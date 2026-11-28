# mojia

> 一个用 Rust + GTK4 编写的、GNOME 风格的 Linux 桌面环境（未来可能演进为完整发行版）。

## 定位

| 维度 | 目标 |
|---|---|
| 体验基线 | GNOME Shell（顶栏 / Overview / 应用网格 / 动态工作区 / Quick Settings / 通知 / OSD） |
| 默认窗口模型 | **Stacking（浮动叠放）**，带边缘吸附；Tiling 作为**可切换的布局引擎**，不是默认 |
| 技术栈 | Rust（合成器与守护进程）+ GTK4 / libadwaita（Shell UI） |
| 显示栈 | 原生 Wayland 合成器（Smithay），XWayland 兼容 X11 应用 |
| 演进目标 | 会话 → 发行版镜像（可启动、可安装、可更新） |

## 文档

| 文档 | 内容 |
|---|---|
| [docs/01-analysis.md](docs/01-analysis.md) | 现状分析：GNOME 技术栈拆解、四条技术路线对比、关键决策、非目标 |
| [docs/02-architecture.md](docs/02-architecture.md) | 总体架构：进程模型、crate 划分、数据模型、协议、渲染、输入、设置、安全 |
| [docs/03-window-management.md](docs/03-window-management.md) | 窗口管理设计：布局引擎抽象、Stacking 与 Tiling 细节、状态机、边界情况 |
| [docs/04-roadmap.md](docs/04-roadmap.md) | 里程碑 M0–M7、验收标准、风险登记、度量指标 |
| [docs/05-references.md](docs/05-references.md) | Smithay 生态的参考实现清单：读什么、抄什么、按里程碑的阅读顺序 |
| [docs/06-m0-notes.md](docs/06-m0-notes.md) | **M0 实现记录**：怎么跑、实现结构、踩过的坑、已知限制 |

## 当前状态

**M0 完成**：可运行的 nested Wayland 合成器（约 2000 行 Rust / Smithay 0.7）。
能跑 GTK4 应用、点击聚焦、拖动/缩放窗口、popup 菜单、2x HiDPI、空闲 CPU = 0。

```bash
cargo build
./target/debug/mojia-comp --command gnome-text-editor --command gnome-calculator
```

![M0](docs/images/m0-stacking.png)

> 在 GNOME 里 nested 跑时 Super 会被宿主占用，用 `MOJIA_MOD_KEY=ctrl`。
> 详见 [docs/06-m0-notes.md](docs/06-m0-notes.md)。

下一步：M1（dmabuf、动画、吸附、工作区、焦点栈）。

## 环境要求（构建）

Ubuntu 24.04 已验证具备：GTK4 4.14、libadwaita、wayland-server、libinput、libdrm、gbm、EGL/GLESv2、libseat、gtk4-layer-shell。
> 注意：本机当前无外网，落地代码时需要 `cargo vendor` 预置依赖。

## 许可证

计划：二进制（合成器 / 会话 / greeter）GPL-3.0-or-later，公共库 crate 双许可 MIT/Apache-2.0。
