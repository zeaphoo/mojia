# Wayland 前端（`mojia-ime-wayland`）

> 给实现了 `zwp_text_input_v3` + `zwp_input_method_v2` 的合成器用的输入法进程。
> 目前的目标是自家桌面 **MOJIA**，但协议是标准的：任何走同一套协议的合成器
> 都能用（fcitx5 用的也是它）。

## 1. 为什么要有第二个前端

IBus 前端（`mojia-ime-engine`）服务于 GNOME / KDE —— 那里 `ibus-daemon`
存在，候选窗由 Shell 的面板画。MOJIA 没有 `ibus-daemon`，也不想为了输入法
把它拖进来，所以直接走 Wayland 原生协议：

| | IBus 前端 | Wayland 前端 |
|---|---|---|
| 谁拉起进程 | `ibus-daemon` | `mojia-session`（或手动） |
| 按键怎么来 | D-Bus `ProcessKeyEvent` | `zwp_input_method_keyboard_grab_v2` |
| 预编辑怎么显示 | IBus `UpdatePreeditText` 信号 | `set_preedit_string` → 应用自己画 |
| 候选窗谁画 | GNOME Shell 面板 | **我们**（`zwp_input_popup_surface_v2`） |
| 输入逻辑 | `mojia-ime-session` | ← 同一份 |

第三行/第五行是重点：**两个前端共用 `Session`**，所以 Shift 切换、全角标点、
密码框保护、候选分页在任何桌面上行为一致。想改按键语义只改一处。

## 2. 进程结构

```
crates/mojia-ime-wayland/src/
  main.rs    解析参数、加载词典/用户词库、连 Wayland
  app.rs     协议派发：input-method / keyboard grab / popup，按键 → Session → commit
  popup.rs   候选窗：wl_shm + ab_glyph 自绘（不依赖 GTK）
```

候选窗为什么自己画：

1. **快** —— 按键到候选出现之间不该有 toolkit 启动成本；
2. **小** —— 常驻进程不该链接整套 GTK/Cairo；
3. **能定位** —— Wayland 下普通窗口无法自己决定位置，只有
   `zwp_input_popup_surface_v2` 能让合成器把它放在光标下面。

字体优先 `Noto Sans CJK` / `Source Han Sans` / `文泉驿`，都找不到时扫描所有
已安装字体挑第一个能显示「你」的（否则候选窗全是豆腐块）。

## 3. 一次按键的旅程

```
key event（evdev keycode + 修饰键）
   │  xkbcommon: keycode + 8 → keysym，修饰键 → IBus 位掩码
   ▼
Session::key(keysym, state, is_press)   ← 和 IBus 前端同一个函数
   │
   ├─ Action::Forward   → 不处理（合成器会在没有文本框时接管转发）
   ├─ Action::Consumed  → set_preedit_string + commit + 重画候选窗
   └─ Action::Commit(t) → commit_string(t) + 清空预编辑 + commit
```

`commit(serial)` 里的 serial 是"已收到的 `done` 事件数"，协议这么规定的
（见 `input-method-unstable-v2.xml` 的 `commit` 说明）。

## 4. 运行

```bash
# 先准备词典（只要一次）
cargo run -p mojia-ime-cli -- deploy --mini

# 在 MOJIA 会话里（mojia-session 会自动拉起它）
cargo run -p mojia-ime-wayland

# 手动指定数据目录 / 看协议流
MOJIA_IME_DATA_DIR=/tmp/ime-test cargo run -p mojia-ime-wayland
WAYLAND_DEBUG=1 cargo run -p mojia-ime-wayland 2>&1 | grep zwp_input
```

合成器需要同时提供两条协议。检查：

```bash
# 在 MOJIA 会话里
wayland-info | grep -E "zwp_input_method|zwp_text_input"
```

## 5. 已知限制

| 限制 | 说明 |
|---|---|
| 没有顶栏指示器 | 中/英状态只在应用里的预编辑上体现；面板指示器是 `mojia-shell` 的活 |
| 只追加，不替换 | 没实现 `delete_surrounding_text`，所以还不能做"整句替换/纠错" |
| 候选窗固定 1x | 未读 `wl_output.scale`，HiDPI 下偏小 |
| 单键盘 | 只用第一个 layout group，没有切布局 |
| 密码框靠 `purpose` | `content_hint` 的 bitfield 还没解析（`sensitive_data` / `hidden_text`） |

## 6. 和 IBus 前端共存

两者可以同时装、同时跑：IBus 前端由 `ibus-daemon` 拉起，Wayland 前端只在你
手动或 `mojia-session` 启动时跑。它们各自持有独立的 `Session` 和用户词库
（同一个 `~/.local/share/mojia/ime/userdb`），学习结果通过文件共享。
