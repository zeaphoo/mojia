# 02 · 总体架构

## 1. 进程模型

```
                         ┌──────────────────────────┐
                         │   systemd --user         │
                         │   (target: mojia-session)│
                         └────────────┬─────────────┘
                                      │ 启动顺序 / 崩溃重启
        ┌──────────────┬──────────────┼───────────────┬──────────────┐
        ▼              ▼              ▼               ▼              ▼
┌───────────────┐ ┌───────────┐ ┌───────────┐ ┌──────────────┐ ┌──────────┐
│ mojia-comp    │ │mojia-shell│ │mojia-     │ │mojia-portal  │ │XWayland  │
│ (合成器)      │ │ (GTK4 UI) │ │settingsd  │ │(portal 后端) │ │(按需)    │
└───────┬───────┘ └─────┬─────┘ └───────────┘ └──────────────┘ └────┬─────┘
        │  Wayland 私有协议 mojia-shell-v1   ▲ D-Bus              │
        └───────────◄───────────────────────┘                     │
        │  wl_surface / layer-shell（Shell 的窗口就是普通 Wayland 表面）│
        └───────────◄─────────────────────────────────────────────┘
        │
        ▼ DRM/KMS · libinput · libseat · EGL/GLES
```

要点：

- **合成器与 Shell 是两个进程**，但 Shell 是合成器的"特权客户端"：由合成器启动、使用 0600 权限的私有 socket、获得 `mojia-shell-v1` 全局。
- Shell 的所有窗口（顶栏、Overview 背景层、OSD、通知弹层）都是普通 `wl_surface`，用 `zwlr_layer_shell_v1` 定位。**没有"进程内 UI"**，因此不存在 GTK 与合成器的线程模型冲突。
- 系统级、低频通信走 D-Bus（电源、设置、通知历史、app 启动）；**逐帧数据只走 Wayland**。

## 2. crate 划分与依赖方向

```
                      mojia-geom        (纯逻辑，无 IO，可单元测试)
                           ▲
        ┌──────────────────┼──────────────────┐
        │                  │                  │
  mojia-wm            mojia-config       mojia-ipc
  (布局/焦点/工作区)    (设置模型)        (D-Bus + 协议胶水)
        ▲
  mojia-comp ──────────► 后端/渲染/输入/protocols  (对 core 的 facade)
        ▲
  mojia-comp 二进制（main.rs 只做装配）

  mojia-shell (GTK4+adw) ──► mojia-ipc / mojia-config
  mojia-settingsd, mojia-session, mojia-greeter, mojia-portal, mojia-ctl
```

| crate | 内容 | 依赖 |
|---|---|---|
| `mojia-geom` | 几何、`Output`/`Workspace`/`Toplevel` 模型、事件枚举、状态机 | 无（`smithay::utils` 的 `Rect`/`Point` 可复制或直接用） |
| `mojia-wm` | 布局引擎、焦点栈、吸附、工作区策略、快捷键动作 | core |
| `mojia-config` | 设置 schema、gsettings 桥、热重载 | core, zbus/glib |
| `mojia-ipc` | `org.mojia.*` D-Bus 接口（zbus 生成）、`mojia-shell-v1` 客户端/服务端桩 | core, zbus, wayland-* |
| `mojia-comp` | Smithay 后端、协议实现、渲染、输入分发、Shell 特权通道 | 全部 |
| `mojia-shell` | GTK4 UI：panel / overview / app grid / quick settings / notifications / OSD / lock | ipc, config |
| `mojia-settings(-core)` | 设置中心（原计划叫 `mojia-control-center`）：`-core` 是键目录/校验/搜索（无 GTK），`mojia-settings` 是 GTK4 UI | core |

> **更新（docs/22）**：`mojia-config` 不再单独成 crate，schema 常量/默认值/校验并入
> `mojia-settings-core`；设置面板定名 `mojia-settings`（用户可见「设置」）。
> 合成器**不链接 glib、不读 dconf**，设置一律经 Shell 翻译成 ctl-socket 请求。

