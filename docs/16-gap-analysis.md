# 16 · 整体盘点：对照 GNOME 还缺什么

> 41 个提交之后，是时候站远一点看一次。这篇不是功能列表的堆砌，而是回答三个问题：
> **① 现在到底有什么；② 对照 GNOME 和那套扩展，缺的东西里哪些真的挡路；
> ③ 接下来按什么顺序做。**
>
> 结论先放在最前面：**"窗口管理 + Shell 皮肤"这条线已经趟通了，
> 但"能日常用"还差三类东西：输入法/协议补齐、Portal 生态、会话与电源。**
> 而且有一个**现在就存在的真 bug**（看视频会锁屏）。

## 1. 现状盘点（客观数字）

| crate | 行数 | 说明 |
|---|---|---|
| `mojia-comp` | ~7.3k | 合成器：渲染、输入、WM、XWayland、组件、SSD、截图 |
| `mojia-shell` | ~4.8k | 面板/Dock/概览/切换器/通知/锁屏/托盘/Vitals/磁盘/缩略图 |
| `mojia-wm` | ~0.7k | 纯逻辑（吸附/工作区/MRU）+ 21 个单测 |
| `mojia-geom` | ~0.2k | 几何 |
| `mojia-session` | ~0.25k | 会话启动器 |
| `mojia-capture-test` | ~0.3k | 截图测试客户端 |

**已实现的 Wayland 全局**：`wl_compositor`、`wl_shm`、`wl_seat`、`wl_output`、
`xdg-shell`、`linux-dmabuf`、`wlr-layer-shell`、`xwayland-shell`、`wlr-screencopy`、
`data_device`（剪贴板基本读写）。

**Shell 组件**：顶栏（工作区点 / 时钟 / Vitals / 托盘 / 磁盘 / 通知 / 窗口列表）、
Dock（pinned+运行中 / 右键菜单 / 自动隐藏 / 拖拽重排 / 悬停缩略图）、
概览（应用网格 + 搜索 + 窗口缩略图 + 跨工作区拖拽）、切换器（缩略图）、
通知中心（历史 + 勿扰）、锁屏（PAM）、空闲自动锁、portal Settings。

**快捷键**（硬编码）：吸附四向、Alt-Tab、概览、锁屏、工作区 1-9、关窗、退出。

## 2. 对照 mutter（合成器侧）

| 能力 | mutter | mojia | 影响 |
|---|---|---|---|
| `xdg-shell` / `wlr-layer-shell` / dmabuf | ✅ | ✅ | 已够跑 GTK/Qt/Eg（大部分）应用 |
| **`text-input-v3` + `input-method-v2`** | ✅ | ✅（18） | ~~中文打不了字~~ 已通；配 `mojia-ime-wayland`，fcitx5 理论可用（未实测） |
| **`ext-idle-notify-v1` + `idle-inhibit`** | ✅ | ✅（17） | ~~看视频/演示时会自动锁屏~~ 已修，实测验证 |
| `pointer-constraints` + `relative-pointer` | ✅ | ✅（17） | 协议已提供；锁定语义用绝对位移近似（真机接 libinput 后改原值） |
| `keyboard-shortcuts-inhibit` | ✅ | ✅（17） | 已提供（一律批准，没有"问用户"这层） |
| `wp_presentation` | ✅ | ❌ | 视频播放器没法对齐 vsync（观众能看到轻微抖动/丢帧） |
| `primary-selection` | ✅ | ✅（17） | 已提供（未逐场景验证中键粘贴） |
| `xdg-activation` | ✅ | ✅（17） | 已提供（没有校验"用户手势"） |
| `xdg-decoration` | ✅ | ✅（17） | 一律回 ClientSide（Wayland 客户端自己画） |
| `tablet` / `tablet-pad` | ✅ | ❌ | 数位板/压力笔不支持 |
| `content-type` / `commit-timing` / `fifo` | ✅ | ❌ | 视频零拷贝直通、精确 tearing 控制 |
| `session-lock` | ✅ | 自研等价物 | 安全语义自己实现了，但第三方锁屏用不了 |
| `drm-lease` | ✅ | ❌ | VR 头显（低优先） |
| 多显示器 / 每屏缩放 | ✅ | ❌ | 只有一个输出（nested） |
| 颜色管理 / ICC / HDR / 夜灯 | ✅ | ❌ | 专业用途才需要，但"夜灯"是日常功能 |
| DRM/KMS + libinput 真实后端 | ✅ | ❌ | **只能跑在别人桌面上**（本机无法验证，见 docs/14 讨论） |

