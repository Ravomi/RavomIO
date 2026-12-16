# RavomIO 产品需求文档（PRD）

> **让嵌入式开发拥有前端级的一体化体验：同一份 `#![no_std]` Rust 状态与视图，桌面即时预览、虚拟时钟单步仿真，一键编译上板无 GPU MCU。**

- 官网：https://ravomio.github.io/ （独立仓库 `../ravomio.github.io`）
- 关联文档：[README.md](./README.md) · [TODO.md](./TODO.md) · [本地实验与基准](./bench/README.md) · [G0/G1 验证记录](./bench/G0-wayamac.md) · 图形引擎母本 `../cpui-embedded`

---

## 1. 产品背景与核心定位

### 1.1 目标痛点

嵌入式 Rust（以 ESP32-C3 `riscv32imc-unknown-none-elf` 为起点）在真实项目落地时面临两层摩擦：

1. **工程脚手架与验证回路割裂**：新建裸机工程需要手工拼装 `.cargo/config.toml`、链接脚本（`-Tlinkall.x`）、`esp-hal` / `esp-bootloader-esp-idf` 兼容版本对以及 `espflash` 参数；一旦带上屏幕 UI，固件的 `#![no_std]` 依赖树又与桌面窗口预览（`winit`）互相冲突，难以在同一工程内低成本做确定性交互回归。
2. **无 GPU 单片机缺乏统一且克制的图形栈**：ESP32-C3 等主流低成本 MCU 没有 GPU，也**没有硬件浮点单元（FPU）**，RAM 仅数百 KB；应用开发者既需要类似 LVGL/Slint/Flutter 的控件、局部刷新与可中断平滑转场，又不能承受动态堆碎片或昂贵的整屏双帧缓冲。

### 1.2 产品定位与三仓协同关系

`RavomIO` 是**面向无 GPU MCU 的 Rust 嵌入式 CLI 工具链（`mio`）与官方 `#![no_std]` 图形运行时平台**。在当前工作区中，它处于承上启下的枢纽位置：

```mermaid
flowchart LR
    CPUI["cpui-embedded<br/>跨架构 #![no_std] 零堆图形母本"]
    RAV["RavomIO (本仓)<br/>mio CLI + ravomio-{ui,hal,host}"]
    NEW["mio new app --ui<br/>自包含双后端用户工程"]
    CAT["CATCAT 真机原生应用<br/>ESP32-C3 + 284x240 ST7789"]

    CPUI -->|"三包解耦内化 (ui / hal / host)"| RAV
    RAV -->|"build.rs 静态打包释放 runtime/"| NEW
    RAV -->|"Cargo 路径依赖"| CAT
    CAT -->|"沉淀光栅动效与 g0.rgb565 像素基线"| RAV
    RAV -.->|"无 FPU + RGB565 热路径优化反哺"| CPUI
```

| 协同方 | 职责边界 | 与 `RavomIO` 的接口关系 |
| :--- | :--- | :--- |
| **`cpui-embedded`** | 独立图形内核与设计器母本（单包 + Feature 门控，覆盖 Cortex-M / RISC-V / Linux） | `RavomIO` 将其拆分为正交的 `crates/ui`、`crates/hal`、`crates/host`，后续在 `RavomIO` 验证通过的无 FPU / RGB565 热路径优化反向回哺母本 |
| **`RavomIO`（本仓）** | `mio` CLI 命令行工具、工程模板生成、编译期自包含 UI 运行时分发、工具链与图形基准体系 | 编译 `mio` 时通过 [`crates/core/build.rs`](./crates/core/build.rs) 将 `crates/{ui,hal,host}` 源码与字库许可证静态内嵌进二进制，生成零外部路径依赖的用户工程 |
| **`CATCAT`** | 已上板日常运行的 ESP32-C3 + 284×240 ST7789（SPI Mode 3 40 MHz）原生硬件应用 | 直接依赖 `../RavomIO/crates/{ui,hal}`，作为图形路线图 G0–G5 的真实负载验收场与像素回归参考源 |

