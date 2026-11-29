# M4（三）· 锁屏：自研锁定协议 + PAM 认证

![锁屏](images/m4-lock.png)

> 状态：已完成并在 nested 会话里实测（锁定 / 密码校验失败 / 解锁 / 快捷键屏蔽）。
> 前置阅读：[08-shell-components.md](08-shell-components.md)（组件机制）、
> [docs/02-architecture.md](02-architecture.md) §7（控制面 IPC）。

## 1. 为什么不用 `ext-session-lock-v1`

上游协议 `ext-session-lock-v1` 的要点是：**锁屏表面由合成器持有所有权**，
客户端（锁屏 UI）只是把 buffer 画上去，客户端一旦崩溃合成器就把表面销毁并保持锁定。
我们的 Shell 是 GTK 程序，要用这个协议得有客户端实现（`gtk4-session-lock` 那类），
而它同样依赖 `gtk4-layer-shell` 的劫持手法（见 DR-11）—— 我们已经决定不碰。

于是自己实现**等价语义**，核心只有一条：

> **锁定的权威在合成器，不在 Shell。** Shell 只是"画锁屏界面"的那个组件。

## 2. 状态机

```
            Mod+L / {"request":"lock"}
   ┌────────┴────────┐
   │  locked = false │ ──────────────► locked = true
   └────────▲────────┘                     │
            │                              │ 发布 {"event":"lock","locked":true}
            │                              ▼
            │                       Shell 显示锁屏窗口
            │                       （标题 mojia:<token>:lock → 提升为 Lock 组件）
            │                              │
            │                       Shell 收密码 → PAM 认证
            │                              │ 通过
            │                       {"request":"unlock"}
            └──────────────────────────────┘
```

关键设计点：

| 决定 | 原因 |
|---|---|
| 锁定状态存 `Mojia.locked`（合成器内） | Shell 崩了/被杀了依然是锁定状态 —— **宁可变黑屏也不能露出窗口** |
| 锁屏窗口销毁 ≠ 解锁 | 只有 `unlock` 请求能解锁；销毁窗口只意味着"没人画锁屏了"，scene 这时什么都不画 |
| 解锁请求走控制面 socket | socket 在 `$XDG_RUNTIME_DIR/mojia-0.ctl`，目录 0700，别的用户发不进来 |
| 锁屏窗口靠标题 token 认领 | 和面板/Dock 同一套机制，别的客户端没法冒充锁屏（也不能用假锁屏把你锁在外面） |

### 渲染

`scene.rs` 的第一条分支：

```rust
if components.locked {          // 合成器状态，不是"有没有锁屏窗口"
    if let Some(lock) = components.lock_component() { 画它 }
    return elements;            // 别的什么都不画
}
```

所以锁定后壁纸层、普通窗口、面板、Dock 全部消失，只剩锁屏（没有锁屏窗口时是全黑）。

### 输入

- **键盘**：`on_keyboard` 里锁定后直接 `FilterResult::Forward`，
  合成器快捷键**全部失效**（包括 `Mod+Escape` 退出、`Mod+Q` 关窗、`Mod+1..9` 换工作区）。
  不塞 `Intercept` 是因为密码还得打进密码框。
- **指针**：`on_pointer_button` 里锁定后只把事件转给当前焦点表面，
  不做"点哪聚焦哪"——锁屏下面的窗口还在 `Space` 里（只是不渲染），
  让它抢到焦点就等于绕过锁屏。

## 3. PAM 认证（`mojia-shell/src/pam.rs`）

没有引入第三方 crate：PAM 应用侧 ABI 只有 4 个函数 + 1 个对话回调，手写 FFI 更可控。

```rust
pam_start("login", user, &conv, &mut handle)
pam_authenticate(handle, 0)
pam_acct_mgmt(handle, 0)      // 认证通过 ≠ 能用：账户可能过期/被锁/密码要改
pam_end(handle, status)
```

- 服务名用 `login`（`/etc/pam.d/login`），和 `su`/`login` 同一套策略，
  指纹/faillock/密码有效期这些系统配置自动生效。
- **对话回调必须用 libc 的 `calloc`/`strdup` 分配响应**：PAM 约定由它 `free()`
  回收，用 Rust 的 `String`/`Box` 会因为分配器不同而崩。
- `pam_authenticate` 是**阻塞**的（读 `/etc/pam.d`、跑 pam_unix、可能调辅助进程，
  本机实测 4s 左右），所以放独立线程，结果通过 `async_channel` 回 GTK 主线程。

### 坑：不要用 `pam_strerror` 的文本做判断

第一版写的是 `if message.contains("Authentication failure")`。中文环境下
`pam_strerror` 返回的是**本地化文本**（"认证失败"），判断直接失效，
用户看到的是一句生硬的"认证失败"而不是"密码错误，请再试一次"。

改法：`AuthError { code, message }` 保留错误码，按 `code` 判断
（`PAM_AUTH_ERR`=6 / `PAM_CRED_INSUFFICIENT`=7 / `PAM_MAXTRIES`=11），
文案自己写。**任何"靠错误字符串匹配"的地方都是定时炸弹。**

