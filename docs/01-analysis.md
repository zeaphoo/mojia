# 01 · 现状分析与路线选择

## 1. 我们要复制的是「哪一部分」

GNOME 不是一个程序，而是几十个组件的组合。必须先把它们分层，才能判断哪些要重写、哪些可以直接复用（生态组件复用越多，落地越快）。

```
┌─────────────────────────────────────────────────────────────┐
│ 应用层        GTK4 / libadwaita 应用（可直接复用，零改动）      │
├─────────────────────────────────────────────────────────────┤
│ Shell 层      顶栏、Overview、应用网格、Quick Settings、        │
│               通知、OSD、锁屏、壁纸、搜索                      │
├─────────────────────────────────────────────────────────────┤
│ 会话层        session manager、settings daemon、portal、       │
│               greeter、logind 集成、XWayland、输入法           │
├─────────────────────────────────────────────────────────────┤
│ 合成器层      Wayland compositor：输入、窗口、工作区、渲染、     │
│               动画、协议实现                                   │
├─────────────────────────────────────────────────────────────┤
│ 系统层        DRM/KMS、libinput、systemd、包管理、发行版镜像     │
└─────────────────────────────────────────────────────────────┘
```

| GNOME 组件 | 职责 | 我们的策略 |
|---|---|---|
| Mutter | 合成器 + 窗口管理 + 输入 + 渲染 + 动画 | **重写**（`mojia-comp`，基于 Smithay） |
| GNOME Shell (JS) | Shell UI，跑在 Mutter 进程内 | **重写**（`mojia-shell`，GTK4，进程外 + 私有协议） |
| gnome-session | 会话生命周期、启动顺序、重启崩溃组件 | 重写（`mojia-session`） |
| gnome-settings-daemon | 主题/字体/缩放/夜间模式/快捷键注册 | 重写（`mojia-settingsd`） |
| GDM / gnome-shell 锁屏 | 登录、会话锁 | 重写（`mojia-greeter` / 锁屏） |
| xdg-desktop-portal-gnome | 截图、屏幕共享、外观设置 | 重写（`mojia-portal`） |
| gnome-control-center | 设置面板 | 派生/复用思路（GTK4 + adw，最后做） |
| GTK4 / libadwaita / dconf / systemd / logind / pipewire | 基础设施 | **原样复用** |
| fcitx5 / IBus | 输入法 | **原样复用**（不自研） |

## 2. 关键技术路线对比

### 路线 A：自研 Wayland 合成器（Smithay）+ 进程外 GTK4 Shell ✅ 采纳

- Rust 生态最成熟：Smithay 已被 COSMIC / niri / anvil 等验证；`calloop` 事件循环与 `wayland-server` 原生 Rust 实现。
- 完全掌控输入、动画、窗口几何 → Overview 这种"窗口纹理参与场景渲染"的 UI 才可能实现。
- 全部代码可控，与 GTK4 生态同源（都是 C/GObject 生态的 Rust 绑定）。

代价：合成器是长期基建，前期无法"看起来像桌面"。

### 路线 B：寄生 / fork Mutter（Cinnamon、Budgie 模式）❌

- 现代 Mutter **已移除稳定的插件 ABI**，gnome-shell 与 Mutter 靠私有头文件紧耦合，外部 Shell 无法像 Cinnamon 时代那样"插进去"。
- fork Mutter 意味着维护 20 万行 C + Clutter，Rust 只能写外围 → 与"用 Rust 写桌面"的目标背离。

### 路线 C：wlroots（C）+ Rust 绑定 ❌

- 合成器逻辑要跨越 C FFI 边界，Rust 的类型安全与生态优势被削弱。
- wlroots 的渲染/场景抽象与 GTK4 无关，仍需自研所有策略层，收益为负。

### 路线 D：只做桌面外壳，跑在现有合成器上（sway / niri / Hyprland）⚠️ 仅作过渡

- 门槛极低，用 layer-shell + foreign-toplevel 就能做出面板和 dock。
- 但 Overview、动画、workspace 缩放、窗口缩略图全部依赖宿主合成器能力，**做不出 GNOME 体验**，也无法成为"完整系统"。
- 唯一价值：M1 阶段可以先用它验证 GTK4 Shell 的视觉/交互原型。

### 评分

| 维度 | A 自研 | B fork Mutter | C wlroots | D 外壳 |
|---|---|---|---|---|
| GNOME 体验保真度 | 高 | 高 | 高 | 低 |
| Rust 契合度 | 高 | 低 | 中 | 高 |
| 工程量 | 大 | 极大 | 大 | 极小 |
| 长期可维护性 | 高 | 低 | 中 | 中 |
| 成为发行版的基础 | 有 | 有 | 有 | 无 |

