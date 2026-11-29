# 10 · M3（一）：popup、panel items 与内置组件

> 状态：**已完成并验证**。面板（layer surface）上的菜单能弹出、能定位、能关掉，
> 外面的点击不会穿透到下面的窗口。

![popup](images/m3-popup.png)

> 顶栏右侧的窗口列表按钮打开的 popover：有箭头、位置被约束在屏幕内、内容是当前工作区的窗口。

## 为什么这件事重要

GTK 里凡是"浮在窗口上面的东西"都是 `xdg_popup`：`GtkPopover`、菜单、下拉框、tooltip、
右键菜单、输入法候选窗。**只要 popup 不通，Shell 就只能放"点了立刻生效"的按钮**——
托盘菜单、磁盘菜单、输入法菜单、应用右键菜单全都没法做。

M2 结束时面板 popover 打不开，M3 把它彻底打通。

## 改了四处

| 位置 | 改动 |
|---|---|
| `popup_constraint_rect()` | 统一计算"popup 可用区域"，**父表面是窗口或 layer surface 都能算**；换算到 positioner 的坐标系（输出矩形 − popup 到顶层父表面的偏移 − 父表面在输出内的位置） |
| `xdg_shell::grab()` | 接入 Smithay 的 `PopupKeyboardGrab` / `PopupPointerGrab`：菜单变成真正的模态弹出，外面点一下只关菜单 |
| `Mojia::handle_popup_commit()` | 把"算约束 + 发初始 configure"搬到**首次 commit 时**（协议要求，且那时才读得到 `popup.parent()`） |
| `on_keyboard` + `dismiss_active_popup()` | 有 popup grab 时 **Esc 由合成器关菜单**（发 `popup_done` 并放掉 keyboard/pointer grab），不依赖客户端也不让它漏到下层窗口 |

## 又是两个"看起来像玄学"的坑

1. **`new_popup` 里读不到 `popup.parent()`。**
   在 `new_popup` 里算约束区域会拿到 `DeadResource`（"resource has been destroyed"），
   因为那一刻 popup 还没提交过、role 数据没准备好。所以定位必须挪到**首次 commit**
   （`handle_popup_commit`）——这同时满足"初始 configure 必须在首次 commit 之后发"的协议要求。

2. **`let _ = xdg.send_configure();` 把错误吞了。**
   之前这里失败得无声无息，导致"点了没反应、日志干净"这种最难查的症状。
   现在会打 `warn!`。**结论：合成器里任何 configure 失败都不能静默。**

另外补了一条：`active_popup` 要在 popup 销毁时清掉（否则 Esc 会去 dismiss 一个已经死掉的资源）。

## 验证过的行为

| 行为 | 结果 |
|---|---|
| 点顶栏"窗口列表"按钮 → popover 弹出 | ✅ 位置在按钮下方、有箭头、被约束在屏幕内 |
| popover 内容是当前工作区的窗口 | ✅ 显示"计算器 · 切换 · ✕" |
| 在 popover 外点一下 → 只关 popover | ✅ 下层窗口没有被点击到 |
| 关掉后继续点面板/窗口 | ✅ 没有 grab 泄漏 |
| `Esc` 关闭 popover | ✅ 合成器侧兜底 |

## 修掉一个真 bug：点击位置和响应位置不一致

M3 里重写命中测试时，`surface_under()` 里把**两种位置**混用了：

| 名字 | 含义 |
|---|---|
| `Space::element_location()` | 窗口的**几何位置**（不含 CSD 阴影留白） |
| `Space::element_under()` 返回的位置 | 窗口的**渲染位置**（= 几何位置 + 阴影留白偏移） |

给客户端算 `wl_pointer` 局部坐标必须用**渲染位置**（因为客户端 surface 的原点是 buffer 原点，
连阴影一起画）。混用之后，发给客户端的坐标整体偏了一个"阴影留白"——在 gnome-calculator 上
大约是 **61×55 逻辑像素**，表现就是"点哪儿都不对，总有半格到一格的偏差"。

修法（与 smallvil 的写法对齐）：

```rust
// 之前（错）：用几何位置
let location = self.space.element_location(&window)?;
window.surface_under(pos - location.to_f64(), ALL)
      .map(|(s, p)| (s, (p + location).to_f64()))

// 现在（对）：用渲染位置
Hit::Window { window, render_location } => window
      .surface_under(pos - render_location.to_f64(), ALL)
      .map(|(s, p)| (s, (p + render_location).to_f64()))
```

注意：**窗口几何**（移动、吸附、吸附预览、restore 几何）仍然必须用 `element_location`，
所以两个位置都要留着，只是不能混。