## 4. UI（`mojia-shell/src/lock.rs`）

- 深色渐变背景（不画壁纸：锁定时合成器连壁纸层都跳过了）
- 圆形头像 + 大号时钟（每秒刷新，不可见时不重绘）+ 用户名
- `GtkPasswordEntry`（带 peek 图标）+ "解锁"按钮
- 失败：红色提示"密码错误，请再试一次"，清空输入并重新聚焦
- 验证中：输入框与按钮置灰，提示"验证中…"

### 坑：头像用 `border-radius: 50%` 会变椭圆

`GtkImage` 加 padding 后宽高不相等，`50%` 圆角就画成了椭圆。
改成固定 `104x104` 的 `GtkBox` 当底、圆角写死 `52px`。

### 坑：密码框打不进字（M4 组件化回归，影响所有 Shell 组件）

现象：锁屏界面完整显示、密码框有光标，但**敲键盘毫无反应**；概览的搜索框同样打不进字。
（用户实际就是撞到这个：无法输入密码，所以没法验证解锁。）

排查过程（值得记，because 第一版判断全错）：

| 步骤 | 结论 |
|---|---|
| 合成器日志 | 按键确实"转发给锁屏"了 —— 但这只说明合成器认为焦点在那个表面上 |
| `WAYLAND_DEBUG=client` | 客户端**收到了** `wl_keyboard.enter` 和后续 `wl_keyboard.key` |
| GTK 侧捕获阶段控制器 | 收到按键了（气泡阶段看不到，是被 GtkText 消费掉了，别被骗） |
| 查 `is_active()` | **false** —— 根因在这 |

根因：组件是普通 `xdg_toplevel`，我们只调了 `keyboard.set_focus` 而**从没发过
`activated` 状态**。GTK/GDK 对"未激活的 toplevel"会丢弃按键（也画不出焦点环）。

修法（三条，缺一不可）：

```rust
// 1) 焦点 + 激活一起发
toplevel.with_pending_state(|s| s.states.set(xdg_toplevel::State::Activated));
toplevel.send_pending_configure();
keyboard.set_focus(self, Some(surface), serial);

// 2) present() 之后再 grab_focus（在 map 信号里）
window.connect_map(|_| prompt.grab_focus());

// 3) 每次 commit 重新确认一次（GTK 内部会重排焦点控件）
```

改完之后概览搜索、锁屏密码框都正常了（`fire` 能过滤应用网格，`ab`+退格+`xyz` 能打进密码框）。

### 坑：显隐只信合成器

认证通过后**不立刻隐藏界面**，而是等合成器的 `{"event":"lock","locked":false}`。
否则会出现"界面已经没了但合成器还以为锁着"（或反过来）的错位帧。

## 5. 实测记录（nested，Ctrl 作为 Mod）

| 步骤 | 结果 |
|---|---|
| `Ctrl+L` | 面板/Dock/窗口全部消失，只剩锁屏界面 ✓ |
| 输入乱码密码 + 回车 | 约 4s 后红色提示"密码错误，请再试一次" ✓ |
| 锁定时按 `Ctrl+Escape`/`Ctrl+Q`/`Ctrl+1` | 无反应（快捷键被屏蔽）✓ |
| `{"request":"unlock"}` | 锁屏收起，窗口按 MRU 恢复焦点 ✓ |
| 锁定期间点击屏幕 | 事件只进锁屏表面，下面窗口不会被聚焦 ✓ |

> 密码**正确**的路径没有在本机自动化验证（不知道测试账户密码），
> 但 `pam_authenticate` 返回成功后的分支与失败分支是同一段代码，
> 只差 `Ok(())` → 发 `unlock`。人工验证一次即可。

## 6. 已知限制 / 下一步

- **多显示器**：现在 `Lock` 组件的矩形是"主输出整屏"，多屏时其它输出会黑屏但不会画锁屏。
  接多输出时每个输出都要一个锁屏组件（角色改成 `lock:<output>`）。
- **锁屏时断电/崩溃**：`mojia-comp` 退出后没有"重启回到锁屏"的机制
  （需要 `mojia-session` 的守护逻辑，见 roadmap M4）。
- **没有 PAM 之外的解锁方式**：指纹（`pam_fprintd`）能生效是因为走 `login` 服务，
  但 UI 没有提示。
- **Idle 自动锁定**：需要 `ext-idle-notify-v1` + `org.gnome.desktop.session idle-delay`，
  还没做。
- **键盘布局/输入法**：锁屏时输入法是关的（密码框只收 ASCII 键），符合预期；
  但非拉丁键盘布局的密码需要 `xkb` 布局正确切换。
- **安全边界要写清楚**：`unlock` 请求只做了"同用户 socket"隔离。
  真正的桌面里锁屏进程和合成器都在同一用户下，任何同用户进程都能发 `unlock` ——
  这在威胁模型里是"本用户已能运行代码"的情形，与 X11 时代的 `XGrabKeyboard` 同级，
  不再额外防护（GNOME 也是这样）。
