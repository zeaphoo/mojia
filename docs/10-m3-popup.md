# 10 · M3（一）：popup 打通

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

## 待复验（本轮环境受限）

验证到一半时**宿主桌面锁屏了**（长时间无人操作 + 我发了排队输入），之后所有 XTEST
输入都被锁屏吃掉，所以下面这条没有结论：

- **普通窗口内的下拉菜单**（例如计算器的"基本 ⌄"）在锁屏前的那次测试里没有弹出。
  需要解锁后重跑确认是回归还是当时的环境问题（怀疑点：测试脚本可能留下了按下的修饰键，
  导致每次点击都被当成 `修饰键+拖动`，客户端根本没收到按键）。

复验命令（解锁后）：

```bash
MOJIA_MOD_KEY=ctrl ./target/debug/mojia-comp --shell --command gnome-calculator
# 点计算器的「基本 ⌄」，看是否弹出菜单；日志里应出现
#   mojia_comp::handlers::xdg_shell: 窗口上的新 popup / popup grab 已建立
```

## 下一步（M3 剩余部分）

1. **panel items**：托盘（StatusNotifierItem）、输入法指示（fcitx5/IBus D-Bus）、Vitals、磁盘菜单、农历时钟。
2. **Dock 完整化**：pinned、拖拽重排、自动隐藏、悬停缩略图（`ext-image-copy-capture`）。
3. **桌面图标**（background 层）、**剪贴板历史**（`ext-data-control-v1`）。
4. **Overview** + 自定义场景渲染（顺带补窗口尺寸动画）。