修复后实测：点计算器的 `7`、`8`、`=`，显示区出现 `78`；面板 popover 不受影响。

## 第二个交付：panel item 基建 + Vitals

![vitals](images/m3-vitals.png)

面板右侧现在是一个 **item 容器**，第一个 item 是 Vitals（对应 GNOME 的 Vitals 扩展）：

| 指标 | 来源 |
|---|---|
| CPU % | `/proc/stat` 两次采样的差值（iowait 算 idle，guest 不重复计数）|
| 内存 % | `/proc/meminfo` 的 `MemTotal − MemAvailable`（和 `free` 一致，缓存不算"已用"）|
| 温度 | `/sys/class/hwmon/*/temp*_input` 取最大值，只接受 1–110 °C 的合理值 |

采样 2 秒一次，解析全部写成纯函数并带 6 个单元测试（`proc` 文本格式最容易悄悄读错字段）。

**这里踩了一个很典型的 GTK 坑**：`Vitals` 的定时器持有 `Rc<Vitals>` 的 `Weak`，
而 `Panel::new` 里的 `let vitals = Vitals::new()` 在函数返回时就把 `Rc` 丢了——
GTK 只持有 label，不持有我们的 `Rc`。结果定时器第一次 `weak.upgrade()` 就返回 `None`，
计时器静默退出，面板上永远停在第一次采样（CPU 一直是空）。

修法：把 `Rc<Vitals>` 存进 `Panel` 保活（`_vitals` 字段）。**规则：凡是我们自己
用 `Rc`/定时器维护的状态，生命周期必须挂到某个长期存活的物体上，不能只靠 widget 树。**

## 第三个交付：托盘宿主（StatusNotifierItem）

![tray](images/m3-tray.png)

顶栏右侧、Vitals 左边现在有托盘图标。实现的是 StatusNotifierItem 协议的 **Host** 一侧：

```
应用 ──(org.kde.StatusNotifierItem)──► Watcher ◄──(订阅注册/注销事件)── 我们（Host）
```

- 启动时向 `org.kde.StatusNotifierWatcher` 读 `RegisteredStatusNotifierItems`，
  再订阅 `StatusNotifierItemRegistered/Unregistered`
- 两种命名风格都支持：KDE 的 `org.kde.StatusNotifierItem-<pid>-<n>`（对象路径固定
  `/StatusNotifierItem`）和 Ayatana 的 `:1.102@/org/ayatana/NotificationItem/Xxx`
- 图标优先用应用自己给的 `IconPixmap`（`a(iiay)`，ARGB32 网络字节序 → RGBA → `gdk::MemoryTexture`），
  再退回 `IconName`，并且会检查图标文件**是否真的存在**
- 左键 `Activate`、右键依次尝试 `ContextMenu` / `SecondaryActivate`

**实测很有说服力**：在 GNOME 里嵌套运行时，连的是宿主自己的 watcher，所以
**宿主会话里的托盘图标（微信、Nutstore）直接出现在 mojia 的顶栏上**。

两个坑：

1. GNOME 的 watcher 对 `RegisterStatusNotifierHost` 返回 `NotSupported`——没关系，
   读列表和订阅事件照样工作，只是"宿主已注册"这个标记拿不到。
2. `IconTheme::has_icon()` 为真不代表图标能显示：Nutstore 的图标名索引还在、文件已经被删，
   直接用就是一张"破图"。要 `lookup_icon()` 拿到 `gio::File` 再 `path().exists()`。

另外 `gio::SignalSubscription` 是 drop 即退订的（`#[must_use]`），必须存进 `Tray` 保活——
和 Vitals 那个坑是同一类问题。

## 第四个交付：磁盘菜单（UDisks2）

![drives](images/m3-drives.png)

对应 GNOME 的 "Removable Drive Menu" 扩展。只有**打开菜单时**才去查 UDisks2
（同步 D-Bus 调用不该出现在启动路径上）：

- `org.freedesktop.DBus.ObjectManager.GetManagedObjects` 一次拿到所有块设备
- 关心 `org.freedesktop.UDisks2.Block`（IdLabel / IdType / IdUsage / Size / PreferredDevice）
  与 `org.freedesktop.UDisks2.Filesystem`（MountPoints）
- 挂载/卸载 = 调 `Filesystem.Mount` / `Unmount`（空选项字典，授权交给 polkit）
- 排序：已挂载在前；列表放 `ScrolledWindow`（max 420px），避免撑满屏幕