**硬规则**：`mojia-geom` / `mojia-wm` 里不出现 `wayland_server`、不出现 `std::process`、不出现文件 IO。这样窗口管理逻辑可以用纯单元测试 + 属性测试覆盖，这是这个项目最重要的可维护性保障。

## 3. 合成器内部结构

```
                    ┌──────────────── mojia-comp ────────────────┐
 libinput ─────────►│ input/    Seat → 分发(快捷键/grab/shell/客户端)│
                   │                                              │
 wayland clients ─►│ protocols/  xdg-shell, layer-shell, dmabuf…   │──► wl_surface
                   │        │                                     │
                   │        ▼                                     │
                   │ wm facade ──► mojia-wm（纯策略）──► 几何指令   │
                   │        │                                     │
                   │        ▼                                     │
                   │ scene/   窗口元素、阴影、圆角、壁纸             │
                   │        │                                     │
                   │        ▼                                     │
                   │ render/  GLES + damage tracking + 帧调度      │──► DRM / winit
                   └──────────────────────────────────────────────┘
```

数据流（一次输入到上屏）：

```
指针事件 → Seat → 命中测试(焦点/grab) → WM 动作 → 几何变更 → damage 标记
        → 帧回调 → 场景重绘(仅更新脏区域) → DRM commit → vblank
```

## 4. 核心数据模型（示意，非最终 API）

```rust
// mojia-geom
pub struct World {
    pub outputs: Vec<Output>,          // 物理/虚拟输出，含 scale、transform、当前工作区
    pub workspaces: Vec<Workspace>,    // 属于某个 output（DR-7）
    pub toplevels: HashMap<ToplevelId, Toplevel>,
    pub seats: Vec<Seat>,
}

pub struct Toplevel {
    pub id: ToplevelId,
    pub app_id: String,
    pub title: String,
    pub state: ToplevelState,          // 见 03 状态机
    pub geometry: Rect,                // 窗口内容区（不含装饰）
    pub constraints: Constraints,      // min/max size、gravity、fixed-size
    pub workspace: WorkspaceId,
    pub z: ZOrder,
    pub transient_for: Option<ToplevelId>,  // 模态对话框
}

pub enum InputEvent { /* 归一化后的指针/键盘/触摸事件，不含 libinput 类型 */ }
pub enum WmCommand { Focus(ToplevelId), Move { id: ToplevelId, delta: Vec2 }, Snap(SnapZone), /* ... */ }
```

`World` 是唯一真相。任何协议请求先被翻译成 `WmCommand`，由 `mojia-wm` 计算后写回 `World`，再产生 "副作用清单"（要发给客户端的新尺寸、要重绘的区域、要发给 Shell 的事件）。**单向数据流，无回调地狱。**

## 5. Wayland 协议清单

| 阶段 | 协议 | 用途 | 来源 |
|---|---|---|---|
| M0 | `wl_compositor` `wl_subcompositor` `wl_shm` `xdg-shell` `wl_seat` `wl_output` `wl_data_device_manager` | 基础 | Smithay |
| M0 | `linux-dmabuf-v1` `drm-lease`? | 零拷贝 | Smithay |
| M1 | `wp_viewporter` `wp_presentation_time` `wp_fractional_scale` `xdg-decoration` `xdg-activation` `xdg-output` | 缩放/装饰/激活 | Smithay |
| M1 | `pointer-constraints` `relative-pointer` `pointer-warp` `idle-inhibit` | 游戏/远程桌面 | Smithay |
| M2 | `zwlr_layer_shell_v1` | **Shell 定位（顶栏 / OSD / 壁纸层）** | Smithay 自带（`wayland::shell::wlr_layer`） |
| M2 | `zwlr_foreign_toplevel_management_v1` / `ext-foreign-toplevel-list-v1` | 面板、dock、屏幕共享 | ⚠️ 上游无 → `cosmic-protocols` 或自研 |
| M2 | **`mojia_shell_v1`** | Shell ⇄ 合成器控制面（私有） | 自研 |
| M3 | `ext-workspace-v1`、`ext-image-copy-capture-v1`（+ legacy `wlr-screencopy`） | 工作区协议、截图 | `cosmic-protocols` + 自研（`wlr-screencopy` 仅兼容） |
| M4 | `ext-session-lock-v1` `wp-idle-notify` `wp-output-management` `gamma-control` | 锁屏/省电/调色 | Smithay + 自研 |
| M4 | `text-input-v3` `input-method-v2` | 输入法 | Smithay |
| M4 | `xwayland-shell-v1` | X11 兼容 | Smithay |
| M5 | `wp-tablet-v2` `wp-content-type` `ext-data-control` | 手绘板/剪贴板管理 | 自研 |

