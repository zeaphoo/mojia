# M4（六）· X11 窗口的服务端装饰（SSD）

> Wayland 客户端（GTK/Qt）自带 CSD，X11 客户端大多**指望 WM 画标题栏**。
> 不给装饰的 X11 窗口就是一块没边、没法拖、没法关的裸画面 —— 这是"能用"和
> "看着像个桌面"之间的差距。

![X11 标题栏](images/m4-ssd-title.png)

## 1. 做了什么

| 元素 | 说明 |
|---|---|
| 标题栏 | 客户区上方一条 26px（`HEADER_HEIGHT`），深色背景 |
| 标题文字 | `ab_glyph` 光栅化成预乘 alpha 位图 → `MemoryRenderBuffer`，左侧 10px 留白；**有中日韩回退字体** |
| 按钮 | 右侧两个 32px 方块：最大化（灰）/ 关闭（红），**悬停变色**，上面有 `□`/`⧉`/`×` 字形 |
| 边框 | 左/右/下 1px 亮边（视觉 + 缩放暗示） |
| 交互 | 拖空白处移动、拖边框缩放、点最大化切换、点关闭关窗口 |

实现只在 `decorations.rs`（约 300 行），合成器其它部分只加了几处钩子：

- `scene.rs`：画窗口之前先画标题栏（`X11Frame::of(window).render(...)`）
- `input.rs`：指针移动时更新悬停高亮；按下时先做一次**装饰命中测试**
- `wm.rs`：`decoration_under()` / `handle_header_click()` / `start_x11_resize()` /
  吸附时给标题栏留位置
- `grabs/x11_resize_grab.rs`：X11 专用的缩放 grab（Wayland 那个依赖 `xdg_toplevel`，
  X11 走 `x11_surface().configure()`）
- `handlers/xwayland.rs`：`property_notify` 里同步标题

## 2. 关键设计：标题栏不是客户端表面

这带来三个后果，每个都要单独处理：

**(1) 命中测试要自己做**
`space.element_under()` 只认客户端表面，标题栏是"凭空画出来的一条矩形"。
所以 `header_under()` 自己按叠放顺序从上往下遍历，拿每个窗口的客户区矩形
算出标题栏矩形再判断。

**(2) 吸附/最大化时必须给标题栏留位置**
客户区仍然由我们 configure。如果标题栏直接盖在客户区上，
最大化后标题栏就跑到工作区外面去了。做法是在 `snap_window()` 里对 X11 窗口
把工作区顶部扣掉 `HEADER_HEIGHT` 再算吸附矩形：

```
工作区:  y=34 ────────────────────────
标题栏:  34 .. 60   ← 合成器画的
客户区:  60 .. 底部  ← configure 给客户端
```

**(3) 窗口移动时标题栏要跟着走**
标题栏位置由"客户区位置"推导（`header_rect(client)`），
所以拖动窗口（`MoveWindowGrab` 改客户区位置）时标题栏自动跟随，不需要额外同步。

## 3. 踩的坑

### 3.1 纯色块的绘制顺序是**反的**

`render_elements` 返回的 `Vec` 里元素顺序与最终绘制顺序相反：

```rust
// 实测：背景放在最后会盖住按钮
vec![background, maximize, close]   // ← 这样按钮会被背景盖掉
```

所以标题文字要先 push、纯色块后 push。这一条是在屏幕上直接看出来的
（anvil 的 SSD 里也是「按钮在前、背景在后」，原来就是这个原因）。

### 3.2 文字要**预乘 alpha**

`MemoryRenderBuffer` 按预乘 alpha 解释 `Argb8888`。直接写 `rgb=白, a=coverage`
边缘会发灰（黑边），必须 `rgb = color * a / 255`。

### 3.3 标题文字不能每次重画都光栅化

`X11Frame` 里缓存了"上次的标题字符串"和位图，标题没变就不重新光栅化；
宽度变了才重建纯色 buffer。否则每帧都要跑一遍字形光栅化 + 纹理上传。

### 3.4 中日韩要回退字体

DejaVu 没有汉字字形，标题里有中文就全是"方框"。做法是**逐字选字体**：
主字体（DejaVu）`glyph_id(ch).0 != 0` 就用它，否则用回退字体
（`arphic-gbsn00lp` 之类的单体 `.ttf`；Noto CJK 是 `.ttc` 合集，
`ab_glyph` 不支持，跳过）。

![中文标题](images/m4-ssd-cjk.png)

### 3.5 按钮字形复用文字光栅化

`×` / `□` / `⧉` 直接当字符用 `ab_glyph` 画（颜色/字号参数化），
不用再引入一套"矢量路径 → 三角化 → GL"的绘图栈。空字形时退化成纯色块。

### 3.6 字体找不到要能降级

按 `DejaVuSans → NotoSans → LiberationSans` 依次尝试，全找不到就打一条 warn
并**只画背景/按钮**（不 panic、不影响窗口可用性）。

## 4. 已知限制

| 项 | 说明 |
|---|---|
| ~~标题实时更新~~ | 已验证：`xprop` 改 `_NET_WM_NAME` → `property_notify` → 标题栏立刻更新（见上图中英文混排） |
| `COMPOUND_TEXT` 标题 | `xclock -title "中文"` 会把 WM_NAME 写成 `COMPOUND_TEXT` 编码，smithay 的 `X11Surface::title()` 只认 `STRING`/`UTF8_STRING`，于是标题为空。正常 GUI 客户端（GTK/Qt）写 `_NET_WM_NAME`（UTF8_STRING）不受影响 |
| 圆角 | 只有直角边 |
| 阴影 | 没画窗口阴影（边界靠 1px 亮边 + 标题栏颜色差） |
| 缩放时的最小尺寸 | 固定 80×60，没有读客户端 `WM_NORMAL_HINTS` 的 min/max |
| 阴影 | 没画窗口阴影（SSD 标题栏和客户区是同样亮度，边界靠颜色差） |

## 5. 实测

| 操作 | 结果 |
|---|---|
| 打开 xclock | 客户区上方出现标题栏，显示 "xclock" ✓ |
| 鼠标移到关闭按钮 | 按钮变亮红 ✓ |
| 点关闭 | 窗口关闭、进程退出 ✓ |
| 拖标题栏空白处 | 窗口跟随移动，标题栏一起动 ✓ |
| 点最大化 | 客户区铺满工作区，标题栏停在工作区顶部（面板下方）✓ |
| 再点一次 | 还原到原来的位置 ✓ |
| 拖右下角边框 | `X11 缩放中 rect=... edges=BOTTOM|RIGHT`，xlogo 从 300×200 变成 375×260 ✓ |
| 输出日志 | `标题栏字体已加载 path=DejaVuSans.ttf`、`命中标题栏 hit=Maximize` 等 ✓ |

![边框缩放](images/m4-ssd-resize.png)

> 缩放要用**真正可缩放**的 X11 客户端验证：`xclock`（固定尺寸）、`zenity` 对话框
> （min==max）都会无视 configure，看起来像"没生效"。`xlogo` 这类普通窗口才能看出来。

> 注意：`xclock` 是**固定尺寸**窗口，它不会接受 configure 放大 ——
> 所以最大化时看起来"客户区没变大"，那是客户端的选择，不是合成器的问题。
> 换 GTK/Qt 的 X11 应用就会正常铺满。
