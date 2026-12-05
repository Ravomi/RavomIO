//! Zero-dependency ELF32/ELF64 little-endian program/section header, symbol, and memory budget analyzer.

use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Optional firmware memory budget constraints for CI / pre-flash size gates.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryBudget {
    /// Maximum allowed Flash footprint in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_flash_bytes: Option<u64>,
    /// Maximum allowed static RAM footprint (`.iram + .data + .bss`) in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_ram_bytes: Option<u64>,
    /// Minimum required `.stack` reservation in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_stack_bytes: Option<u64>,
    /// Maximum allowed size of any single ELF symbol (catches bloated async `Future`s or arrays).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_symbol_bytes: Option<u64>,
}

impl MemoryBudget {
    /// Returns `true` when at least one budget constraint is configured.
    pub fn has_any(&self) -> bool {
        self.max_flash_bytes.is_some()
            || self.max_ram_bytes.is_some()
            || self.min_stack_bytes.is_some()
            || self.max_symbol_bytes.is_some()
    }

    /// Validate an [`ElfMemoryReport`] against configured limits, returning
    /// [`AppError::MemoryBudgetExceeded`] if any constraint is violated.
    pub fn validate(&self, report: &ElfMemoryReport) -> Result<()> {
        let mut violations = Vec::new();
        if let Some(max_flash) = self.max_flash_bytes {
            if report.flash_bytes > max_flash {
                violations.push(format!(
                    "flash {} B exceeds max_flash_bytes {} B",
                    report.flash_bytes, max_flash
                ));
            }
        }
        let ram_bytes = report.total_ram_bytes();
        if let Some(max_ram) = self.max_ram_bytes {
            if ram_bytes > max_ram {
                violations.push(format!(
                    "RAM {} B exceeds max_ram_bytes {} B",
                    ram_bytes, max_ram
                ));
            }
        }
        if let Some(min_stack) = self.min_stack_bytes {
            if report.stack_bytes < min_stack {
                violations.push(format!(
                    "stack {} B is below min_stack_bytes {} B",
                    report.stack_bytes, min_stack
                ));
            }
        }
        if let Some(max_sym) = self.max_symbol_bytes {
            if let Some(largest) = report.symbols.iter().find(|s| s.size > max_sym) {
                violations.push(format!(
                    "symbol `{}` ({}) {} B exceeds max_symbol_bytes {} B",
                    largest.name, largest.section, largest.size, max_sym
                ));
            }
        }
        if violations.is_empty() {
            Ok(())
        } else {
            Err(AppError::MemoryBudgetExceeded(violations.join("; ")))
        }
    }
}

const ELF_MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];
const ELF_CLASS_32: u8 = 1;
const ELF_CLASS_64: u8 = 2;
const ELF_DATA_LSB: u8 = 1;

const PT_LOAD: u32 = 1;

const SHT_NULL: u32 = 0;
const SHT_SYMTAB: u32 = 2;
const SHT_NOBITS: u32 = 8;

const SHF_WRITE: u64 = 0x1;
const SHF_ALLOC: u64 = 0x2;
const SHF_EXECINSTR: u64 = 0x4;

const STT_NOTYPE: u8 = 0;
const STT_OBJECT: u8 = 1;
const STT_FUNC: u8 = 2;

const MAX_STORED_SYMBOLS: usize = 500;
const ZERO_SIZE_LABEL_WINDOW: u64 = 0x1000;

/// Memory footprint of a single allocatable ELF section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionUsage {
    /// Section name from `.shstrtab` (e.g. `.text`, `.rodata`, `.data`, `.bss`, `.stack`).
    pub name: String,
    /// Virtual memory address (`sh_addr`) from the ELF section header.
    pub addr: u64,
    /// Section size in bytes (`sh_size`).
    pub size: u64,
}

/// An ELF `PT_LOAD` program segment describing physical (LMA) vs. virtual (VMA) placement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadSegment {
    /// Virtual memory address (`p_vaddr`).
    pub vaddr: u64,
    /// Physical load memory address (`p_paddr`).
    pub paddr: u64,
    /// Bytes stored in the ELF file (`p_filesz`).
    pub file_size: u64,
    /// Bytes occupied in target memory at runtime (`p_memsz`).
    pub mem_size: u64,
    /// ELF segment permission bits (`PF_R=4`, `PF_W=2`, `PF_X=1`).
    pub flags: u32,
}

impl LoadSegment {
    /// Format segment flags as a compact `RWX` string (e.g. `"RX"`, `"RW"`, `"R"`).
    pub fn flags_str(&self) -> String {
        let mut s = String::with_capacity(3);
        if (self.flags & 0x4) != 0 {
            s.push('R');
        }
        if (self.flags & 0x2) != 0 {
            s.push('W');
        }
        if (self.flags & 0x1) != 0 {
            s.push('X');
        }
        if s.is_empty() {
            s.push('-');
        }
        s
    }

    /// Return `true` when this loadable segment copies initialized bytes from Flash LMA (`paddr`)
    /// into a different runtime RAM VMA (`vaddr`).
    pub fn is_lma_vma_copy(&self) -> bool {
        self.file_size > 0 && self.paddr != self.vaddr
    }
}

/// Footprint of an individual function or static object from `.symtab`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolUsage {
    /// Demangled symbol name when Rust mangling is recognized, otherwise `raw_name`.
    pub name: String,
    /// Raw mangled symbol name from `.strtab`.
    pub raw_name: String,
    /// Owning ELF section name (e.g. `.text`, `.bss`, `.rodata`).
    pub section: String,
    /// Symbol address (`st_value`).
    pub addr: u64,
    /// Symbol byte size (`st_size`).
    pub size: u64,
    /// Symbol kind (`"FUNC"` or `"OBJ"`).
    pub kind: String,
}

/// Per-section byte delta between two builds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SectionDelta {
    /// Section name.
    pub name: String,
    /// Section size in the baseline report.
    pub before: u64,
    /// Section size in the current report.
    pub after: u64,
    /// Signed difference (`after - before`).
    pub delta: i64,
}

/// Per-symbol byte delta between two builds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolDelta {
    /// Demangled symbol name.
    pub name: String,
    /// Symbol kind (`"FUNC"` or `"OBJ"`).
    pub kind: String,
    /// Owning ELF section (from the post-change build when present).
    pub section: String,
    /// Symbol size in the baseline build.
    pub before: u64,
    /// Symbol size in the current build.
    pub after: u64,
    /// Signed difference (`after - before`).
    pub delta: i64,
}

/// Memory usage delta between a baseline [`ElfMemoryReport`] and a current report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryDiff {
    /// Signed Flash delta in bytes.
    pub flash_delta: i64,
    /// Signed RAM code (`.iram`/`.rwtext`/`.ramfunc`) delta in bytes.
    pub ram_code_delta: i64,
    /// Signed `.data` delta in bytes.
    pub ram_data_delta: i64,
    /// Signed `.bss` delta in bytes.
    pub ram_bss_delta: i64,
    /// Signed total static RAM delta in bytes.
    pub total_ram_delta: i64,
    /// Signed `.stack` delta in bytes.
    pub stack_delta: i64,
    /// Per-section deltas sorted by largest absolute change.
    pub section_deltas: Vec<SectionDelta>,
    /// Per-symbol deltas sorted by largest absolute change.
    #[serde(default)]
    pub symbol_deltas: Vec<SymbolDelta>,
}

fn fmt_signed_bytes(delta: i64) -> String {
    if delta > 0 {
        format!("+{delta} B")
    } else {
        format!("{delta} B")
    }
}

fn fmt_signed_kib(delta: i64) -> String {
    let kib = delta as f64 / 1024.0;
    if delta > 0 {
        format!("+{kib:.1} KiB")
    } else {
        format!("{kib:.1} KiB")
    }
}

impl MemoryDiff {
    /// Return `true` when all region, section, and symbol deltas are zero.
    pub fn is_empty(&self) -> bool {
        self.flash_delta == 0
            && self.ram_code_delta == 0
            && self.ram_data_delta == 0
            && self.ram_bss_delta == 0
            && self.total_ram_delta == 0
            && self.stack_delta == 0
            && self.section_deltas.is_empty()
            && self.symbol_deltas.is_empty()
    }

    /// Format a concise single-line signed delta summary for CLI and build logs.
    pub fn summary_line(&self) -> String {
        format!(
            "Delta: Flash {}, RAM {}, Stack {}",
            fmt_signed_bytes(self.flash_delta),
            fmt_signed_bytes(self.total_ram_delta),
            fmt_signed_bytes(self.stack_delta),
        )
    }

    /// Render an aligned table of the largest symbol-level size changes.
    pub fn format_symbol_deltas(&self, limit: usize) -> String {
        if self.symbol_deltas.is_empty() || limit == 0 {
            return "Changed symbols: (none)".to_string();
        }
        let shown = &self.symbol_deltas[..self.symbol_deltas.len().min(limit)];
        let mut out = String::new();
        let _ = writeln!(out, "Changed symbols (top {}):", shown.len());
        let _ = writeln!(
            out,
            "  {:<5} {:<16} {:>9} {:>9} {:>10}  SYMBOL",
            "KIND", "SECTION", "BEFORE", "AFTER", "DELTA"
        );
        for d in shown {
            let _ = writeln!(
                out,
                "  {:<5} {:<16} {:>9} {:>9} {:>10}  {}",
                d.kind,
                d.section,
                d.before,
                d.after,
                fmt_signed_bytes(d.delta),
                d.name
            );
        }
        out.trim_end().to_string()
    }

    /// Render a multi-line signed delta breakdown and top changed sections table.
    pub fn format_detailed(&self, top: usize) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "Delta vs baseline:\n  Flash: {:>10} ({})\n  RAM:   {:>10} ({})\n  Stack: {:>10} ({})",
            fmt_signed_kib(self.flash_delta),
            fmt_signed_bytes(self.flash_delta),
            fmt_signed_kib(self.total_ram_delta),
            fmt_signed_bytes(self.total_ram_delta),
            fmt_signed_kib(self.stack_delta),
            fmt_signed_bytes(self.stack_delta),
        );
        if !self.section_deltas.is_empty() && top > 0 {
            let shown = &self.section_deltas[..self.section_deltas.len().min(top)];
            let _ = writeln!(out, "\nChanged sections (top {}):", shown.len());
            let _ = writeln!(
                out,
                "  {:<22} {:>10} {:>10} {:>12}",
                "SECTION", "BEFORE", "AFTER", "DELTA"
            );
            for d in shown {
                let _ = writeln!(
                    out,
                    "  {:<22} {:>10} {:>10} {:>12}",
                    d.name,
                    d.before,
                    d.after,
                    fmt_signed_bytes(d.delta)
                );
            }
        }
        out.trim_end().to_string()
    }
}