> Smithay 未内建的协议（**foreign-toplevel、ext-image-copy-capture / wlr-screencopy、wlr-output-management、gamma-control、wlr-screencopy** 等）需要在 `protocols/` 里用 `wayland-scanner` 生成 + 实现，或直接依赖 `cosmic-protocols`。这是明确的额外工作量，必须排进里程碑，不能"假装有"。
>
> 参考实现清单见 [05-references.md](05-references.md)。

## 6. Shell ⇄ 合成器私有协议 `mojia_shell_v1`

设计原则：**合成器拥有权威时间轴与几何；Shell 只上报意图、渲染自己的像素。**

```xml
<protocol name="mojia_shell_v1">
  <interface name="mojia_shell_v1" version="1">
    <!-- Shell → 合成器：意图 -->
    <request name="set_overview">      <arg name="enabled" type="uint"/></request>
    <request name="set_overview_hit_region"><arg name="x" type="int"/><arg name="y" type="int"/>
                                            <arg name="w" type="int"/><arg name="h" type="int"/></request>
    <request name="activate_app">      <arg name="app_id" type="string"/></request>
    <request name="switch_workspace">  <arg name="output" type="object" interface="wl_output"/>
                                       <arg name="index" type="int"/></request>
    <request name="move_focused_to_workspace"><arg name="index" type="int"/></request>
    <request name="set_pointer_grab_owner"><arg name="owner" type="uint"/></request>
    <request name="begin_window_drag"><arg name="toplevel" type="uint"/></request>

    <!-- 合成器 → Shell：状态与权威时间轴 -->
    <event name="overview_progress">   <arg name="progress" type="fixed"/></event>
    <event name="overview_geometry"><!-- 每个工作区缩略图矩形、缩放比 --></event>
    <event name="workspace_state"><!-- count / active / 每 output 的活动工作区 --></event>
    <event name="focus_changed">       <arg name="app_id" type="string"/><arg name="title" type="string"/></event>
    <event name="toplevel_list_changed"/><!-- 供 dock/alt-tab 缩略图请求 -->
  </interface>
</protocol>
```

关键点：`overview_progress` 由**合成器**用统一的帧时钟推进（0.0 → 1.0），Shell 收到后只做 `progress → 透明度/位移` 的映射。这样窗口缩放与 Shell 背景、搜索框动画**天然同步**，不会出现两套动画曲线打架（这是进程外 Shell 最容易翻车的地方）。

Overview 的分工：

| 内容 | 归属 |
|---|---|
| 窗口缩略图、工作区缩放与位移 | 合成器（直接变换窗口纹理，无额外拷贝） |
| 壁纸模糊、暗化遮罩 | Shell（layer-shell background，或合成器做更高效） |
| 搜索框、应用网格、工作区指示点、拖拽高亮 | Shell（GTK4） |
| 拖拽窗口到另一个工作区 | 合成器接管 grab，Shell 上报落点矩形 |

