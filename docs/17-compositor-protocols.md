# 17 · 合成器侧补齐：一打日常协议 + 最小化

> 整体盘点（[16](16-gap-analysis.md)）的结论是"缺口不在 UI，在地基"。
> 这篇是**地基第一波**：把日常应用会用到的协议补上，并修掉"看视频会被锁屏"这个真 bug。

## 1. 先修的那个 bug：看视频会锁屏

之前只有"有没有输入"的空闲计时：

```
last_activity + idle_timeout → 锁屏
```

播放器/浏览器**没有任何办法告诉合成器"我在放东西"**，所以：
全屏看视频 5 分钟 → 屏幕锁了。这不是"缺功能"，是每天都会撞上的错误行为。

修法分两部分：

| 协议 | 作用 |
|---|---|
| `zwp_idle_inhibit_manager_v1` | 客户端可以"按住"某个表面，声明"我在忙" |
| `ext_idle_notify_v1` | 反向：客户端想知道"用户空闲了"（屏保、状态上报） |

合成器侧：

```rust
// 客户端 inhibit/uninhibit → 维护 inhibited_surfaces
// 空闲检查时：
if self.idle_inhibited() { self.last_activity = now(); return; }   // 让路
```

**实测**（`mojia-capture-test --inhibit 10` 是我为这个写的测试客户端）：

| 场景 | 结果 |
|---|---|
| 空闲超时 4 秒 + 客户端持有 inhibitor，等 9 秒 | **没有锁屏** ✓ |
| inhibitor 退出后再等 6 秒 | 正常锁屏 ✓ |

> 顺带把 `ext-idle-notify` 也接上了：任何输入都会 `notify_activity`，
> 有 inhibitor 时把 notifier 标记为 inhibited —— 两套语义不会打架。

## 2. 最小化语义

之前 WM 里只有 `Floating / Snapped / Fullscreen`，**没有"最小化"**。
后果不只是"少个功能"：Dock 里点已聚焦的图标毫无反应（GNOME 里这是常见操作）。

实现要点：

- `Managed` 加 `minimized: bool`（**和 `kind` 正交**：最小化一个吸附窗口，
  还原后仍然是原来的吸附几何）
- 最小化 = 从 `Space` 里摘下来（不渲染、不命中测试），但窗口对象和 `Managed` 全保留
- 焦点按 MRU 交给下一个；没有别的窗口就置空（交给顶栏）
- `apply_workspace_visibility` 和 `mru_windows` 都跳过最小化的窗口（不进 Alt-Tab）
- 快捷键 `Mod+H`，控制面 `{"request":"toggle_minimize","id":N}`
- Dock：**点已聚焦的图标 = 最小化**（和 GNOME 的手感一致）

实测：`toggle_minimize` 之后窗口从屏幕消失、Dock 图标还在；再 toggle 一次
原样回来并重新获得焦点。

## 3. 补上的一批协议

| 协议 | 解决的现实问题 | 实现要点 |
|---|---|---|
| `zwp_idle_inhibit_manager_v1` | 看视频不许锁屏 | 维护存活表面集合；空闲检查让路 |
| `ext_idle_notify_v1` | 客户端要空闲通知 | smithay 自带状态机；输入时 `notify_activity` |
| `zwp_pointer_constraints_v1` | 游戏/3D 的指针锁定与限制 | 只在"该表面有指针焦点"时激活；`cursor_position_hint` 直接摆光标 |
| `zwp_relative_pointer_manager_v1` | 相对位移（鼠标视角） | 用绝对位移算 delta 后 `pointer.relative_motion` |
| `zwp_keyboard_shortcuts_inhibit_manager_v1` | 虚拟机/远程桌面抢快捷键 | 客户端一申请就激活；合焦点被抑制时**合成器快捷键全部让路** |
| `zwp_primary_selection_device_manager_v1` | 终端中键粘贴 | smithay 直接提供 |
| `xdg_activation_v1` | 点链接/托盘唤起已有窗口 | 找到窗口 → 必要时切工作区 → 聚焦 |
| `zxdg_decoration_manager_v1` | 装饰归属协商 | 一律回 `ClientSide`（我们只给 X11 画 SSD） |
| `zwp_xwayland_keyboard_grab_manager_v1` | X11 游戏抓键盘 | 默认实现（`keyboard.set_grab`）够用；缺的是 `keyboard_focus_for_xsurface`，已按窗口反查填上 |

**验证方式**（这比"编译过了"更重要）：用 `WAYLAND_DEBUG=client` 跑一个客户端，
把 `wl_registry.global` 里出现的接口名全列出来：

```
wl_compositor  wl_subcompositor  wl_shm  wl_seat  wl_output  wl_data_device_manager
xdg_wm_base  zwlr_layer_shell_v1  zwp_linux_dmabuf_v1  zwlr_screencopy_manager_v1
ext_idle_notifier_v1  zwp_idle_inhibit_manager_v1  zwp_pointer_constraints_v1
zwp_relative_pointer_manager_v1  zwp_keyboard_shortcuts_inhibit_manager_v1
zwp_primary_selection_device_manager_v1  xdg_activation_v1  zxdg_decoration_manager_v1
zxdg_output_manager_v1
```

