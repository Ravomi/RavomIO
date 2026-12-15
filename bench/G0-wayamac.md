# wayamac · CATCAT 原生版

## G0 初始基线

WayadeMac-mini.local，Darwin arm64，rustc 1.100.0 (0ef1bc386)，Cargo 1.100.0。RavomIO `refactor/ravomio-ui` @ ac84fe8，原有 TODO 未提交；相邻 CATCAT 1.0.1 非 Git 目录。以下从 RavomIO 根目录执行：

```sh
(cd ../CATCAT && rustc -vV && rustup target list --installed && cargo -V)
(cd ../CATCAT/tools/preview && cargo test --locked --target "$(rustc -vV | awk '/^host:/ {print $2}')")
(cd ../CATCAT && cargo build --release --locked && wc -c target/riscv32imc-unknown-none-elf/release/CATCAT && shasum -a 256 target/riscv32imc-unknown-none-elf/release/CATCAT)
```

目标已安装；桌面 5/5；固件链接通过。ELF 1,437,776 B（文件长度，非 Flash/RAM），SHA256 d540304877a018718bb1abd6e53edd0dd016bbad19c88f5a423edb24d21817be。CATCAT 固件/preview Cargo.lock SHA256 分别为 663642752be096bd172e13aef71421ed295306bd7c8705fcd8082cd1e1e8e11c、e8326dc4a609531dd7ea6dfe06837b3ca8e39d9c6181daea546fdac94054672e。

`ls /dev/cu.*` 仅蓝牙及 debug-console。ESP32-C3 284×240 SPI Mode 3 40 MHz：TODO 历史首帧约 70 ms、USB 切页约 164–198 ms（非面板刷新率），本机未测。待接板确认端口后再用 `bench_navigation.py` 测 USB 屏心路径，另测四个实体键圆心路径、首帧、RAM 和时序；不刷机。下一步：固定桌面图纸与输入。

## G0 桌面回归

`../CATCAT/tools/preview/src/baseline.rs` 固定 25×25 四色图、中文长名和输入。`g0.rgb565` 在提取前生成，首页（双 100%）、图纸、图库、设置顺序，284×240 行优先 RGB565 LE，545280 B，SHA256 `ac2799b8aee990fc08efdfc8be1343f88d04bc4a76e778119af8973faccfd871`。在 preview 目录 `shasum -a 256 g0.rgb565`，复跑上节测试即可逐字节核对；仅主动换基线时运行 `cargo run --locked --target "$(rustc -vV | awk '/^host:/ {print $2}')" -- --g0`（覆盖文件）。

7/7 通过；复跑 release 链接通过，ELF 长度不变。覆盖断连、低电、四键同按/释放、快速反转、26×22 绘制矩形与圆心、单调覆盖、局部对整帧、空闲。同步切页在覆盖过半时由测试排队状态变化，返回即应用；不代表固件已能中途处理输入。无桌面阻塞。下一步：G1 共享差分与插值。

## G1 首项 · 提取后复验

`crates/ui/src/motion/raster.rs` 提供 `mix_rgb565`、`RasterFade<B>`、`CircularReveal`，复用 `DamageList<1>` 和 `StripBuffer`。框架不分配，调用者提供矩形、缓存、时钟 tick、周期、时长、圆心、半径区间。CATCAT 保留按键坐标与曲线、图纸、分块策略、外设；`st7789.rs` 直接交付绘制条带。缓存像素仍为 82×80×2 帧，即 26,240 B，现需单块连续空间（原为两块）；不代表峰值 RAM，需实板核验堆余量。预算不足时构造返回 None，应用低内存降级尚未完成。

```sh
cargo test --locked -p ravomio-ui --quiet
cargo check --locked -p ravomio-ui --target riscv32imc-unknown-none-elf
git diff --check
(cd ../CATCAT && shasum firmware/CATCAT.elf)
```

UI 38 项通过（含文档测试、非零偏移、跳步、裁剪、反转、零时长、预算不足），RISC-V check 通过。重跑 G0 命令：preview 7/7，参考图 SHA256 不变；release 链接通过，ELF 1,439,236 B（相对初始 +1,460 B，仅文件长度），SHA256 `9c0a3b986c065d47a1f044f4c99a5ae8cc8e3ca5377b3f3899c47542395d6f9b`。受保护文件 `firmware/CATCAT.elf` 前后 SHA1 同为 `68f3c8df1f11de057f0e2b3b321a5d2e91255ca2`。未刷机。无软件验证阻塞，硬件仍待测。下一项：按时间推进可中断切页，验证真实事件轮询、暂停、丢帧和取消；不可把本轮同步回放当作实时转场。
