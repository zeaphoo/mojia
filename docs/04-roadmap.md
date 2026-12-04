# 04 · 路线图、验收与风险

## 里程碑（每个都是可运行、可验证的垂直切片）

### M0 · 骨架（nested 合成器）✅ 已完成
- `mojia-comp --nested`：在现有 X11/Wayland 会话里开一个窗口，作为 Wayland 合成器。
- 协议：`wl_compositor` / `wl_shm` / `wl_seat` / `xdg-shell` / `linux-dmabuf` / `wl_output`。
- 输入：键盘、指针；光标渲染；焦点跟随。
- 窗口：层叠绘制（z-order）、基础拖动。

**验收**：在其中运行 `gtk4-demo` 与一个 Qt 应用，能聚焦、能输入、能拖动，无崩溃。

**实际结果**（详见 [06-m0-notes.md](06-m0-notes.md)）：GTK4 应用（文本编辑器/时钟/计算器/字体查看器）
均可运行并聚焦、拖动（CSD 标题栏与 `修饰键+拖动`）、缩放（CSD 边缘与 `修饰键+右键`）、
popup 菜单正确渲染、2x HiDPI、空闲 CPU = 0 tick。
未达成：`gtk4-demo` 未安装；GL 客户端（alacritty）因缺 dmabuf 无法建窗 → 并入 M1 首项。

### M1 · 可当日常 WM 用 ✅ 已完成
- CSD 边缘 resize、`xdg-decoration`、SSD fallback（X11 窗口先不做，M4）。
- 吸附（半屏/四分之一/最大化）、全屏、动态工作区、Alt+Tab/focus_rank。
- 多显示器 + per-output scale、damage tracking、帧调度器、动画框架。
- `mojia-wm` 单元测试 + 属性测试落地。

**验收**：连续 8 小时在里面写代码（编辑器 + 浏览器 + 终端），CPU 空闲 ≈0%，无窗口错位。
**这一阶段之后项目"能用"，是第一个心理关口。**

**实际结果**（详见 [07-m1-notes.md](07-m1-notes.md)）：dmabuf 已接（GL 客户端可用）、
半屏/四分之一/最大化吸附（含拖动预览与 restore 几何）、动态工作区、
MRU 焦点栈与焦点回收全部完成，`mojia-geom`/`mojia-wm` 拆分并配 24 个单测，
空闲 CPU 0 tick/5s、clippy 0 warning。
未做：窗口尺寸/工作区切换动画（需要自定义场景渲染，与 M3 Overview 一起做）、
键盘四分之一吸附（与 ctrl 作修饰键的 nested 场景冲突）、SSD、popup 键盘 grab。

### M2 · Shell 化 ✅ 骨架完成
- 接入 Smithay 自带的 `zwlr_layer_shell_v1`（`wayland::shell::wlr_layer`），并实现/接入 foreign-toplevel（优先用 `cosmic-protocols`，无则自研）。
- `mojia-shell`：顶栏（时钟 / 工作区指示 / app 菜单）、壁纸（layer-shell background）。
- `mojia_shell_v1` 协议 + token 鉴权；`org.mojia.Shell` D-Bus。
- 启动应用：解析 `.desktop`、app 索引、`xdg-activation`。
- `mojiactl` 可用。

**验收**：无终端的情况下完成"打开 Overview 以外的全部日常操作"（启动应用、切工作区、看时间）。
**关键风险**：进程外 Shell 的输入焦点与 grab 冲突（面板弹出菜单时不应把焦点给窗口）→ 用 layer-shell 的 `keyboard_interactivity` + 显式 grab 所有权协议解决。

**实际结果**（详见 [09-m2-notes.md](09-m2-notes.md)）：`zwlr_layer_shell_v1` + 工作区 + Shell 控制面
（unix socket JSON）+ 顶栏（工作区指示/日期时钟/窗口列表）+ Dock（运行应用、点击激活、右键关闭）全部跑通，
窗口吸附会避开面板与 Dock。
未达成：面板 popover（layer surface 上的 xdg_popup 定位/键盘 grab）、面板 items（托盘/输入法/Vitals/农历）、
Dock 的 pinned/拖拽/缩略图、桌面图标。注意范围已按 [08-shell-components.md](08-shell-components.md) 扩大。

### M3 · Shell 完整化 + Overview（体验分水岭）🔶 进行中
- 合成器：工作区缩略图渲染、窗口缩放/位移、`overview_progress` 时间轴、拖拽落点。
- Shell：搜索框（fuzzy + desktop entry + 已打开窗口）、应用网格、工作区指示、拖拽高亮。
- 三指上滑 / `Super` 单击 / `Super+Tab` 手势。

