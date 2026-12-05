# RavomIO 产品需求文档（PRD）

> **让开发硬件像是写前端项目一样优雅简单。**

状态：赛事与产品主线 PRD · 2026-12-05  
参赛话题：`#嘉立创EDA CLI API AI硬件开发工具生态热身赛`  
关联文档：[README.md](./README.md) · [Agent Skill](./.agents/skills/ravomio/SKILL.md)

---

## 1. 赛事逻辑对齐与精准定位

### 为什么选「工具生态赛道」而不是再做一个画板 Agent？

嘉立创本次热身赛以 **`lceda-pro` CLI** 和面向 Git/AI 的 **`.eprj3` 文件夹工程格式** 为起点，划分了两条互补赛道：
- **AI Agent 赛道**：偏重“让大模型动手画板/改版/布局”（例如社区已有的 `easyeda-agent` 负责 EDA 内部建库、画原理图、PCB 与 DRC）。
- **工具生态赛道**：偏重**硬核确定性求解器、核心基建、事务级 MCP/SDK 与 CI 自动化**——不强制绑定单一模型，评委核心看**精确度、工程边界、防幻觉护栏与行业复用价值**。

**RavomIO 的生态卡位极其清晰——不做重复的“画图的手”，而做嘉立创 EDA 生态里「懂芯片的眼 + 实板验证的尺」**：

| 生态环节 | 负责方 | 核心职责 |
| :--- | :--- | :--- |
| **EDA 内部画图与改板** | 嘉立创 EDA（`lceda-pro` CLI） / `easyeda-agent` | 原理图绘制、器件布局、PCB 布线、ERC/DRC 与物理修改执行 |
| **软硬确定性验证与交付底座（本项）** | **RavomIO（CLI + 求解器 + MCP + Skill）** | 消费 `.eprj3` 文件夹工程与 `lceda-pro` CLI 导出网表 → 确定性 MCU AF 复用/时钟树/拓扑/Strapping 静态求解 → 改版 `diff` 与候选脚推荐 → 带预检护栏的 C/Rust BSP 生成 → 零依赖 ELF 体积门禁 → 实板证据 `evidence.json` 反哺 `eco` 工单 → `pack` 交付 AI-Ready 开发板包 |
| **下游固件构建与实板执行** | PlatformIO（C/C++）/ Cargo（Rust）/ `probe-rs` / `espflash` | 零侵入承接编译与烧录，不重造历史构建器 |

### 逐条对齐官方评审红线与交付硬指标
- **合规全新仓库**：独立新建 `Ravomi/Ravomio`（最终提交前转公开），保留自 2026-12-05 起真实连续的 Commit 记录，绝非赛前成品换壳。
- **实质接入 `.eprj3` 与 `lceda-pro` CLI**：直接解析 `.eprj3` 文件夹结构及 `lceda-pro` CLI 导出数据（同时兼容 `easyeda-agent` 导出网表），无预设假结果。
- **确定性求解 + 事务级护栏**：所有引脚/时钟检查均带 `RuleProvenance` 证据溯源，`gen` 与 `eda_codegen` 默认先过静态门禁并支持 `--dry-run`，MCP 严格区分 `read-only` / `build` / `hardware` 权限。
- **开源复现规范**：中文 `README.md` + 目标验收表 + 至少 **3 个真实可运行 `.eprj3` 测试案例** + 完整保留 `#嘉立创EDA CLI API AI硬件开发工具生态热身赛` 话题。

---

## 2. 产品闭环：从 Rev A 到 AI-Ready 开发板交付

```text
Rev A 原理图 (.eprj3 文件夹 / lceda-pro CLI)
  ↓  ravomio inspect → check (AF复用/拓扑/Strapping/时钟树) → gen --dry-run → gen
固件构建与体检 (PlatformIO C/C++ 或 Cargo Rust → ravomio size 符号级预算门禁)
  ↓  实板烧录与调试采集 (monitor / Backtrace / 外设自检 → 结构化 evidence.json)
ravomio eco (结合原理图 + ELF 体积 + 实板证据 → 带溯源的硬件改版工单 ECO)
  ↓  人工确认后由嘉立创 EDA / easyeda-agent 执行原理图/Layout 优化 + DRC → Rev B
ravomio diff (Rev A → Rev B 引脚变更追踪) → 自动同步更新固件与检查
  ↓  定版发布新开发板
ravomio pack → 一键输出「AI-Ready 开发板交付包」
               (给 AI 看的零幻觉手册 BOARD_AI.md/SKILL.md + 同步 C/Rust BSP 库 + 约束包)
```