## 4. 已知限制（诚实清单）

| 项 | 说明 |
|---|---|
| `pointer-constraints` 的**锁定语义** | 我们在 nested 后端拿不到"原始相对移动"，只能用绝对位移算 delta。真机上接 libinput 后应该用 `PointerMotionEvent` 的原始增量 |
| `pointer-constraints` 的限制区域 | 客户端设的 lock region 生效，但我们没有在 `confine` 时裁剪光标位置（smithay 的 grab 会处理大部分情况，未逐场景验证） |
| `keyboard-shortcuts-inhibit` | 一申请就批准，没有"提示用户"这一层（GNOME 会问一次） |
| `xdg-decoration` | 一律回 ClientSide；Wayland 客户端的 SSD 我们不做（X11 才画） |
| `xdg-activation` | 任何客户端都能提权（没有校验 token 是否来自"用户手势"） |
| `primary-selection` | 只做了管理端，没有测试过中键粘贴（需要终端类客户端） |
| `data-control` | 只桥接到 `wl_data_device` 的选中 clipboard；`primary` 传了但没验证（要终端类客户端） |
| `output-management` 的方向 | 报告/接收的都是**用户方向**，DRM 的翻转补偿在后端换算（docs/22 §76.3）；旋转 90° 后画面与输入尚未上真机验证 |
| `ext-idle-notify` | 只接了默认 seat；多 seat 时要在每个 seat 上 `notify_activity` |

## 5. 下一步（地基第一波剩下的）

1. **输入法**（`text_input_v3` + `input_method_v2`）—— 唯一还挡着"中文能不能用"的东西，
   本机有 `ibus-daemon` 可以联调
2. 媒体键（XF86Audio*）+ OSD 音量条
3. Quick Settings 面板（音量/亮度/勿扰/锁屏/关机）
4. 壁纸

---

## 6. 剪贴板管理器：`ext-data-control` + `zwlr-data-control`

### 6.1 之前是什么状况

`wl_data_device`（拖放 + 选区）一直在。但它有个前提：**客户端必须有键盘焦点**
才能拿到 `wl_data_device` 的选区事件。于是这几类东西全都用不了：

- `wl-copy` / `wl-paste`（命令行复制粘贴）
- 剪贴板历史 / 剪贴板管理器
- 密码管理器（它要"复制密码"然后立刻清空剪贴板）

它们要的是"**不需要焦点**，随时能读能写剪贴板" —— 这就是 data-control 协议。

### 6.2 两套实现，同一份状态

| 协议 | 谁在用 |
|---|---|
| `ext-data-control-v1`（标准） | `wl-clipboard` ≥ 2.2、新一点的剪贴板管理器 |
| `zwlr-data-control-v1`（wlroots 老标准） | `wl-clipboard` < 2.2、很多还没迁的工具 |

两个都开了（`handlers/protocols.rs::init_data_control`）。smithay 把它们都桥接
到同一份 `wl_data_device` 选区状态上，所以**不会出现"两个剪贴板"** ——
实测交叉验证过（下面 6.4 的第三条）。

### 6.3 探针：`mojia-capture-test --copy-text / --paste-text`

本机没装 `wl-clipboard`，所以自己写了个最小客户端（`crates/mojia-capture-test/src/clipboard.rs`）。
它做的就是 `wl-copy`/`wl-paste` 那件事：

```
WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --copy-text '你好'   # 当源，等 5 秒
WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --paste-text        # 读当前剪贴板
MOJIA_CLIP_WLR=1 ...                                                          # 强制走老标准
```

### 6.4 实测（xvfb，三个方向）

```
# 1) 空剪贴板
use: ext-data-control-v1
paste: 剪贴板是空的（或者对方没响应）

# 2) ext 写 → ext 读
mimes: text/plain;charset=utf-8
copy: 对方已经取走数据
paste: 23 bytes
你好 clipboard 测试

# 3) 老标准写 → 新标准读（同一份剪贴板，不是两份）
use: zwlr-data-control-v1   (写)
use: ext-data-control-v1    (读)
paste: 14 bytes
cross protocol
```

第 3 条是关键：如果两套协议各接了一份状态，这条必然读不到。

### 6.5 踩到的坑

1. **`delegate_data_control!` 不是 `delegate_wlr_data_control!`**
   —— smithay 的宏名和模块名不一致（模块叫 `wlr_data_control`，宏叫
   `delegate_data_control`，且在 crate 根导出）。找它的时候别被绕进去。
2. **读剪贴板必须先关写端**。`read_to_string` 要 EOF；写完不 drop 写端就永远等。
   探针里 `drop(write_end)` 那一行是必须的。
3. **`PrimarySelectionState` 不是 `Clone`**。想同时给两个 data-control state 用，
   得传引用（`Some(&state.primary_selection_state)`），不能先 clone 一份出来。
