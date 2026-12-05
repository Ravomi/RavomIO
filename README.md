# RavomIO

> **让开发硬件像是写前端项目一样优雅简单。**

`#嘉立创EDA CLI API AI硬件开发工具生态热身赛`

**RavomIO** 是专门面向 **嘉立创 EDA（`.eprj3` + 嘉立创 EDA CLI）** 设计的轻量软硬衔接 CLI 与 MCP 工具：读取原理图网表与器件连接，在打板前静态检查 MCU 引脚复用、缺失关键调试/晶振引脚与时钟树冲突，支持两版原理图挪脚 Diff，自动生成 C/Rust 板级引脚初始化代码，并通过标准 MCP 协议让 AI 照着真实原理图写驱动。

---

## 为什么做这个工具

1. **硬件改版与固件脱节**：在嘉立创 EDA 连好 UART / SPI / I2C / CAN / PWM / 晶振 / SWD 后，软件还得人工盯着原理图抄引脚；硬件改版换两个脚，代码漏改一个就得查半天。
2. **EDA ERC 查不出 MCU 软件复用与时钟问题**：ERC 只检查电路连通性，查不出 STM32 / ESP32 / GD32 的外设复用冲突、引脚重复占用或总线时钟超频，往往回板贴片上电后才暴露。
3. **AI 写驱动缺少真实原理图上下文**：开发者让 AI 写嵌入式初始化代码时，AI 看不到 `.eprj3` 里的真实接线，容易瞎猜引脚。

---

## 目标验收表

> 严格区分**当前已实现**与**开发计划中**，随真实 commit 持续更新。

| 编号 | 目标能力 / 测试案例 | 预期结果 | 当前状态 |
| :--- | :--- | :--- | :--- |
| **Core-1** | 硬件网表与引脚快照模型（`ravomio inspect`） | 解析器件引脚、网络映射与外设角色，输出结构化终端报告与 JSON | ✅ Day-1 已落地（JSON 快照解析；待接入官方 `.eprj3` 规范与嘉立创 EDA CLI） |
| **Core-2** | 打板前引脚冲突、AF 复用与时钟树静态检查（`ravomio check` / `ravomio chip`） | 拦住引脚重复占用、未知/固定引脚误用、AF 不兼容（并推荐候选引脚）、时钟树超频与缺失 SWD，附带数据来源溯源（`Builtin Exact` / `Exact Pack` / `Family Profile`） | ✅ Stage 1 已落地（内置 13 款多厂商精确封装、5 类时钟树求解、Embassy `stm32-data` JSON 零依赖导入与 Chip Pack 加载） |
| **Core-3** | 两版工程改版 Diff（`ravomio diff`） | 对比新旧版本，输出新增/删除/换脚的外设变更列表（支持 `--json`） | ✅ Day-1 已落地 |
| **Core-4** | 板级初始化代码生成（`ravomio gen`） | 自动生成 C 引脚宏头文件（`board_pins.h`）与 Rust 初始化骨架（`board_init.rs`），支持衔接 PlatformIO / Cargo | ✅ Day-1 已落地 |
| **Core-5** | 标准 stdio MCP Server（`ravomio mcp`） | 暴露 `eda_inspect` / `eda_check` / `eda_diff` / `eda_codegen` / `eda_chip_info` / `elf_size`，兼容 DeepSeek / Qwen / Claude / OpenAI / Gemini 等支持 MCP 的客户端 | ✅ Stage 2 已落地（含芯片封装/时钟树查询与 ELF 体积/符号/预算分析） |
| **Core-6** | 零依赖 ELF 固件内存与符号分析（`ravomio size`） | 解析 ELF32/ELF64 Flash/RAM/Stack、`PT_LOAD` 段、`.symtab`（含 Rust demangling）、基线 Diff 及预算门禁（超限返回非零退出码） | ✅ Stage 2 已落地（零外部依赖，已实测通过） |
| **Case-1** | **案例 1：STM32F103C8T6 最小系统 + 外设扩展板（`.eprj3`）** | 故意制造外设抢复用脚并拦截 → 修复后生成代码 → 编译、ELF 检查、仿真及 ST-LINK 实板验证 | 🚧 待接入真实 `.eprj3` 工程与实板验证（当前提供 Day-1 冲突样例 `examples/case1-stm32f103-conflict/snapshot.json`） |
| **Case-2** | **案例 2：立创·实战派 ESP32-S3 核心板（`.eprj3`）** | 模拟同板挪脚改版 → `ravomio diff` 标出变更 → AI 调 MCP 同步更新固件 → USB-JTAG 实板串口验证 | ⏳ 计划中 |
| **Case-3** | **案例 3：跨主控/跨封装换型（STM32 → GD32 / STM32C532 `.eprj3`）** | 换主控后重算时钟树与引脚复用，输出无冲突替代引脚与固件迁移补丁并通过交叉编译验证 | ⏳ 计划中 |

---

## 快速安装与运行

需要 Rust 工具链（`rustc` / `cargo` 1.80+）：

```bash
cargo build --release
```

### 运行 Day-1 内置测试案例

```bash
# 1. 查看引脚拓扑摘要
cargo run -- inspect examples/case1-stm32f103-conflict/snapshot.json

# 2. 执行打板前静态检查（冲突样例会检出 PA9 重复占用并返回非零退出码）
cargo run -- check examples/case1-stm32f103-conflict/snapshot.json

# 3. 修复版检查并通过后生成 C (board_pins.h) 与 Rust (board_init.rs) 代码
cargo run -- check examples/case1-stm32f103-conflict/snapshot_fixed.json
cargo run -- gen examples/case1-stm32f103-conflict/snapshot_fixed.json --out-dir /tmp/ravomio-gen

# 4. 对比两版硬件改版引脚差异
cargo run -- diff examples/case1-stm32f103-conflict/snapshot.json examples/case1-stm32f103-conflict/snapshot_fixed.json

# 5. 查询内置 MCU 封装、候选复用引脚与时钟树求解
cargo run -- chip list
cargo run -- chip inspect STM32F103C8T6 --signal USART1_TX --target-mhz 72

# 6. 分析固件 ELF 内存占用、最大符号、PT_LOAD 段与预算门禁
cargo run -- size ./target/debug/ravomio --top 10 --symbols 10 --segments

# 7. 启动 stdio MCP Server（供 AI Coding Agent 调用）
cargo run -- mcp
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
