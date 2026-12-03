# 08 · Shell 组件清单（Shell 不只是顶栏）

> 本文由"我自己在用的一套 GNOME 扩展"反推而来：**每个扩展都对应 GNOME 缺的一个内建能力**。
> 结论：mojia 不打算做扩展系统（v1），而是把这些能力全部做成 **内建组件 + 可配置**。

## 1. GNOME 扩展 → mojia 内建组件

| 用户的 GNOME 扩展 | 它解决什么 | mojia 的做法 | 需要合成器提供什么 |
|---|---|---|---|
| **Dash to Panel** | 把"活动/时钟/状态区"和任务栏合并成一条 | Panel 支持 `separate`（GNOME 默认：顶栏 + 底部 dock）与 `merged`（一条栏里既有状态区又有任务栏）两种布局；位置可上/下 | layer-shell（top/bottom + exclusive zone） |
| **Ubuntu Dock**（已关） | 底部 Dock | Dock 是独立 layer surface：pinned + running、悬停预览、拖拽重排、自动隐藏 | layer-shell + 窗口列表（D-Bus） |
| **Desktop Icons NG (DING)** | 桌面图标（文件/挂载卷/回收站） | 壁纸层 `background` layer surface 里的图标视图；文件监视 + 拖放 | layer-shell background + UDisks2 |
| **Ubuntu AppIndicators** | 托盘图标（StatusNotifierItem） | Shell 内建 SNI 宿主（`org.kde.StatusNotifierWatcher` + dbusmenu） | 无（纯 D-Bus） |
| **Chinese Calendar** | 时钟里显示农历/节气 | Clock widget 支持格式化模板，内建农历/节气 | 无 |
| **Vitals** | 面板显示 CPU/内存/温度/风扇 | panel item，读 `/proc` 与 `/sys/class/hwmon`，采样间隔可配 | 无 |
| **Removable Drive Menu** | 面板里的可移动磁盘菜单 | panel item + UDisks2（挂载/弹出） | 无 |
| **Clipboard Indicator**（已关） | 剪贴板历史 | Shell 内建剪贴板管理器 | **`ext-data-control-v1`**（合成器侧） |
| **Customize IBus / IBus Tweaker** | 输入法指示器、快速切换 | panel item，读 fcitx5/IBus 的 D-Bus 状态 | `text-input-v3` + `input-method-v2` |
| **Unblank lock screen** | 锁屏时不熄屏 | 合成器行为：锁屏期间禁止 blank | 锁屏 + idle 策略 |
| **Ubuntu Tiling Assistant**（已关） | 更好的半屏/四分之一吸附 | **M1 已内建**（拖拽预览 + 四分之一 + restore） | 已完成 |

**反过来看**：这 12 个扩展里有 9 个是"面板/桌面上的一个小部件"，因为它们只需要读数据、显示、点击。做成内建组件后，用户不需要装任何扩展——这是我们相对 GNOME 的**结构性优势**，不是功能数量问题。

## 2. Shell 的组件全景

```
┌──────────────────────────────── 面板层 (layer=top) ────────────────────────────────┐
│ 左：活动/工作区指示     中：时钟(农历)      右：托盘 · 输入法 · Vitals · 磁盘 · 快速设置 · 电源 │
│                              〔merged 模式下这里还有任务栏〕                          │
├──────────────────────────────── 窗口层 (普通 toplevel) ─────────────────────────────┤
├──────────────────────────────── Dock 层 (layer=bottom/top, 独立 surface) ────────────┤
│ pinned ● running(app 指示点) · 悬停缩略图 · 拖拽重排 · 自动隐藏                        │
├──────────────────────────────── 桌面图标层 (layer=background) ───────────────────────┤
│ 文件 / 挂载卷 / 回收站（图标视图 + 右键菜单）                                          │
├──────────────────────────────── 壁纸（最底） ────────────────────────────────────────┤
└──────────────────────────────────────────────────────────────────────────────────┘
        + 覆盖层 (layer=overlay)：OSD、通知横幅、右键菜单、Alt-Tab、任务栏缩略图
        + 全屏层：Overview（工作区缩放 + 应用网格 + 搜索）、锁屏
```

| 组件 | layer / 进程 | 里程碑 |
|---|---|---|
| 顶栏 Panel（工作区、日期时钟、窗口列表） | `top` + exclusive | ✅ M2 |
| Dock（running + 点击激活 + 右键关闭） | `top` + auto exclusive | ✅ M2 |
| 退出/重启菜单、快速设置的骨架 | popup | M2 |
| 面板 popover（菜单/托盘/磁盘） | popup | ✅ M3（xdg_popup 已打通） |
| 通知守护 + OSD（音量/亮度） | `overlay` | M3 |
| 桌面图标（壁纸层） | `background` | M3 |
| 托盘 SNI 宿主 | panel item | M3 |
| 剪贴板历史 | panel item（需 `ext-data-control-v1`） | M3 |
| Vitals / 农历 / 磁盘菜单 | panel items | M3 |
| Alt-Tab 切换器（带缩略图） | `overlay` | M3 |
| Overview（工作区缩放 + 应用网格 + 搜索） | 全屏 `overlay` | M3 |
| 锁屏 | 合成器内或独立进程 | M4 |

