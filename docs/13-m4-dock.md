# M4（五）· Dock 自动隐藏 + 拖拽重排

> 两项都需要"跨进程配合"或"GTK 拖放"，各自踩到的坑不一样，
> 但共同点是：**合成器不参与的地方，Shell 自己要能独立验证**。

## 1. 自动隐藏（策略由 Shell 下发，行为由合成器执行）

Dock 是"带角色的组件"（见 docs/08 §4.1），它的显示/隐藏会影响：

| 影响面 | 处理 |
|---|---|
| 渲染 | `Component.hidden = true` 时 scene 跳过（不是"画到屏幕外"那么糊） |
| 工作区（reserved） | 隐藏时 `component_reserved()` 不再给它留底部空间 → 最大化窗口铺满 |
| 命中测试 | 隐藏时把它在 `Space` 里挪到输出下方（屏幕外），指针不可能命中 |
| 状态切换后 | 调 `refresh_work_area()` 重排所有最大化/吸附窗口 |

策略有三种（`~/.config/mojia/dock.conf` 里的 `autohide=`）：

| 值 | 行为 |
|---|---|
| `never` | 一直显示 |
| `intelligent`（默认） | **有窗口压到 Dock 区域时隐藏**，否则显示（Ubuntu Dock 的手感） |
| `always` | 一直隐藏，指针贴到屏幕下边缘 2px 才出来 |

职责划分：

- **Shell**：读 `dock.conf`，启动时发 `{"request":"set_dock_autohide","mode":"..."}`
- **合成器**：持有策略、判断"该不该让位"（只有它知道窗口几何和指针位置）、
  唤出/收起（`reveal_dock_if_needed` 在每次指针移动时先跑一遍）

![自动隐藏唤出](images/m4-dock-reveal.png)

> 为什么要合成器做：Shell 拿不到"指针在屏幕哪个位置"（它只知道自己的表面），
> 也不知道窗口几何。这正是"合成器管时间轴与输入、Shell 只画像素"（DR-2）的又一个例子。

**实测**：`always` 模式下 Dock 立即消失，指针移到屏幕最下沿 2px 后出现；
`intelligent` 模式下无窗口覆盖时保持显示（覆盖时隐藏走同一个 `set_dock_hidden` 路径）。

## 2. 拖拽重排 pinned 项

![拖拽重排](images/m4-dock-reorder.png)

- 每个 pinned 图标的**外层容器**上挂 `GtkDragSource`（内容 = `.desktop` 文件名）
  和 `GtkDropTarget`（接受 String）
- 拖 A 到 B 上 = 把 A 插到 B 前面；立刻写回 `dock.conf` 并重建 Dock
- 只有 pinned 项可重排（运行中的临时图标没有稳定身份）

实测：把 TextEditor 拖到 Calculator 上 → Dock 顺序变成 `TextEditor, Calculator`，
`dock.conf` 同步写成同样的顺序。

## 3. 这轮踩的坑

### 3.1 X11 窗口的"焦点判定"不能用 `toplevel()`

`focus_window` 原来用 `window.toplevel()` 取键盘焦点表面。X11（XWayland）窗口
**没有 toplevel**，于是 `focused_surface = None` —— X11 窗口永远拿不到键盘焦点。

改成 `WaylandFocus::wl_surface()`（同时覆盖 Wayland 与 X11）：

```rust
use smithay::wayland::seat::WaylandFocus;
let focused_surface = window.wl_surface().map(|s| s.into_owned());
```

> 顺带一个教训：中途为了"减少无谓 publish"加过一条"焦点变了才 publish"的优化，
> 结果 X11 窗口的焦点判定为 `None == None`，**X11 窗口直接从快照/Dock 里消失了**。
> 已经回滚 —— 正确的省事办法在 Shell 侧（快照没变就不重建控件）。
> 教训：*优化要挑"观测不到副作用"的地方；焦点这种跨后端的判定，先别动。*

### 3.2 X11 的键盘输入：三个独立环节，缺一个就打不了字

X11（XWayland）窗口打不了字，其实是三件事叠在一起，逐个修完才行：

**(1) 关联是异步的** —— `X11Surface::wl_surface()` 在 `map_window_request` 时还是
`None`，17ms 后 XWayland 才通过 `xwayland_surface.set_serial` 完成关联。
那时 `register_window` 早已把键盘焦点设成 `None` 了。修法：实现
`XWaylandShellHandler::surface_associated`，关联完成后如果这个窗口"该有焦点"
（焦点栈栈顶），补设一次。

**(2) 光设 `wl_surface` 焦点，X 服务器里的输入焦点不会变** —— smithay 只在
`KeyboardTarget for X11Surface::enter` 里做 `XSetInputFocus`（GloballyActive 时还要
发 `WM_TAKE_FOCUS`）。而我们的 `SeatHandler::KeyboardFocus = WlSurface`
（`PopupManager::grab_popup` 写死了这个约束，改不成自定义枚举），于是那条实现
永远走不到。修法：`focus_window` 里对 X11 窗口额外调一次
`KeyboardTarget::<Mojia>::enter(&x11, ...)` —— 它除了发 `XSetInputFocus`，
还会给 wl_surface 补一次 enter（对客户端幂等）。

**(3) `close_focused` 只认 `toplevel()`** —— 所以 `Mod+Q` / Dock 菜单的"关闭"
对 X11 应用是黑洞。修法：抽出 `state::close_window()`，X11 走 `x11_surface().close()`。

**验证方式**（值得记下来，因为 X11 这边没有 `WAYLAND_DEBUG` 可用）：

| 想确认 | 手段 |
|---|---|
| X 服务器里的输入焦点到底是谁 | 20 行 C：`XGetInputFocus`（`gcc xfocus.c -lX11`）。python-xlib 在 :0 上会因为 randr 扩展初始化报错 |
| 按键有没有进到 X11 客户端 | `zenity --entry`（**必须 `GDK_BACKEND=x11`**），点进输入框敲字看有没有出现 |
| 关窗口 | `Mod+Q` 或 Dock 右键"×"，然后 `pgrep` 看进程还在不在 |

> **踩空的一次**：一开始用 `xev` 验证，`KeyPress` 一直是 0，看起来像"还是没修好"。
> 实际原因是 `xev`/`xclock` 这类老 X 工具**不设 WM_HINTS**，smithay 的 `InputMode`
> 判定为 `None` 就直接跳过了 `XSetInputFocus`（它们本来也不接受键盘输入）。
> 换成 zenity（正常 GUI 应用）后立刻就能打字了。
> 教训：**测试客户端要选"真的会接受键盘输入"的那种**，否则会把自己的修复误判成失败。

## 4. 下一步（Shell 侧剩下能 nested 验证的）

- Dock 悬停缩略图（要 `ext-image-copy-capture`，属于合成器新协议）
- 通知操作按钮（`actions`）与按应用分组
- 剪贴板历史（要 `ext-data-control-v1`）
- 自动隐藏的过渡动画（现在是一帧切换；要接入动画框架）
- `intelligent` 模式下"窗口只遮住 Dock 一部分"的边界判定（现在是矩形相交即让位）