**例外：锁屏与 OSD 建议留在合成器内渲染。** 参考 cosmic-comp 的混合模式（合成器内用 iced 画锁屏/OSD，panel/launcher 是独立进程）：锁屏必须保证"Shell 崩溃时锁屏依然有效"且不可被伪造，所以锁屏表面应由合成器自己生成；音量/亮度 OSD 则需要在 ~150ms 内响应按键，走进程边界不划算。这两处可以后续再引入一个极小的内建渲染路径（或把 `mojia-lock` 做成合成器启动的子进程 + 崩溃即锁屏的看门狗）。

## 7. D-Bus 接口

| 接口 | 提供者 | 说明 |
|---|---|---|
| `org.freedesktop.Notifications` | `mojia-shell` | 通知守护；历史存 `mojia-settingsd` |
| `org.freedesktop.portal.Settings` | `mojia-portal` | 外观/深色模式/强调色，GTK/adw 依赖（DR-4） |
| `org.freedesktop.impl.portal.*` | `mojia-portal` | Screenshot / ScreenCast / Lockdown / Appearance |
| `org.mojia.Shell` | `mojia-shell` | 打开 Overview、弹通知、锁屏、显示 OSD |
| `org.mojia.Wm` | `mojia-comp` | `ListWindows`、`SwitchWorkspace`、`SetLayout`（给 `mojiactl`） |
| `org.mojia.Session` | `mojia-session` | 注销/关机/重启（经 logind）、会话锁状态 |
| `org.mojia.SettingsDaemon` | `mojia-settingsd` | 快捷键注册、主题/字体应用 |

## 8. 渲染与帧调度

- `smithay` 的 GLES 渲染器 + damage tracking：只重绘脏矩形，Idle 时 0% CPU。
- **帧调度器**：只有一个 vblank 驱动的 `FrameClock`。动画（spring / cubic-bezier）注册后只在有时长时唤醒帧回调；无动画无帧。120Hz 屏幕上动画跟屏幕刷新率走。
- 圆角 / 阴影：**按需**离屏渲染（需要 alpha 混合时才开 FBO），无装饰的小窗口走直通路径，避免每窗口一次 offscreen 开销。
- 色彩/缩放：per-output integer scale + `wp_fractional_scale`；HDR/色彩管理留接口（M7+）。
- 性能预算（验收指标）：空桌面 CPU ≈ 0%，输入到上屏 ≤ 1 帧，60Hz 下 Shell 动画 frame time p99 < 8ms，常驻内存 comp+shell < 200MB。

## 9. 输入、快捷键、grab

- `libinput` → `Seat`：指针/键盘/触摸/手势。
- **分发优先级**：合成器内部 grab（拖动、resize、Overview、锁屏）> Shell（layer-shell surface 命中）> 客户端。
- 快捷键：统一 registry（`<Super>Return → spawn:foot`、`<Super>Tab → wm:switch-window`），由 `mojia-settingsd` 从 gsettings 读取并热重载；动作分三类：`wm:`（合成器内建）、`spawn:`、`dbus:`。
- 手势：三指上滑 = Overview（`libinput` gesture 事件），四指左右 = 切换工作区；与触摸板驱动解耦。

## 10. 配置与设置（DR-4 的落地方式）

> **更新（docs/22 §4.1）**：改成「两层真源」——桌面级/跨进程的值在 dconf，
> 应用私有偏好仍在该应用的 `~/.config/mojia/<app>/config.toml`（可 diff、可单测）。
> 设置中心是层 1 的写端 UI；层 2 v1 只读 + 提供入口。

**会话级区域设置**（docs/22 §24）：`org.mojia.session` 的 `language` / `timezone`
由 `mojia-session` 在启动时读成 `LANG` / `TZ`（`session/src/region_env.rs`，
走 `gsettings` 子进程，会话启动器至今不链 glib）。语言/时区必须在**进程环境**里，
所以只能在这里落地；系统级的 `localectl` / `timedatectl` 我们只读不写。

