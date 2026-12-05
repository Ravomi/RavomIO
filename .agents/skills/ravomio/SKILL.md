---
name: ravomio
description: >-
  End-to-end hardware-to-firmware workflow for EasyEDA Pro (.eprj3 / CLI snapshots):
  inspect, static pin/clock/topology checks, revision diff, guarded C/Rust codegen,
  ELF memory gates, safe flash/monitor evidence capture, ECO planning, and AI-Ready Board Packs.
---

# RavomIO Agent Skill

> **让开发硬件像是写前端项目一样优雅简单。**

## Mandatory Guardrail Workflow

Always follow this order — **never guess MCU pins, never skip pre-flight checks, never silently mutate hardware**:

1. **Inspect & Query Chip**: `ravomio inspect <path> --json` / `ravomio chip inspect <mcu>` (MCP: `eda_inspect`, `eda_chip_info`).
2. **Pre-flight Check**: `ravomio check <path> --json` (MCP: `eda_check`). Ensure **0 errors** (`E001`–`E005`) and inspect warnings (`W001`–`W004`) plus each finding's `provenance`.
3. **Revision Diff**: `ravomio diff <before> <after> --json` (MCP: `eda_diff`).
4. **Guarded Codegen**: `ravomio gen <path> --dry-run` → `ravomio gen <path> --out-dir <dir>` (MCP: `eda_codegen`).
5. **ELF Budget Gate**: `ravomio size <elf> --symbols 10 --segments --max-flash ...` (MCP: `elf_size`).
6. **Hardware Loop**: `ravomio device list` → `ravomio flash <elf> --mcu <mcu> --dry-run` → `ravomio monitor --port <port> --elf <elf> --save-evidence evidence.json` (MCP: `device_list`, `flash_plan`, and hardware-mode `monitor_sample`).
7. **Evidence-Driven ECO**: `ravomio eco <path> --evidence evidence.json --json` (MCP: `eda_eco_plan`) — present ECO actions for human approval before modifying schematics/layout in EasyEDA Pro.
8. **AI-Ready Board Pack**: `ravomio pack <path> --dry-run` → `ravomio pack <path> --out-dir <dir>` (MCP: `eda_pack_board`).

## MCP Server Permission Tiers

- `--mode read-only` (default): All read-only analysis, dry-run planning, ECO planning, and codegen/pack preview tools.
- `--mode build`: Read-only + build/file-writing operations.
- `--mode hardware`: Build + physical serial/hardware tools (`monitor_sample`).