---

## 3. 三大核心价值场景

### 场景 A · 打板前 MCU 静态检查与固件直出
- **痛点**：EDA 的 ERC 只检查电气连通性，查不出 MCU 外设复用冲突、固定引脚误用、ESP32-S3 Strapping 引脚被拉偏、外围器件接错外设或时钟树超频；硬件一挪脚，固件漏改就得排查半天。
- **能力**：解析 `.eprj3` / 嘉立创 EDA CLI 网表，基于芯片引脚矩阵与时钟树求解器提前拦住错误，给出候选替代引脚，并一键生成 C（`board_pins.h`）与 Rust（`board_init.rs`）代码。

### 场景 B · 实板调试证据反哺硬件改版（Rev A → Rev B）
- **痛点**：首板回来调试踩到的坑（如频繁进下载模式、I2C 缺上拉、UART 接反、Flash/RAM 见顶需换主控、ADC 采样受 DC-DC 干扰）往往停留在工程师脑子里，改版和固件同步全靠口头沟通。
- **能力**：
  - **第一层（软件直接可观测）**：通过串口/RTT/Backtrace 采集与 `ravomio size` 沉淀结构化 `evidence.json`，由 `ravomio eco` 自动生成带原因溯源的改版建议单（挪脚、补上下拉、换主控重算时钟树与最小挪脚方案）。
  - **第二层（物理层数据辅助 Layout）**：将板载 ADC 噪声方差、逻辑分析仪/示波器实测指标与 PCB 位置信息联合输入 Agent，输出有实测依据的 Layout 优化建议（远离干扰源、补退耦电容、清理模拟地回流）。
  - **护栏**：绝不“看完日志就静默改板下单”，必须经 **实板证据 → ECO 变更单 → 人工确认 → EDA 执行 + DRC → `ravomio check & diff` 门禁**。

### 场景 C · 新开发板定版一键输出「AI-Ready 开发板交付包」（`ravomio pack`）
- **痛点**：传统开发板出厂只给几百页人类 PDF 手册和零散例程，AI 写驱动时依然频繁瞎编引脚、踩 Strapping 坑；硬件一旦小改版，文档和例程立刻过时。
- **能力**：就像前端发包自带 `.d.ts` 类型定义与 `llms.txt`，`ravomio pack` 从验证通过的最终版 `.eprj3` 与实板证据一键产出：
  1. **给 AI 设计的零幻觉开发板手册（`BOARD_AI.md` / `SKILL.md`）**：包含精确引脚表、外设拓扑、时钟树参数、Strapping/保留脚禁忌、实板踩坑记录与标准编译/烧录/自检命令；
  2. **与原理图严格一致的 BSP 适配库**：C/PlatformIO（`board_pins.h` + `board_init.c` + `platformio.ini`）与 Rust（`board_init.rs`），每次硬件迭代自动同步更新；
  3. **机读硬件约束包（`board_pack.json`）**：供 `ravomio check` / `ravomio mcp` 加载，保障后续二次扩展板设计不冲突；
  4. **实板验证基线**：ELF Flash/RAM 基线快照与预期启动/自检输出。

---

## 4. 功能清单与当前实现对齐

> 严格对齐仓库真实代码状态，未实现项明确标为规划中。

