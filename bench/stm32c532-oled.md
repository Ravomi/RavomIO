# STM32C532CCT6 + 128×64 OLED Real-Silicon Baseline

Measured on connected hardware via ST-LINK/V2.1 (`0483:374b`, `V2J31S21`) and `/dev/ttyACM0` (`115200` baud).

## Hardware & Toolchain Status

- **MCU**: STM32C532CCT6 (ARM Cortex-M33 r0p4, `SWD DPIDR 0x6ba02477`, `3.22 V` observed via OpenOCD `swd`)
- **Display**: 128×64 1-bpp OLED (`ravomio-hal` `Ssd1306I2c` / `BitBangI2c`, `128 B` stack page buffer)
- **Debug/Flash**:
  - `OpenOCD 0.12.0+dev-snapshot` (`interface/stlink.cfg`, `transport select swd`) attaches to `stm32c5.cpu` (Cortex-M33 r0p4).
  - `probe-rs info` / `st-info --probe` currently cannot identify/flash `STM32C532` on `V2J31S21` (`chipid: 0x000` / banked DP unsupported); firmware build verified locally without overwriting device flash.

## Release Build Size

Command:

```sh
(cd boards/stm32c532-oled && cargo build --release --locked)
size boards/stm32c532-oled/target/thumbv8m.main-none-eabi/release/ravomio-stm32c532-oled
```

Observed output:

- `text`: `115024` B
- `data`: `0` B
- `bss`: `4` B
- `dec`: `115028` B (`0x1c154`)

## Real-Silicon FPS Benchmark (`/dev/ttyACM0` command `'b'`)

Observed output:

- **400 kHz Fast-Mode (`half=1250ns`)**:
  - Full (`1024 B`): `25 FPS` (`38752 us`)
  - Label: `78 FPS`
  - `+1px Bar` (`1 B`): `2932 FPS` (`340 us`)
- **Max Zero-NACK Turbo (`half=100ns`)**:
  - Full (`1024 B`): `63 FPS` (`15688 us`)
  - Label: `162 FPS`
  - `+1px Bar` (`1 B`): `6279 FPS` (`159 us`)
