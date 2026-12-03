# 18 · 输入法：`text-input-v3` + `input-method-v2`

> 状态：**打通**。合成器提供两条协议，输入法（本仓库的
> `crates/mojia-ime-wayland`）是普通 Wayland 客户端；`mojia-session` 负责把它拉起来。
> 本文记录"为什么是这样、坑在哪、怎么验"。

## 1. 之前缺的是什么

`docs/16` 的第一条缺口：

> `text-input-v3` + `input-method-v2` —— **中文打不了字**（fcitx5/ibus 完全用不了）。

本来有三条路：

| 方案 | 代价 |
|---|---|
| 内建输入法（合成器进程里跑引擎） | 违背"引擎与前端解耦"；崩溃带走整个桌面；无法用 fcitx5 |
| 实现自定义私有协议 | 只有自家输入法能用，等于把生态关在门外 |
| **实现标准协议** | 一次投入，fcitx5 / ibus / 自研都能接 |

选了第三条。好消息是 smithay 0.7 已经把两条协议的服务端都实现了
（`wayland::text_input`、`wayland::input_method`，后者基于
`wayland-protocols-misc` 的 `zwp_input_method_v2`），我们只做接线。

## 2. 数据流

```
应用（GTK/Qt/Electron）                    mojia-ime-wayland
      │ zwp_text_input_v3                        │ zwp_input_method_v2
      │  enable / set_content_type               │  activate / deactivate
      │  set_surrounding_text / cursor_rect      │  commit_string / set_preedit_string
      ▼                                          ▼
   ┌────────────────────────────────────────────────────────┐
   │ mojia-comp                                             │
   │  · text-input 焦点 == 键盘焦点（smithay 自动）          │
   │  · IM 的 commit/preedit 直接写进聚焦的 text-input       │
   │  · 候选窗：zwp_input_popup_surface_v2，由我们摆位置      │
   └────────────────────────────────────────────────────────┘
```

关键点：**合成器不解析拼音**。它只转发三样东西——按键、提交文本、候选窗表面。

## 3. 合成器侧（mojia-comp）

| 文件 | 干什么 |
|---|---|
| `handlers/text_input.rs` | 两个全局、`InputMethodHandler`（候选窗生命周期 + 父窗口几何）、X11 兜底转发 |
| `state.rs` | `text_input_manager` / `input_method_manager` / `ime_popup` 三个字段 |
| `handlers/mod.rs` | `delegate_text_input_manager!` / `delegate_input_method_manager!` |
| `scene.rs` | 候选窗按"父窗口位置 + 光标矩形"每帧重算并压在最上层 |
| `input.rs` | 快捷键优先，其次才是输入法（见 §4） |
| `mojia-session` | 起会话时等合成器 socket 就绪，按 `org.mojia.ime.enabled-engines` 拉起前端（`--no-ime` 可关、`--ime <路径>` 可覆盖）。清单在 设置 › 输入法 里改，见 docs/22 §16 |

焦点/激活是白送的：`wl_keyboard.enter` 时 smithay 会 `activate` 输入法并给
text-input 发 `enter`；`leave` 时 `deactivate`。所以"点进输入框就能打字"
不需要我们写任何状态机。

## 4. 两个必须自己处理的坑

### 4.1 输入法抓了键盘，X11 应用就没有按键了

`zwp_input_method_v2.grab_keyboard` 在 smithay 里是**一次性、永久**的：
装上之后所有按键都走 `zwp_input_method_keyboard_grab_v2`，而协议里**没有
"把这个键还给应用"的请求**。XWayland 客户端根本没有 `text-input-v3`，
于是它们的按键会被输入法收走然后丢掉（终端里敲不出字）。

处理方式（`handlers/text_input.rs` + `input.rs`）：

1. 用 `TextInputSeat::with_active_text_input` 判断"当前有没有活跃的文本框"；
2. 没有时，合成器在按键过滤器里**直接投递给焦点表面**
   （`KeyboardTarget::key` / `modifiers`），并 `Intercept`，绕开抓取。

于是：输入框里有输入法，没有输入框（含 X11 应用）时按键直达应用。

### 4.2 候选窗的位置

Ime 只负责画，位置由合成器算：
`父窗口 element_location - 窗口几何偏移 + 光标矩形`，再往下让出一个行高。
每帧重算（不是缓存），所以窗口拖动、页面滚动、切换工作区都不需要额外通知。

`zwp_input_popup_surface_v2` 不是窗口：不进 `Space`、不进 Alt-Tab、不参与吸附。

## 5. 安全边界（已知问题）

`InputMethodManagerState::new(..., |_client| true)` —— 现在**任何客户端**都能
抢注成输入法（同一时间只有一个，后来的会收到 `unavailable`）。这在单用户
桌面上与 fcitx5 的模型一致，但理论上意味着"能连 Wayland 就能记录你的按键"。

后续方案（未排期）：

- 只允许持有会话 token 的客户端（和 Shell 组件同一套 `MOJIA_SHELL_TOKEN` 机制）；
- 或者专用 socket + `SO_PEERCRED` 校验可执行文件路径。

## 6. 怎么验

```bash
# 1. 一次编完全部（合成器 + Shell + 输入法）
cargo build

# 2. 起会话（同一个 target/ 下的输入法会被自动拉起）
MOJIA_MOD_KEY=ctrl ./target/debug/mojia-session

# 3. 在里面开 gedit / gtk4-demo，点进输入框，敲 nihao
```

预期：

- 应用里出现带下划线的 `ni hao` 预编辑（text-input 的 `preedit_string`）；
- 光标下方出现候选窗（自绘，不是 GTK 窗口）；
- 空格/数字选词后字符真正进入应用（`commit_string`）；
- 密码框里 `purpose=password` → 输入法强制 ASCII，组词被丢弃，顶栏指示不变
  （Wayland 前端没有顶栏指示器，这块和 GNOME 的差异见 §7）。

只看协议流：

```bash
WAYLAND_DEBUG=1 ./target/debug/mojia-ime-wayland 2>&1 | grep -E "zwp_input_method|zwp_text_input"
```

## 7. 还没做的

| 缺口 | 影响 |
|---|---|
| 顶栏输入法指示器（中/英、候选翻页按钮） | 用户在 mojia 里看不到"现在是中文还是英文"；`mojia-shell` 的 panel 需要加一个 item，走控制面或 D-Bus |
| `content_hint` 的 bitfield 解析 | `wayland-scanner` 生成的类型是 `WEnum`，目前只按 `purpose` 判断密码框；`sensitive_data` / `hidden_text` 提示还没用上 |
| `surrounding_text` / `delete_surrounding_text` | 智能纠错、整句替换用不了（现在是"只追加"） |
| 候选窗跟随输出缩放 | 现在是 1x 绘制，HiDPI 下偏小 |
| fcitx5 / ibus 实测 | 协议已经对上，但没跑过第三方输入法（它们的 popup 用法略有差异） |
| 键盘布局切换（group） | 只用第一个 layout |