**工作区模式**（docs/22 §22）：`org.gnome.mutter dynamic-workspaces` +
`org.gnome.desktop.wm.preferences num-workspaces` → Shell `workspaces.rs` →
`Request::SetWorkspaces { dynamic, count }` → `mojia-wm::Workspaces::set_fixed`。
固定模式下 `normalize` 不再改数量、`ensure` 不扩容（否则窗口会被搬到不存在的工作区）。

```
真源：dconf（层 1：桌面级 / 跨进程）
  org.gnome.desktop.interface   ← 兼容视图：gtk-theme / icon-theme / font-name /
                                   text-scaling-factor / color-scheme / accent-color
  org.gnome.desktop.wm.keybindings, org.gnome.mutter.*  ← 部分只读映射
  org.mojia.*                   ← 自有：布局策略、动画曲线、面板布局、Shell 选项

读取方：mojia-config（glib 绑定，监听变更，广播 → comp / shell / settingsd）
```

好处：在有 `org.gnome.*` schema 的系统上，现有 GTK 应用、`dconf-editor`、主题切换工具全部直接可用；我们只需要"写"这些键 + 通过 portal 暴露。

## 11. 安全与特权

- 私有 socket 权限 `0600`，仅启动 Shell 时注入 `MOJIA_SHELL_TOKEN`，`mojia_shell_v1` 绑定校验 token（防止任意程序冒充 Shell 抢占 Overview / 输入）。
- Shell 不作为 root 运行；DRM master / logind seat 由合成器经 logind 获取。
- Flatpak 应用只能通过 portal（截图、屏幕共享、文件选择器都必须 portal 化，否则沙箱应用不可用）。
- 锁屏期间：合成器拒绝所有非 lock surface 的输入与新 surface 映射（`ext-session-lock-v1` 保证）。

## 12. 工程结构与工具链

```
mojia/
├── Cargo.toml                 # workspace
├── crates/                    # 见 §2
├── protocols/                 # *.xml（自研协议）
├── data/
│   ├── schemas/               # org.mojia.* gschema
│   ├── systemd/user/          # mojia-session.target 等
│   ├── dbus-1/                # 总线策略
│   └── applications/          # mojia-comp.desktop（wayland-session）
├── docs/
└── image/                     # mkosi 配置（M7）
```

主要依赖（版本在 M0 时 pin 并 vendor）：

| 领域 | crate |
|---|---|
| 合成器 | `smithay`（features: `backend_winit`,`backend_udev`,`backend_drm`,`backend_libinput`,`backend_session_libseat`,`renderer_gl`,`renderer_pixman`,`xwayland`,`desktop`） |
| 事件循环 | `calloop`, `calloop-wayland-source` |
| 协议 | `wayland-server`, `wayland-backend`, `wayland-protocols`, `wayland-protocols-wlr`, `wayland-scanner` |
| UI | `gtk4`, `libadwaita`, `gtk4-layer-shell` |
| 系统 | `zbus`/`ashpd`, `rustix`, `nix`(仅必要处), `serde`, `toml`, `glib` |
| 杂项 | `tracing`, `thiserror`, `fuzzy-matcher`(Overview 搜索), `image`, `notify` |
| 测试 | `insta`(快照), `proptest`(几何), `serial_test` |

### 12.1 依赖版本策略（floor-first）

项目目标是**通用 Linux 桌面**，所以版本声明取“通用最低”，**不**取“本机装得上的最新”：
本机只需要能编能跑，发行版上的可达性才是验收面。

三条规则：

1. **Cargo 的 `vX_Y` feature = 代码真正用到的最高 API 引入版本**，不是本机库版本。
   gtk-rs 的 `v4_12`/`v5_12` 是“开了哪些 API”，不是一个可以随便写高的上限；
   它实际就是**运行时最低版本要求**（调用了 4.12 的符号，4.10 的系统上跑不了）。
2. **这个声明必须由编译验证**，不能靠记忆：把 feature 降到候选值再 `cargo check`，
   编译不过就说明有价值更高的 API（错误信息里直接给出符号名）。升级声明时要写一句
   “为什么是这级”。