---

## 2. 核心用户体验闭环：「一份界面，两个后端」

开发者安装 Rust 工具链、`riscv32imc-unknown-none-elf` 目标与 `espflash` 后，通过 `mio` 完成从环境自检到桌面预览、虚拟时钟仿真与固件编译烧录的完整回路：

1. **环境体检**：`mio doctor` 校验主机 `cargo`、`rustc`、`espflash` 可用性及 `riscv32imc-unknown-none-elf` 目标安装状态。
2. **创建共享 UI 工程**：`mio new dashboard --ui`（或纯串口工程 `mio new hello --board esp32-c3-devkitm-1`）生成 `mio.toml`、固件源码、`preview/` 桌面宿主包裹层以及自包含的 `runtime/crates/{ui,hal,host}`。
   - `src/model.rs`：纯 Rust 业务状态机（零平台依赖，可直接跑单元测试）；
   - `src/view.rs`：基于 `ravomio-ui` 的 284×240 RGB565 共享界面，使用 `284×4`（`2,272 B`）栈条带缓冲按批渲染；
   - **依赖隔离保证**：桌面窗口依赖（`winit` / `softbuffer`）严格封闭在 `preview/Cargo.toml` 引用的 `ravomio-host` 内，裸机固件 `Cargo.toml` 绝不引入任何桌面系统库。
3. **桌面交互预览与确定性时钟仿真**：
   - `mio preview`：自动探测宿主机 `host-tuple`（避开工程 `.cargo/config.toml` 的嵌入式默认 target），拉起原生桌面窗口手动点击交互；
   - `mio sim --speed <1..=100>`：带虚拟时钟控制的桌面模拟器，支持倍率调节、`Pause/Resume`、`Step +1s` 单步推进与 `Reset clock` 清零暂停（用于确定性调试应用状态与时间流，非 MCU 指令级仿真）。
4. **固件构建、烧录与串口监视**：
   - `mio build [--release] [--catcat]`（别名 `b`）：编译唯一固件 ELF；默认仅串口输出，`--catcat` 启用 ST7789 284×240 屏端与实体键连线特性；
   - `mio flash`（`f`）/ `mio run`（`r`）/ `mio monitor`（`m`）：仅在 Cargo 编译成功且产物唯一时调用 `espflash` 执行烧录或打开串口监视器。

---

## 3. 模块架构与功能规格（严格对齐源码状态）

> 严格区分**已落地代码**、**软件已验证但待实板核验**以及**路线图规划项**，不将待办命令或设计目标表述为现有功能。

### 3.1 `mio` CLI 与工程内核（[`crates/cli`](./crates/cli/Cargo.toml)、[`crates/core`](./crates/core/Cargo.toml)）

| 命令 / 模块 | 参数与别名 | 实际行为与工程护栏 | 当前状态 |
| :--- | :--- | :--- | :--- |
| `mio new <path>` | 别名 `n`；`--ui`、`--board`（默认 `esp32-c3-devkitm-1`） | 校验 ASCII 合法工程名、目标目录不存在防覆盖；写入 `mio.toml`、`.cargo/config.toml`（`-Tlinkall.x`）及可选 `--ui` 运行时 | 已落地 |
| `mio init` | 别名 `i`；`--board` | 仅允许在空目录初始化，拒绝覆盖任何已有文件 | 已落地 |
| `mio preview` | 无 | 校验 `mio.toml` 与 `preview/Cargo.toml`，显式指定宿主机 target 启动桌面交互预览 | 已落地 |
| `mio sim` | `--speed 1..=100`（默认 `1`） | 启动虚拟时钟模拟面板（暂停、+1s 单步、重置时钟与应用状态） | 已落地 |
| `mio build` | 别名 `b`；`--release`、`--catcat` | 解析 Cargo JSON 诊断流定位唯一二进制产物路径；多二进制或构建失败即报错退出 | 已落地 |
| `mio flash` / `run` | 别名 `f` / `r`；`--release`、`--catcat`、`--port` | 先执行 `build`，失败时绝不调用 `espflash`；`run` 烧录后按 `mio.toml` 的 `monitor_baud` 进入串口监视 | 已落地；`--catcat` 模板屏显与按键待实板验证 |
| `mio monitor` | 别名 `m`；`-p/--port`、`-b/--baud` | 读取 `mio.toml` 默认波特率（可被 `-b` 覆盖）并调用 `espflash monitor` | 已落地 |
| `mio clean` / `doctor` | `clean` 别名 `c` | `clean` 清理 Cargo 构建产物；`doctor` 检查主机工具链与 `riscv32imc-unknown-none-elf` | 已落地 |
| `mio run --timings` / `mio explain` | 分阶段计时与重编译归因 | 记录构建/链接/烧录/首条输出耗时，解释冷热构建与源码变更失效原因 | **规划中（未实现，见 `TODO.md` P1）** |

