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

## 开发验证

`cargo test --workspace` 检查生成工程的清单、防覆盖、板卡校验及构建失败时不调用烧录器。`cargo clippy --workspace --all-targets -- -D warnings` 检查主机代码。两者均不替代目标固件构建或实板验证。
