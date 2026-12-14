# RavomIO

面向 ESP32-C3 的 Rust 嵌入式 CLI 原型。官网：https://ravomio.github.io/ （独立仓库）。

## 本地试用

在仓库根目录执行。使用绝对路径，不覆盖 PATH 中已有的 `mio`。

```sh
cargo build --locked
MIO="$PWD/target/debug/mio"
"$MIO" doctor
```

需要 Rust stable、Cargo、rustup、ESP32-C3 目标和 espflash。根据检查结果补齐缺少的工具：

```sh
rustup target add riscv32imc-unknown-none-elf
cargo install espflash --locked
```

在仓库外创建一个新工程（首次构建需要下载依赖）：

```sh
cd "$(mktemp -d)"
"$MIO" new hello --board esp32-c3-devkitm-1
cd hello
"$MIO" b --release
```

确认连接正确的 ESP32-C3 后，执行 `"$MIO" r --release -p /dev/ttyACM0` 编译、写入设备并监视串口。请按实际端口替换路径。预期每秒输出 `Hello from RavomIO!`。`f` 仅构建并烧录，`m -b 115200` 仅监视，`c` 调用 cargo clean。`init` 只接受空目录。

`mio.toml` 声明 `board` 和 `monitor_baud`。固件是标准 Cargo 工程，依赖由 Cargo 管理。目前仅支持单个固件二进制。

## 一份界面，两个后端

```sh
cd "$(mktemp -d)"
"$MIO" new dashboard --ui
cd dashboard
"$MIO" preview          # CPUI 手动交互
"$MIO" sim --speed 2    # 虚拟时钟，可暂停、单步和重置
"$MIO" b --release --catcat  # 仅编译 CATCAT 屏端固件
```

`src/view.rs` 声明标题、进度条和按钮，`src/model.rs` 保存状态。桌面由 `preview/` 的 CPUI 原生控件显示；固件使用随项目生成的 `ui/`（`ravomio-ui`，no_std），按 4 行一批输出 RGB565。屏端为固定单列，最多 5 项，ASCII 字体，不保证和桌面逐像素相同。`Reset` 重置应用，`Reset clock` 同时重置并暂停模拟时钟。

普通构建只输出串口。仅在确认 CATCAT 接线后使用 `mio run --release --catcat`（会覆盖设备）。ST7789 284×240，SPI Mode 3，GPIO7/6/4 为 SCK/MOSI/DC，GPIO8 低电平点亮背光，GPIO1/5 对应 Advance/Reset。驱动已经交叉链接，实际显示和按钮仍待实板验证。这是共享 UI 示例，不是 CATCAT 完整应用移植。

## 开发验证

`cargo test --workspace` 检查生成工程的清单、防覆盖、板卡校验及构建失败时不调用烧录器。`cargo clippy --workspace --all-targets -- -D warnings` 检查主机代码。两者均不替代目标固件构建或实板验证。
