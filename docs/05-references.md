# 05 · 参考实现（Smithay 生态）

> 记录来源可靠性：★=高（确信存在且内容如描述），☆=需在联网环境核对细节。当前开发环境无外网，落地前请以 `smithay` 仓库 README 的 "Projects using Smithay" 列表 + 各项目 Cargo.toml 里的 smithay 版本为准。

## 1. 总览

| 项目 | 定位 | 规模 | 对我们的价值 | 置信 |
|---|---|---|---|---|
| `smithay/smithay` → `smallvil/` | 官方最小合成器 | ~400 行 | **M0 的直接起点** | ★ |
| `smithay/smithay` → `anvil/` | 官方参考合成器 | 中 | 后端组织、绘制、layer-shell 实战、调试 HUD | ★ |
| `smithay/smithay` → `examples/` | 单点示例 | 小 | 截图、指针约束、多输出、自定义协议 | ★ |
| `pop-os/cosmic-comp` | 生产级合成器（System76） | 大 | **进程模型 / 装饰渲染 / 多 GPU / 协议矩阵** | ★ |
| `YaLTeR/niri` | 生产级滚动平铺合成器 | 中大 | **动画与帧时钟 / 布局树 / IPC / 配置热重载** | ★ |
| `cosmic-protocols` | 协议服务端实现库 | 小 | 直接依赖：workspace、foreign-toplevel-list、image-copy-capture | ★ |
| `Smithay/smithay-egui` | 把 egui 渲染进 smithay 场景 | 小 | "进程内 UI"的唯一现成模板 | ★ |
| `EmbarkStudios/cardboard` | kiosk 极简合成器 | 极小 | winit 嵌套 + 单应用全屏的最小结构 | ★ |
| `Strata` / `MagmaWM` / `Pinnacle` / `Catacomb` / `Sudbury` | 其他 Smithay 合成器 | 小–中 | 各自解决过一类问题（模块化/移动端/ChromeOS），按需翻 | ★ |
| COSMIC 全家桶（session/greeter/portal/settingsd） | 完整 Rust DE | 大 | M4 会话层的现成骨架 | ★ |
| `wayland-book` / `wayland.app` | 协议资料 | — | 协议语义权威解释 | ★ |

## 2. 逐个说明：读什么、抄什么、别抄什么

### 2.1 `smallvil`（M0 蓝本）

路径：`smallvil/src/main.rs`、`smallvil/src/shell/mod.rs`、`smallvil/src/input_handler.rs`

- **抄**：`State` 的字段组织、一长串 `delegate_*!` 宏的完整清单、`Space<Window>` 的用法、指针焦点循环、`wl_output` 的创建时机。
- **别抄**：几何处理是"一次性一切"（无动画、无吸附、无工作区），这部分我们用自己的 `mojia-wm` 替换。

### 2.2 `anvil`（后端与绘制的参考）

- `anvil/src/winit.rs` `anvil/src/udev.rs` `anvil/src/x11.rs` —— **同一个 `State` 被三种后端驱动**的组织方式，正是我们 `backend/` 门面要的形状。
- `anvil/src/drawing.rs` —— 光标绘制、`CursorMode`、FPS/帧计时。
- `anvil/src/shell/mod.rs` —— layer-shell（`LayerMap` / `LayerSurface`）与普通窗口共存，以及"哪个 layer 先渲染"的顺序。
- `anvil/src/output.rs` —— 多输出 + 不同 scale 的处理。

### 2.3 `cosmic-comp`（生产级架构 + 进程模型）

- `src/wayland/handlers/*` —— 每个协议一个 handler 文件，模块划分可以直接照搬（这也解释了"哪些协议必须在合成器里"）。
- `src/shell/` —— workspace / window / focus 的组织；`src/backend/` —— kms / winit / x11。
- `src/render/` —— 自定义 `RenderElement`（装饰、圆角、阴影渐变），是"GNOME 风格装饰"最接近的现成代码。
- `COSMIC` 的整体进程划分（comp + panel + launcher + notifications + osd + session + greeter + portal）**就是我们要做的东西的 Rust 版**。
- 注意：它维护 fork `system76/smithay`，**该 fork 与上游的 diff 就是"上游当前还缺哪些协议/能力"的清单**——比读文档快得多。

### 2.4 `niri`（动画 / 布局 / IPC）