*注：当前 `mio.toml` 采用 `#[serde(deny_unknown_fields)]` 严格校验 `board`（仅支持 `esp32-c3-devkitm-1`）与正整数 `monitor_baud`。*

### 3.2 三包解耦的图形运行时与独立板级示例

1. **[`crates/ui`](./crates/ui/Cargo.toml)（`ravomio-ui`）**：
   - 纯 `#![no_std]`、零堆分配、仅依赖 `libm`（及可选 `defmt`）。
   - 包含几何与脏矩形（`IRect`、`DamageList`、`StripIter`、`PageIter`）、表面抽象（`Canvas`、`StripBuffer`、`MonoPageBuffer`、`ClippedCanvas`）、5×7 ASCII 与 12/15/20 px `PackedFont` 中文字库、内联 298 个矢量图标（`src/icons/`）、零堆 `Animator`、27 种即时模式控件，以及 2D 加速软件参考接口（`accel.rs`）。
   - **G1 新增光栅动效原语（[`src/motion/raster.rs`](./crates/ui/src/motion/raster.rs)，已落地）**：提供无浮点纯整数 `mix_rgb565`、可逆二次缓出 `RasterFade<B>` 与圆环差分揭示 `CircularReveal`，存储预算完全由调用方传入，预算不足安全返回 `None`。
2. **[`crates/hal`](./crates/hal/Cargo.toml)（`ravomio-hal`）**：
   - `#![no_std]` `embedded-hal` 1.0 驱动层：`St7789`（RGB565 SPI）、`Ssd1306I2c` / `Ssd1306Spi`（SSD1306 / SH1106 / CH1116）、`BitBangI2c`、`GpioKeypad`、`NoPin` / `NoPinLow`、`St7789Dma`。
3. **[`crates/host`](./crates/host/Cargo.toml)（`ravomio-host`）**：
   - 桌面 `winit` + `softbuffer` 窗口宿主、PNG 截图导出、Linux `/dev/fb0` + `evdev` 后端，以及独立 `simulator`、`designer`、`preview` 示例与 `hot_reload.sh` 热重载脚本。
4. **配套工具与板级验证工程**：
   - [`tools/fontconv`](./tools/fontconv/Cargo.toml)：离线 TTF/OTF/EBDT 中文字库子集生成工具；
   - [`boards/stm32c532-oled`](./boards/stm32c532-oled/Cargo.toml) 与 [`boards/qemu-rv32`](./boards/qemu-rv32/Cargo.toml)：独立交叉编译板级固件（使用各自 `.cargo/config.toml`，不属于 `mio new` 可选板卡）。

---

## 4. 设计原则与工程验证基准