**过滤是关键**：第一版把 48 个设备全列出来了，因为 snap 在系统上造了几十个 loop 设备。
现在跳过 `/dev/loop*`，并要求 `IdUsage == "filesystem"`，桌面机上是干净的两项
（`nvme0n1p1 → /boot/efi`、`nvme0n1p2 → /`）。

## 第五个交付：Dock 的 pinned 应用 + `.desktop` 解析

![dock](images/m3-dock-pinned.png)

- `~/.config/mojia/dock.conf`：一行一个 `.desktop` 文件名（`#` 注释）
- Dock 先排 pinned：**没运行也能点，点了直接启动**；运行中的 pinned 图标带高亮
- 其余按 `app_id` 归并的窗口追加在后面（点击激活、右键关闭）

**顺手写了一个 `.desktop` 解析器**（`desktop_entry.rs`）：gtk-rs 的 `gio` crate
并不包含 `GDesktopAppInfo`（那在 `gio-unix` 里），而 M3 的启动器/应用网格反正也要用。
只解析 `[Desktop Entry]` 组，跳过 `Hidden`/`NoDisplay`/非 Application，支持
`StartupWMClass` 匹配（`app_id` 对齐）、`%f/%U` 字段码剥离，6 个单元测试。

实测：点 Dock 里 pinned 的计算器 → 窗口出现（`org.gnome.Calculator / 计算器`）。

## 第六个交付：Alt-Tab 切换器

![switcher](images/m3-switcher.png)

键位由**合成器独占**，UI 由 **Shell** 画，两边通过控制面同步：

| 时刻 | 谁 | 做什么 |
|---|---|---|
| `Mod+Tab` 第一次 | 合成器 | 按 MRU 取当前工作区的窗口列表，`selected=1`，推 `{"event":"switcher",...}` |
| 继续按 Tab | 合成器 | `selected = (selected+1) % len`，再推 |
| **松开修饰键** | 合成器 | 提交：聚焦选中窗口，推空列表 |
| `Esc` / `Enter` | 合成器 | 取消 / 提交 |
| 收到消息 | Shell | overlay 层的 layer surface，横排卡片，选中项高亮；空列表就隐藏 |

为什么键位必须在合成器：客户端拿不到"修饰键是否还按着"这个信息，切换器的开/关完全由
输入状态决定。**Renderer 分工仍然是"合成器管时间轴、Shell 管像素"**。

实测（`Mod=Ctrl`）：

```
Ctrl+Tab   → 打开窗口切换器 len=2 selected=1
（松开 Ctrl）→ 切换器提交 id=2 → 焦点窗口变成 org.gnome.clocks → 切换器 count=0 收起
```

踩到的坑：**XTEST 注入的按键要求嵌套窗口先拿到 X 输入焦点**。不先点一下窗口，
按键会全部落到宿主窗口上，表现就是"按 Ctrl+Tab 毫无反应"，很容易误判成功能没实现。

## 第七个交付：Overview 的应用网格 + 搜索（前半）

![appgrid](images/m3-overview-appgrid.png)

`Mod+A` 打开全屏 overlay：搜索框 + 全部应用图标（`desktop_entry::scan_all()`，本机 121 个），
输入即时过滤，回车启动第一个匹配项，点击图标直接启动，Esc 关闭。

实现要点：

- overlay 用 `KeyboardMode::Exclusive`，合成器在它 commit 之后把键盘焦点交给它，
  所以搜索框能直接打字（这也是为什么"开关状态"必须由合成器掌握）
- 开关消息走控制面：`{"event":"overview","open":bool}`；Shell 关的时候发回
  `{"request":"close_overview"}`
- 每次打开都重新扫一遍 `.desktop`（应用可能刚装上）

实测：`Ctrl+A` → 网格 121 个应用；输入 `calc` → 过滤；回车 → 启动 Calculator 并关闭 Overview。

**注意**：这是 Overview 的前半。后半（工作区缩放 + 窗口缩略图 + 把窗口拖到别的工作区）
需要"自定义场景渲染"——不再把整屏交给 `space::render_output`，而是自己拼元素列表，
用 `RescaleRenderElement` 把窗口纹理缩到缩略图尺寸。这一步同时能解锁窗口尺寸动画和
Dock/切换器里的真缩略图，是 M3 剩下的最后一块硬骨头。

## 第八个交付：自定义场景渲染 + 窗口打开动画

![open animation](images/m3-scene.png)

这是 M3 剩下的关键基建。之前整屏交给 `space::render_output`，现在自己拼元素列表
（`scene.rs`）：

```
背景层 → 底部层 → 普通窗口（可带每窗口变换）→ 顶部层 → 覆盖层 → 光标/吸附预览
```

