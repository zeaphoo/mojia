# 06 · M0 实现记录（nested 合成器）

> 状态：**M0 完成，可演示**。约 2000 行 Rust，基于 Smithay 0.7。

## 效果

| 多窗口叠放（Cascade + 焦点/激活状态） | Popup 菜单 |
|---|---|
| ![stacking](images/m0-stacking.png) | ![popup](images/m0-popup.png) |

> 截图是嵌套会话（跑在宿主 GNOME 里的一个窗口），缩放 2x（HiDPI）。

## 怎么跑

```bash
cargo build

# 直接启动，并在里面拉起几个 GTK4 应用：
./target/debug/mojia-comp --command gnome-text-editor --command gnome-calculator

# 或者只启动合成器，再从另一个终端连进去：
./target/debug/mojia-comp
WAYLAND_DISPLAY=mojia-0 gnome-calculator
```

默认快捷键用 **Super**。但 nested 模式跑在 GNOME 里时 Super 会被宿主抓走
（GNOME 的 overlay-key），此时改用 Ctrl：

```bash
MOJIA_MOD_KEY=ctrl ./target/debug/mojia-comp     # 或 --mod-key ctrl
```

| 快捷键 | 作用 |
|---|---|
| `<Mod>+左键拖动` | 移动窗口（任意位置） |
| `<Mod>+右键拖动` | 从右下角缩放窗口 |
| `<Mod>+Q` | 关闭焦点窗口 |
| `<Mod>+Tab` | 切换到下一个窗口 |
| `<Mod>+Escape` | 退出合成器 |

拖动 CSD 标题栏移动窗口、拖动 CSD 边缘缩放、点击聚焦/置顶、`xdg_popup`、
2x 缩放、光标主题、按需重绘（空闲 CPU = 0）——都已可用。

调试：`MOJIA_DEBUG=mojia_comp=trace`（按模块过滤，如 `mojia_comp::grabs=trace`）。

## 实现结构

| 文件 | 职责 |
|---|---|
| `main.rs` | CLI、事件循环、启动客户端 |
| `state.rs` | `Mojia`：Smithay 状态 + `Space<Window>` + 焦点/工作区（后续）逻辑；Wayland socket 与 dispatch 循环 |
| `backend/mod.rs` | `BackendHandle` 门面（目前只有 `request_repaint`），隔离后端 |
| `backend/winit.rs` | nested 后端：winit 事件、输出、渲染提交、帧回调 |
| `input.rs` | 输入分发：键盘（含快捷键过滤）、指针、轴事件 |
| `grabs/move_grab.rs` | 拖动窗口的 pointer grab |
| `grabs/resize_grab.rs` | 缩放窗口的 pointer grab（含 commit 时回填位置，移植自 smallvil） |
| `handlers/xdg_shell.rs` | xdg-shell：新窗口、popup、move/resize 请求、最大化/全屏 |
| `handlers/compositor.rs` | surface commit → 重绘触发 |
| `draws.rs` / `cursor.rs` | 自绘渲染元素：光标（主题图标 + 客户端 cursor surface） |

## 三个踩过的坑（都值得记住）

1. **`display.flush_clients()` 必须跟在 `dispatch_clients()` 后面。**
   `dispatch` 只读请求不发回复；不 flush 的话客户端会一直等，而且它**不会再发新请求**，
   事件循环随之彻底睡死——表现为"客户端连上了但永远没有窗口"，极难定位。
   （本项目最初只是因为首帧恰好晚于客户端连接才侥幸能跑。）

2. **winit/GL 后端的输出必须用 `Transform::Flipped180`。**
   帧缓冲原点在左下，用 `Transform::Normal` 会让整个桌面上下颠倒（文字全部镜像）。

3. **`Space::element_under()` 返回的是"渲染位置"，不是窗口几何位置。**
   对 CSD 窗口它包含阴影留白偏移（这里差了 61x55 逻辑像素）。命中测试用它是对的
   （`window.surface_under(pos - render_location)` 需要它），但**移动/缩放窗口必须用
   `Space::element_location()`**，否则窗口会在拖动开始时"跳"一下。

## 与设计的偏差

| 设计 | 实际 | 原因 |
|---|---|---|
| 快捷键修饰键固定 Super | 可配置（`MOJIA_MOD_KEY` / `--mod-key`） | nested 模式跑在 GNOME 里时 Super 被宿主占用，这是刚需而不是测试补丁 |
| `FrameClock` 帧调度器 | 暂用"脏标记 + 按需 request_redraw" | 足够让空闲 CPU 归零；等 M1 有动画时再引入真正的帧时钟 |
| 无后端门面 | 加了 `BackendHandle` 门面 | 需要在 commit 回调里触发重绘，又不能把后端类型带进 `state` |

## 已知限制（M1 之前的清单）

- **没有 dmabuf/EGL 客户端缓冲**：只有 `wl_shm`，所以纯 GL 客户端（alacritty 等）无法
  建窗；GTK4/Qt 会自动回退到 shm。→ M1 第一件事加 `zwp_linux_dmabuf_v1`。
- **popup 没有键盘 grab**：菜单打开时 Esc 不会只关菜单，也不阻止焦点转移。
- **焦点窗口销毁后键盘焦点不回收**：下次点击才会重建焦点。
- **没有动画、没有吸附、没有工作区**（M1 的主题）。
- **没有 SSD**：只支持 CSD；X11 窗口与无 CSD 的 Wayland 客户端暂时没有标题栏。
- **内存 128MB RSS**（2560x1600 @2x，含 EGL/软件光栅化缓冲），需要观察。
- 输出缩放变化时只重新加载了光标位图，客户端的分数缩放协议还没接。

## 下一步（M1）

1. `linux-dmabuf` + `wl_drm`（否则 GL 客户端不可用）+ 零拷贝路径。
2. 帧时钟 + 动画（窗口移动插值、最大化/全屏过渡）。
3. 吸附（半屏/四分之一）+ 动态工作区 + `Super+1..9`。
4. 焦点栈 / Alt+Tab 覆盖层切换器。
5. `mojia-core` / `mojia-wm` 拆库，把 `state` 里的几何策略搬出去并写单元测试。