> 一句话：**协议层是"能跑普通应用"，但离"能跑所有日常应用"还差一打协议**，
> 其中 `text-input` 和 `idle-inhibit` 两条直接决定"中文用户能不能用、看视频会不会锁屏"。

## 3. 对照 gnome-shell（Shell 侧）

| GNOME 组件 | mojia | 差距 |
|---|---|---|
| 概览搜索 | ✅ 应用 + 设置项两段，匹配方式/上限可配（docs/22 §23） | 缺文件/计算器/网页等 provider |
| 顶栏：活动/时钟/状态区 | ✅ 工作区点 / 时钟 / Vitals / 托盘 / 磁盘 / 通知 / 窗口列表 | 缺**输入法指示**、**电池**、**网络/蓝牙**、**音量/亮度**、**键盘布局**（设置侧已有：声音/网络/蓝牙面板，见 docs/22） |
| 时钟下拉（日历 + 通知中心合并） | 部分（通知中心独立 popover） | 缺**日历**、农历（你原来用的 Chinese Calendar 扩展就是补这个） |
| Quick Settings（音量/亮度/Wi-Fi/蓝牙/勿扰/电源） | ❌ | 日常高频入口，缺了会很难受 |
| OSD（音量/亮度/媒体键） | 音量 ✅（docs/22 §19） | 亮度要等 comp 的 gamma/背光；媒体键（播放/暂停）也还没接 |
| 概览（工作区缩放 + 应用网格 + 搜索 + 拖拽） | ✅ | 工作区预览是"卡片 + 缩略图"，没有 GNOME 那种"整屏缩放"的动效 |
| Alt-Tab / 同应用窗口切换 | 部分（Alt-Tab 有缩略图） | 缺"同一应用多窗口"的二级切换（Alt+\`） |
| Dock / Dash | ✅（自动隐藏、菜单、重排、悬停缩略图） | 缺最小化语义（见下）、缺"点击已聚焦 → 最小化"、缺动画 |
| 通知 | ✅（历史 + 勿扰） | 缺 `actions`（通知里的按钮）、内联回复、按应用分组 |
| 锁屏 | ✅（PAM） | 缺壁纸/模糊、缺"多屏各自锁"、缺指纹提示 |
| 屏幕录制 / 截图 UI | ❌（只有底层 wlr-screencopy） | 缺 portal ScreenCast / 自带截图 UI |
| 壁纸 | ❌（纯色背景） | 视觉上"不像个桌面" |
| 桌面图标 | ❌（你明确说先不做） | — |
| 无障碍（AT-SPI、屏幕阅读器、缩放、虚拟键盘） | ❌ | 长期缺口，短期内不排期，但要知道这是"残疾用户完全用不了" |
| 会话恢复 / Shell 崩溃自动重启 | ❌ | 现在 Shell 挂了面板和 Dock 就没了，只能重开会话 |

**~~一个结构性缺口：没有"最小化"概念~~** —— 已在 [17](17-compositor-protocols.md) 补上：
`Managed.minimized` 与 `kind` 正交，最小化=从 Space 摘下，Dock 点已聚焦图标即可收起。

## 4. 对照 gnome-settings-daemon 系列（后台守护）

| gsd 模块 | 干什么 | mojia |
|---|---|---|
| power | 空闲/合盖/挂起/电池策略、DPMS 息屏 | ❌（只有"空闲锁屏"这一条） |
| media-keys | 音量/亮度/媒体控制键、OSD | 音量键 + OSD ✅（docs/22 §19）；亮度/播放键待做 |
| keyboard | 键盘布局、快捷键注册（可配） | ❌（硬编码表 + 只能 xkb 默认布局） |
| color | 夜灯、ICC 配置 | ❌ |
| clipboard | 历史 | ❌ |
| sharing / rfkill / smartcard / wacom / a11y / xsettings | 各自领域 | ❌ |
| housekeeping | 临时文件清理 | 不需要（不做） |

> 这些不是"锦上添花"：`media-keys` 和 `power` 是日常使用中**每天都要碰**的两块。

## 5. 对照 portal（`xdg-desktop-portal` 后端）

这是"能不能跑 Flatpak/沙箱应用"的关键。我们目前只有 **Settings** 一个。

| Portal | 沙箱应用里的用途 | 状态 |
|---|---|---|
| Settings | 读写主题/字体（已有） | ✅ |
| **FileChooser** | 打开/保存文件 | ❌ → **Flatpak 应用打不开文件** |
| **OpenURI** | 点链接用默认浏览器打开 | ❌ |
| **Screenshot** | 截图（很多应用内置） | ❌（底层已有 wlr-screencopy，差一层） |
| **ScreenCast** | 共享屏幕/录屏（会议软件） | ❌（需要 PipeWire + dmabuf 管线） |
| Notification | 沙箱应用发通知 | 部分（有 Notifications 服务，但没 portal 层） |
| GlobalShortcuts / RemoteDesktop / InputCapture / Lockdown / Wallpaper / Account / Location | 各自场景 | ❌ |

> 结论：**现在挂个 Flatpak 应用基本不可用**（文件选择器都没有）。这是"生态"层面的缺口，
> 比多做几个面板小部件重要得多。

## 6. 对照"我在用的那套 GNOME 扩展"（docs/08 的状态更新）

| 扩展 | 它解决的 | mojia 现在 |
|---|---|---|
| Dash to Panel | 状态栏 + 任务栏合并成一条 | ⚠️ 只做了 `separate`（顶栏 + 底部 Dock），没做 merged 布局 |
| Ubuntu Dock | 底部 Dock | ✅ pinned/运行中、菜单、自动隐藏、重排、悬停缩略图；⚠️ 缺最小化 |
| DING（桌面图标） | 桌面文件图标 | ⏸ 你明确说不做 |
| AppIndicators | 托盘图标 | ✅ SNI 宿主（`tray.rs`） |
| Chinese Calendar | 时钟里显示农历/节气 | ❌ 时钟只有公历时间 |
| Vitals | CPU/内存/温度 | ✅ |
| Removable Drive Menu | 挂载/弹出磁盘 | ✅（UDisks2） |
| Clipboard Indicator | 剪贴板历史 | ❌ 需要 `ext-data-control-v1` |
| Customize IBus | 输入法指示/切换 | ⏳ 协议已通（18），缺顶栏指示器 |
| Unblank lock screen | 锁屏时不熄屏 | ✅（锁定期间不重复锁、不计空闲） |
| Tiling Assistant | 更好的吸附 | ✅ 半屏/四分之一/最大化 + 预览；⚠️ 缺"吸附辅助建议"（Snap Assist） |

**净结论**：11 个扩展里，**7 个已经内建**，2 个没做（桌面图标按你要求、剪贴板），
2 个是半成品（merged 面板、Snap Assist），1 个做不了（输入法，缺协议）。

## 7. 挡路的缺口（按"日常使用影响"排序）

| # | 缺口 | 为什么挡路 | 工作量 | nested 可验证 |
|---|---|---|---|---|
| 1 | **`text-input-v3` + `input-method-v2`** | 中文打不了字 | 中（协议 + 输入法联调） | ✅（配 fcitx5） |
| 2 | **`idle-inhibit` + `ext-idle-notify`** | **看视频会被锁屏**（现存 bug） | 小 | ✅ |
| 3 | **最小化语义** | Dock 点击已聚焦窗口无反应；工作流不完整 | 小（WM 加状态 + Dock 接线） | ✅ |
| 4 | **媒体键 + OSD**（音量/亮度） | ~~按音量键毫无反应~~ 音量 ✅；亮度待 comp | 中（sysfs/gamma） | 音量会动宿主 |
| 5 | **Quick Settings 面板** | 日常高频入口全缺 | 中 | ✅ |
| 6 | **壁纸** | 视觉上不像桌面 | 小 | ✅ |
| 7 | **portal：FileChooser / OpenURI** | Flatpak 应用基本不可用 | 中 | ✅ |
| 8 | `pointer-constraints` / `relative-pointer` | 游戏、3D、远程桌面 | 小 | 部分 |
| 9 | 多显示器 | 双屏用户直接不能用 | 大 | ❌（nested 只有一屏） |
| 10 | 电源（合盖/挂起/DPMS） | 笔记本用户 | 中 | ❌ |
| 11 | DRM/KMS 真实会话 | 不能独立启动 | 大 | ❌（本机阻塞） |
| 12 | 无障碍 | 残疾用户完全不可用 | 很大 | 部分 |

## 8. 建议的三个波次

**第一波：把"日常卡点"清掉（都是 nested 能验证的）**
1. `idle-inhibit` + `ext-idle-notify`（先堵住"看视频锁屏"这个真 bug）
2. 最小化语义 + Dock 点击已聚焦窗口最小化
3. 输入法链路（`text-input-v3` + `input-method-v2` + fcitx5 实测）
4. ~~媒体键 + OSD（音量）~~ ✅ 见 docs/22 §19；剩下亮度 + Quick Settings 第一版（音量、亮度、勿扰、锁屏、关机）
5. 壁纸（一个静态图片层就够）

> 做完这一波，才算"中文用户能每天用"。

**第二波：生态与体验**
6. portal：FileChooser + OpenURI + Screenshot（复用已有截图能力）+ Notification
7. 通知 `actions` / 内联回复、日历（含农历）
8. `ext-image-copy-capture` 的 per-window source（缩略图不再带遮挡内容）
9. Snap Assist（吸附后建议另一侧窗口）
10. Shell 崩溃自动重启（`mojia-session` 守护）

**第三波：系统级（受环境限制）**
11. DRM/KMS + libinput + logind（需要真机；QEMU/vkms 或第二台机器）
12. 多显示器 + 每屏缩放
13. 电源管理、夜灯、颜色管理
14. 无障碍（AT-SPI 桥、虚拟键盘、缩放）

## 9. 明确不做的

| 项 | 理由 |
|---|---|
| 扩展系统（JS/进程内 monkey-patch） | 正是我们要摆脱的东西（DR-10）；组件全内建 + 配置化 |
| 桌面图标 | 你的决定；而且它和"文件管理器"边界模糊 |
| 自己的浏览器 | 已**有边界地反转**：见 [docs/21](21-web-browser-plan.md)（只做外壳 + WebKitGTK 宿主，不自研排版/JS 引擎） |
| 自己的终端 / 文件管理器 | 已**有边界地反转**：终端见 [docs/19](19-terminal-plan.md)，文件管理器见 [docs/20](20-file-manager-plan.md)（不自研 VFS/VTE 之类的地基） |
| 全套 IPC/legacy X11 内部协议 | 用 XWayland 兜住即可 |
| 自研合成器插件 ABI | 收益低、维护成本高 |

## 10. 一句话总结

我们已经把"**窗口管理 + Shell 皮肤 + X11 兼容 + 截图/缩略图**"这条最显眼的线走通了
（7.3k + 4.8k 行，41 个提交，每个里程碑都能跑）。
真正拦住"日常用"的不再是 UI 细节，而是三块**看不见的地基**：

1. **输入法**（中文用户的门槛）
2. **idle-inhibit / portal**（后台应用与沙箱应用的生存条件）
3. **真实会话与电源**（离开别人的桌面、离开插着电的开发机）

所以下一步不该再往面板上加小部件了 —— 先把这三块地基补上。
