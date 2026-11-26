# Linux 前端选型：IBus vs 自绘候选窗

记录做出 "Linux 首发走 IBus、GNOME 优先、暂不自绘候选窗" 这一决定的依据。
若将来要支持 fcitx5 / 自绘 UI，从这里接着讨论。

## 关键认识

"用 IBus 还是自绘" 不是同一维度的二选一：

- **按键与文本注入**：Linux 上必须通过某个 input method 框架（IBus / Fcitx5 /
  `zwp_input_method_v2`）才能作用于任意应用。
- **候选窗**：只是这个框架之上的一层 UI，可以交给框架面板，也可以自己画。

也就是说"自绘候选窗" = "自己实现/接管前端"，不等于省掉 IBus。

## 三条路线

### 1. 纯 IBus 引擎（选定）

- 只发 `UpdatePreeditText` / `UpdateLookupTable` / `CommitText`。
- 候选窗由 panel 画：GNOME 下是 gnome-shell，其他桌面是 `ibus-ui-gtk3`。
- 优点：GNOME Wayland 上几乎唯一可行；所有 toolkit 通吃；定位/多屏/HiDPI
  由面板处理；工作量最小。
- 代价：候选窗样式不可控；做不了 emoji picker、皮肤、动画等富 UI。

### 2. Fcitx5 addon（将来要自绘时再考虑）

- core 编进 fcitx5 addon，候选窗用它的 classic UI（Wayland 下 layer-shell，
  能贴光标）+ 主题。
- 中文输入法在 Linux 的事实标准（Rime、搜狗）。
- 代价：addon API 是 C++，Rust 需要 cxx/FFI；**GNOME Wayland 是短板**，
  Mutter 对 `zwp_input_method_v2` / input-popup-surface 支持差。

### 3. 自己实现 IM 前端 + 自绘窗

- 等于重写一个 fcitx5，工作量以人年计。
- 候选窗贴光标依赖 `zwp_input_popup_surface_v2`，目前只有 wlroots 系和部分
  KWin 支持，GNOME 没有。
- 只在"只支持 Sway 类环境"时才有意义。

## 决定性约束

1. **Wayland 没有全局坐标**：自绘窗要贴光标必须靠 compositor 提供的
   popup surface，桌面碎片化严重。IBus/Fcitx5 已经解决了这块。
2. **GNOME 不允许替换 panel**：gnome-shell 自己实现
   `org.freedesktop.IBus.Panel`，所以"IBus 收键 + 自绘候选窗"在 GNOME 上
   走不通。
3. **Flatpak/Snap 沙箱**：私有 Unix socket 在沙箱里不可达；IBus/Fcitx5 能用
   是因为走总线。这也是删掉 tapkey 私有 socket daemon 的硬性理由。
4. **跨平台复用的是 core，不是前端**：Rime 的形态 = librime + 每平台一个壳
   （Weasel/TSF、Squirrel/IMKit、fcitx5-rime、ibus-rime）。

## 因此

- Linux：`yunshu-engine` 作为 IBus 组件，一个进程多个 Engine 对象。
- 不自绘候选窗；候选窗样式跟随桌面。
- 将来若必须自绘：优先做 **fcitx5 addon**（KDE/Sway），GNOME 继续用 IBus
  面板；两条前端共享同一份 core。
- Windows/macOS 后续各自做 TSF / IMKit 薄壳，候选窗优先用系统组件。

## 何时重新评估

- 产品明确要求品牌化候选窗；
- 目标桌面转向 KDE/Sway；
- GNOME 开始支持第三方 input popup surface（届时纯 Wayland 自绘才可行）。
