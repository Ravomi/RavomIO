# RavomIO 路线图索引

具体可认领任务与缺陷统一在 **GitHub Issues** 中跟踪（`gh issue list`）；长期架构与验收规格见 [PRD.md](PRD.md)。本文件仅保留已完成基线索引、Issue 映射与暂未建单的远期候选项。

## 已完成基线

- **G0 软件验证与参考图**：`../CATCAT` 预览测试 5/5、7/7 与 release 固件链接通过（见 [bench/G0-wayamac.md](bench/G0-wayamac.md)）。
- **G1 渲染与动效抽取**：`crates/{ui,hal,host}` 拆分完成，RGB565 插值与圆环差分已提取至 `ravomio-ui`；UI 38/38、preview 7/7、RISC-V check 与 release 链接通过（见 [bench/G0-wayamac.md](bench/G0-wayamac.md)）。
- **共享 UI 脚手架**：`mio new dashboard --ui`、`mio preview`、`mio sim --speed 2`（暂停/单步/重置）已可用。
- **本地工具链实验**（见 [bench/README.md](bench/README.md)）：
  - 四组 HAL / bootloader / 串口配置交叉链接（`bench/compat.sh`）
  - 跨工程共享 Cargo 产物与 ELF 哈希校验（`bench/cache.sh`）
  - Cargo 任务解锁链分析（`bench/chain.py`）
  - CLI 启动与模拟预构建延迟测量（`bench/loop.py`）
  - `CARGO_INCREMENTAL=0/1` 对比（`bench/incremental.py`）

## 已迁移至 GitHub Issues 的任务

### 图形框架（G 线）

| 阶段 | Issue | 说明 |
| --- | --- | --- |
| G0 | [#1](../../issues/1) | 补测 ESP32-C3 实板 USB 与实体键切页耗时基线 |
| G1 | [#5](../../issues/5) | 实现按时间推进的可中断转场（慢帧补绘与输入不阻塞） |
| G1 | [#6](../../issues/6) | 整理 CPUI 图标预栅格化与字体子集可复现资源流程 |
| G1 | [#7](../../issues/7) | 用 CATCAT 与第二个分辨率示例共用 `crates/ui` API 并清理重复代码 |
| G2 | [#8](../../issues/8) | 实现声明式约束/行列布局与稳定控件 ID（自动脏边界失效） |
| G2 | [#9](../../issues/9) | 统一 Canvas 路径、填充、描边、裁剪与二维变换 |
| G3 | [#10](../../issues/10) | 实现 feature 隔离的透视卡片与 96x96 局部视口 3D 网格示例 |
| G4 | [#11](../../issues/11) | 建立 ESP32-C3 分项性能基准与 LVGL/Slint 对照记录 |

### 工具链与实板验证（P 线）

| 优先级 | Issue | 说明 |
| --- | --- | --- |
| P0 | [#2](../../issues/2) | 同板对照 `Cargo + espflash` 与 `mio` 流程并测量编辑到首条输出耗时 |
| P0 | [#3](../../issues/3) | 建立 HAL 模板兼容测试（`esp-hal` 1.0.0 USB Serial/JTAG 与 1.3 UART） |
| P1 | [#4](../../issues/4) | CATCAT ST7789（284x240 无片选 SPI Mode 3）实屏渲染适配与跨端对齐 |
| P1 | [#12](../../issues/12) | 实现 `mio run --timings` 分阶段构建与烧录计时 |
| P1 | [#13](../../issues/13) | 实现 `mio explain` 重编译原因诊断与基准测量 |

### Mio 协同与远期演进（INT-01 / Mio 线）

| 阶段 | Issue | 说明 |
| --- | --- | --- |
| P1 / INT-01 | [#15](../../issues/15) | 实现可选 Mio 版本对接与失败回退验收工程 |
| Mio / 渲染 | [#16](../../issues/16) | 渲染后端能力分级：极低 RAM 分批渲染与 2.5D GPU / PSRAM 无缝切换 |
| Mio / 开发 | [#17](../../issues/17) | 桌面热重载闭环与 AI 友好声明式跨屏 UI 适配 |
| Mio / 交互 | [#18](../../issues/18) | 扩展 `PalEvent` / `InputSource` 支持多模态与端侧智能体交互 |

## 暂未建单的远期候选项

以下条目需在 G4 / P1 数据确认存在明确收益后再拆分为 GitHub Issues：

- **G5 · 与 `cpui-embedded` 同源收敛与性能反哺**：收敛单一演进源（`RavomIO/crates/{ui,hal,host}`）、评估 `ravomio-ui` 分包 `opt-level = 3`、`StripBuffer<Rgb565>` 字形混色特化、无 FPU 定点插值与单次布局、ST7789 写屏批处理（见 [bench/G5-rv32.md](bench/G5-rv32.md)）。
- **P2 · 仅在基准显示瓶颈时推进**：跨项目内容寻址缓存、基于任务图的并行调度、常驻调度器/预构建对比、`rustc` 查询失效与代码生成复用。