/// Aggregated Flash, RAM, stack, segment, and symbol memory usage extracted from an ELF binary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElfMemoryReport {
    /// Total bytes stored in non-volatile Flash (`.text`, `.rodata`, `.data` LMA, etc.).
    pub flash_bytes: u64,
    /// Total file-backed bytes summed across `PT_LOAD` program headers (`p_filesz`).
    #[serde(default)]
    pub loadable_flash_bytes: u64,
    /// RAM-resident executable code bytes (e.g. ESP32 IRAM `.trap`/`.rwtext*`, ARM/RP2040 `.ramfunc*`/`.time_critical*`).
    pub ram_code_bytes: u64,
    /// Initialized static RAM bytes (`.data`, `.data.*`, etc.).
    pub ram_data_bytes: u64,
    /// Zero-initialized static RAM bytes (`.bss`, `.sbss`, etc., excluding `.stack`).
    pub ram_bss_bytes: u64,
    /// Dedicated stack reservation bytes (`.stack*`), when defined in the ELF.
    pub stack_bytes: u64,
    /// Individual non-empty allocatable sections in section-table order.
    pub sections: Vec<SectionUsage>,
    /// Loadable `PT_LOAD` program headers present in the ELF.
    #[serde(default)]
    pub segments: Vec<LoadSegment>,
    /// Largest `.symtab` functions and static objects sorted descending by size.
    #[serde(default)]
    pub symbols: Vec<SymbolUsage>,
}

impl ElfMemoryReport {
    /// Combined static RAM usage (`ram_code_bytes + ram_data_bytes + ram_bss_bytes`).
    pub fn total_ram_bytes(&self) -> u64 {
        self.ram_code_bytes
            .saturating_add(self.ram_data_bytes)
            .saturating_add(self.ram_bss_bytes)
    }

    /// Format a concise single-line Flash / RAM / Stack summary for CLI and build logs.
    pub fn summary_line(&self) -> String {
        if self.ram_code_bytes > 0 {
            format!(
                "Memory: Flash {} B, RAM {} B (.iram {} B + .data {} B + .bss {} B), Stack {} B",
                self.flash_bytes,
                self.total_ram_bytes(),
                self.ram_code_bytes,
                self.ram_data_bytes,
                self.ram_bss_bytes,
                self.stack_bytes
            )
        } else {
            format!(
                "Memory: Flash {} B, RAM {} B (.data {} B + .bss {} B), Stack {} B",
                self.flash_bytes,
                self.total_ram_bytes(),
                self.ram_data_bytes,
                self.ram_bss_bytes,
                self.stack_bytes
            )
        }
    }

    /// Return the largest allocatable sections sorted by descending byte size.
    pub fn top_sections(&self, limit: usize) -> Vec<&SectionUsage> {
        let mut sorted: Vec<&SectionUsage> = self.sections.iter().collect();
        sorted.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
        sorted.truncate(limit);
        sorted
    }

    /// Return up to `limit` largest `.symtab` symbols sorted descending by byte size.
    pub fn top_symbols(&self, limit: usize) -> &[SymbolUsage] {
        &self.symbols[..self.symbols.len().min(limit)]
    }

    /// Render a human-readable table of the largest `.symtab` functions and static objects.
    pub fn format_symbols_table(&self, limit: usize) -> String {
        let top = self.top_symbols(limit);
        if top.is_empty() {
            return "Top symbols: (none — binary is stripped or has no .symtab)".to_string();
        }
        let mut out = String::new();
        let _ = writeln!(out, "Top {} symbols:", top.len());
        let _ = writeln!(
            out,
            "  {:<5} {:<16} {:>9} {:>8}  SYMBOL",
            "KIND", "SECTION", "BYTES", "KiB"
        );
        for sym in top {
            let _ = writeln!(
                out,
                "  {:<5} {:<16} {:>9} {:>8.1}  {}",
                sym.kind,
                sym.section,
                sym.size,
                sym.size as f64 / 1024.0,
                sym.name
            );
        }
        out.trim_end().to_string()
    }

    /// Render a human-readable table of `PT_LOAD` program segments.
    pub fn format_segments_table(&self) -> String {
        if self.segments.is_empty() {
            return "PT_LOAD segments: (none)".to_string();
        }
        let mut out = String::new();
        let _ = writeln!(
            out,
            "PT_LOAD segments ({}, file-backed {} B / {:.1} KiB):",
            self.segments.len(),
            self.loadable_flash_bytes,
            self.loadable_flash_bytes as f64 / 1024.0
        );
        let _ = writeln!(
            out,
            "  {:<4} {:>10} {:>10} {:>10} {:>10}  ROLE",
            "FLG", "VADDR", "PADDR", "FILESZ", "MEMSZ"
        );
        for seg in &self.segments {
            let role = if seg.is_lma_vma_copy() {
                "LMA->VMA copy"
            } else if seg.file_size == 0 {
                "NOBITS/RAM"
            } else {
                "in-place"
            };
            let _ = writeln!(
                out,
                "  {:<4} 0x{:08x} 0x{:08x} {:>10} {:>10}  {}",
                seg.flags_str(),
                seg.vaddr,
                seg.paddr,
                seg.file_size,
                seg.mem_size,
                role
            );
        }
        out.trim_end().to_string()
    }

    /// Render a human-readable multi-line memory summary with optional board/budget utilization
    /// and a sorted breakdown of the largest sections.
    pub fn format_detailed(
        &self,
        board_flash: Option<u64>,
        board_ram: Option<u64>,
        budget: Option<&MemoryBudget>,
        top: usize,
    ) -> String {
        let mut out = String::new();
        let flash_cap = budget
            .and_then(|b| b.max_flash_bytes)
            .map(|v| ("budget", v))
            .or_else(|| board_flash.map(|v| ("board", v)));
        let ram_cap = budget
            .and_then(|b| b.max_ram_bytes)
            .map(|v| ("budget", v))
            .or_else(|| board_ram.map(|v| ("board", v)));

        let flash_pct = match flash_cap {
            Some((label, cap)) if cap > 0 => format!(
                " ({:.1}% of {} {:.1} KiB)",
                (self.flash_bytes as f64 / cap as f64) * 100.0,
                label,
                cap as f64 / 1024.0
            ),
            _ => String::new(),
        };
        let _ = writeln!(
            out,
            "Flash: {:>8.1} KiB ({} B){}",
            self.flash_bytes as f64 / 1024.0,
            self.flash_bytes,
            flash_pct
        );

        let total_ram = self.total_ram_bytes();
        let ram_breakdown = if self.ram_code_bytes > 0 {
            format!(
                ".iram {} B + .data {} B + .bss {} B",
                self.ram_code_bytes, self.ram_data_bytes, self.ram_bss_bytes
            )
        } else {
            format!(
                ".data {} B + .bss {} B",
                self.ram_data_bytes, self.ram_bss_bytes
            )
        };
        let ram_pct = match ram_cap {
            Some((label, cap)) if cap > 0 => format!(
                " ({:.1}% of {} {:.1} KiB)",
                (total_ram as f64 / cap as f64) * 100.0,
                label,
                cap as f64 / 1024.0
            ),
            _ => String::new(),
        };
        let _ = writeln!(
            out,
            "RAM:   {:>8.1} KiB ({} B) [{ram_breakdown}]{ram_pct}",
            total_ram as f64 / 1024.0,
            total_ram
        );

        let stack_note = match budget.and_then(|b| b.min_stack_bytes) {
            Some(min_stack) => format!(" (min {min_stack} B)"),
            None => String::new(),
        };
        let _ = writeln!(
            out,
            "Stack: {:>8.1} KiB ({} B){}",
            self.stack_bytes as f64 / 1024.0,
            self.stack_bytes,
            stack_note
        );

        let top_list = self.top_sections(top);
        if !top_list.is_empty() {
            let _ = writeln!(out, "\nTop {} sections:", top_list.len());
            let _ = writeln!(
                out,
                "  {:<22} {:>10} {:>10} {:>9}",
                "SECTION", "ADDR", "BYTES", "KiB"
            );
            for sec in top_list {
                let _ = writeln!(
                    out,
                    "  {:<22} 0x{:08x} {:>10} {:>9.1}",
                    sec.name,
                    sec.addr,
                    sec.size,
                    sec.size as f64 / 1024.0
                );
            }
        }
        out.trim_end().to_string()
    }
}

