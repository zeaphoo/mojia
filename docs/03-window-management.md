# 03 · 窗口管理设计（默认 Stacking，Tiling 可选）

## 1. 为什么需要抽象

GNOME（stacking）与 Hyprland/niri（tiling）的本质差异不在于"窗口怎么摆"，而在于**谁决定几何**：

- Stacking：**客户端/用户**决定位置与大小，合成器只做约束修正（吸附、最大化、边界）。
- Tiling：**布局算法**决定几何，客户端没有位置话语权（`configure` 直接下发）。

所以抽象点不是 `arrange()` 一个函数，而是「几何所有权」+「能力集」。

## 2. 布局引擎 trait

```rust
// mojia-wm
pub struct LayoutCaps {
    pub client_positioned: bool,   // 客户端可自定位（stacking: true, tiling: false)
    pub free_resize: bool,
    pub snap_edges: bool,          // 边缘吸附
    pub maximize: bool,
    pub minimize: bool,            // tiling 下常为 false
    pub stack_windows: bool,       // 允许重叠
    pub overview_layout: OverviewKind,
}

pub trait LayoutEngine: Send {
    fn kind(&self) -> LayoutKind;              // Stacking | Tiling(Master) | Tiling(Scroller) | Tiling(Dwindle)
    fn caps(&self) -> LayoutCaps;

    /// 计算某个工作区的最终几何。纯函数式：输入不变则输出不变。
    fn arrange(&mut self, ctx: &ArrangeCtx<'_>, out: &mut Vec<(ToplevelId, Rect)>);

    /// 用户/客户端意图，返回被接受的动作（可能被策略拒绝，例如 tiling 下拒绝 move）
    fn on_request(&mut self, req: LayoutRequest, ctx: &ArrangeCtx<'_>) -> Vec<WmEffect>;

    /// 新窗口的初始位置策略（stacking: 层叠偏移 + 居中；tiling: 插入点）
    fn placement(&self, ctx: &ArrangeCtx<'_>) -> Placement;
}
```

`arrange` 必须**幂等 + 可重放**（同样的 `World` 输入得到同样的输出），这让窗口管理逻辑可以完全脱离 Wayland 单测，并且支持"录制-回放"调试。

## 3. 共同模型

```
Output
 └── Workspace (Vec, 每个 output 一组)
      └── Toplevel*
           ├── state: Unmapped | Pending | Floating | Snapped(Zone) | Maximized | Fullscreen | Minimized
           ├── z: ZOrder（叠放次序，仅 stacking 有意义）
           └── focus_rank: usize（最近使用次序，全局维护）
```

工作区策略：默认**动态工作区**（`dynamic-workspaces`）：最后一个工作区被占用时追加一个空工作区，空工作区自动回收（与 GNOME 一致）。固定数量作为可选配置。

## 4. Stacking 引擎（默认）

与 GNOME/Mutter 对齐的行为集合：

| 行为 | 说明 |
|---|---|
| 自由定位 / 拖动 | 合成器接收 `move` grab，delta 应用，松手后可选吸附 |
| CSD 边缘 resize | 客户端因 CSD 有不可见 resize 边框，需按 `xdg-decoration`/`_GTK_SHOW_WINDOW_MENU` 等规则做边缘命中（参考 Mutter 的 `MetaFrame` 逻辑），窗口阴影额外扩展命中区 |
| 边缘吸附（轻量 tiling） | 拖到左/右 → 半屏；到顶部 → 最大化；`Super+←/→/↑/↓` 快捷键；四分之一需 `Super+Ctrl` 组合 |
| 最大化 / 全屏 | 全屏需拒绝其他窗口覆盖（z-order 置顶 + 独占输出），动画为几何插值 |
| 模态对话框 | `transient_for` 的窗口跟随父窗口、居中于父窗口、父窗口不可聚焦 |
| 焦点 | click-to-focus 默认；`focus-follows-mouse` 可配；焦点栈用于 Alt+Tab |
| 智能放置 | 层叠偏移 + 避开已占用区域；记住 app 的"上次尺寸"（GNOME 的 `MetaWindow` 会记忆 size hints） |
| 分组 | 不做 tab group / 窗口分组（GNOME 也没有） |

Z-order / 焦点规则（顺序即优先级）：

```
锁屏 > 全屏独占 > 模态对话框(父) > Shell 弹层(layer-shell overlay/top) > 普通窗口 > Shell 面板(layer-shell top) > 壁纸(bottom)
```
普通窗口内部：最近聚焦的在上层（GNOME 行为）。

## 5. Tiling 引擎（可选）

三个实现，共用一个 `TilingLayout` 内部树结构：

| 变体 | 语义 | 类比 |
|---|---|---|
| `Master` | 主区域 + 侧栏堆叠，比例可调 | dwm / XMonad Tall |
| `Scroller` | 水平无限滚动的列，每列宽度独立 | niri |
| `Dwindle` | 二分分割，按比例递归 | Hyprland 默认 |

Tiling 下的关键取舍：

- `caps.client_positioned = false` → 忽略客户端的 move/set_position 请求，`configure` 直接给几何。
- `minimize` 无意义 → 快捷键改为"移到暂存区（scratchpad / hidden workspace）"。
- 窗口尺寸约束（min/max）与布局冲突时的回退：**优先满足客户端的 min size**，布局树按剩余空间重排（而不是强行裁剪），必要时把窗口溢出到下一列。
- 浮动例外：`transient_for` 对话框、`xdg-popup`、固定尺寸窗口始终浮动（`floating: true` 白名单）。

