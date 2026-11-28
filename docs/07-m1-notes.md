# 07 · M1 实现记录（可日用 + 吸附/工作区/焦点栈）

> 状态：**M1 完成**。`mojia-core` / `mojia-wm` 两个纯逻辑 crate 落地，24 个单元测试。

## 效果

| 左右半屏吸附（拖动/快捷键都能到） | 拖动时的吸附预览 |
|---|---|
| ![snap](images/m1-snap.png) | ![preview](images/m1-snap-preview.png) |

## 本次新增

| 能力 | 说明 |
|---|---|
| **linux-dmabuf** | 纯 GL 客户端（alacritty 等）现在能建窗；带 feedback 的 v4，取不到渲染节点时退回 v3 |
| **吸附（轻量 tiling）** | 拖到边缘/角落 → 半屏/四分之一，拖到顶部中间 → 最大化；拖动时半透明预览；吸附会记录 `restore` 几何，下次拖动自动"脱开"并保持光标相对位置 |
| **动态工作区** | 末尾始终留一个空工作区，空工作区自动回收；`Mod+1..9` 切换、`Mod+Shift+N` 把窗口搬过去并跟过去、`Mod+PageUp/Down` 顺序切换 |
| **MRU 焦点栈** | `Mod+Tab` / `Mod+Shift+Tab` 在**当前工作区**内按最近使用顺序切换（不跳到看不见的窗口） |
| **焦点回收** | 焦点窗口被销毁时，焦点自动交给当前工作区 MRU 的下一个 |
| **纯逻辑分层** | `mojia-core`（几何）+ `mojia-wm`（吸附/工作区/焦点栈），零 Wayland 依赖、可单测 |

## 快捷键（修饰键 `<Mod>` 默认 Super）

| 快捷键 | 作用 |
|---|---|
| `<Mod>+左键拖动` | 移动窗口；拖到边缘/角落吸附，顶部最大化 |
| `<Mod>+右键拖动` | 从右下角缩放 |
| `<Mod>+← / → / ↑ / ↓` | 左半屏 / 右半屏 / 最大化 / 还原 |
| `<Mod>+Tab`（+Shift 反向） | MRU 切换窗口 |
| `<Mod>+1..9` | 切换工作区 |
| `<Mod>+Shift+1..9` | 把焦点窗口搬到工作区 N 并跟过去 |
| `<Mod>+PageUp / PageDown` | 上一个 / 下一个工作区 |
| `<Mod>+Q` | 关闭焦点窗口 |
| `<Mod>+Escape` | 退出合成器 |

## 架构：分层真正落地了

```
mojia-core   几何（Rect/Size/Point）+ 纯计算                  ← 零依赖
    ▲
mojia-wm     SnapZone/detect_zone/detach_rect、Workspaces、
             FocusStack、Managed（几何+状态纯数据）            ← 只依赖 mojia-core
    ▲
mojia-comp   wm.rs：把策略作用到 smithay 的 Space / xdg-shell   ← 唯一做 IO 的地方
```

| 层 | 职责 | 可测试性 |
|---|---|---|
| `mojia-wm` | 决定"应该是什么几何/状态" | 纯函数 + 24 个单测 |
| `mojia-comp/src/wm.rs` | configure、map/unmap、焦点、工作区可见性 | 需要真实客户端，靠手工/脚本验证 |
| `mojia-comp/src/convert.rs` | 逻辑类型 ⇄ smithay 类型 | 薄转换 |

单元测试覆盖：半屏/四分之一严格拼满（含奇数尺寸与非零原点输出）、角落/边缘判定、脱开吸附时保持光标相对位置、动态工作区数量与夹紧、循环切换、MRU 顺序与过滤、`Managed` 的 restore 语义。

## 集成时踩的坑

**`unset_grab()` 会回调 grab 自己的 `unset()`，顺序错了就会丢数据。**

`MoveWindowGrab` 在鼠标松开时要"读取吸附区域 → 结束 grab → 应用吸附"。一开始写成先 `unset_grab()` 再读区域，结果 `unset()` 里清理预览的代码先把区域清掉了，松手永远不吸附——表现是"预览能显示，但松手窗口不动"。正确顺序是先把区域取出来再 `unset_grab`。

## 与设计的偏差

| 设计 | 实际 | 原因 |
|---|---|---|
| 引入 `trait LayoutEngine` + `arrange()` | 未引入，Stacking 语义直接写在 `mojia-wm` 的具体函数里 | 目前只有一种布局；trait 要等 M5 出现第二个引擎时再抽，避免提前抽象 |
| `mojia-core` 是几何的唯一真相 | 几何仍以 smithay `Space` 为运行时真相，`Managed.rect` 是镜像 | 改成"core 为真相 + 单向推给 Space"要重写渲染循环，收益在 M3（Overview 需要统一几何）时更明显 |
| 动画/帧时钟 | 未做 | 尺寸动画需要自定义场景渲染（`RescaleRenderElement` 包装每个窗口），和 M3 的 Overview 是同一件事，放在一起做更划算 |
| 键盘四分之一吸附 | 未做 | 与 `ctrl`/`alt` 作修饰键的 nested 场景冲突（宿主会抢 Ctrl+Alt+方向键）；四分之一只能靠拖到角落 |

## 度量

| 指标 | 结果 |
|---|---|
| 空闲 CPU | **0 tick / 5s**（按需重绘仍然有效） |
| 常驻内存 | 112 MB RSS（2560x1600 @2x） |
| 单元测试 | 24 通过 / 0 失败（`cargo test --workspace`） |
| clippy | 0 warning（`--workspace --all-targets`） |

## 已知限制（下一个里程碑的入口）

- **窗口尺寸动画**没有：吸附/最大化是瞬间改变几何。需要自定义场景渲染（见上表）。
- **工作区切换没有动画**，也没有 GNOME 那种工作区垂直排布/总览。
- **没有 SSD**：X11 窗口、无 CSD 的 Wayland 客户端暂时没有标题栏。
- **没有 popup 键盘 grab**：菜单打开时 Esc 不会只关菜单。
- **dmabuf v3 回退路径未实测**（当前机器能拿到渲染节点，走的是 v4）。
- **`Mod+Q` 之外没有窗口菜单**；没有"双击标题栏最大化"。
- 多输出未做（几何与工作区都按单输出写，但类型已经按 `output_rect()` 取，改动面不大）。

## 下一步（M2：Shell 化）

1. `zwlr_layer_shell_v1` 接入（Smithay 自带），起 `mojia-shell`：顶栏 + 壁纸。
2. 私有协议 `mojia_shell_v1`（含 token 鉴权）+ `org.mojia.Shell` D-Bus。
3. 启动器：`.desktop` 解析 + 应用索引 + `xdg-activation`。
4. `mojiactl`：列出窗口、切工作区、切布局、截图。
5. 顺手补：窗口尺寸动画（配合自定义场景渲染）、popup grab、双击标题栏最大化。