**验收**：60Hz 下 Overview 动画 p99 < 8ms；120Hz 下不丢帧；搜索 1000 个 .desktop 首字延迟 < 50ms。

**已完成（M3 第一步）**：`xdg_popup` 打通——layer surface 上的 popup 能正确定位/翻转/滑动，
popup grab 让"外面点一下只关菜单、不穿透"，Esc 由合成器兜底关闭。详见 [10-m3-popup.md](10-m3-popup.md)。

### M4 · 真实会话 🔶 进行中（XWayland 已起步）
- DRM/KMS + libinput + libseat 后端，logind 集成，多 GPU。
- `mojia-session`（systemd user target）、`mojia-greeter`（greetd + gtk4-layer-shell，设计见 [23-greeter-plan.md](23-greeter-plan.md)）。
  ~~锁屏（`ext-session-lock-v1` + `gtk4-session-lock`）~~ → **改成自研**（见下）。
- `mojia-settingsd`：主题/字体/缩放/夜间模式/快捷键注册。
- `mojia-portal`：Appearance / Screenshot / ScreenCast / Lockdown。**没有它 Flatpak 应用基本不可用。**
- ~~XWayland 按需启动~~（已完成：rootless + XWM；X11 窗口的键盘焦点/关闭已打通，
  SSD 装饰已实现：自绘标题栏 + 标题文字 + 关闭/最大化 + 拖动，见
  [14-m4-ssd.md](14-m4-ssd.md)）。
- 通知（`org.freedesktop.Notifications` + 通知中心）、OSD（音量/亮度）。
- 输入法：`text-input-v3` + `input-method-v2`，与 fcitx5 实测。

**验收**：从 greeter 登录 → 中文输入 → 跑 Flatpak 应用 → 截图 → 锁屏 → 注销，全程无鼠标键盘失效。

**进展（第二项）通知守护**：`org.freedesktop.Notifications` 由 `mojia-shell` 提供
（zbus 跑在独立线程的 tokio runtime 里，收到通知通过 `async_channel` 丢给 GTK 主线程）。
UI 是 overlay 层右上角的卡片，5 秒自动消失、点一下立即关。
`GetCapabilities` 返回 body / body-markup / icon-static。
实测：`notify-send` 发的通知显示在右上角（见 `docs/images/m4-notification.png`）。

> 测试注意：宿主 GNOME 已经占着 `org.freedesktop.Notifications`，所以嵌套开发时要切到
> **私有 D-Bus 会话**，`scripts/private-bus.sh` 封装了这件事（**故意不配 servicedir**：
> 否则 D-Bus 激活会把宿主真实的 `xdg-desktop-portal` 拉起来抢总线名，我第一次就是这么被坑的）。

**进展（第五项）去掉 `gtk4-layer-shell` 依赖**：Shell 的面板/Dock/Overview/切换器/通知
不再依赖那个 C 库，改成"普通 `xdg_toplevel` + 标题里带 token 声明角色"，合成器
（`components.rs`）负责排版、预留工作区、层序与焦点。

> 为什么必须自己实现：上游 `gtk4-layer-shell` 的客户端实现是**劫持 libwayland 调用、
> 假装自己是 xdg_wm_base 服务端**（`xdg-surface-server.c` / `libwayland-shim.c`），
> 把 GTK 已经分配的 xdg_toplevel 角色"接管"掉。那套做法没法在 Rust 里干净复刻。
>
> 实测：面板贴顶独占 34px、Dock 底部居中、Overview 全屏覆盖层、应用网格全部正常；
> `ldd mojia-shell` 里已经没有 `libgtk4-layer-shell`。

**进展（第二项）锁屏**：`Mod+L` 锁定 —— 合成器 `Mojia.locked` 是唯一权威（Shell 挂了也
保持锁定、黑屏），锁屏界面是普通的 `lock` 角色组件，密码走 PAM `login` 服务
（手写 FFI，无第三方 crate），认证通过才由控制面回 `unlock`。锁定期间合成器快捷键
与"点哪聚焦哪"全部屏蔽。详见 [11-m4-lock.md](11-m4-lock.md)。

> 为什么不用 `ext-session-lock-v1`：它的客户端实现同样要靠 `gtk4-layer-shell` 那套
> libwayland 劫持（DR-11），所以按等价语义自己实现：**锁定状态归合成器，Shell 只画像素**。
>
> 待补：多显示器（每个输出一个锁屏表面）、崩溃后回到锁屏。

