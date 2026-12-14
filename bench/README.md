# RavomIO 本地实验

在仓库根目录运行 `cargo build --locked`。以下脚本只使用临时目录，不访问硬件。Linux、rustc/Cargo 1.100.1，目标 `riscv32imc-unknown-none-elf`。先 `rustup target add riscv32imc-unknown-none-elf`，再运行 `bash bench/compat.sh` 预取依赖。Python 仅用于开发基准，不是 CLI 运行依赖。

## 兼容与模拟

- `bash bench/compat.sh`：esp-hal / esp-bootloader-esp-idf 版本对 1.0.0 / 0.4.0 和 1.3.0 / 0.7.0 均通过 USB JTAG、UART 两种 release 链接。均使用 `-Tlinkall.x`，新版由 bootloader crate 提供。未验证 UART 硬件输出。
- 从仓库根目录运行：

```sh
MIO="$PWD/target/debug/mio"
cd "$(mktemp -d)"
"$MIO" new dashboard --ui
cd dashboard
cargo test --manifest-path preview/Cargo.toml --target "$(rustc --print host-tuple)"
"$MIO" sim --speed 2
```

速度倍率 1–100，默认 1。Pause/Resume 暂停或继续；Step +1s 暂停并推进一秒；`Reset clock` 清零并暂停。虚拟显示器上 2x 运行约 2 秒显示 4 秒，重置和单步显示 0 → 1。手动预览仍用 `mio preview`。模拟的是计数器状态，不是 MCU 指令或 ST7789 像素。旧版项目若无 `preview/sim.rs`，请另建模板对比迁移。

## 构建实验

以下均为单机样例，不是普遍加速承诺。

- `bash bench/cache.sh`：共享 Cargo target + 按 SHA-256 存储 ELF。两份同名同源项目 10.50 / 0.03 s，编辑后 0.11 s，独立重建 10.31 s。未固定构建日期时哈希不符，固定 `SOURCE_DATE_EPOCH` 后编辑结果与独立重建一致。不是输入寻址的生产缓存。
- `python3 bench/loop.py`：每组 20 次，按组顺序运行。无改动 Cargo / mio 中位 61.6 / 58.8 ms，不能据此认定加速。普通编辑、预构建命中、落空的前台中位数分别 158.4 / 72.3 / 189.7 ms，P95 为 197.8 / 89.1 / 204.2 ms，子进程 CPU 为 183.5 / 272.1 / 410.3 ms。预构建为理想化模拟；未运行守护进程。`mio --help` 中位 1.8 ms，不足以支持默认常驻的决策。
- `python3 bench/incremental.py`：切换 `CARGO_INCREMENTAL=0/1`，各 10 次常量编辑中位 189.1 / 112.2 ms。各组含基线均有 11 个不同 ELF，无修改重建未改变 ELF 时间戳。不代表直接观测到链接器内部复用。
- 在新生成的 UI 工程运行 `cargo build --release --timings`，再以 `--target-dir target-j4 -j4` 重跑。回到仓库运行 `python3 bench/chain.py <工程目录>/target/cargo-timings/cargo-timing.html`，再对 `target-j4` 执行一次。各 163 个单元，默认与 -j4 任务跨度 9.32 / 22.28 s，平均并发 5.48 / 2.90，尾部均受 esp-hal 影响。各一次，报告为实际解锁链近似，不是完整依赖图。脚本依赖 Cargo 计时 HTML 内部格式。

## 待实板验证

CATCAT 源码标注 ST7789、284×240、无片选 SPI Mode 3。`--catcat` 已实现屏端示例，默认仅串口。后续先核对接线，再比较相同事件下的布局和状态。基准应固定工具链、端口、缓存与固件输入，交替比较 Cargo + espflash 与 mio，从修改到首条带本次构建标识的正确输出计时，记录失败与恢复步骤。不要将历史 Hello 固件结果计入本轮。