fn invalid_elf(msg: impl Into<String>) -> AppError {
    AppError::Io(io::Error::new(io::ErrorKind::InvalidData, msg.into()))
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| invalid_elf("truncated ELF u16 field"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| invalid_elf("truncated ELF u32 field"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64_le(bytes: &[u8], offset: usize) -> Result<u64> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or_else(|| invalid_elf("truncated ELF u64 field"))?;
    Ok(u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

struct RawSectionHeader {
    name_offset: u32,
    sh_type: u32,
    sh_flags: u64,
    sh_addr: u64,
    sh_offset: u64,
    sh_size: u64,
    sh_link: u32,
    sh_entsize: u64,
}

fn parse_section_header(bytes: &[u8], offset: usize, is_64bit: bool) -> Result<RawSectionHeader> {
    if is_64bit {
        Ok(RawSectionHeader {
            name_offset: read_u32_le(bytes, offset)?,
            sh_type: read_u32_le(bytes, offset + 4)?,
            sh_flags: read_u64_le(bytes, offset + 8)?,
            sh_addr: read_u64_le(bytes, offset + 16)?,
            sh_offset: read_u64_le(bytes, offset + 24)?,
            sh_size: read_u64_le(bytes, offset + 32)?,
            sh_link: read_u32_le(bytes, offset + 40)?,
            sh_entsize: read_u64_le(bytes, offset + 56)?,
        })
    } else {
        Ok(RawSectionHeader {
            name_offset: read_u32_le(bytes, offset)?,
            sh_type: read_u32_le(bytes, offset + 4)?,
            sh_flags: u64::from(read_u32_le(bytes, offset + 8)?),
            sh_addr: u64::from(read_u32_le(bytes, offset + 12)?),
            sh_offset: u64::from(read_u32_le(bytes, offset + 16)?),
            sh_size: u64::from(read_u32_le(bytes, offset + 20)?),
            sh_link: read_u32_le(bytes, offset + 24)?,
            sh_entsize: u64::from(read_u32_le(bytes, offset + 36)?),
        })
    }
}

fn parse_load_segments(bytes: &[u8], is_64bit: bool) -> Result<Vec<LoadSegment>> {
    let (e_phoff, e_phentsize, e_phnum) = if is_64bit {
        (
            read_u64_le(bytes, 32)?,
            read_u16_le(bytes, 54)?,
            read_u16_le(bytes, 56)?,
        )
    } else {
        (
            u64::from(read_u32_le(bytes, 28)?),
            read_u16_le(bytes, 42)?,
            read_u16_le(bytes, 44)?,
        )
    };
    if e_phoff == 0 || e_phnum == 0 {
        return Ok(Vec::new());
    }
    let min_phentsize = if is_64bit { 56usize } else { 32usize };
    let phentsize = usize::from(e_phentsize);
    if phentsize < min_phentsize {
        return Ok(Vec::new());
    }
    let Ok(phoff) = usize::try_from(e_phoff) else {
        return Ok(Vec::new());
    };
    let phnum = usize::from(e_phnum);
    let Some(table_len) = phnum.checked_mul(phentsize) else {
        return Ok(Vec::new());
    };
    let Some(table_end) = phoff.checked_add(table_len) else {
        return Ok(Vec::new());
    };
    if table_end > bytes.len() {
        return Ok(Vec::new());
    }

    let mut segments = Vec::new();
    for idx in 0..phnum {
        let off = phoff + idx * phentsize;
        let p_type = read_u32_le(bytes, off)?;
        if p_type != PT_LOAD {
            continue;
        }
        let seg = if is_64bit {
            LoadSegment {
                flags: read_u32_le(bytes, off + 4)?,
                vaddr: read_u64_le(bytes, off + 16)?,
                paddr: read_u64_le(bytes, off + 24)?,
                file_size: read_u64_le(bytes, off + 32)?,
                mem_size: read_u64_le(bytes, off + 40)?,
            }
        } else {
            LoadSegment {
                vaddr: u64::from(read_u32_le(bytes, off + 8)?),
                paddr: u64::from(read_u32_le(bytes, off + 12)?),
                file_size: u64::from(read_u32_le(bytes, off + 16)?),
                mem_size: u64::from(read_u32_le(bytes, off + 20)?),
                flags: read_u32_le(bytes, off + 24)?,
            }
        };
        if seg.mem_size > 0 {
            segments.push(seg);
        }
    }
    Ok(segments)
}

fn unescape_legacy_rust_segment(seg: &str) -> String {
    seg.replace("$LT$", "<")
        .replace("$GT$", ">")
        .replace("$u20$", " ")
        .replace("$C$", ",")
        .replace("$BP$", "*")
        .replace("$RF$", "&")
        .replace("$LP$", "(")
        .replace("$RP$", ")")
        .replace("..", "::")
}

fn is_rust_legacy_hash(seg: &str) -> bool {
    seg.len() == 17 && seg.starts_with('h') && seg[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn demangle_legacy_rust(raw: &str) -> Option<String> {
    let body = raw.strip_prefix("_ZN").or_else(|| raw.strip_prefix("ZN"))?;
    let mut rest = body;
    let mut parts = Vec::new();
    while !rest.is_empty() && !rest.starts_with('E') {
        let digits_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len == 0 {
            return None;
        }
        let len: usize = rest[..digits_len].parse().ok()?;
        let after_len = &rest[digits_len..];
        if len == 0 || after_len.len() < len {
            return None;
        }
        parts.push(&after_len[..len]);
        rest = &after_len[len..];
    }
    if parts.is_empty() {
        return None;
    }
    if parts.last().is_some_and(|last| is_rust_legacy_hash(last)) {
        parts.pop();
    }
    if parts.is_empty() {
        return None;
    }
    let cleaned: Vec<String> = parts
        .into_iter()
        .map(unescape_legacy_rust_segment)
        .collect();
    Some(cleaned.join("::"))
}

fn demangle_v0_rust(raw: &str) -> Option<String> {
    let body = raw.strip_prefix("_R")?;
    let b = body.as_bytes();
    let mut i = 0usize;
    let mut parts = Vec::new();
    while i < b.len() {
        let ch = b[i];
        if (ch == b's' || ch == b'B') && i + 1 < b.len() {
            if let Some(rel_end) = b[i + 1..].iter().position(|&c| c == b'_') {
                let disambig = &b[i + 1..i + 1 + rel_end];
                if disambig.iter().all(|c| c.is_ascii_alphanumeric()) {
                    i = i + 1 + rel_end + 1;
                    continue;
                }
            }
        }
        if ch == b'K' && i + 2 < b.len() {
            if let Some(rel_end) = b[i + 2..].iter().position(|&c| c == b'_') {
                if rel_end <= 18 {
                    i = i + 2 + rel_end + 1;
                    continue;
                }
            }
        }
        if ch.is_ascii_digit() && ch != b'0' {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() && j - i < 5 {
                j += 1;
            }
            if let Ok(len) = std::str::from_utf8(&b[i..j]).unwrap_or("").parse::<usize>() {
                let start = if j < b.len() && b[j] == b'_' {
                    j + 1
                } else {
                    j
                };
                if let Some(end) = start.checked_add(len) {
                    if end <= b.len() {
                        let slice = &b[start..end];
                        if !slice.is_empty()
                            && slice
                                .iter()
                                .all(|&c| c.is_ascii_alphanumeric() || c == b'_')
                        {
                            if let Ok(ident) = std::str::from_utf8(slice) {
                                parts.push(ident.to_string());
                                i = end;
                                continue;
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("::"))
    }
}

/// Demangle legacy Rust (`_ZN...E`) and Rust v0 (`_R...`) symbol names without external crates.
pub fn demangle_symbol_name(raw: &str) -> String {
    if raw.starts_with("_R") {
        if let Some(d) = demangle_v0_rust(raw) {
            return d;
        }
    } else if raw.starts_with("_ZN") || raw.starts_with("ZN") {
        if let Some(d) = demangle_legacy_rust(raw) {
            return d;
        }
    }
    raw.to_string()
}

fn is_ignored_compiler_symbol(raw_name: &str) -> bool {
    raw_name.is_empty()
        || matches!(raw_name, "$t" | "$d" | "$a" | "$x")
        || raw_name.starts_with("$t.")
        || raw_name.starts_with("$d.")
        || raw_name.starts_with("$x.")
        || raw_name.starts_with(".L")
}

fn parse_all_symbols(
    bytes: &[u8],
    raw_sections: &[RawSectionHeader],
    shstrtab: &[u8],
    is_64bit: bool,
    include_zero_size: bool,
) -> Vec<SymbolUsage> {
    let Some(sym_hdr) = raw_sections.iter().find(|s| s.sh_type == SHT_SYMTAB) else {
        return Vec::new();
    };
    let min_entsize = if is_64bit { 24usize } else { 16usize };
    let Ok(entsize) = usize::try_from(sym_hdr.sh_entsize) else {
        return Vec::new();
    };
    if entsize < min_entsize {
        return Vec::new();
    }
    let Ok(sym_off) = usize::try_from(sym_hdr.sh_offset) else {
        return Vec::new();
    };
    let Ok(sym_sz) = usize::try_from(sym_hdr.sh_size) else {
        return Vec::new();
    };
    let Some(sym_end) = sym_off.checked_add(sym_sz) else {
        return Vec::new();
    };
    if sym_end > bytes.len() {
        return Vec::new();
    }

    let Some(str_hdr) = raw_sections.get(sym_hdr.sh_link as usize) else {
        return Vec::new();
    };
    let Ok(str_off) = usize::try_from(str_hdr.sh_offset) else {
        return Vec::new();
    };
    let Ok(str_sz) = usize::try_from(str_hdr.sh_size) else {
        return Vec::new();
    };
    let Some(str_end) = str_off.checked_add(str_sz) else {
        return Vec::new();
    };
    let Some(strtab) = bytes.get(str_off..str_end) else {
        return Vec::new();
    };

    let count = sym_sz / entsize;
    let mut symbols = Vec::new();
    for idx in 0..count {
        let off = sym_off + idx * entsize;
        let parsed = if is_64bit {
            (|| -> Result<(u32, u8, u16, u64, u64)> {
                Ok((
                    read_u32_le(bytes, off)?,
                    bytes[off + 4],
                    read_u16_le(bytes, off + 6)?,
                    read_u64_le(bytes, off + 8)?,
                    read_u64_le(bytes, off + 16)?,
                ))
            })()
        } else {
            (|| -> Result<(u32, u8, u16, u64, u64)> {
                Ok((
                    read_u32_le(bytes, off)?,
                    bytes[off + 12],
                    read_u16_le(bytes, off + 14)?,
                    u64::from(read_u32_le(bytes, off + 4)?),
                    u64::from(read_u32_le(bytes, off + 8)?),
                ))
            })()
        };
        let Ok((st_name, st_info, st_shndx, st_value, st_size)) = parsed else {
            break;
        };
        if st_shndx == 0 || st_shndx >= 0xff00 {
            continue;
        }
        if !include_zero_size && st_size == 0 {
            continue;
        }
        let sec_hdr = raw_sections.get(usize::from(st_shndx));
        let st_type = st_info & 0x0f;
        let kind = match st_type {
            STT_FUNC => "FUNC",
            STT_OBJECT => "OBJ",
            STT_NOTYPE if include_zero_size => {
                if sec_hdr.is_some_and(|s| (s.sh_flags & SHF_EXECINSTR) != 0) {
                    "FUNC"
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        let raw_name = read_c_str(strtab, st_name);
        if is_ignored_compiler_symbol(&raw_name) {
            continue;
        }
        let section = sec_hdr
            .map(|sec| read_c_str(shstrtab, sec.name_offset))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("sh#{st_shndx}"));
        let name = demangle_symbol_name(&raw_name);
        symbols.push(SymbolUsage {
            name,
            raw_name,
            section,
            addr: st_value,
            size: st_size,
            kind: kind.to_string(),
        });
    }
    symbols
}

fn parse_symbols(
    bytes: &[u8],
    raw_sections: &[RawSectionHeader],
    shstrtab: &[u8],
    is_64bit: bool,
) -> Vec<SymbolUsage> {
    let mut symbols = parse_all_symbols(bytes, raw_sections, shstrtab, is_64bit, false);
    symbols.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    symbols.truncate(MAX_STORED_SYMBOLS);
    symbols
}

fn read_c_str(table: &[u8], offset: u32) -> String {
    let start = offset as usize;
    let Some(rest) = table.get(start..) else {
        return String::new();
    };
    let len = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    String::from_utf8_lossy(&rest[..len]).into_owned()
}

fn is_stack_section(name: &str) -> bool {
    name == ".stack" || name.starts_with(".stack.") || name == ".stack_dummy"
}

fn is_bss_name(name: &str) -> bool {
    matches!(
        name,
        ".bss" | ".sbss" | ".uninit" | ".noinit" | ".dtcm" | ".ccmram"
    ) || name.starts_with(".bss.")
        || name.starts_with(".sbss.")
        || name.starts_with(".uninit.")
        || name.starts_with(".noinit.")
        || name.starts_with(".dtcm.")
        || name.starts_with(".ccmram.")
}

fn is_ram_code_section(name: &str) -> bool {
    matches!(
        name,
        ".trap"
            | ".rwtext"
            | ".ramfunc"
            | ".time_critical"
            | ".iram"
            | ".iram0.text"
            | ".iram1"
            | ".fast.text"
            | ".itcm"
            | ".itcm.text"
    ) || name.starts_with(".rwtext.")
        || name.starts_with(".ramfunc.")
        || name.starts_with(".time_critical.")
        || name.starts_with(".iram.")
        || name.starts_with(".iram0.text.")
        || name.starts_with(".iram1.")
        || name.starts_with(".fast.text.")
        || name.starts_with(".itcm.")
}

/// Inspect a little-endian ELF32 or ELF64 firmware binary and summarize Flash, RAM, and stack usage.
pub fn inspect_elf_memory(path: &Path) -> Result<ElfMemoryReport> {
    let bytes = fs::read(path)?;
    inspect_elf_memory_bytes(&bytes)
}

/// Return `true` when `path` begins with the 4-byte ELF magic header (`\x7fELF`).
pub fn is_elf_file(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).is_ok() && magic == ELF_MAGIC
}

fn parse_elf_sections_and_shstrtab(bytes: &[u8]) -> Result<(bool, Vec<RawSectionHeader>, &[u8])> {
    if bytes.len() < 52 || bytes.get(..4) != Some(&ELF_MAGIC) {
        return Err(invalid_elf("not an ELF binary"));
    }
    let class = bytes[4];
    let is_64bit = match class {
        ELF_CLASS_32 => false,
        ELF_CLASS_64 => {
            if bytes.len() < 64 {
                return Err(invalid_elf("truncated ELF64 header"));
            }
            true
        }
        other => return Err(invalid_elf(format!("unsupported ELF class {other}"))),
    };
    if bytes[5] != ELF_DATA_LSB {
        return Err(invalid_elf(format!(
            "unsupported ELF endianness {} (expected little-endian)",
            bytes[5]
        )));
    }

    let (e_shoff, e_shentsize, e_shnum, e_shstrndx) = if is_64bit {
        (
            read_u64_le(bytes, 40)?,
            read_u16_le(bytes, 58)?,
            read_u16_le(bytes, 60)?,
            read_u16_le(bytes, 62)?,
        )
    } else {
        (
            u64::from(read_u32_le(bytes, 32)?),
            read_u16_le(bytes, 46)?,
            read_u16_le(bytes, 48)?,
            read_u16_le(bytes, 50)?,
        )
    };

    if e_shoff == 0 {
        return Ok((is_64bit, Vec::new(), &[]));
    }

    let min_shentsize = if is_64bit { 64usize } else { 40usize };
    let shentsize = usize::from(e_shentsize);
    if shentsize < min_shentsize {
        return Err(invalid_elf(format!(
            "invalid ELF section header entry size {shentsize}"
        )));
    }
    let shoff = usize::try_from(e_shoff).map_err(|_| invalid_elf("ELF shoff overflow"))?;
    if shoff
        .checked_add(shentsize)
        .is_none_or(|end| end > bytes.len())
    {
        return Err(invalid_elf("ELF section header table out of bounds"));
    }

    let section0 = parse_section_header(bytes, shoff, is_64bit)?;
    let shnum = if e_shnum == 0 {
        usize::try_from(section0.sh_size).map_err(|_| invalid_elf("ELF shnum overflow"))?
    } else {
        usize::from(e_shnum)
    };
    let shstrndx = if e_shstrndx == 0xffff {
        section0.sh_link as usize
    } else {
        usize::from(e_shstrndx)
    };

    let table_len = shnum
        .checked_mul(shentsize)
        .ok_or_else(|| invalid_elf("ELF section table size overflow"))?;
    let table_end = shoff
        .checked_add(table_len)
        .ok_or_else(|| invalid_elf("ELF section table end overflow"))?;
    if table_end > bytes.len() {
        return Err(invalid_elf("ELF section header table extends past EOF"));
    }

    let mut raw_sections = Vec::with_capacity(shnum);
    for idx in 0..shnum {
        let entry_off = shoff + idx * shentsize;
        raw_sections.push(parse_section_header(bytes, entry_off, is_64bit)?);
    }

    let shstrtab = if shstrndx == 0 {
        &[]
    } else if let Some(str_hdr) = raw_sections.get(shstrndx) {
        let str_off = usize::try_from(str_hdr.sh_offset)
            .map_err(|_| invalid_elf("ELF shstrtab offset overflow"))?;
        let str_sz = usize::try_from(str_hdr.sh_size)
            .map_err(|_| invalid_elf("ELF shstrtab size overflow"))?;
        let str_end = str_off
            .checked_add(str_sz)
            .ok_or_else(|| invalid_elf("ELF shstrtab end overflow"))?;
        bytes
            .get(str_off..str_end)
            .ok_or_else(|| invalid_elf("ELF shstrtab out of bounds"))?
    } else {
        &[]
    };

    Ok((is_64bit, raw_sections, shstrtab))
}

/// Parse ELF32/ELF64 section headers from an in-memory buffer.
pub fn inspect_elf_memory_bytes(bytes: &[u8]) -> Result<ElfMemoryReport> {
    let (is_64bit, raw_sections, shstrtab) = parse_elf_sections_and_shstrtab(bytes)?;

    if raw_sections.is_empty() {
        let segments = parse_load_segments(bytes, is_64bit)?;
        let mut loadable_flash_bytes = 0u64;
        let mut ram_code_bytes = 0u64;
        let mut ram_data_bytes = 0u64;
        let mut ram_bss_bytes = 0u64;
        for seg in &segments {
            loadable_flash_bytes = loadable_flash_bytes.saturating_add(seg.file_size);
            let writable = (seg.flags & 2) != 0;
            let executable = (seg.flags & 1) != 0;
            let zero_fill = seg.mem_size.saturating_sub(seg.file_size);
            if seg.is_lma_vma_copy() && executable {
                ram_code_bytes = ram_code_bytes.saturating_add(seg.file_size);
                ram_bss_bytes = ram_bss_bytes.saturating_add(zero_fill);
            } else if writable || seg.is_lma_vma_copy() {
                ram_data_bytes = ram_data_bytes.saturating_add(seg.file_size);
                ram_bss_bytes = ram_bss_bytes.saturating_add(zero_fill);
            }
        }
        return Ok(ElfMemoryReport {
            flash_bytes: loadable_flash_bytes,
            loadable_flash_bytes,
            ram_code_bytes,
            ram_data_bytes,
            ram_bss_bytes,
            segments,
            ..ElfMemoryReport::default()
        });
    }

    let segments = parse_load_segments(bytes, is_64bit)?;
    let symbols = parse_symbols(bytes, &raw_sections, shstrtab, is_64bit);

    let mut flash_bytes = 0u64;
    let mut ram_code_bytes = 0u64;
    let mut ram_data_bytes = 0u64;
    let mut ram_bss_bytes = 0u64;
    let mut stack_bytes = 0u64;
    let mut sections = Vec::new();

    for sec in &raw_sections {
        if sec.sh_type == SHT_NULL || (sec.sh_flags & SHF_ALLOC) == 0 || sec.sh_size == 0 {
            continue;
        }
        let name = read_c_str(shstrtab, sec.name_offset);
        sections.push(SectionUsage {
            name: name.clone(),
            addr: sec.sh_addr,
            size: sec.sh_size,
        });

        if is_stack_section(&name) {
            stack_bytes = stack_bytes.saturating_add(sec.sh_size);
            continue;
        }
        // esp-hal / embedded linker scripts emit *_dummy NOBITS VMA spacers that occupy neither Flash nor DRAM.
        if sec.sh_type == SHT_NOBITS && name.ends_with("_dummy") {
            continue;
        }

        let writable = (sec.sh_flags & SHF_WRITE) != 0;
        if sec.sh_type == SHT_NOBITS {
            if writable || is_bss_name(&name) {
                ram_bss_bytes = ram_bss_bytes.saturating_add(sec.sh_size);
            }
        } else {
            let in_lma_vma_copy = segments.iter().any(|seg| {
                seg.is_lma_vma_copy()
                    && sec.sh_addr >= seg.vaddr
                    && sec.sh_addr < seg.vaddr.saturating_add(seg.mem_size)
            });
            flash_bytes = flash_bytes.saturating_add(sec.sh_size);
            if is_ram_code_section(&name)
                || (in_lma_vma_copy && (sec.sh_flags & SHF_EXECINSTR) != 0)
            {
                ram_code_bytes = ram_code_bytes.saturating_add(sec.sh_size);
            } else if writable || in_lma_vma_copy {
                ram_data_bytes = ram_data_bytes.saturating_add(sec.sh_size);
            }
        }
    }

    let loadable_flash_bytes = if segments.is_empty() {
        flash_bytes
    } else {
        segments
            .iter()
            .map(|s| s.file_size)
            .fold(0u64, u64::saturating_add)
    };

    Ok(ElfMemoryReport {
        flash_bytes,
        loadable_flash_bytes,
        ram_code_bytes,
        ram_data_bytes,
        ram_bss_bytes,
        stack_bytes,
        sections,
        segments,
        symbols,
    })
}

fn signed_delta(after: u64, before: u64) -> i64 {
    i64::try_from(after)
        .unwrap_or(i64::MAX)
        .saturating_sub(i64::try_from(before).unwrap_or(i64::MAX))
}

/// Compute Flash, RAM, stack, section, and symbol byte deltas between `before` and `after`.
pub fn diff_memory_reports(before: &ElfMemoryReport, after: &ElfMemoryReport) -> MemoryDiff {
    let mut before_map: BTreeMap<&str, u64> = BTreeMap::new();
    for sec in &before.sections {
        *before_map.entry(sec.name.as_str()).or_insert(0) += sec.size;
    }
    let mut after_map: BTreeMap<&str, u64> = BTreeMap::new();
    for sec in &after.sections {
        *after_map.entry(sec.name.as_str()).or_insert(0) += sec.size;
    }

    let mut all_names: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for (name, &b) in &before_map {
        all_names.entry(name).or_insert((0, 0)).0 = b;
    }
    for (name, &a) in &after_map {
        all_names.entry(name).or_insert((0, 0)).1 = a;
    }

    let mut section_deltas: Vec<SectionDelta> = all_names
        .into_iter()
        .filter_map(|(name, (b, a))| {
            let delta = signed_delta(a, b);
            (delta != 0).then(|| SectionDelta {
                name: name.to_string(),
                before: b,
                after: a,
                delta,
            })
        })
        .collect();
    section_deltas.sort_by(|a, b| {
        b.delta
            .abs()
            .cmp(&a.delta.abs())
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut sym_map: BTreeMap<(&str, &str), (u64, u64, &str)> = BTreeMap::new();
    for sym in &before.symbols {
        let entry = sym_map
            .entry((sym.name.as_str(), sym.kind.as_str()))
            .or_insert((0, 0, sym.section.as_str()));
        entry.0 = entry.0.saturating_add(sym.size);
    }
    for sym in &after.symbols {
        let entry = sym_map
            .entry((sym.name.as_str(), sym.kind.as_str()))
            .or_insert((0, 0, sym.section.as_str()));
        entry.1 = entry.1.saturating_add(sym.size);
        entry.2 = sym.section.as_str();
    }

    let mut symbol_deltas: Vec<SymbolDelta> = sym_map
        .into_iter()
        .filter_map(|((name, kind), (b, a, section))| {
            let delta = signed_delta(a, b);
            (delta != 0).then(|| SymbolDelta {
                name: name.to_string(),
                kind: kind.to_string(),
                section: section.to_string(),
                before: b,
                after: a,
                delta,
            })
        })
        .collect();
    symbol_deltas.sort_by(|a, b| {
        b.delta
            .abs()
            .cmp(&a.delta.abs())
            .then_with(|| a.name.cmp(&b.name))
    });

    MemoryDiff {
        flash_delta: signed_delta(after.flash_bytes, before.flash_bytes),
        ram_code_delta: signed_delta(after.ram_code_bytes, before.ram_code_bytes),
        ram_data_delta: signed_delta(after.ram_data_bytes, before.ram_data_bytes),
        ram_bss_delta: signed_delta(after.ram_bss_bytes, before.ram_bss_bytes),
        total_ram_delta: signed_delta(after.total_ram_bytes(), before.total_ram_bytes()),
        stack_delta: signed_delta(after.stack_bytes, before.stack_bytes),
        section_deltas,
        symbol_deltas,
    }
}

/// Decoded symbol match for a runtime address observed in crash logs or backtraces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedSymbol {
    /// Demangled symbol name.
    pub name: String,
    /// Owning ELF section name (e.g. `.text`, `.rwtext`, `.bss`).
    pub section: String,
    /// Base virtual address of the symbol.
    pub addr: u64,
    /// Byte offset inside the symbol (`query_addr - symbol.addr`).
    pub offset: u64,
    /// Symbol kind (`"FUNC"` or `"OBJ"`).
    pub kind: String,
}

impl ResolvedSymbol {
    /// Format as `<name> + 0x<offset>` when offset > 0, or `<name>` at exact entry.
    pub fn display_name(&self) -> String {
        if self.offset == 0 {
            self.name.clone()
        } else {
            format!("{} + 0x{:x}", self.name, self.offset)
        }
    }
}

/// Full-ELF address-to-symbol resolver for live crash backtrace decoding on serial streams.
#[derive(Debug, Clone, Default)]
pub struct SymbolResolver {
    funcs: Vec<SymbolUsage>,
    objects: Vec<SymbolUsage>,
}

impl SymbolResolver {
    /// Build a [`SymbolResolver`] by indexing all `.symtab` symbols from an ELF file.
    pub fn from_elf(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)?;
        Self::from_elf_bytes(&bytes)
    }

    /// Build a [`SymbolResolver`] from in-memory ELF32/ELF64 bytes.
    pub fn from_elf_bytes(bytes: &[u8]) -> Result<Self> {
        let (is_64bit, raw_sections, shstrtab) = parse_elf_sections_and_shstrtab(bytes)?;
        let all = parse_all_symbols(bytes, &raw_sections, shstrtab, is_64bit, true);
        let mut funcs = Vec::new();
        let mut objects = Vec::new();
        for mut sym in all {
            if sym.kind == "FUNC" {
                // Normalize ARM Thumb bit-0 marker so odd return addresses match cleanly.
                sym.addr &= !1;
                funcs.push(sym);
            } else if sym.size > 0 {
                objects.push(sym);
            }
        }
        funcs.sort_by(|a, b| {
            a.addr
                .cmp(&b.addr)
                .then_with(|| Reverse(a.size).cmp(&Reverse(b.size)))
                .then_with(|| a.name.cmp(&b.name))
        });
        objects.sort_by(|a, b| {
            a.addr
                .cmp(&b.addr)
                .then_with(|| Reverse(a.size).cmp(&Reverse(b.size)))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(Self { funcs, objects })
    }

    /// Total number of indexed function and static object symbols.
    pub fn symbol_count(&self) -> usize {
        self.funcs.len() + self.objects.len()
    }

    /// Resolve a code/backtrace address (normalizing ARM Thumb LSB bit 0) against indexed functions.
    pub fn resolve_func(&self, addr: u64) -> Option<ResolvedSymbol> {
        let query = addr & !1;
        let idx = self.funcs.partition_point(|s| s.addr <= query);
        if idx == 0 {
            return None;
        }
        // Scan backward in case nested or overlapping symbols share a range, preferring sized matches.
        for i in (0..idx).rev() {
            let sym = &self.funcs[i];
            let end = sym.addr.saturating_add(sym.size);
            if sym.size > 0 && query < end {
                return Some(ResolvedSymbol {
                    name: sym.name.clone(),
                    section: sym.section.clone(),
                    addr: sym.addr,
                    offset: query - sym.addr,
                    kind: sym.kind.clone(),
                });
            }
            // Stop scanning far past the enclosing address range.
            if query.saturating_sub(sym.addr) > 0x10_0000 {
                break;
            }
        }
        // Fallback for size-0 assembly labels right before the next same-section symbol.
        let nearest = &self.funcs[idx - 1];
        if nearest.size == 0 {
            let offset = query.saturating_sub(nearest.addr);
            let within_next = self
                .funcs
                .get(idx)
                .is_none_or(|next| next.section != nearest.section || query < next.addr);
            if within_next && offset <= ZERO_SIZE_LABEL_WINDOW {
                return Some(ResolvedSymbol {
                    name: nearest.name.clone(),
                    section: nearest.section.clone(),
                    addr: nearest.addr,
                    offset,
                    kind: nearest.kind.clone(),
                });
            }
        }
        None
    }

    /// Resolve an address against indexed functions first, then sized static objects.
    pub fn resolve(&self, addr: u64) -> Option<ResolvedSymbol> {
        if let Some(func) = self.resolve_func(addr) {
            return Some(func);
        }
        let idx = self.objects.partition_point(|s| s.addr <= addr);
        for i in (0..idx).rev() {
            let sym = &self.objects[i];
            if addr < sym.addr.saturating_add(sym.size) {
                return Some(ResolvedSymbol {
                    name: sym.name.clone(),
                    section: sym.section.clone(),
                    addr: sym.addr,
                    offset: addr - sym.addr,
                    kind: sym.kind.clone(),
                });
            }
            if addr.saturating_sub(sym.addr) > 0x10_0000 {
                break;
            }
        }
        None
    }

    /// Find the virtual/link address of an exact ELF symbol name (e.g. `_SEGGER_RTT`),
    /// searching static objects first and then functions.
    pub fn find_symbol_addr(&self, name: &str) -> Option<u64> {
        let matches = |sym: &SymbolUsage| {
            sym.raw_name == name
                || sym.raw_name.strip_prefix('_') == Some(name)
                || sym.name == name
                || sym.name.ends_with(&format!("::{name}"))
        };
        self.objects
            .iter()
            .chain(self.funcs.iter())
            .find(|sym| matches(sym))
            .map(|sym| sym.addr)
    }

    /// Extract hexadecimal addresses (`0x...`, 6..=16 hex digits) from a serial log line and resolve
    /// each code address via [`Self::resolve_func`], preserving order and deduplicating addresses.
    pub fn decode_line(&self, line: &str) -> Vec<(u64, ResolvedSymbol)> {
        if self.funcs.is_empty() || (!line.contains("0x") && !line.contains("0X")) {
            return Vec::new();
        }
        let bytes = line.as_bytes();
        let mut results = Vec::new();
        let mut seen = HashSet::new();
        let mut i = 0usize;
        while i + 2 < bytes.len() {
            let is_hex_prefix = bytes[i] == b'0' && matches!(bytes[i + 1], b'x' | b'X');
            let left_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if is_hex_prefix && left_ok {
                let mut end = i + 2;
                while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                    end += 1;
                }
                let digits = end - (i + 2);
                let right_ok = end == bytes.len()
                    || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
                if right_ok && (6..=16).contains(&digits) {
                    if let Ok(addr) = u64::from_str_radix(&line[i + 2..end], 16) {
                        if seen.insert(addr) {
                            if let Some(sym) = self.resolve_func(addr) {
                                results.push((addr, sym));
                            }
                        }
                    }
                }
                i = end;
            } else {
                i += 1;
            }
        }
        results
    }

    /// Format decoded symbol annotation lines for a serial/monitor log line.
    pub fn format_decoded_annotations(&self, line: &str) -> Vec<String> {
        let matches = self.decode_line(line);
        if matches.is_empty() {
            return Vec::new();
        }
        let multi = matches.len() > 1;
        matches
            .into_iter()
            .enumerate()
            .map(|(idx, (addr, sym))| {
                if multi {
                    format!(
                        "  ↳ #{} 0x{:08x} -> {} ({})",
                        idx + 1,
                        addr,
                        sym.display_name(),
                        sym.section
                    )
                } else {
                    format!(
                        "  ↳ 0x{:08x} -> {} ({})",
                        addr,
                        sym.display_name(),
                        sym.section
                    )
                }
            })
            .collect()
    }
}

/// Inspect an ELF binary or load a previously saved JSON [`ElfMemoryReport`] baseline.
pub fn inspect_or_load_report(path: &Path) -> Result<ElfMemoryReport> {
    if is_elf_file(path) {
        return inspect_elf_memory(path);
    }
    let text = fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|err| {
        invalid_elf(format!(
            "invalid memory report JSON {}: {err}",
            path.display()
        ))
    })
}

/// Persist an [`ElfMemoryReport`] as pretty JSON for later `--diff` comparisons.
pub fn save_report_json(path: &Path, report: &ElfMemoryReport) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let json = serde_json::to_string_pretty(report)
        .map_err(|err| invalid_elf(format!("failed to serialize memory report: {err}")))?;
    fs::write(path, json)?;
    Ok(())
}

/// Canonical per-environment snapshot path used to compute automatic build-to-build memory deltas.
pub fn baseline_snapshot_path(root: &Path, env_name: &str, release: bool) -> PathBuf {
    let profile = if release { "release" } else { "debug" };
    root.join(".ravom")
        .join(format!("last_size_{env_name}_{profile}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SynthSection<'a> {
        name: &'a str,
        sh_type: u32,
        sh_flags: u64,
        sh_addr: u64,
        sh_size: u64,
    }

    fn build_synth_elf(is_64bit: bool, sections: &[SynthSection<'_>]) -> Vec<u8> {
        let mut shstrtab = vec![0u8];
        let mut name_offsets = Vec::with_capacity(sections.len());
        for sec in sections {
            name_offsets.push(shstrtab.len() as u32);
            shstrtab.extend_from_slice(sec.name.as_bytes());
            shstrtab.push(0);
        }
        let shstr_name_off = shstrtab.len() as u32;
        shstrtab.extend_from_slice(b".shstrtab\0");

        let ehdr_size = if is_64bit { 64usize } else { 52usize };
        let shdr_size = if is_64bit { 64usize } else { 40usize };
        let shstr_offset = ehdr_size;
        let shoff = shstr_offset + shstrtab.len();
        let shnum = sections.len() + 2; // null + sections + .shstrtab
        let shstrndx = (shnum - 1) as u16;

        let mut buf = vec![0u8; shoff + shnum * shdr_size];
        buf[0..4].copy_from_slice(&ELF_MAGIC);
        buf[4] = if is_64bit { ELF_CLASS_64 } else { ELF_CLASS_32 };
        buf[5] = ELF_DATA_LSB;
        buf[6] = 1; // EV_CURRENT

        if is_64bit {
            buf[40..48].copy_from_slice(&(shoff as u64).to_le_bytes());
            buf[58..60].copy_from_slice(&(shdr_size as u16).to_le_bytes());
            buf[60..62].copy_from_slice(&(shnum as u16).to_le_bytes());
            buf[62..64].copy_from_slice(&shstrndx.to_le_bytes());
        } else {
            buf[32..36].copy_from_slice(&(shoff as u32).to_le_bytes());
            buf[46..48].copy_from_slice(&(shdr_size as u16).to_le_bytes());
            buf[48..50].copy_from_slice(&(shnum as u16).to_le_bytes());
            buf[50..52].copy_from_slice(&shstrndx.to_le_bytes());
        }
        buf[shstr_offset..shstr_offset + shstrtab.len()].copy_from_slice(&shstrtab);

        let write_shdr = |buf: &mut [u8],
                          idx: usize,
                          sh_name: u32,
                          sh_type: u32,
                          sh_flags: u64,
                          sh_addr: u64,
                          sh_offset: u64,
                          sh_size: u64| {
            let off = shoff + idx * shdr_size;
            buf[off..off + 4].copy_from_slice(&sh_name.to_le_bytes());
            buf[off + 4..off + 8].copy_from_slice(&sh_type.to_le_bytes());
            if is_64bit {
                buf[off + 8..off + 16].copy_from_slice(&sh_flags.to_le_bytes());
                buf[off + 16..off + 24].copy_from_slice(&sh_addr.to_le_bytes());
                buf[off + 24..off + 32].copy_from_slice(&sh_offset.to_le_bytes());
                buf[off + 32..off + 40].copy_from_slice(&sh_size.to_le_bytes());
            } else {
                buf[off + 8..off + 12].copy_from_slice(&(sh_flags as u32).to_le_bytes());
                buf[off + 12..off + 16].copy_from_slice(&(sh_addr as u32).to_le_bytes());
                buf[off + 16..off + 20].copy_from_slice(&(sh_offset as u32).to_le_bytes());
                buf[off + 20..off + 24].copy_from_slice(&(sh_size as u32).to_le_bytes());
            }
        };

        for (i, sec) in sections.iter().enumerate() {
            write_shdr(
                &mut buf,
                i + 1,
                name_offsets[i],
                sec.sh_type,
                sec.sh_flags,
                sec.sh_addr,
                0,
                sec.sh_size,
            );
        }
        write_shdr(
            &mut buf,
            shnum - 1,
            shstr_name_off,
            3, // SHT_STRTAB
            0,
            0,
            shstr_offset as u64,
            shstrtab.len() as u64,
        );
        buf
    }

    #[test]
    fn parses_elf32_sections_and_classifies_flash_ram_and_stack() {
        let elf = build_synth_elf(
            false,
            &[
                SynthSection {
                    name: ".text",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | 0x4,
                    sh_addr: 0x4200_0000,
                    sh_size: 16_384,
                },
                SynthSection {
                    name: ".rodata",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC,
                    sh_addr: 0x3c00_0000,
                    sh_size: 4_096,
                },
                SynthSection {
                    name: ".data",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: 0x3fc8_0000,
                    sh_size: 512,
                },
                SynthSection {
                    name: ".bss",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: 0x3fc8_0200,
                    sh_size: 2_048,
                },
                SynthSection {
                    name: ".rotext_dummy",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC,
                    sh_addr: 0x4200_0000,
                    sh_size: 65_536,
                },
                SynthSection {
                    name: ".stack",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC,
                    sh_addr: 0x3fc8_0a00,
                    sh_size: 8_192,
                },
                SynthSection {
                    name: ".debug_info",
                    sh_type: 1,
                    sh_flags: 0,
                    sh_addr: 0,
                    sh_size: 100_000,
                },
            ],
        );

        let dir = std::env::temp_dir().join(format!("ravomio_size_elf32_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test dir");
        let elf_path = dir.join("firmware.elf");
        fs::write(&elf_path, &elf).expect("write elf");

        assert!(is_elf_file(&elf_path));
        let report = inspect_elf_memory(&elf_path).expect("inspect elf32");
        assert_eq!(report.flash_bytes, 16_384 + 4_096 + 512);
        assert_eq!(report.ram_data_bytes, 512);
        assert_eq!(report.ram_bss_bytes, 2_048);
        assert_eq!(report.stack_bytes, 8_192);
        assert_eq!(report.total_ram_bytes(), 2_560);
        assert!(!report.sections.iter().any(|s| s.name == ".debug_info"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_elf64_sections_cleanly() {
        let elf = build_synth_elf(
            true,
            &[
                SynthSection {
                    name: ".text",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | 0x4,
                    sh_addr: 0x0040_0000,
                    sh_size: 8_000,
                },
                SynthSection {
                    name: ".data",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: 0x2000_0000,
                    sh_size: 256,
                },
                SynthSection {
                    name: ".bss",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: 0x2000_0100,
                    sh_size: 1_024,
                },
            ],
        );

        let report = inspect_elf_memory_bytes(&elf).expect("inspect elf64");
        assert_eq!(report.flash_bytes, 8_256);
        assert_eq!(report.ram_data_bytes, 256);
        assert_eq!(report.ram_bss_bytes, 1_024);
        assert_eq!(report.stack_bytes, 0);
        assert_eq!(report.sections.len(), 3);
    }

    #[test]
    fn rejects_invalid_or_truncated_elf() {
        assert!(inspect_elf_memory_bytes(b"not an elf").is_err());
        let mut big_endian = build_synth_elf(false, &[]);
        big_endian[5] = 2; // ELFDATA2MSB
        assert!(inspect_elf_memory_bytes(&big_endian).is_err());
    }

    #[test]
    fn counts_esp_iram_sections_without_double_counting_dummy_spacers() {
        let elf = build_synth_elf(
            false,
            &[
                SynthSection {
                    name: ".trap",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | 0x4,
                    sh_addr: 0x4038_0000,
                    sh_size: 1_920,
                },
                SynthSection {
                    name: ".rwtext",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | 0x4,
                    sh_addr: 0x4038_0780,
                    sh_size: 4_684,
                },
                SynthSection {
                    name: ".rwtext.wifi",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | 0x4,
                    sh_addr: 0x4038_19cc,
                    sh_size: 27_380,
                },
                SynthSection {
                    name: ".rwdata_dummy",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC,
                    sh_addr: 0x3fc8_0000,
                    sh_size: 33_984,
                },
                SynthSection {
                    name: ".data",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: 0x3fc8_84c0,
                    sh_size: 6_504,
                },
                SynthSection {
                    name: ".bss",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: 0x3fc8_9f58,
                    sh_size: 235_080,
                },
                SynthSection {
                    name: ".rodata",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC,
                    sh_addr: 0x3c00_0120,
                    sh_size: 687_472,
                },
                SynthSection {
                    name: ".rotext_dummy",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC,
                    sh_addr: 0x4200_0020,
                    sh_size: 720_896,
                },
                SynthSection {
                    name: ".text",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | 0x4,
                    sh_addr: 0x420b_0020,
                    sh_size: 846_558,
                },
                SynthSection {
                    name: ".stack",
                    sh_type: SHT_NOBITS,
                    sh_flags: SHF_ALLOC,
                    sh_addr: 0x3fcc_35a0,
                    sh_size: 44_640,
                },
            ],
        );

        let report = inspect_elf_memory_bytes(&elf).expect("inspect esp32c3 elf");
        assert_eq!(report.ram_code_bytes, 1_920 + 4_684 + 27_380);
        assert_eq!(report.ram_data_bytes, 6_504);
        assert_eq!(report.ram_bss_bytes, 235_080);
        assert_eq!(report.total_ram_bytes(), 33_984 + 6_504 + 235_080);
        assert_eq!(report.flash_bytes, 33_984 + 6_504 + 687_472 + 846_558);
        assert_eq!(report.stack_bytes, 44_640);
        assert!(report.summary_line().contains(".iram 33984 B"));
    }

    #[test]
    fn handles_missing_shstrtab_shn_undef_cleanly() {
        let mut elf = build_synth_elf(
            false,
            &[
                SynthSection {
                    name: ".text",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | 0x4,
                    sh_addr: 0x0800_0000,
                    sh_size: 4_096,
                },
                SynthSection {
                    name: ".data",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | SHF_WRITE,
                    sh_addr: 0x2000_0000,
                    sh_size: 512,
                },
            ],
        );
        // Set e_shstrndx = SHN_UNDEF (0) and put a huge bogus sh_size on section 0
        // to ensure section 0 is never treated as .shstrtab.
        elf[50..52].copy_from_slice(&0u16.to_le_bytes());
        let shoff = u32::from_le_bytes([elf[32], elf[33], elf[34], elf[35]]) as usize;
        elf[shoff + 20..shoff + 24].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());

        let report = inspect_elf_memory_bytes(&elf).expect("inspect without shstrtab");
        assert_eq!(report.flash_bytes, 4_608);
        assert_eq!(report.ram_data_bytes, 512);
        assert!(report.sections.iter().all(|s| s.name.is_empty()));
    }

    #[test]
    fn formats_detailed_report_with_percentages_and_top_sections() {
        let report = ElfMemoryReport {
            flash_bytes: 524_288,
            ram_code_bytes: 32_768,
            ram_data_bytes: 4_096,
            ram_bss_bytes: 65_536,
            stack_bytes: 32_768,
            sections: vec![
                SectionUsage {
                    name: ".data".to_string(),
                    addr: 0x3fc8_0000,
                    size: 4_096,
                },
                SectionUsage {
                    name: ".text".to_string(),
                    addr: 0x4200_0000,
                    size: 400_000,
                },
                SectionUsage {
                    name: ".rodata".to_string(),
                    addr: 0x3c00_0000,
                    size: 120_192,
                },
            ],
            ..ElfMemoryReport::default()
        };
        let budget = MemoryBudget {
            max_flash_bytes: Some(1_048_576),
            max_ram_bytes: Some(204_800),
            min_stack_bytes: Some(16_384),
            max_symbol_bytes: None,
        };
        let top = report.top_sections(2);
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].name, ".text");
        assert_eq!(top[1].name, ".rodata");

        let rendered = report.format_detailed(Some(4_194_304), Some(409_600), Some(&budget), 2);
        assert!(rendered.contains("50.0% of budget"), "{rendered}");
        assert!(rendered.contains(".iram 32768 B"), "{rendered}");
        assert!(rendered.contains("min 16384 B"), "{rendered}");
        assert!(rendered.contains("Top 2 sections:"), "{rendered}");
        assert!(rendered.contains(".text"), "{rendered}");
        assert!(!rendered.contains("0x3fc80000"), "{rendered}");
    }

    #[test]
    fn pt_load_lma_vma_copy_classifies_custom_ram_code_and_data_sections() {
        // Synthetic ELF32 with two PT_LOAD segments:
        // 0: Flash in-place (.text at 0x0800_0000)
        // 1: LMA!=VMA copy segment (vaddr=0x2000_0000, paddr=0x0801_0000, memsz=4096, filesz=4096)
        // Containing custom-named `.custom_fast_fn` (AX, non-writable) and `.custom_ro_ram` (A, non-writable).
        let mut elf = build_synth_elf(
            false,
            &[
                SynthSection {
                    name: ".text",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | SHF_EXECINSTR,
                    sh_addr: 0x0800_0000,
                    sh_size: 8_192,
                },
                SynthSection {
                    name: ".custom_fast_fn",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC | SHF_EXECINSTR,
                    sh_addr: 0x2000_0000,
                    sh_size: 1_024,
                },
                SynthSection {
                    name: ".custom_ro_ram",
                    sh_type: 1,
                    sh_flags: SHF_ALLOC,
                    sh_addr: 0x2000_0400,
                    sh_size: 512,
                },
            ],
        );

        let phoff = elf.len();
        let phentsize = 32usize;
        let phnum = 2u16;
        elf.resize(phoff + 2 * phentsize, 0);
        elf[28..32].copy_from_slice(&(phoff as u32).to_le_bytes());
        elf[42..44].copy_from_slice(&(phentsize as u16).to_le_bytes());
        elf[44..46].copy_from_slice(&phnum.to_le_bytes());

        // Segment 0: Flash in-place
        elf[phoff..phoff + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
        elf[phoff + 8..phoff + 12].copy_from_slice(&0x0800_0000u32.to_le_bytes());
        elf[phoff + 12..phoff + 16].copy_from_slice(&0x0800_0000u32.to_le_bytes());
        elf[phoff + 16..phoff + 20].copy_from_slice(&8_192u32.to_le_bytes());
        elf[phoff + 20..phoff + 24].copy_from_slice(&8_192u32.to_le_bytes());
        elf[phoff + 24..phoff + 28].copy_from_slice(&5u32.to_le_bytes()); // R|X

        // Segment 1: LMA != VMA copy
        let p1 = phoff + phentsize;
        elf[p1..p1 + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
        elf[p1 + 8..p1 + 12].copy_from_slice(&0x2000_0000u32.to_le_bytes());
        elf[p1 + 12..p1 + 16].copy_from_slice(&0x0801_0000u32.to_le_bytes());
        elf[p1 + 16..p1 + 20].copy_from_slice(&1_536u32.to_le_bytes());
        elf[p1 + 20..p1 + 24].copy_from_slice(&1_536u32.to_le_bytes());
        elf[p1 + 24..p1 + 28].copy_from_slice(&7u32.to_le_bytes()); // R|W|X

        let report = inspect_elf_memory_bytes(&elf).expect("inspect elf with PT_LOAD");
        assert_eq!(report.segments.len(), 2);
        assert_eq!(report.loadable_flash_bytes, 8_192 + 1_536);
        assert_eq!(report.ram_code_bytes, 1_024);
        assert_eq!(report.ram_data_bytes, 512);
        assert_eq!(report.total_ram_bytes(), 1_536);
        assert_eq!(report.flash_bytes, 8_192 + 1_536);
        assert!(report.format_segments_table().contains("LMA->VMA copy"));
    }

    #[test]
    fn parses_symtab_and_demangles_rust_v0_and_legacy_symbols() {
        assert_eq!(
            demangle_symbol_name("_RNvNtCsf1BvQVUWwZm_6CATCAT3ble4POOL"),
            "CATCAT::ble::POOL"
        );
        assert_eq!(
            demangle_symbol_name("_RNvNvNtCsf1BvQVUWwZm_6CATCAT6___main4HEAP"),
            "CATCAT::__main::HEAP"
        );
        assert_eq!(
            demangle_symbol_name("_ZN6catcat4main17h0123456789abcdefE"),
            "catcat::main"
        );
        assert_eq!(demangle_symbol_name("plain_c_isr"), "plain_c_isr");

        // Build an ELF32 containing .text, .shstrtab, .strtab, and .symtab
        let mut shstrtab = b"\0.text\0.shstrtab\0.strtab\0.symtab\0".to_vec();
        while !shstrtab.len().is_multiple_of(4) {
            shstrtab.push(0);
        }
        let mut strtab = b"\0".to_vec();
        let sym1_off = strtab.len() as u32;
        strtab.extend_from_slice(b"_RNvNtCsf1BvQVUWwZm_6CATCAT3ble4POOL\0");
        let sym2_off = strtab.len() as u32;
        strtab.extend_from_slice(b"_ZN6catcat4loop17h0123456789abcdefE\0");

        let mut symtab = Vec::new();
        // Null symbol 0
        symtab.extend_from_slice(&[0u8; 16]);
        // Symbol 1: OBJECT, size 4096, shndx = 1 (.text)
        symtab.extend_from_slice(&sym1_off.to_le_bytes());
        symtab.extend_from_slice(&0x4200_0000u32.to_le_bytes());
        symtab.extend_from_slice(&4096u32.to_le_bytes());
        symtab.push((1 << 4) | STT_OBJECT);
        symtab.push(0);
        symtab.extend_from_slice(&1u16.to_le_bytes());
        // Symbol 2: FUNC, size 8192, shndx = 1 (.text)
        symtab.extend_from_slice(&sym2_off.to_le_bytes());
        symtab.extend_from_slice(&0x4200_1000u32.to_le_bytes());
        symtab.extend_from_slice(&8192u32.to_le_bytes());
        symtab.push((1 << 4) | STT_FUNC);
        symtab.push(0);
        symtab.extend_from_slice(&1u16.to_le_bytes());

        let shstr_off = 52usize;
        let str_off = shstr_off + shstrtab.len();
        let sym_off = str_off + strtab.len();
        let shoff = sym_off + symtab.len();
        let shnum = 5usize; // null, .text, .shstrtab, .strtab, .symtab

        let mut elf = vec![0u8; shoff + shnum * 40];
        elf[0..4].copy_from_slice(&ELF_MAGIC);
        elf[4] = ELF_CLASS_32;
        elf[5] = ELF_DATA_LSB;
        elf[6] = 1;
        elf[32..36].copy_from_slice(&(shoff as u32).to_le_bytes());
        elf[46..48].copy_from_slice(&40u16.to_le_bytes());
        elf[48..50].copy_from_slice(&(shnum as u16).to_le_bytes());
        elf[50..52].copy_from_slice(&2u16.to_le_bytes());
        elf[shstr_off..str_off].copy_from_slice(&shstrtab);
        elf[str_off..sym_off].copy_from_slice(&strtab);
        elf[sym_off..shoff].copy_from_slice(&symtab);

        let write_sh = |buf: &mut [u8],
                        idx: usize,
                        name: u32,
                        tp: u32,
                        fl: u32,
                        addr: u32,
                        off: u32,
                        sz: u32,
                        link: u32,
                        entsz: u32| {
            let s = shoff + idx * 40;
            buf[s..s + 4].copy_from_slice(&name.to_le_bytes());
            buf[s + 4..s + 8].copy_from_slice(&tp.to_le_bytes());
            buf[s + 8..s + 12].copy_from_slice(&fl.to_le_bytes());
            buf[s + 12..s + 16].copy_from_slice(&addr.to_le_bytes());
            buf[s + 16..s + 20].copy_from_slice(&off.to_le_bytes());
            buf[s + 20..s + 24].copy_from_slice(&sz.to_le_bytes());
            buf[s + 24..s + 28].copy_from_slice(&link.to_le_bytes());
            buf[s + 36..s + 40].copy_from_slice(&entsz.to_le_bytes());
        };
        // .text (idx 1), .shstrtab (idx 2), .strtab (idx 3), .symtab (idx 4)
        write_sh(&mut elf, 1, 1, 1, 6, 0x4200_0000, 0, 12_288, 0, 0);
        write_sh(
            &mut elf,
            2,
            7,
            3,
            0,
            0,
            shstr_off as u32,
            shstrtab.len() as u32,
            0,
            0,
        );
        write_sh(
            &mut elf,
            3,
            17,
            3,
            0,
            0,
            str_off as u32,
            strtab.len() as u32,
            0,
            0,
        );
        write_sh(
            &mut elf,
            4,
            25,
            SHT_SYMTAB,
            0,
            0,
            sym_off as u32,
            symtab.len() as u32,
            3,
            16,
        );

        let report = inspect_elf_memory_bytes(&elf).expect("inspect elf with symtab");
        assert_eq!(report.symbols.len(), 2);
        assert_eq!(report.symbols[0].name, "catcat::loop");
        assert_eq!(report.symbols[0].size, 8192);
        assert_eq!(report.symbols[0].kind, "FUNC");
        assert_eq!(report.symbols[0].section, ".text");
        assert_eq!(report.symbols[1].name, "CATCAT::ble::POOL");
        assert_eq!(report.symbols[1].kind, "OBJ");
        assert!(report.format_symbols_table(2).contains("catcat::loop"));
    }

    #[test]
    fn diffs_two_memory_reports_and_roundtrips_json_baseline() {
        let before = ElfMemoryReport {
            flash_bytes: 100_000,
            ram_code_bytes: 4_000,
            ram_data_bytes: 1_000,
            ram_bss_bytes: 8_000,
            stack_bytes: 4_096,
            sections: vec![
                SectionUsage {
                    name: ".text".to_string(),
                    addr: 0x0800_0000,
                    size: 90_000,
                },
                SectionUsage {
                    name: ".bss".to_string(),
                    addr: 0x2000_0000,
                    size: 8_000,
                },
            ],
            ..ElfMemoryReport::default()
        };
        let after = ElfMemoryReport {
            flash_bytes: 104_096,
            ram_code_bytes: 4_000,
            ram_data_bytes: 1_000,
            ram_bss_bytes: 7_488,
            stack_bytes: 4_608,
            sections: vec![
                SectionUsage {
                    name: ".text".to_string(),
                    addr: 0x0800_0000,
                    size: 94_096,
                },
                SectionUsage {
                    name: ".bss".to_string(),
                    addr: 0x2000_0000,
                    size: 7_488,
                },
            ],
            ..ElfMemoryReport::default()
        };

        let dir = std::env::temp_dir().join(format!("ravomio_size_diff_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test dir");
        let snap = baseline_snapshot_path(&dir, "c3", true);
        save_report_json(&snap, &before).expect("save baseline");
        let loaded = inspect_or_load_report(&snap).expect("load baseline");
        assert_eq!(loaded, before);

        let diff = diff_memory_reports(&loaded, &after);
        assert!(!diff.is_empty());
        assert_eq!(diff.flash_delta, 4_096);
        assert_eq!(diff.total_ram_delta, -512);
        assert_eq!(diff.stack_delta, 512);
        assert_eq!(diff.section_deltas[0].name, ".text");
        assert_eq!(diff.section_deltas[0].delta, 4_096);
        assert!(diff.summary_line().contains("Flash +4096 B"));
        assert!(diff.format_detailed(5).contains("Changed sections"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn diff_memory_reports_tracks_symbol_deltas() {
        let before = ElfMemoryReport {
            flash_bytes: 50_000,
            symbols: vec![
                SymbolUsage {
                    name: "catcat::ble::advertising_task".to_string(),
                    raw_name: "raw1".to_string(),
                    section: ".text".to_string(),
                    addr: 0x4200_1000,
                    size: 4_096,
                    kind: "FUNC".to_string(),
                },
                SymbolUsage {
                    name: "catcat::old_demo".to_string(),
                    raw_name: "raw2".to_string(),
                    section: ".text".to_string(),
                    addr: 0x4200_3000,
                    size: 1_024,
                    kind: "FUNC".to_string(),
                },
            ],
            ..ElfMemoryReport::default()
        };
        let after = ElfMemoryReport {
            flash_bytes: 62_288,
            symbols: vec![
                SymbolUsage {
                    name: "catcat::ble::advertising_task".to_string(),
                    raw_name: "raw1".to_string(),
                    section: ".text".to_string(),
                    addr: 0x4200_1000,
                    size: 16_384,
                    kind: "FUNC".to_string(),
                },
                SymbolUsage {
                    name: "catcat::ui::FONT_GLYPHS".to_string(),
                    raw_name: "raw3".to_string(),
                    section: ".rodata".to_string(),
                    addr: 0x3c00_1000,
                    size: 6_144,
                    kind: "OBJ".to_string(),
                },
            ],
            ..ElfMemoryReport::default()
        };

        let diff = diff_memory_reports(&before, &after);
        assert_eq!(diff.symbol_deltas.len(), 3);
        assert_eq!(diff.symbol_deltas[0].name, "catcat::ble::advertising_task");
        assert_eq!(diff.symbol_deltas[0].delta, 12_288);
        assert_eq!(diff.symbol_deltas[1].name, "catcat::ui::FONT_GLYPHS");
        assert_eq!(diff.symbol_deltas[1].delta, 6_144);
        assert_eq!(diff.symbol_deltas[2].name, "catcat::old_demo");
        assert_eq!(diff.symbol_deltas[2].delta, -1_024);

        let table = diff.format_symbol_deltas(10);
        assert!(table.contains("Changed symbols (top 3):"));
        assert!(table.contains("+12288 B"));
        assert!(table.contains("catcat::ble::advertising_task"));
    }

    #[test]
    fn symbol_resolver_decodes_esp_backtrace_and_arm_thumb_addresses() {
        let mut shstrtab = b"\0.text\0.shstrtab\0.strtab\0.symtab\0".to_vec();
        while !shstrtab.len().is_multiple_of(4) {
            shstrtab.push(0);
        }
        let mut strtab = b"\0".to_vec();
        let sym1_off = strtab.len() as u32;
        strtab.extend_from_slice(b"_RNvNtCsf1BvQVUWwZm_6catcat4main5entry\0");
        let sym2_off = strtab.len() as u32;
        strtab.extend_from_slice(b"_ZN6catcat3pid6update17h0123456789abcdefE\0");
        let sym3_off = strtab.len() as u32;
        strtab.extend_from_slice(b"_RNvCs123_6catcat4HEAP\0");
        let sym4_off = strtab.len() as u32;
        strtab.extend_from_slice(b"$t.0\0");

        let mut symtab = Vec::new();
        symtab.extend_from_slice(&[0u8; 16]);
        // Symbol 1: ESP32 FUNC at 0x4201a000..0x4201a800
        symtab.extend_from_slice(&sym1_off.to_le_bytes());
        symtab.extend_from_slice(&0x4201_a000u32.to_le_bytes());
        symtab.extend_from_slice(&0x800u32.to_le_bytes());
        symtab.push((1 << 4) | STT_FUNC);
        symtab.push(0);
        symtab.extend_from_slice(&1u16.to_le_bytes());
        // Symbol 2: ARM Thumb FUNC with odd st_value 0x08000101 (size 0x100)
        symtab.extend_from_slice(&sym2_off.to_le_bytes());
        symtab.extend_from_slice(&0x0800_0101u32.to_le_bytes());
        symtab.extend_from_slice(&0x100u32.to_le_bytes());
        symtab.push((1 << 4) | STT_FUNC);
        symtab.push(0);
        symtab.extend_from_slice(&1u16.to_le_bytes());
        // Symbol 3: Static OBJ at 0x3fc90000 (stack/RAM) should NOT be decoded as a crash PC
        symtab.extend_from_slice(&sym3_off.to_le_bytes());
        symtab.extend_from_slice(&0x3fc9_0000u32.to_le_bytes());
        symtab.extend_from_slice(&0x2000u32.to_le_bytes());
        symtab.push((1 << 4) | STT_OBJECT);
        symtab.push(0);
        symtab.extend_from_slice(&1u16.to_le_bytes());
        // Symbol 4: ARM mapping symbol $t.0 should be ignored
        symtab.extend_from_slice(&sym4_off.to_le_bytes());
        symtab.extend_from_slice(&0x4201_a000u32.to_le_bytes());
        symtab.extend_from_slice(&4u32.to_le_bytes());
        symtab.push(STT_FUNC);
        symtab.push(0);
        symtab.extend_from_slice(&1u16.to_le_bytes());

        let shstr_off = 52usize;
        let str_off = shstr_off + shstrtab.len();
        let sym_off = str_off + strtab.len();
        let shoff = sym_off + symtab.len();
        let shnum = 5usize;

        let mut elf = vec![0u8; shoff + shnum * 40];
        elf[0..4].copy_from_slice(&ELF_MAGIC);
        elf[4] = ELF_CLASS_32;
        elf[5] = ELF_DATA_LSB;
        elf[6] = 1;
        elf[32..36].copy_from_slice(&(shoff as u32).to_le_bytes());
        elf[46..48].copy_from_slice(&40u16.to_le_bytes());
        elf[48..50].copy_from_slice(&(shnum as u16).to_le_bytes());
        elf[50..52].copy_from_slice(&2u16.to_le_bytes());
        elf[shstr_off..str_off].copy_from_slice(&shstrtab);
        elf[str_off..sym_off].copy_from_slice(&strtab);
        elf[sym_off..shoff].copy_from_slice(&symtab);

        let write_sh = |buf: &mut [u8],
                        idx: usize,
                        name: u32,
                        tp: u32,
                        fl: u32,
                        addr: u32,
                        off: u32,
                        sz: u32,
                        link: u32,
                        entsz: u32| {
            let s = shoff + idx * 40;
            buf[s..s + 4].copy_from_slice(&name.to_le_bytes());
            buf[s + 4..s + 8].copy_from_slice(&tp.to_le_bytes());
            buf[s + 8..s + 12].copy_from_slice(&fl.to_le_bytes());
            buf[s + 12..s + 16].copy_from_slice(&addr.to_le_bytes());
            buf[s + 16..s + 20].copy_from_slice(&off.to_le_bytes());
            buf[s + 20..s + 24].copy_from_slice(&sz.to_le_bytes());
            buf[s + 24..s + 28].copy_from_slice(&link.to_le_bytes());
            buf[s + 36..s + 40].copy_from_slice(&entsz.to_le_bytes());
        };
        write_sh(&mut elf, 1, 1, 1, 6, 0x0800_0000, 0, 0x1000, 0, 0);
        write_sh(
            &mut elf,
            2,
            7,
            3,
            0,
            0,
            shstr_off as u32,
            shstrtab.len() as u32,
            0,
            0,
        );
        write_sh(
            &mut elf,
            3,
            17,
            3,
            0,
            0,
            str_off as u32,
            strtab.len() as u32,
            0,
            0,
        );
        write_sh(
            &mut elf,
            4,
            25,
            SHT_SYMTAB,
            0,
            0,
            sym_off as u32,
            symtab.len() as u32,
            3,
            16,
        );

        let resolver = SymbolResolver::from_elf_bytes(&elf).expect("build resolver");
        assert_eq!(resolver.symbol_count(), 3);

        // ESP32 Backtrace line with PC:SP pairs plus ARM Thumb odd PC
        let line = "Backtrace: 0x4201a3c8:0x3fc91000 0x08000145:0x20001000 err=0x3c";
        let annotations = resolver.format_decoded_annotations(line);
        assert_eq!(annotations.len(), 2);
        assert_eq!(
            annotations[0],
            "  ↳ #1 0x4201a3c8 -> catcat::main::entry + 0x3c8 (.text)"
        );
        assert_eq!(
            annotations[1],
            "  ↳ #2 0x08000145 -> catcat::pid::update + 0x44 (.text)"
        );
        // Deduplicates repeated addresses and leaves objects accessible via `resolve()`
        assert_eq!(
            resolver
                .resolve(0x3fc9_0010)
                .expect("object resolve")
                .display_name(),
            "catcat::HEAP + 0x10"
        );
        assert_eq!(
            resolver.find_symbol_addr("_RNvCs123_6catcat4HEAP"),
            Some(0x3fc9_0000)
        );
        assert_eq!(resolver.find_symbol_addr("HEAP"), Some(0x3fc9_0000));
        assert_eq!(
            resolver.find_symbol_addr("catcat::pid::update"),
            Some(0x0800_0100)
        );
        assert_eq!(resolver.find_symbol_addr("_SEGGER_RTT"), None);
    }

    #[test]
    fn stripped_sectionless_elf_derives_flash_and_ram_from_multi_pt_load() {
        // ELF32 with e_shoff = 0 (stripped section headers) and 3 PT_LOAD segments:
        // 1) Flash .text/.rodata: vaddr=0x0800_0000, paddr=0x0800_0000, filesz=4096, memsz=4096, PF_R|PF_X
        // 2) LMA->VMA .itcm code: vaddr=0x0000_0000, paddr=0x0800_1000, filesz=512,  memsz=512,  PF_R|PF_X
        // 3) LMA->VMA .data+.bss: vaddr=0x2000_0000, paddr=0x0800_1200, filesz=256,  memsz=1024, PF_R|PF_W
        let phoff = 52usize;
        let mut elf = vec![0u8; phoff + 3 * 32];
        elf[0..4].copy_from_slice(&ELF_MAGIC);
        elf[4] = ELF_CLASS_32;
        elf[5] = ELF_DATA_LSB;
        elf[28..32].copy_from_slice(&(phoff as u32).to_le_bytes());
        elf[42..44].copy_from_slice(&32u16.to_le_bytes());
        elf[44..46].copy_from_slice(&3u16.to_le_bytes());

        let write_ph =
            |buf: &mut [u8], idx: usize, vaddr: u32, paddr: u32, fsz: u32, msz: u32, fl: u32| {
                let o = phoff + idx * 32;
                buf[o..o + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
                buf[o + 8..o + 12].copy_from_slice(&vaddr.to_le_bytes());
                buf[o + 12..o + 16].copy_from_slice(&paddr.to_le_bytes());
                buf[o + 16..o + 20].copy_from_slice(&fsz.to_le_bytes());
                buf[o + 20..o + 24].copy_from_slice(&msz.to_le_bytes());
                buf[o + 24..o + 28].copy_from_slice(&fl.to_le_bytes());
            };
        write_ph(&mut elf, 0, 0x0800_0000, 0x0800_0000, 4096, 4096, 5);
        write_ph(&mut elf, 1, 0x0000_0000, 0x0800_1000, 512, 512, 5);
        write_ph(&mut elf, 2, 0x2000_0000, 0x0800_1200, 256, 1024, 6);

        let report = inspect_elf_memory_bytes(&elf).expect("inspect stripped elf");
        assert_eq!(report.flash_bytes, 4096 + 512 + 256);
        assert_eq!(report.loadable_flash_bytes, 4096 + 512 + 256);
        assert_eq!(report.ram_code_bytes, 512);
        assert_eq!(report.ram_data_bytes, 256);
        assert_eq!(report.ram_bss_bytes, 768);
        assert_eq!(report.total_ram_bytes(), 512 + 256 + 768);
    }

    #[test]
    fn custom_linker_section_names_classify_itcm_and_uninit() {
        assert!(is_ram_code_section(".itcm"));
        assert!(is_ram_code_section(".itcm.text"));
        assert!(is_bss_name(".uninit"));
        assert!(is_bss_name(".noinit.dma"));
        assert!(is_bss_name(".ccmram"));
        assert!(is_bss_name(".dtcm.buf"));
    }
}
