# RavomIO

> **让开发硬件像是写前端项目一样优雅简单。**

`#嘉立创EDA CLI API AI硬件开发工具生态热身赛`

**RavomIO** 是专门面向 **嘉立创 EDA（`.eprj3` + `lceda-pro` CLI）** 设计的确定性软硬衔接工具链（CLI + MCP + Agent Skill）：从原理图网表出发，在打板前完成 MCU 引脚复用、外围拓扑、Strapping 引脚与时钟树静态校验；支持两版硬件改版 Diff、带预检护栏的 C/Rust 代码生成、零依赖 ELF 符号级体积门禁、单句柄串口监控与 Backtrace 反解；并进一步打通 **「实板证据 `evidence.json` → `ravomio eco` 改版工单 → `ravomio pack` 一键交付 AI-Ready 开发板包（AI 专用手册 + 同步 C/Rust BSP 库）」** 的完整闭环。

详见 [产品需求文档 PRD.md](./PRD.md) 与 [Agent Skill](./.agents/skills/ravomio/SKILL.md)。

---

## 目标验收表

> 严格区分**当前已实现**与**待接真机 / 官方 `.eprj3` 规范项**，随真实 commit 持续更新。

| 编号 | 目标能力 / 测试案例 | 预期结果 | 当前状态 |
| :--- | :--- | :--- | :--- |
| **Core-1** | 硬件网表与引脚快照模型（`ravomio inspect`） | 解析器件引脚、网络映射与外设角色，输出结构化终端报告与 JSON | ✅ 已落地（JSON 快照解析；待接入官方 `.eprj3` 文件夹规范与 `lceda-pro` CLI） |
| **Core-2** | 打板前静态检查与芯片底座（`ravomio check` / `ravomio chip`） | 拦住引脚冲突、未知/固定脚误用、AF 复用不支持（推荐候选脚）、外围器件拓扑不匹配、ESP32-S3 Strapping 引脚与时钟超频，每条附 `RuleProvenance` 溯源 | ✅ 已落地（13 款内置精确封装、5 类时钟树求解、Embassy `stm32-data` 导入） |
| **Core-3** | 两版工程改版 Diff（`ravomio diff`） | 对比新旧版本，输出 `added`/`removed`/`remapped` 外设脚与主控变更 | ✅ 已落地 |
| **Core-4** | 带预检护栏的代码生成（`ravomio gen`） | 生成前自动跑 `check` 拦截错误（支持 `--dry-run`），输出 C `board_pins.h` 与 Rust `board_init.rs` | ✅ 已落地 |
| **Core-5** | 零依赖 ELF 内存与符号门禁（`ravomio size`） | 解析 ELF32/ELF64 Flash/RAM/Stack、`PT_LOAD`、`.symtab`（Rust demangling）、基线 Diff 与预算门禁 | ✅ 已落地 |
| **Core-6** | 硬件闭环底座（`ravomio device` / `flash` / `monitor`） | `probe-rs` 目标映射、`espflash` 非破坏偏移写/只读备份、串口设备发现、安全复位、原始字节流容错、Backtrace 解码与 `evidence.json` 导出 | ✅ 已落地（主机与单测验证通过；物理板实测待接真机） |
| **Core-7** | 实板证据驱动 ECO 与 AI-Ready 打包（`ravomio eco` / `pack`） | 由原理图 + `evidence.json` + ELF 报告生成可审计改版工单；定版一键输出 `BOARD_AI.md` + `SKILL.md` + C/Rust BSP + `platformio.ini` + `board_pack.json` | ✅ 已落地 |
| **Core-8** | 权限分层 MCP Server + Agent Skill（`ravomio mcp --mode`） | 暴露 11 个强类型域工具（`read-only` / `build` / `hardware` 隔离），配套 `.agents/skills/ravomio/SKILL.md` | ✅ 已落地 |
| **Case-1** | **案例 1：STM32F103C8T6 最小系统 + 外设扩展板** | 检出 `PA9` 复用冲突并拦截 `gen` → 修复版通过 `check`/`gen --dry-run`/`diff` | ✅ 快照样例已跑通（`examples/case1-stm32f103-conflict/`）；⏳ 待配真实 `.eprj3` 与 ST-LINK 实板 |
| **Case-2** | **案例 2：立创·实战派 ESP32-S3 调试反哺改版闭环** | 由 `rev_a.json` + `evidence_bootloop.json` 跑 `ravomio eco` 产出 `GPIO0` 挪脚与 I2C 上拉/ADC Layout 工单 → `diff rev_a rev_b` 验证改版 | ✅ 快照与证据样例已跑通（`examples/case2-esp32s3-rev-eco/`）；⏳ 待配真实 `.eprj3` 与实板 |
| **Case-3** | **案例 3：STM32F103 → GD32F103 跨主控换型与 AI-Ready 打包** | `diff` 识别主控切换 + 108 MHz 时钟重算 → `ravomio pack` 一键生成 `BOARD_AI.md` / `SKILL.md` / `board_pins.h` / `board_init.rs` / `platformio.ini` | ✅ 快照样例已跑通（`examples/case3-stm32-to-gd32-migration/`）；⏳ 待配真实 `.eprj3` 与交叉编译 |

---

## 快速安装与运行

需要 Rust 工具链（`rustc` / `cargo` 1.80+）：

```bash
cargo build --release
```

### 运行全部 3 个内置测试案例

```bash
# === 案例 1：STM32F103 引脚冲突拦截 → 修复 → 代码生成 ===
cargo run -- inspect examples/case1-stm32f103-conflict/snapshot.json
cargo run -- check examples/case1-stm32f103-conflict/snapshot.json              # exit 1: E001_PIN_CONFLICT (PA9)
cargo run -- gen examples/case1-stm32f103-conflict/snapshot.json --dry-run    # 护栏拦截
cargo run -- check examples/case1-stm32f103-conflict/snapshot_fixed.json      # PASS
cargo run -- gen examples/case1-stm32f103-conflict/snapshot_fixed.json --dry-run
cargo run -- diff examples/case1-stm32f103-conflict/snapshot.json examples/case1-stm32f103-conflict/snapshot_fixed.json

# === 案例 2：ESP32-S3 实板调试证据反哺 Rev A -> Rev B 改版工单 ===
cargo run -- eco examples/case2-esp32s3-rev-eco/rev_a.json --evidence examples/case2-esp32s3-rev-eco/evidence_bootloop.json
cargo run -- diff examples/case2-esp32s3-rev-eco/rev_a.json examples/case2-esp32s3-rev-eco/rev_b.json

# === 案例 3：STM32 -> GD32 跨主控迁移 + 一键输出 AI-Ready 开发板交付包 ===
cargo run -- diff examples/case3-stm32-to-gd32-migration/stm32f103.json examples/case3-stm32-to-gd32-migration/gd32f103.json
cargo run -- pack examples/case3-stm32-to-gd32-migration/gd32f103.json --out-dir /tmp/gd32-board-pack --dry-run

# === 芯片库、ELF 门禁、烧录规划与 MCP Server ===
cargo run -- chip inspect STM32F103C8T6 --signal USART1_TX --target-mhz 72
cargo run -- size ./target/debug/ravomio --top 10 --symbols 10 --segments
cargo run -- flash target/app.bin --mcu ESP32-S3 --port /dev/ttyACM0 --offset 0x10000 --dry-run
cargo run -- mcp --mode read-only
```

### 运行测试与代码检查

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

---

## 开源协议

本项目基于 [MIT License](./LICENSE) 开源。