3. 如果结论覆盖不到想支持的发行版，就**改代码**（换旧 API / 去掉功能），
   而不是反过来把版本声明拉高。`eval` 结论用容器验，不用本机验。

当前实测（`cargo check --workspace --all-targets`，2026-12）：

| 依赖 | 声明 | 真的被什么卡住 |
|---|---|---|
| `gtk4` | **`v4_12`** | `GtkCssProvider::load_from_string`（6 处：shell / files / terminal ×2 / settings / viewer）、`GtkColumnView::scroll_to` + `GtkGridView::scroll_to` + `gtk::ListScrollFlags`（`mojia-files/src/tab.rs:380`）——全是 4.12 API。之前写的 `v4_14` 是虚高，实测降到 `v4_12` 全绿 |
| `vte4` | `v0_76` | VTE 的 GTK4 分支就是从 0.76 开始，**不可降** |
| `sourceview5` | **`v5_2`** ✅ 已实测 | 只用 5.0 级别的 `GtkSourceFileLoader/Saver`、`SearchContext`、`StyleSchemeManager`、`LanguageManager`；用 `v5_2` 编了一个小程序逐个点过这些 API，`cargo build` 绿（见 `docs/26` §4.2） |
| `gtk4-layer-shell` | 源码编译（`scripts/setup-deps.sh`） | 上游无发行版包，只能自带 |

由 `gtk4 v4_12` 推出来的**发行版矩阵**（结论，不是输入；表内版本落地前用容器核实）：

| 发行版 | GTK4 | 在矩阵里？ |
|---|---|---|
| Ubuntu 24.04 LTS / Debian 13 | 4.14 / 4.18 | ✅ |
| Fedora 39+ | 4.12+ | ✅ |
| Debian 12（支持到 2026-06） | 4.8 | ❌ 需换掉 4.10 的 `FileDialog`/`AlertDialog`/`ColorDialog`/`FontDialog` + 4.12 的 `load_from_string`/`scroll_to` |
| Ubuntu 22.04 LTS | 4.6 | ❌ 同上 + 更多 |

想支持 Debian 12 的话：`GtkFileDialog` → `GtkFileChooserNative`、`AlertDialog` → `GtkMessageDialog`、
`ColorDialog`/`FontDialog` → `ColorChooserDialog`/`FontChooserDialog`、
`load_from_string` → `load_from_data(&[u8])`、`scroll_to` → 自己算行高设 `vadjustment`。
这是一次单独的工作项（约 1–2 天），不混在别的功能里做。

验证命令（本机装什么版本无所谓，只要 `pkg-config gtk4` 能编）：

```sh
# 1) 声明是不是虚高：把 feature 降到候选值，能编就说明真码只用到那级
sed -i 's/v4_12/v4_10/' crates/*/Cargo.toml && cargo check --workspace --all-targets
# 2) 容器里验发行版（不改本机）
#    podman run --rm -v $PWD:/w -w /w debian:trixie sh -c 'apt-get update && \
#      apt-get install -y cargo libgtk-4-dev pkg-config && cargo check --workspace'
```

## 13. 测试与调试

| 手段 | 说明 |
|---|---|
| `mojia-geom`/`mojia-wm` 单元 + 属性测试 | 输入任意几何/尺寸序列，断言无重叠、无越界、尺寸合法 |
| Headless 后端 | `mojia-comp --headless --output 1920x1080`，用于 CI 与 golden 渲染测试（截图为 PNG 对比） |
| 协议集成测试 | 用 `wayland-client` 写"假客户端"，断言 configure 序列、焦点、吸附结果 |
| 场景录制/回放 | 记录输入事件流 + 时间戳，回放复现 bug（时序类问题唯一可复现的办法） |
| 调试开关 | `MOJIA_DEBUG=render:1,input:1,layout:1`；运行时 HUD（帧时间、damage 面积、surface 数） |
| `mojiactl` | `mojiactl windows` / `switch-workspace 2` / `set-layout tiling` / `screenshot` |