**进展（第二/三项）Shell 完善**：通知中心（历史 + 未读角标 + 勿扰）、
Dock 右键菜单（切窗口 / 新建窗口 / 固定或移除，写回 `dock.conf`）、
**空闲自动锁**（Shell 读 `org.gnome.desktop.session idle-delay` → 控制面下发 →
合成器 1 秒心跳判定，和 `Mod+L` 走同一条锁屏路径）。详见
[12-m4-shell-polish.md](12-m4-shell-polish.md)。

**进展（第二项收尾）Dock**：自动隐藏（Shell 从 `dock.conf` 读策略 → 控制面下发 →
合成器判定"有窗口压到 Dock 就让位"，隐藏时不占工作区、不参与命中测试；
指针贴屏幕下沿 2px 唤出）与 pinned 项拖拽重排（写回 `dock.conf`）。
详见 [13-m4-dock.md](13-m4-dock.md)。

> 这一轮还修掉两个隐蔽 bug：① 组件从不发 `xdg_toplevel` 的 `activated`，
> 导致 GTK 静默丢弃按键（概览搜索框/锁屏密码框打不进字）；② `focus_window`
> 每次点击都 `publish_state()`，Shell 重建 Dock/面板控件，正在按的那颗按钮被销毁
> —— 表现是"右键菜单永远不弹"。

**进展（第四项）会话入口 `mojia-session`**：决定 socket 名、设置会话环境
（`XDG_CURRENT_DESKTOP=mojia:GNOME` 的 `:GNOME` 后缀很关键，很多应用靠它选 adwaita 行为）、
把变量导入 **D-Bus 激活环境**与 **systemd user manager**（否则 GApplication/portal 起来的
进程看不到 `WAYLAND_DISPLAY`），然后拉起 compositor + Shell 并等它退出。

坑：会话里一旦设了 `WAYLAND_DISPLAY=mojia-0`，nested 模式的合成器（本身是 Wayland 客户端）
会去连这个还没建好的 socket → 起不来。所以 spawn 合成器时要把它**换回宿主的**
`WAYLAND_DISPLAY`（宿主是 X11 就直接删掉这个变量）。

**进展（第三项）portal Settings**：`org.freedesktop.portal.Settings` 也由 `mojia-shell` 提供，
后端读 gsettings（`org.gnome.desktop.interface`），这样 GNOME 生态的键值就是唯一真相：

```
color-scheme        = 0（default；prefer-dark → 1，prefer-light → 2）
gtk-theme           = 'Yaru'
text-scaling-factor = 1.0
cursor-size         = 24
```

坑：`gio::Settings` 不是 `Sync`，而 zbus 的 interface 必须 `Send + Sync`，所以改成用
`gsettings` CLI 读值（settings portal 调用频率极低，一次子进程完全可以接受）。

**进展（输入法）**：`text-input-v3` + `input-method-v2` 已接入，输入法是普通客户端
（`mojia-ime-wayland`），会话自动拉起；见 [18-input-method.md](18-input-method.md)。

**进展（第一项）**：XWayland 已接入——`XWayland::spawn` 起 rootless XWayland，
`XWaylandEvent::Ready` 后创建内置 `X11Wm`，X11 窗口走 `XwmHandler`
（map/configure/unmap/destroy）并复用同一套 `register_window`。
实测：XWayland 就绪（display :0）、`xclock`/`xeyes` 的窗口能被 XWM 接管并"已映射"。
**已修**：X11 窗口现在能出现在控制面快照里（`focus_window()` 末尾漏了 `publish_state()`——
Wayland 窗口侥幸靠"首次 commit 标题变化"补了一次 publish，X11 窗口没有 commit，所以永远不出现）。
另外 `window_title_and_app_id()` 补上 X11 分支（`WM_CLASS` → app_id，`title()` → 标题）。
实测：`xclock` 渲染在合成器里，窗口列表显示 `XClock / xclock`。

### M5 · 第二布局引擎（Tiling 可选）
- `Scroller` 与 `Master` 两个 tiling 引擎，per-output 切换，配置持久化。
- tiling 下的 scratchpad、窗口交换、列宽调整快捷键。
- 布局迁移（stacking ⇄ tiling 不丢窗口）。

**验收**：同一会话中 `Super+Shift+L` 在两屏分别切换布局，窗口全部存活且合法。

### M6 · 发行版化
- mkosi 镜像（基座在 Fedora / Arch / bootc 中定夺，见 01 §5）。
- 安装器（Calamares 或自研 adw 安装器）、首次启动向导、默认应用集、字体与图标包。
- 更新与回滚（rpm-ostree 或 pacman 双分区）。
- 崩溃上报/日志收集、`mojia-doctor` 诊断命令。

**验收**：U 盘启动 → 安装到磁盘 → 重启进入图形登录 → 配置网络/中文 → 关闭电源。

