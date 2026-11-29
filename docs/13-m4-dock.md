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

### 3.2 已知限制：X11 的键盘输入仍未打通

`wl_surface()` 对 X11 窗口返回 `None`（`xwayland_surface` 的关联还没建立），
所以 X11 窗口仍然拿不到键盘焦点 —— `Mod+Q` 关不掉 xclock，但鼠标拖动/吸附正常。
这属于 XWayland 集成待办（需要处理 `XWaylandShellHandler::surface_associated`
并确认 XWayland 侧发过 `set_serial`），记录在这里而不是假装没有。

## 4. 下一步（Shell 侧剩下能 nested 验证的）

- Dock 悬停缩略图（要 `ext-image-copy-capture`，属于合成器新协议）
- 通知操作按钮（`actions`）与按应用分组
- 剪贴板历史（要 `ext-data-control-v1`）
- 自动隐藏的过渡动画（现在是一帧切换；要接入动画框架）
- `intelligent` 模式下"窗口只遮住 Dock 一部分"的边界判定（现在是矩形相交即让位）
