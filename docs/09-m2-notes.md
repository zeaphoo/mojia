# 09 · M2 实现记录（Shell：顶栏 + Dock）

> 状态：**M2 骨架完成**。新增 `mojia-shell` 进程（GTK4 + layer-shell），
> 合成器补上 layer-shell、工作区（work area）与 Shell 控制面。

![shell](images/m2-shell.png)

> 顶栏：工作区指示（可点）| 日期 + 时钟 | 窗口列表；底部 Dock：运行中的应用（点击激活、右键关闭）。
> 两个窗口分别吸附在左右半屏——注意它们都**避开了顶栏和 Dock**（工作区生效）。

## 本次新增

| 部分 | 内容 |
|---|---|
| 合成器 | `zwlr_layer_shell_v1`（Smithay 自带）：面板/Dock 的映射、独占区、初始 configure |
| 合成器 | **工作区（work area）**：`LayerMap::non_exclusive_zone()` 取代原来的整屏输出，吸附/最大化都按工作区算 |
| 合成器 | 命中测试重写：overlay → top（面板）→ 窗口 → bottom → background，且能识别"可聚焦的 layer surface" |
| 合成器 | layer surface 也发送 `frame callback`（见下面第 1 个坑） |
| 合成器 | **Shell 控制面 IPC**：`$XDG_RUNTIME_DIR/mojia-0.ctl`，行分隔 JSON；推送窗口列表/工作区，接收 activate/close/switch/cycle |
| Shell | 新 crate `mojia-shell`：顶栏 + Dock；GTK4 + `gtk4-layer-shell`；状态从控制面订阅 |
| 构建 | `scripts/setup-deps.sh` 在 `~/.local/mojia` 里编译系统缺失的 `gtk4-layer-shell`；`scripts/env.sh` 提供环境变量 |

## 怎么跑

```bash
sh scripts/setup-deps.sh          # 只跑一次：编译 gtk4-layer-shell 到 ~/.local/mojia
. scripts/env.sh                  # PKG_CONFIG_PATH / LD_LIBRARY_PATH
cargo build

# 一条命令带 Shell 起会话
MOJIA_MOD_KEY=ctrl ./target/debug/mojia-comp --shell

# 或者手动：
./target/debug/mojia-comp
WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-shell
```

shell 也可以用 `MOJIA_DEBUG=mojia_shell=debug` 单独调试；不想要 Shell 就不加 `--shell`。

## 三个坑（都很有代表性）

1. **layer surface 必须收到 `frame callback`，否则 GTK 只画一帧。**
   我们原来只在 `space.elements()`（普通窗口）上发 frame callback。面板/Dock 首次映射时画好了，
   之后所有内容更新（工作区变色、Dock 出图标）都不上屏——现象是"状态日志全对，界面纹丝不动"。
   修法：渲染循环里对每个输出的 `layer_map` 也发 `send_frame`。

2. **`.resizable(false)` 的 GTK 窗口不会被 configure 改尺寸。**
   面板锚定左右、独占 34px，但合成器下发的 configure（宽 1280）被 GTK 忽略，
   窗口一直是内容的自然宽度（223px）。去掉 `resizable(false)` 立刻正常。

3. **layer surface 的初始 configure 必须由合成器在首次 commit 之后发。**
   Smithay 的 `arrange()` 刻意不代发（协议要求）。漏掉的症状是"layer surface 建了、日志也有、工作区也算好了，但永远没图"。
   修法：在 `WlSurface::commit` 里检查 `initial_configure_sent`，没有就 `send_pending_configure()`。

另外一条经验：**独占区要用 `auto_exclusive_zone_enable()`**，否则手写的固定值很容易和窗口实际高度对不上，
表现为"Dock 压住窗口底部几个像素"。

## 架构：三个进程，两条通道

```
mojia-comp ── Wayland（wl_surface / layer-shell）──► mojia-shell 的顶栏与 Dock
     ▲                                                    │
     └──────── unix socket（行分隔 JSON，控制面）──────────┘
```

- **画像素**走 Wayland（layer-shell），合成器不知道面板里有什么，只管按独占区排版；
- **交换状态**走控制面（低频）：窗口列表、焦点、工作区；Shell 发回 activate/close/switch/cycle。

```json
// 合成器 → Shell
{"event":"state","snapshot":{"windows":[{"id":1,"app_id":"org.gnome.Calculator",
  "title":"计算器","workspace":0,"focused":true,"snapped":"left-half"}],
  "workspace":0,"workspace_count":2,"mod_key":"ctrl"}}
// Shell → 合成器
{"request":"switch_workspace","index":1}
```

> 控制面为什么不走 Wayland：这些是低频状态，不值得为它写私有协议；
> 逐帧数据（Overview 进度）才是 M3 私有协议 `mojia_shell_v1` 的用武之地。
> M4 会把这条通道换成 `org.mojia.Wm`（D-Bus），消息结构不变。

## 与设计的偏差

| 设计 | 实际 | 原因 |
|---|---|---|
| layer-shell 在 M2 "自研" | 用 Smithay 自带的 `wlr_layer` | 早就内建了（M0 时误判，已在 docs/02 更正） |
| 私有 Wayland 协议 `mojia_shell_v1` | M2 先用 unix socket JSON | 低频状态用不着 Wayland；M3 Overview 再上私有协议 |
| 顶栏用 libadwaita | 纯 GTK4 + 自写 CSS | 系统里没有 libadwaita；面板这种"自绘小部件"用 CSS 完全够 |
| Dock 有悬停缩略图 | 只有图标 + tooltip | 缩略图需要 toplevel capture（`ext-image-copy-capture`），排 M3 |

## 已知限制

- **面板的 popover 打不开**（GTK popover = xdg_popup，其父是 layer surface，布局/初始 configure 还没打通）。
  工作区点、Dock 图标这类"直接生效"的按钮是好的。
- 面板 item 还很少：只有工作区 / 时钟 / 窗口列表。托盘、输入法指示、Vitals、磁盘菜单、农历都还没做（M3）。
- Dock 没有 pinned 列表、没有拖拽重排、没有自动隐藏。
- 桌面图标（background 层）还没做。
- 没有窗口缩略图（Alt-Tab、Dock 悬停都需要）。
- 多输出未做（面板只会出现在第一个输出）。
- 键盘焦点：点面板会把键盘焦点给面板（`KeyboardMode::OnDemand`），点回窗口才还回去。

## 下一步（M3：让 Shell 真正"像桌面"）

1. **popup 打通**：layer surface 的 xdg_popup 定位 + 键盘 grab（面板菜单全靠它）。
2. **panel items**：托盘（StatusNotifierItem）、输入法指示（fcitx5/IBus D-Bus）、Vitals、磁盘菜单、农历时钟。
3. **Dock 完整化**：pinned、拖拽重排、自动隐藏、悬停缩略图（需要 `ext-image-copy-capture`）。
4. **桌面图标**：background 层 + 文件监视。
5. **剪贴板历史**：`ext-data-control-v1`。
6. **Overview**：私有协议 + 自定义场景渲染（顺带把窗口尺寸动画补上）。
7. **Alt-Tab 切换器**（overlay 层）。