**结论：A。** 用 Smithay 自研合成器，用 GTK4 在进程外实现 Shell，通过私有协议把两者绑成一个整体。

## 3. 关键决策记录

| ID | 决策 | 理由 | 代价 / 缓解 |
|---|---|---|---|
| DR-1 | 合成器核心用 Smithay 自研 | Rust 生态、完全掌控渲染与输入 | Smithay 仍是 0.x，API 会变 → 后端 API 全部封装在 `backend/` 门面后，pin 版本 + vendor |
| DR-2 | Shell UI 是**独立进程**的 GTK4 应用 | 避开"把 GTK 渲染进合成器场景"的灰色 API；开发调试独立、崩溃不带走整个桌面 | Overview 动画需与合成器同步 → 合成器下发权威 `overview_progress`，Shell 不做自主计时。例外：**锁屏与 OSD 留在合成器内**（安全 + 延迟），参考 cosmic-comp 的 iced/进程外混合模式 |
| DR-3 | 默认 Stacking，Tiling 是**可插拔布局引擎** | 与 GNOME 一致；Tiling 用户可切换，不与 Hyprland 抢定位 | 需要一套策略抽象（见 03） |
| DR-4 | 兼容 `org.gnome.desktop.*` gsettings 作为外观/字体/动画的事实标准 | 所有 GTK/adw 应用自动跟随主题、字体、缩放、深色模式，**零生态成本** | 需实现 `org.freedesktop.portal.Settings` + 只读 schema 视图 |
| DR-5 | 输入法外置（fcitx5 / IBus），只实现 `text-input-v3` + `input-method-v2` 服务端 | 输入法是最容易失败的自研领域 | 依赖外部守护进程存在 |
| DR-6 | 私有控制协议走 Wayland，不用 D-Bus | Overview 进度、命中区域等是**按帧/按事件**的数据，D-Bus 会引入延迟与缓冲问题 | 需要自己写协议 XML 与服务端实现 |
| DR-7 | Workspace 与布局策略都以 **output 为单位**（全局工作区为后续可选） | 多显示器 + 混合布局（一个屏 tiling、一个屏 stacking）语义才清晰 | 与 GNOME 的全局工作区行为差异，作为可配置项后补 |
| DR-8 | 先 nested（X11/Wayland 里的窗口）后 DRM | 迭代速度决定项目生死；nested 下 90% 逻辑可验证 | DRM 阶段才暴露 vsync / 多 GPU / logind 问题 |
| DR-9 | X11 窗口的装饰由我们的 XWM 提供（SSD），Wayland 窗口默认 CSD | Mutter 同样如此；老应用不能裸着 | 需要在合成器里画 titlebar（字体 + 布局）→ 延后到 M4 |
| DR-11 | Shell 组件**不依赖** `gtk4-layer-shell`，改成"带 token 的标题 + 合成器排版" | 上游 C 库是靠劫持 libwayland、假装自己是 xdg_wm_base 才把 GTK 骗成 layer surface 的（`xdg-surface-server.c`），无法在 Rust 里干净复刻；我们自己实现同等功能反而更简单 | 失去 layer-shell 客户端的标准兼容性（第三方面板/壁纸不能直接跑，但服务端仍在）。token 防止冒充，见 `components.rs` |
| DR-10 | 扩展机制**不在 v1 范围** | GNOME 靠 JS 扩展，Rust 侧需要新的 ABI/沙箱设计，过早决定会锁死架构 | 预留事件总线 + WASM 评估（M7 之后） |

## 4. 非目标（明确不做的事）

- 不做 tiling-first 桌面（不是 niri / Hyprland 的替代品）。
- 不复刻 GNOME 的 JS 扩展 API（不做 GJS 兼容层）。
- 不自研输入法、音视频栈、蓝牙栈（用 PipeWire / BlueZ / fcitx5）。
- 不在 v1 支持 X11 会话（仅 Wayland 会话 + XWayland 兼容层），与 GNOME 49 的方向一致。
- 不追求"配置文件驱动的极简 WM"（那是 sway 的领域）。

## 5. 开放问题（需要后续实测决定）

1. Smithay 的分数缩放与多 GPU（`gbm` per-GPU）在目标版本上的完成度。
2. GTK4 的 `GtkWindow` 离屏/嵌套渲染是否可作为 Overview 内容的内嵌方案（若能，可减少一次进程边界）。
3. 单显示器下是否值得实现全局工作区以完全对齐 GNOME（影响 DR-7）。
4. 发行版基座：Fedora（GTK/GNOME 最新、CI 友好）vs Arch（滚动、打包简单）vs bootc 镜像。