## 3. 界面布局模型（代替 Dash to Panel）

```toml
[panel]
mode = "separate"      # separate(GNOME 式) | merged(Dash to Panel 式)
position = "top"       # top | bottom
height = 32
left = ["activities", "workspaces"]
center = ["clock"]
right = ["tray", "input-method", "vitals", "drives", "quick-settings", "power"]

[dock]
enabled = true
position = "bottom"
autohide = "intelligent"   # never | intelligent | always
show = "running+pinned"    # running | running+pinned
icon_size = 48

[clock]
format = "%H:%M"
lunar = true               # 农历/节气
```

**这不是扩展 API**，只是我们 Shell 的配置项。用户想要 Dash to Panel 的行为就改 `mode`，不用装扩展、也不用担心扩展随 GNOME 版本失效。

> **更新（docs/22）**：上面这份 TOML 是"样子"，最终真源是 dconf：
> 面板/Dock/时钟的键落在 `org.mojia.shell` / `org.mojia.dock` / `org.gnome.desktop.interface`，
> 编辑入口是 **设置中心**（`mojia-settings` › 桌面与面板 / 日期与时间）。
> 高频开关（音量/亮度/勿扰）留在 Shell 的 Quick Settings，与设置中心**共用同一份键目录**
> （`mojia-settings-core`），不做两套配置。

## 4. 对合成器提出的新要求（M2 必须补）

| 要求 | 原因 | 做法 |
|---|---|---|
| `zwlr_layer_shell_v1` | 所有面板/Dock/桌面图标/OSD 的载体 | Smithay 自带 `wayland::shell::wlr_layer` |
| **工作区（work area）概念** | 面板和 Dock 占了边，窗口的吸附/最大化不能再占满整屏 | `layer_map_for_output().non_exclusive_zone()`，替换现在的 `output_rect()` |
| layer surface 参与命中测试与键盘焦点 | 否则点面板会把焦点给下面的窗口 | `surface_under` 先查 layer map（从上层到下），再查窗口 |
| exclusive zone 变化时重排 | 面板隐藏/显示时最大化窗口要跟着变 | `map.arrange()` + 对最大化窗口重新 configure |
| 窗口列表 D-Bus | Dock 要显示 running 应用、悬停缩略图 | `org.mojia.Wm`（低频走 D-Bus；逐帧数据留给 M3 的私有 Wayland 协议） |
| 窗口缩略图 | Dock 悬停预览、Alt-Tab | M3：`ext-image-copy-capture`（合成器渲染 → dmabuf → Shell 显示） |
| `ext-data-control-v1` | 剪贴板历史 | M3，自研协议实现 |

### 4.1 组件化之后的"键盘焦点"三条铁律（踩过坑）

去掉 `gtk4-layer-shell` 之后，组件是普通 `xdg_toplevel`，**键盘焦点要自己管**。
概览搜索框、锁屏密码框都在这上面栽过一次（界面画得好好的，但敲键盘毫无反应）：

1. **只调 `keyboard.set_focus` 不够**：客户端只会收到 `wl_keyboard.enter`，
   但 GTK 会因为 `xdg_toplevel` 没有 `activated` 状态而把窗口当"未激活"，
   按键被静默丢弃（GDK 里能查到 `wl_keyboard.key` 已经送到，GTK 就是不处理）。
   所以必须同时 `xdg_toplevel.with_pending_state(|s| s.states.set(Activated))` +
   `send_pending_configure()`。
2. **`present()` 是异步的**：紧接着 `grab_focus()` 可能落在还没映射的控件上而失效，
   要在窗口的 `map` 信号里再抓一次。
3. **焦点要在每次提交后重新确认**：GTK 内部会重排焦点控件（换表面、重建子控件），
   只在"提升为组件"的那一刻设一次焦点，过一会儿可能就失效了。
   `refocus_component_keyboard()` 在每个 commit 上重发一次 activated + enter。

> 调试这类问题的正确姿势：`WAYLAND_DEBUG=client` 看客户端到底收到 `wl_keyboard.key`
> 没有；收到了就是 GTK 侧问题（激活状态/焦点控件），没收到才是合成器的焦点问题。
> 只在合成器里打日志会被"转发成功"骗过去。

## 5. 为什么不做扩展系统（DR-10 补充理由）

GNOME 需要上面那 12 个扩展，是因为：

1. Shell 是 **JS + 进程内** 的，第三方想加东西只能 monkey-patch 它的类；
2. 面板/Dock/桌面图标这些**结构性**需求没有配置入口，只能靠扩展重写布局；
3. 扩展随 GNOME 版本失效（每次大版本都要修）。

我们的 Shell 是**自己写的 GTK4 进程**：加一个 panel item 就是加一个 widget，加一种布局就是加一个配置项。
所以 v1 的策略是"**把常见需求全内建，用配置组合**"，而不是"提供扩展 API 让别人实现"。
真正的扩展需求（第三方应用集成、脚本化）留到 M7 用 WASM/外部进程订阅事件总线来评估（见 DR-10）。
