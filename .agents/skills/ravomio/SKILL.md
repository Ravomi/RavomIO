---
name: ravomio
description: >-
  Workflow for inspecting, validating, diffing, generating MCU firmware pin/clock bindings,
  and auditing ELF budgets from EasyEDA Pro (.eprj3 / CLI netlist snapshots) via RavomIO CLI and MCP.
---

# RavomIO Agent Skill

> **让开发硬件像是写前端项目一样优雅简单。**

Use this skill whenever working with EasyEDA Pro (`.eprj3` / schematic snapshots) and MCU firmware pinout, clock tree, ELF memory budget, or revision synchronization.

## Mandatory Guardrail Workflow

Always follow this order — **never guess MCU pins or generate firmware code before checking**:

1. **Inspect & Query Chip** (`ravomio inspect <path> --json` / `ravomio chip inspect <mcu>` or MCP `eda_inspect` / `eda_chip_info`)
   - Verify MCU part, package provenance (`Exact Pack` / `Builtin Exact` / `Family Profile`), candidate pins, and solved clock tree.
2. **Pre-flight Check** (`ravomio check <path> --json` or MCP `eda_check`)
   - Verify **0 errors** (`E001_PIN_CONFLICT`, `E002_SYSCLK_OVERCLOCK`, `E003_UNKNOWN_PIN`, `E004_FIXED_PIN_MISUSE`, `E005_UNSUPPORTED_AF`).
   - Review warnings (`W001_MISSING_SWD`, `W002_CLOCK_SPEC_WARNING`, `W003_TOPOLOGY_MISMATCH`, `W004_STRAPPING_PIN`) and each finding's `provenance` (`schematic_netlist`, `exact_pin_matrix`, `family_datasheet_limit`, `peer_topology_inferred`).
3. **Revision Diff** (`ravomio diff <before> <after> --json` or MCP `eda_diff`)
   - Identify every `added`, `removed`, or `remapped` peripheral signal before editing firmware drivers.
4. **Dry-Run Preview → Generate** (`ravomio gen <path> --dry-run` → `ravomio gen <path> --out-dir <dir>` or MCP `eda_codegen`)
   - `gen` and `eda_codegen` automatically refuse snapshots with blocking errors unless explicitly forced.
5. **ELF Memory Gate** (`ravomio size <elf> --symbols 10 --segments --max-flash ...` or MCP `elf_size`)
   - Check Flash/RAM/Stack budgets and symbol deltas after compiling firmware.

## MCP Server Setup

Start the read-only stdio MCP server (safe default):

```bash
ravomio mcp --mode read-only
```

Available tools:
- `eda_inspect(path)`
- `eda_check(path)`
- `eda_diff(before, after)`
- `eda_codegen(path, force?)`
- `eda_chip_info(mcu, family?, signal?, target_mhz?)`
- `elf_size(path, diff_against?, symbols?, max_flash_bytes?, max_ram_bytes?, min_stack_bytes?, max_symbol_bytes?)`