### M7 · 打磨
- 动画曲线统一、手势惯性、模糊/圆角质量、HDR 评估。
- 扩展机制调研（WASM vs 外部进程订阅事件总线，DR-10）。
- 无障碍（AT-SPI，GTK4 自带大部分）与国际化。

## 风险登记

| # | 风险 | 影响 | 缓解 |
|---|---|---|---|
| R1 | Smithay 0.x API 破坏性变更 | 高（返工） | 全部封装在 `backend/` facade；pin + vendor；升级按季度评审 |
| R2 | 进程外 Shell 的动画/输入同步 | 高（体验崩塌） | 合成器下权威 `overview_progress`；输入 grab 所有权集中到合成器 |
| R3 | foreign-toplevel / screencopy / output-management 等协议上游缺失 | 中（工期） | 优先依赖 `cosmic-protocols`；layer-shell 已由 Smithay 提供；缺失项按需最小实现 |
| R4 | CSD 边缘 resize 与阴影命中 | 中 | 直接抄 Mutter 的命中规则并写测试；早期就用 GTK/Qt 应用做矩阵测试 |
| R5 | 输入法（fcitx5 实测失败） | 高（中文用户） | M4 前置到 M2 做一次 30 分钟的连通性验证，尽早暴露 |
| R6 | 分数缩放 / 多 DPI | 中 | M1 就确定 scale 模型，避免后期改纹理管理 |
| R7 | XWayland + flatpak portal 组合 | 中 | M4 集中处理；用 portal 官方 `portal-test` 探针 |
| R8 | 依赖无法联网获取（当前环境） | 中（阻塞） | `cargo vendor` + 离线镜像；CI 用固定 lockfile |
| R9 | 范围蔓延（想做 IDE/文件管理器/浏览器） | 高（项目死亡） | 严格守住"非目标"清单（01 §4）；已反转的三项都必须带边界：终端 [docs/19](19-terminal-plan.md)、文件管理器 [docs/20](20-file-manager-plan.md)、浏览器 [docs/21](21-web-browser-plan.md)（只做外壳 + 引擎宿主） |

## 度量指标（每个里程碑都测，写进 CI）

| 指标 | 目标 |
|---|---|
| 空桌面 CPU / 内存 | ≈ 0% / comp+shell < 200MB |
| 输入到上屏延迟 | ≤ 1 帧（用 `wp_presentation` 反馈测量） |
| 动画帧时间 p99 | 60Hz: <8ms；120Hz: <6ms |
| 冷启动到可交互（DRM） | < 2s |
| `mojia-geom` 测试覆盖率 | > 80%（纯逻辑，无借口） |
| 崩溃率 | M4 起：每会话 < 1 次可自愈崩溃（session 自动重启 Shell） |

## 阶段性结论（第 41 个提交时的整体盘点）

做完 M4 的大部分之后重新对照整个 GNOME 栈盘了一次，结论见
[16-gap-analysis.md](16-gap-analysis.md)。要点：

- **已内建 7/11 个原本靠 GNOME 扩展补的能力**（Dock、托盘、Vitals、磁盘、吸附、
  锁屏不熄屏、概览/切换器），剩下的输入法做不了（缺协议）、桌面图标明确不做。
- **真正的缺口不在 UI**，在三块地基：
  1. 输入法协议（`text-input-v3` + `input-method-v2`）—— 中文用户门槛
  2. `idle-inhibit`（**现在看视频会被自动锁屏，是现存 bug**）与 portal 生态
     （FileChooser/OpenURI/Screenshot/ScreenCast）
  3. 真实会话：DRM/KMS + libinput + logind + 多屏 + 电源
- 另外两个结构性问题：**没有最小化语义**（Dock 点已聚焦窗口无反应）、
  **XA11 之外的协议缺口一打**（pointer-constraints、presentation、primary-selection…）。

因此下一阶段顺序调整为：**先补地基（输入法 / idle-inhibit / 最小化 / 媒体键+OSD /
壁纸），再做生态（portal、通知 actions、per-window 缩略图），最后才是真实会话**。

## 建议的下一步动作

1. 冻结 Smithay 与 gtk4-rs 版本，`cargo vendor` 到仓库（离线环境必需）。
2. 写 M0：`mojia-comp --nested`，跑通 `gtk4-demo`（先不抽象架构，直接照 `anvil` 骨架）。
3. 同时开一条"视觉原型"支线：纯 GTK4 做顶栏 + Overview 外观（跑在现有 GNOME/任意合成器上），用于锁定设计语言。
4. M0 完成后立刻补 `mojia-geom`/`mojia-wm` 的抽象与测试，再进入 M1。