### 4.1 核心工程原则
1. **先测量，再扩建工具链**：所有缓存、并行度、常驻预构建与增量开关决策均先由 [`bench/`](./bench/README.md) 脚本量化对照（如 `mio --help` 启动中位数仅 `1.8 ms`，故不默认引入常驻后台守护进程；不把 Cargo 热缓存收益冒充为 `mio` 加速）。
2. **无 GPU 软件路径优先，硬件加速可选**：所有视觉能力必须先在纯 CPU `#![no_std]` 路径跑通并通过像素级回归校验，再按数据瓶颈决定是否引入 DMA 双缓冲、定点化或硬件 2D 加速；关闭 3D/高阶特性时不支付额外 RAM 与深度缓冲成本。
3. **实板安全与可回退红线**：真机评测前核对端口与分区，**严禁整片擦除**，保留可回退日常固件（如 `CATCAT` 受保护基线 ELF 哈希核验），OTA 与回滚须独立验收。

### 4.2 已建立的自动化验证门禁
- **工作区单测与静态检查**：`cargo test --workspace`（覆盖 CLI 清单生成、防覆盖、非法板卡拦截、构建失败阻断烧录、`ravomio-ui` 38 项含光栅转场边界测试、`ravomio-hal` 驱动测试、Linux fbdev 测试）与 `cargo clippy --workspace --all-targets -- -D warnings`。
- **HAL / 引导库交叉链接兼容实验**：[`bench/compat.sh`](./bench/compat.sh) 验证 `esp-hal` / `esp-bootloader-esp-idf` `1.0.0 / 0.4.0` 与 `1.3.0 / 0.7.0` 在 USB JTAG 与 UART 配置下的 release 链接。
- **G0 桌面像素级金标准回归**：结合 `../CATCAT/tools/preview` 的 `g0.rgb565`（`545,280 B` 四页固定输入参考图，SHA-256 逐字节比对），确保抽离渲染与动效原语前后画面零退化。

---

## 5. 分阶段演进路线图（详见 [`TODO.md`](./TODO.md)）

### 5.1 图形框架路线（G0 – G5）
- **G0 · 可复现基线**：桌面 7/7 像素回归与 `riscv32imc` release 链接已通过；待接 ESP32-C3 实板补齐 USB 与实体键切页耗时、RAM 基线。
- **G1 · 可复用渲染与可中断动效**：`RasterFade` 与 `CircularReveal` 已抽入 `ravomio-ui`；下一步将同步圆环遍历升级为按时间推进、可随时响应输入反向/取消的可中断转场，并固化图标与字库资源生成流程。
- **G2 · 声明式约束布局与统一矢量 Canvas**：引入稳定控件 ID、状态变更自动脏区失效，以及跨条带一致的路径填充/描边/裁剪/二维变换。
- **G3 · 可选轻量 3D UI 与软件网格光栅化**：以独立模块/Feature 提供 2D 卡片透视翻转（含逆变换命中测试）与局部视口软件三角形光栅化。
- **G4 · 同板定量对照**：在 ESP32-C3 + 40 MHz SPI RGB565 上拆项报告 CPU 绘制、SPI 写屏、P50/P95 帧间隔与 RAM/Flash，同工作量对照 LVGL 与 Slint。
- **G5 · 与 `cpui-embedded` 同源收敛与性能反哺**：收敛双仓单一源码主干；在 G0/G4 度量保护下推进 UI 包分包 `-O3` 编译配置、`StripBuffer<Rgb565>::blend_alpha_mask` 原地混色特化、无 FPU 定点插值、多条带单次布局预计算与 `St7789::flush` SPI 批处理，并同步回哺 `cpui-embedded`。

### 5.2 工具链路线（P0 – P2）
- **P0 · 核心价值实板对照**：同板同缓存对比 `mio` 与原生 `Cargo + espflash` 的首次配置、故障恢复及编辑至实板首条输出耗时；补齐模板兼容回归。
- **P1 · 可观测性与双端一致性**：验证桌面与 CATCAT 实板在相同输入序列下的状态/布局一致性；按需落地 `mio run --timings` 与 `mio explain`。
- **P2 · 按瓶颈推进构建加速**：仅在 P0/P1 基准证实构建瓶颈后，再评估跨项目输入寻址缓存、任务关键路径调度或后台预构建。