- 每窗口变换用 `RescaleRenderElement`，**以窗口中心为原点**缩放，
  `loc' = center + (loc - center) * f`，不需要额外的 relocate
- 交给 `OutputDamageTracker::render_output` 做 damage 跟踪
- 动画期间每帧都请求下一帧；动画结束（`tick_animations` 清理）后立刻回到"空闲 0 帧"

第一个使用者是**窗口打开动画**：新窗口从 0.92 缩放到 1.0，160ms、三次缓出。
日志里能看到 9 帧"窗口缩放渲染"，对应 160ms @ 60Hz。

**为什么必须自己做渲染**：窗口一旦只是"一组可变换的元素"，后面就能直接复用——
Overview 的工作区缩略图、Dock 悬停预览、吸附/最大化的尺寸动画，都是同一个缩放原语。

回归验证：吸附（`Mod+←` → `left-half`）、面板、Dock、Alt-Tab、Overview 全部正常；
z 序（Dock 在窗口之上）也正确。

## 第九个交付：尺寸动画 + Overview 窗口缩略图

![thumbs](images/m3-overview-thumbs.png)

### 尺寸动画：延迟 configure

吸附/最大化以前是"瞬间变"：立刻把目标尺寸 configure 给客户端。现在改成：

```
按下 Mod+←
  ├─ managed.rect = 目标矩形（权威几何）
  ├─ 启动 RectAnim { from: 当前矩形, to: 目标矩形, commit_geometry: true }
  ├─ 动画期间：**不 configure**，只把客户端纹理缩放到插值矩形
  └─ 动画结束（tick_animations）→ 才 configure + map 到目标位置
```

日志里能看到 9 帧，`factor` 从 0.992 平滑走到 1.0，目标矩形收敛到 `(0,34,640,688)`
（工作区左半屏）。

`RectAnim` 用三次缓出；`commit_geometry` 区分"纯视觉动画"（打开动画、进出 Overview）
和"需要落实几何的动画"（吸附/还原）。

### Overview 缩略图

`window_transform()` 返回的不再是"缩放倍数"，而是**目标矩形**，场景渲染负责换算：

- 1.0 倍位移 → `RelocateRenderElement(loc, Absolute)`
- 其他倍数 → 解出缩放原点 `O = (target_loc − actual_loc·f) / (1 − f)`，
  交给 `RescaleRenderElement`，一步同时完成缩放与位移

坐标换算写成注释留在 `scene.rs` 里，因为这条公式错了会"跳一下"，很难肉眼定位。

Overview 打开时每个窗口飞到各自工作区的缩略图位置（220ms），关闭时飞回来；
同一工作区的窗口按顺序轻微错开，像叠放的缩略图。Shell 的 overlay 改成**上半屏透明**
（只给下半屏的应用网格铺背景），这样合成器画的缩略图能透出来。

### 跨工作区拖拽

![drag](images/m3-overview-drag.png)

Overview 里可以直接把窗口缩略图拖到别的工作区：

- 打开 Overview 时先把**所有工作区**的窗口都放进 Space（平时非当前工作区的窗口是 unmap 的），
  否则只能看到一个工作区的缩略图
- 按下命中缩略图 → `overview_drag = { id, grab_offset, current }`，
  记录"指针相对缩略图左上角的偏移"，拖动时缩略图严格跟手、不跳
- 拖动期间指针事件由合成器接管，不转发给下面的 overlay/窗口
- 松手 → 按落点算出目标工作区（`overview_workspace_at`）→ 改 `managed.workspace` →
  `normalize_workspaces`（动态工作区会多出一个空工作区）→ 缩略图飞回新位置（160ms）

实测日志：

```
开始拖动窗口缩略图 id=1 from_workspace=0
把窗口拖到别的工作区 id=1 workspace=1
```

### 还没做的

- 缩略图目前是"叠放的卡片"，没有 GNOME 那种大预览 + 窗口标题 + 关闭按钮
- 拖拽时目标工作区框没有高亮（可以用现成的 `SolidColorBuffer` 画个框）

## 下一步（M3 剩余部分）

1. **panel items**：托盘（StatusNotifierItem）、输入法指示（fcitx5/IBus D-Bus）、Vitals、磁盘菜单、农历时钟。
2. **Dock 完整化**：pinned、拖拽重排、自动隐藏、悬停缩略图（`ext-image-copy-capture`）。
3. **桌面图标**（background 层）、**剪贴板历史**（`ext-data-control-v1`）。
4. **Overview** + 自定义场景渲染（顺带补窗口尺寸动画）。