- `src/animation/` —— spring 动画 + 帧调度，我们的 `FrameClock` 设计应直接对标这里（避免自己发明一套会抖的插值器）。
- `src/layout/` —— 滚动平铺的布局树，`Tiling(Scroller)` 变体的参考。
- `niri-ipc/` + `niri msg` —— JSON over unix socket 的 CLI/IPC 设计，对标 `mojiactl`。
- `src/handlers/layer_shell.rs` —— layer-shell 的 exclusive zone、键盘交互性、Shell 弹层与窗口焦点的冲突处理（正是我们 R2 风险点的答案）。
- 配置：KDL + 热重载 + 校验错误提示，值得抄交互。

### 2.5 `smithay-egui`

演示完整链路：**外部渲染器的输出 → 离屏纹理 → 作为合成器场景元素合成**。如果将来要评估"GTK 进程内渲染"（DR-2 的替代方案），这就是唯一现成的技术模板；也说明"进程内给合成器画 UI"并不需要把整个 GTK 搬进合成器。

### 2.6 `cardboard`

极简 kiosk 合成器（Embark Studios）。价值：几十行看到 winit 嵌套 + 单 surface 全屏 + 输入直通的最小闭环。适合在 M0 前花 30 分钟建立心智模型。

### 2.7 其他 Smithay 合成器

Smithay README 的 "Other compositors that use Smithay" 列表（按 0.7.0 时的内容）：
Cosmic、Catacomb（移动端）、MagmaWM、Niri、Strata、Pinnacle（AwesomeWM 风格）、
Sudbury（ChromeOS）、wprs（Wayland 版 xpra）。

- `Pinnacle`：Rust 写策略、Lua 可配置，看"布局决策与配置分离"的做法。
- `Strata`：模块化架构，看 crate 切分。
- `Catacomb`：移动端手势/单窗口模型。
- 注意：没有找到以 GTK4 作为合成器内 UI 工具包的成熟项目（`smithay-egui` 是最接近的实验），
  这印证了本项目的选择：**Shell UI 走独立进程 + layer-shell，而不是进程内渲染 GTK**。

### 2.8 COSMIC 全家桶（M4 会话层）

| 我们的组件 | 对应参考 |
|---|---|
| `mojia-session` | `cosmic-session`（systemd user target、组件崩溃重启、环境变量、XWayland 启动） |
| `mojia-greeter` | `cosmic-greeter`（greetd 协议客户端 + GTK4 界面）；另见 `tuigreet` / `agreety`（TUI，调协议时先拿它当对照组）。设计见 [23-greeter-plan.md](23-greeter-plan.md) |
| `mojia-portal` | `xdg-desktop-portal-cosmic`（Appearance/Screenshot/ScreenCast 的 Rust 实现） |
| `mojia-settingsd` | `cosmic-settings-daemon` |
| `mojia-shell` 的通知/OSD | `cosmic-notifications` / `cosmic-osd`（注意：**它们是独立进程**，反向印证 DR-2） |

## 3. 按里程碑的阅读顺序

| 阶段 | 读 |
|---|---|
| M0 | `smallvil` 全量 → `anvil/src/winit.rs` + `drawing.rs` → `cardboard` |
| M1 | `cosmic-comp` 的 `shell/` 与 `render/` → `niri/src/animation/` |
| M2 | `anvil/src/shell/mod.rs`（layer-shell）→ `niri/src/handlers/layer_shell.rs` → `cosmic-protocols` 的 foreign-toplevel |
| M3 | `niri/src/animation/` + `cosmic-comp` 的 workspace 渲染 |
| M4 | COSMIC 的 session / greeter / portal 三件套 |
| M5 | `niri/src/layout/`（Scroller）、`cosmic-comp` 的 layout 抽象 |
| 全程 | `smithay/CHANGELOG.md`（0.x 破坏性变更的唯一真相源）、`smithay/examples/` |

## 4. 可直接复用的 crate（省工期）

| crate | 用途 |
|---|---|
| `smithay` | 合成器核心（含 layer-shell、session-lock、fractional-scale、xwayland、text-input） |
| `cosmic-protocols` | workspace / foreign-toplevel-list / image-copy-capture / toplevel-info 等服务端实现 |
| `smithay-client-toolkit` | 写测试客户端与 `mojiactl` |
| `wayland-protocols`(`-wlr`) + `wayland-scanner` | 剩余自研协议 |
| `calloop` + `calloop-wayland-source` | 事件循环 |
| `smithay-egui`（可选） | 评估进程内 UI |

## 5. 协议资料

- <https://wayland-book.com> —— 协议设计原理（C 示例，但概念通用，Smithay 的抽象正是它的 Rust 化）。
- <https://wayland.app/protocols/> —— 协议查询与各合成器支持矩阵，选协议前先查它。
- `wayland-protocols/protocols/*.xml`、`wlr-protocols/unstable/*.xml` —— 实现时的唯一权威。