| 模块 | 命令 / MCP 工具 | 核心能力 | 当前状态 |
| :--- | :--- | :--- | :--- |
| **原理图接入** | `ravomio inspect` / `eda_inspect` | 读取标准化原理图快照；后续接入官方 `.eprj3` 归档与嘉立创 EDA CLI 导出 | ✅ JSON 快照已落地；⏳ `.eprj3`/EDA CLI 适配器待接入 |
| **芯片底座与时钟树** | `ravomio chip list/inspect/import-stm32` / `eda_chip_info` | 13 款内置精确 MCU 封装、5 类时钟树求解器、Embassy `stm32-data` JSON 导入、Chip Pack 与溯源标签 | ✅ 已落地（`864b58f`） |
| **静态校验与护栏** | `ravomio check` / `eda_check` | 引脚重复占用、主频超频、未知引脚、固定脚误用、AF 复用不支持（带候选脚推荐）、外围器件拓扑推断（`CH340`/`TJA1050` 等）、ESP32-S3 Strapping 警告，每条附 `RuleProvenance` 溯源 | ✅ 已落地（`864b58f` + `d2b1135`） |
| **改版 Diff** | `ravomio diff` / `eda_diff` | 对比两版快照，列出 `added` / `removed` / `remapped` 外设脚与主控变更 | ✅ 已落地 |
| **代码生成与预检** | `ravomio gen [--dry-run] [--force]` / `eda_codegen` | 默认先跑 `check` 拦截错误，生成含时钟频点与引脚宏的 `board_pins.h` 与 `board_init.rs` | ✅ 已落地（`d2b1135`） |
| **ELF 体积与符号门禁** | `ravomio size` / `elf_size` | 零依赖 ELF32/ELF64 Flash/RAM/Stack 统计、`PT_LOAD` 分析、`.symtab` Rust demangling、基线 Diff、预算门禁与 `SymbolResolver` 地址反解 | ✅ 已落地（`ab49684`） |
| **MCP 与 Agent Skill** | `ravomio mcp --mode read-only\|build\|hardware` + `.agents/skills/ravomio/SKILL.md` | 权限分层 stdio MCP Server 与标准 AI 工作流规范 | ✅ 已落地（`d2b1135`） |
| **实板调试与证据采集** | `ravomio device` / `flash` / `monitor --save-evidence` / `device_list` / `flash_plan` / `monitor_sample` | `probe-rs` 目标映射、`espflash` 非破坏偏移写/只读备份、串口发现、安全复位、原始字节流容错、实时 Backtrace 解码与 `evidence.json` 导出 | ✅ 已落地（`23574f7`，主机与单测验证通过；物理板实测待接真机） |
| **实板驱动硬件改版** | `ravomio eco` / `eda_eco_plan` | 输入「原理图快照 + ELF 报告 + `evidence.json`」，输出带依据、需人工审批的 Rev B 改版工单（对接嘉立创 EDA / `easyeda-agent`） | ✅ 已落地 |
| **AI-Ready 开发板打包** | `ravomio pack` / `eda_pack_board` | 一键生成给 AI 用的开发板手册（`BOARD_AI.md`/`SKILL.md`）+ 同步 C/Rust BSP 库 + `platformio.ini` + `board_pack.json` 约束包 | ✅ 已落地 |

---

## 5. 工程护栏与设计原则

1. **先离线预检，再执行，执行后回读**：所有写入或生成操作默认先过静态检查与 `--dry-run` 预览；硬件改版必须经过 ECO 工单与人工确认。
2. **全程证据溯源（Provenance）**：芯片封装区分 `Exact Pack` / `Builtin Exact` / `Family Profile`，检查规则区分 `schematic_netlist` / `exact_pin_matrix` / `family_datasheet_limit` / `peer_topology_inferred`，不向开发者或 AI 隐瞒推断假设。
3. **MCP 权限隔离**：默认 `read-only`，严格隔离只读分析、文件生成/构建与真实硬件操作。
4. **下游兼容主流生态**：生成产物同时服务 **PlatformIO（C/C++）** 与 **Cargo（Rust）**，让硬件工程师与评委零门槛复现。

---

## 6. 赛事验收案例（至少 3 个可运行真实工程）

| 案例 | 硬件载体（`.eprj3`） | 核心验收闭环 |
| :--- | :--- | :--- |
| **案例 1** | **STM32F103C8T6 最小系统 + 外设扩展板** | 注入引脚复用冲突与时钟超频 → `check` 打板前拦截并推荐候选脚 → 修复后 `gen` 生成代码 → 编译、`size` 门禁检查及 ST-LINK 实板验证 |
| **案例 2** | **立创·实战派 ESP32-S3 核心板** | 模拟实板调试发现 Strapping/挪脚问题 → 输出 `evidence.json` 与 `eco` 改版建议 → 改版后 `diff` 追踪变更 → AI 经 MCP 同步固件并 USB-JTAG 实板验证 |
| **案例 3** | **跨主控/跨封装换型（STM32 → GD32 / STM32C532）** | 换主控后自动重算时钟树、校验 AF 复用与重映射 → 通过 `ravomio pack` 输出新版开发板的 **AI 专用手册（`BOARD_AI.md`/`SKILL.md`）+ C/Rust 适配库** 并验证交叉编译 |