## 6. 切换与共存

```
配置：org.mojia.wm.layouts = { "eDP-1": "stacking", "HDMI-1": "tiling-master" }
快捷键：Super+Shift+L 循环当前 output 的布局引擎
```

- 策略**以 output 为单位**（DR-7），因此"一个屏 tiling + 一个屏 stacking"天然可行。
- 切换时执行一次 `reconcile`：把窗口几何从旧引擎语义迁移到新引擎（例如 tiling → stacking 保留当前几何作为浮动起点）。
- 布局引擎是无状态的纯策略（状态只在内部树里），切换不丢窗口，只丢 tiling 树的划分比例（可持久化）。

## 7. 窗口生命周期状态机

```
                 ┌──────────┐   map    ┌─────────┐
  new xdg_toplevel│ Unmapped ├─────────►│ Pending │ (已发首个 configure，等 ack)
                 └──────────┘          └────┬────┘
                          first commit     │
                                            ▼
                                     ┌─────────────┐
        ┌───────────────────────────►│  Managed    │◄──────────────┐
        │   unminimize                └──────┬──────┘  unmaximize   │
        ▼                                     │ maximize/fullscreen│
   ┌──────────┐                          ┌────▼─────┐  ┌──────────┐ │
   │Minimized │                          │Maximized │  │Fullscreen├─┘
   └──────────┘                          └──────────┘  └──────────┘
                                            unmap/destroy → 从 World 移除，焦点移交给 focus_rank 下一个
```

三条硬规则：

1. **`Pending` 期间绝不做几何动画**：客户端可能拒绝初始 configure，动画会抖。
2. **`configure` 序列单线程化**：每次尺寸变更递增 `serial`，收到 `ack` 前的再次变更是"合并"而非排队（避免 configure 风暴）。
3. **`unmap` 与 `destroy` 区分**：X11 应用会 unmap/remap（如虚拟桌面切换），不能当作销毁。

## 8. 边界情况清单（必须写测试）

| 情况 | 处理 |
|---|---|
| 窗口在工作区 A，A 被删除（动态工作区回收） | 窗口迁移到相邻工作区，保持 focus_rank |
| 拖动时 output 热插拔 | 取消 grab，窗口迁到主 output 并 clamp 几何 |
| 客户端拒绝 `configure`（固定尺寸） | 布局按客户端尺寸重排，记录 warning |
| 全屏窗口 + 通知弹出 | 通知走 layer-shell overlay 但受"全屏抑制"策略约束（可配置） |
| 分数缩放切换 | 全量重排 + 重新生成窗口纹理缩放，Shell 面板重新布局 |
| 窗口大于工作区（移动自大屏） | 按比例缩小到工作区（stacking）/ 布局重新分配（tiling） |
| `xdg_popup`/`subsurface` 跨窗口边界 | 不受窗口裁剪，需单独收集进场景的 popup 层 |
| 窗口 map 后立即 destroy（闪退） | `Pending` → 直接移除，不发 configure 之后的副作用 |
| Alt+Tab 时窗口正在动画 | 焦点立即切换，动画只影响视觉 |

## 9. 输入与几何交互的归属

| 交互 | 处理者 | 备注 |
|---|---|---|
| 拖动标题栏 / `Super+拖动任意位置` | 合成器（`move` grab） | 客户端收到 `xdg_toplevel.move` 后由我们服务器端实现，不用客户端的交互式 move |
| CSD 边缘 resize | 合成器（`resize` grab） | 需要 `xdg_toplevel.resize` 服务端实现 + 边缘命中扩展 |
| 内容区点击 | 转发给客户端 | grab 期间屏蔽 |
| 滑动切换工作区 | 合成器（手势） | 动画由合成器驱动 |
| Overview 拖拽窗口 | 合成器 grab，Shell 提供落点 | 见 02 §6 |

> **实现现状（M1）**：本文的 `trait LayoutEngine` 与 `capabilities()` 还没落地——目前只有
> Stacking 一种语义，直接以 `mojia-wm` 里的具体函数实现（`detect_zone` / `Managed::apply_snap` /
> `Workspaces` / `FocusStack`）。等 M5 引入第二个引擎（Tiling）时再抽 trait，避免提前抽象。
> 几何的运行时真相仍在 smithay `Space` 里，`Managed.rect` 是镜像；M3（Overview 需要统一几何）
> 时再改成"core 为真相、单向推给 Space"。

## 10. 可测试性（这是设计的一部分，不是附加项）

```rust
// 纯逻辑测试示例
let mut wm = Wm::new(LayoutKind::Stacking);
wm.apply(WmCommand::Map { id: a, size: (800, 600), .. });
wm.apply(WmCommand::Map { id: b, size: (800, 600), .. });
wm.apply(WmCommand::Snap { id: b, zone: SnapZone::Right });
assert_eq!(wm.rect_of(b), Rect::new(960, 0, 960, 1080));   // 1920x1080
assert_eq!(wm.rect_of(a), Rect::new(0, 0, 800, 600));      // 未被挤压
assert_eq!(wm.focus(), b);
```

属性测试：随机 200 个窗口的 map/move/resize/snap 序列 → 断言"没有窗口几何超出工作区"、"没有两条相同 z 层级的窗口在 stacking 下出现镜像重叠"等不变量。
