# RavomIO

面向 ESP32-C3 的 Rust 嵌入式 CLI 原型，负责工程脚手架、桌面预览/模拟、构建与上板验证；与独立图形引擎 [Mio](https://github.com/Ravomi/Mio) 的分工及远期协同方向见 [PRD.md](PRD.md)。官网：https://ravomio.github.io/ （独立仓库）。

## 本地试用

在仓库根目录执行。使用绝对路径，不覆盖 PATH 中已有的 `mio`。

```sh
cargo build --locked
MIO="$PWD/target/debug/mio"
"$MIO" doctor
"$MIO" doctor --json   # CI / 脚本可读的带版本号 JSON 自检报告
```

需要 Rust stable、Cargo、rustup、ESP32-C3 目标和 espflash。根据检查结果补齐缺少的工具：

```sh
rustup target add riscv32imc-unknown-none-elf
cargo install espflash --locked
```

在仓库外创建一个新工程（交互终端下省略目录名可启动引导式向导；完整参数模式或 CI 管道不会阻塞等待输入）：

```sh
cd "$(mktemp -d)"
"$MIO" new                              # 交互终端：逐步选择目录、串口/图形模板并确认
"$MIO" new hello --board esp32-c3-devkitm-1  # 参数模式：直接生成，无额外提问
cd hello
"$MIO" b --release
"$MIO" b --release --json               # 输出含 status / artifact / stage 的 JSON 结果
```

确认连接正确的 ESP32-C3 后，执行 `"$MIO" r --release -p /dev/ttyACM0` 编译、写入设备并监视串口。请按实际端口替换路径。预期每秒输出 `Hello from RavomIO!`。`f` 仅构建并烧录，`m -b 115200` 仅监视，`c` 调用 cargo clean。`init` 只接受空目录。

`mio.toml` 声明 `board` 和 `monitor_baud`。固件是标准 Cargo 工程，依赖由 Cargo 管理。目前仅支持单个固件二进制。

## 一份界面，两个后端

```sh
cd "$(mktemp -d)"
"$MIO" new dashboard --ui
cd dashboard
"$MIO" preview          # 桌面窗口手动交互
"$MIO" sim --speed 2    # 虚拟时钟，可暂停、单步和重置
"$MIO" b --release --catcat  # 仅编译 CATCAT 屏端固件
```

`src/model.rs` 保存状态，`src/view.rs` 为桌面和 CATCAT 共用的 284×240 界面，按 4 行一批渲染 RGB565。生成的 `runtime/crates/` 包含 `ravomio-ui`（`no_std` 绘制和控件）、`ravomio-hal`（硬件接口）和 `ravomio-host`（桌面窗口与 Linux framebuffer）。桌面预览由 `preview/` 接入窗口，固件不依赖窗口系统。`Reset` 重置应用，`Reset clock` 同时重置并暂停模拟时钟。

普通构建只输出串口。仅在确认 CATCAT 接线后使用 `mio run --release --catcat`（会覆盖设备）。ST7789 284×240，SPI Mode 3，GPIO7/6/4 为 SCK/MOSI/DC，GPIO8 低电平点亮背光，GPIO1/5 对应 Advance/Reset。驱动已经交叉链接，实际显示和按钮仍待实板验证。这是共享 UI 示例，不是 CATCAT 完整应用移植。

## 独立示例

在仓库根目录执行：

```sh
cargo run -p ravomio-host --example simulator
cargo run -p ravomio-host --example designer
bash crates/host/scripts/hot_reload.sh  # Linux，监听源码和 live_ui.cfg
rustup target add thumbv8m.main-none-eabi
(cd boards/stm32c532-oled && cargo build --release --locked)  # 只构建，不烧录
```

`boards/` 中的独立固件使用各自的 `.cargo/config.toml`，不是 `mio new` 可选的板卡。UI 移植来源和字体许可见 `crates/ui/NOTICE`、`LICENSE` 和 `font-licenses/`。

## 开发验证

`cargo test --workspace --locked` 覆盖生成工程清单、防覆盖、板卡校验、构建失败不调烧录器、伪终端交互向导（`Esc` 返回、`Ctrl+C` 取消、40 列窄屏、`NO_COLOR`、`TERM=dumb`）以及 `doctor --json` / `build --json` 机器输出。`cargo clippy --workspace --all-targets --locked -- -D warnings` 检查主机代码。两者均不替代目标固件构建或实板验证。
