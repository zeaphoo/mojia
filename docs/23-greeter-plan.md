# 23 · 登录管理器（mojia-greeter）——greetd 之后我们只写界面

> 一句话结论：**我们不做显示管理器，只做 greeter。**
> 认证、seat/VT 的持有、logind 会话的建立全部交给 [greetd](https://git.sr.ht/~kennylevinsen/greetd)（Rust，约 5k 行，已稳定多年）；
> 我们只新增两样东西：合成器的 `--greeter` 模式，和 `mojia-greeter`（GTK4 + layer-shell 的登录界面）。
>
> 反面靶子：**不要**写第二套 PAM 流程，**不要**照 SDDM/GDM 的模型设计 ——
> 那些"DM 功能"在 Wayland 时代分别属于 greetd、logind、`mojia-lock`、`mojia-session` 和 greeter 自己（见 §1）。

前置阅读：[04-roadmap.md](04-roadmap.md) M4（会话层）、[11-m4-lock.md](11-m4-lock.md)（锁屏，**与本文的边界见 §8**）、
[02-architecture.md](02-architecture.md) §6–§7（进程模型 / 控制面）。

---

## 0. 现状与位置

M4 里 `mojia-session` 已经能跑（环境注入 + 组件生命周期），锁屏也已经自研落地，
但**还没有"从黑屏到桌面"的那一段**：今天只能在一个已有的 GNOME/sway 会话里
`cargo run -p mojia-comp`，出了事退回到宿主的 GDM。要成为真正的桌面环境，
这一段必须是我们自己的。

`docs/04-roadmap.md` 里已经写了 `mojia-greeter`（greetd + gtk4-layer-shell），
`docs/05-references.md` §2.8 把参考实现定成了 `cosmic-greeter`。本文把这个决定展开成可执行的设计。

---

## 1. 概念澄清：Wayland 时代"DM"被拆成了三段

X11 时代的 DM（GDM/SDDM/LightDM）是**单体**：它同时管登录界面、`xauth` cookie、
X 服务器、会话进程、VTs、远程登录。Wayland 时代这些职责被拆开了：

| 职责 | 归谁（我们的选择） | 为什么 |
|---|---|---|
| 图形登录界面 | **`mojia-greeter`**（我们写） | 只有我们知道想长什么样 |
| 密码校验 | **greetd**（PAM 对话在 daemon 里） | 见 §2.2 |
| seat / VT / DRM master | **greetd**（经 logind + libseat） | 需要特权，不能给 UI |
| 建立 logind 会话（`pam_systemd`） | **greetd** | 决定 `XDG_SESSION_TYPE`、cgroup、设备 ACL |
| 拉起用户会话 | **greetd** → `mojia-session --drm` | greeter 退出后由 daemon 拉起 |
| 会话内崩溃重启 / 环境注入 | `mojia-session`（已有） | 已有 |
| 注销（回登录界面） | greetd 会话结束 → 重新拉 greeter | 不是"重启 DM" |
| 锁屏 | `mojia-lock`（已有，合成器权威） | 已有 |
| 用户切换 | logind `SwitchToUser` | greetd 不碰 |
| 外观 / 头像 / 语言 | greeter 自己（+ AccountService 只读） | — |
| 远程登录（XDMCP/RDP） | **不做** | 见 §11 |

这张表就是整个设计的骨架：**greeter 是一个没有任何特权的 Wayland 客户端**，
它唯一的能力是给 greetd 发三条 IPC 消息。

---

## 2. 为什么是 greetd

### 2.1 候选对比

| 方案 | 优点 | 否决理由 |
|---|---|---|
| **SDDM** | 成熟，QML 主题生态好，KDE 默认 | C++ + Qt5 依赖；X11 时代模型（`Xsetup`、`xauth`）；主题系统要在别人的框架里写"我们的登录界面"，等于两个技术栈 |
| **GDM** | 功能最全（a11y、多 seat、远程） | 登录界面本质是受限 GNOME Shell，主题不可改；依赖一整个 gnome-shell 工具链；**和我们要取代 GNOME 是同一个东西** |
| **LightDM** | 轻，greeter 接口简单 | C；X11 优先；维护不活跃 |
| **ly** | 极简 TUI | C；自己管 PAM 和 VT，等于把 greetd 重写一遍还没它稳 |
| **cosmic-session / raw `startx` 式自启** | 无依赖 | 那就没有"登录"了：没认证、没 VT 切换、没多用户 |
| **自研 daemon** | 全可控 | 要重写 PAM 会话、libseat、VT 竞态、`utmp`……收益为负 |
| **greetd** | Rust；**协议极小**（4 条请求）；daemon 与 UI 彻底解耦；发行版普遍已打包 | 无（见 2.3 的代价） |

### 2.2 为什么认证必须在 daemon 里，而不是给 UI

greeter 以**专用无特权用户 `greeter`** 运行，跑在 logind 给它的一个临时的、只能是 greeter 图形会话里。
把 PAM 放进 UI 会立刻破功：

1. UI 进程只要崩一次，难道要重新输密码？——greetd 里保存的是**一次 PAM 对话的 handle**，UI 崩溃时它 `cancel_session` 干净回收。
2. UI 如果自己做 PAM，就得读 `/etc/shadow` 或持有 PAM handle 的进程是"可被任意 Wayland 客户端连上的合成器里的一个进程"——攻击面更大。
3. greetd 用 `pam_systemd` **先**建会话**再**跑 greeter，DRM/VT 的访问权才落到 greeter 会话上（否则 libseat 拿不到设备）。

所以：**`mojia-greeter` 只负责"收集字符串"，不做任何判断。**

### 2.3 代价（要认）

- greetd 的 PAM 服务名是 `greetd`（`/etc/pam.d/greetd`），**与锁屏用的 `login` 不是同一份**：
  faillock 计数、指纹、二次验证的配置要**分别**改。用户会疑惑"为什么登录失败 3 次锁了，锁屏却没事"。
- greetd 的日志在 `journalctl -u greetd`，和我们的 `MOJIA_DEBUG` 是两套。
- greetd 是发行版打包的 systemd 服务，**我们是它的下属**，不能反过来控制它（比如"从桌面里锁定屏幕"就走我们自己的协议，不经过 greetd）。

---

## 3. 架构与一次完整的开机流程

```
systemd
  └─ greetd.service (root)
       ├─ 读 /etc/greetd/config.toml → [default_session]
       ├─ pam_start("greetd", "greeter") → 建 greeter 的 logind 会话（VT 1）
       └─ exec mojia-comp --greeter          ← 合成器！(用户 greeter)
            └─ spawn mojia-greeter            ← 登录界面 (用户 greeter)
                 └─ UnixStream(GREETD_SOCK)
                      create_session → post_auth_message_response → start_session
       ↓（PAM 认证通过）
       ├─ 关闭 greeter 会话（SIGTERM 合成器 → 释放 DRM master / VT）
       └─ pam_start("greetd", "alice") → 新 logind 会话（同一 VT）
            └─ exec mojia-session --drm    ← 用户会话（用户 alice）
                 └─ mojia-session 起 mojia-comp（无 --greeter）+ mojia-shell + …
```

三个必须记住的点：

1. **greeter 和用户会话是两个不同的 logind 会话、不同的用户、不同的进程树**。
   greeter 会话里杀掉的任何东西都不会残留到用户会话（这是它能"干净"的原因，也是为什么不能在 greeter 里 `import-environment` 给用户会话用——`mojia-session` 已经在做正确的事）。
2. **DRM master 交接是唯一真正危险的地方**：`mojia-comp --greeter` 退出必须是"优雅地 `seat_close` 再 exit"，
   而不是被 `SIGKILL` —— 否则新会话 open seat 时会和残留的 master 打架（表现为黑屏或 `EBUSY`）。见 §5.4。
3. **`mojia-session --drm` 目前是 stub**（`exit 2`）。登录流程的最后一跳依赖 `docs/04-roadmap.md` M4 的 DRM/libseat 后端 ——
   这是本文 §9 里 G3 的阻塞项，不是本文能绕过的。

---

## 4. greetd 协议

### 4.1 传输

- 路径由环境变量 **`GREETD_SOCK`** 传给 greeter（默认 `/run/greetd-ipc.sock`）。
- Unix `SOCK_STREAM`，**长度前缀 + JSON**：先写 4 字节小端长度，再写 JSON；响应同格式。

> **坑（我自己先踩了一次）**：我们的控制面 `mojia-comp/src/ipc.rs` 是**行分隔 JSON**，
> 于是很容易想当然地把它复用到 greeter 上。**协议不同：greetd 是长度前缀。**
> 别手搓，直接用 `greetd_ipc` crate 的 `codec::sync::{read_from, write_to}`。

### 4.2 四条请求 / 三种响应

```rust
// greeter → greetd
CreateSession { username }                      // 开始一次 PAM（可能立刻要求密码）
PostAuthMessageResponse { response: Option<String> }  // None = 空输入/直接回车
StartSession { cmd: Vec<String>, env: Vec<String> }
CancelSession

// greetd → greeter
AuthMessage { auth_message_type: Visible|Secret|Info|Error, auth_message: String }
Success
Error { error_type: ErrorType, description: String }
```

握手是一个**循环**，不要写成线性脚本：

```
create_session ──► AuthMessage(Secret,"Password: ") ──► post_auth_message_response("pw")
                ──┬─► AuthMessage(Secret,"Password: ")    // 密码错，继续
                  ├─► AuthMessage(Info,"指纹验证中…")      // 指纹/二次认证也走这个循环
                  └─► Success ──► start_session(cmd, env)
```

`auth_message_type == Error` 是"要显示的提示"，**不是**协议错误，不要当失败处理。

> **坑**：`error_type` 里 `AuthError` / `Error` 要区分对待 —— 前者可以让用户重输，
> 后者是 daemon 侧故障（PAM 配置错、找不到会话命令），重输没用，要显示可操作的诊断信息。
> 这跟 [11-m4-lock.md](11-m4-lock.md) §3 的结论是同一条：**按枚举判断，不按字符串**（`description` 是给人看的，可能被本地化）。

### 4.3 我们要传什么给 `start_session`

```rust
cmd = ["mojia-session", "--drm"]
env = []   // 什么都别传！
```

- `WAYLAND_DISPLAY`、`XDG_SESSION_TYPE` 由**新会话的 PAM 栈 + `mojia-session`** 决定，greeter 无权也没有必要注入。
- 用户在登录界面选的会话（多会话时）来自 `/usr/share/wayland-sessions/*.desktop` 的 `Exec=`，
  **白名单**：只有 `mojia-*` 开头的才允许执行（防止有人往那个目录扔一个 `.desktop` 就当 keystroke 注入——虽然需要 root，但白名单是免费的）。

---

## 5. 合成器改动：`mojia-comp --greeter`

目标是让"greeter 模式"和"锁屏"共用同一套骨架，而不是又写一个合成器。

### 5.1 参数与互斥

```rust
// main.rs Args 增加
pub greeter: bool,   // --greeter：只允许 mojia-greeter 的 surface
```

- `--greeter` 与 `--shell` 互斥（greeter 模式下没有 Shell、没有面板、没有 Dock）。
- greeter 模式下**不启动 XWayland**（省一次 X socket 与 ~30MB；登录界面上不需要 X11 应用）。
- 控制面 socket 仍然创建（日志/调试用），但**不暴露任何能"取消 greeter"的请求** —— greeter 只能由 greetd 结束。

### 5.2 角色：`ShellRole::Greeter`

复用现有的"标题 token 认领"机制（`components.rs`：`mojia:<token>:<role>`）：

| 项 | 值 |
|---|---|
| 角色名 | `greeter` |
| 认领方式 | 标题 `mojia:<token>:greeter`，token 只在 greeter 会话的环境变量里 |
| 尺寸 | 主输出整屏（`component_rect` 同 `Lock`） |
| 优先级 | 高于一切；greeter 模式下它就是唯一可见的东西 |

> 与 `Lock` 的区别：`Lock` 是"会话内、可以变回桌面"的状态；`Greeter` 是"整个进程生命周期内不可退出"的状态。
> 所以 `Greeter` 不应该做成一个可以来去（map/unmap）的组件，而是**启动时就确定模式**（一个 `Mojia.greeter: Option<...>` 字段）。

### 5.3 渲染 / 输入分支

`scene.rs` 里的第一条分支（和 `locked` 同构，逻辑更短）：

```rust
if self.greeter_mode {
    if let Some(surface) = self.greeter_component() { 画它 }
    return elements;    // 没有 greeter 也什么都不画：黑屏 > 露出别的东西
}
```

- **输入**：和锁屏失败分支完全一样 —— 合成器快捷键全部失效（`FilterResult::Forward`），
  指针不做"点哪聚焦哪"。可以**直接抽成 `fn restricted_input(&self) -> bool { self.greeter_mode || self.locked }`**，
  比复制两份好（锁屏那七条结论一条都不用重写）。
- **不允许新 surface 映射**：非 greeter 的 toplevel 在 greeter 模式下直接不渲染（让它连上但画不出来，比拒绝映射更容易调）。

### 5.4 DRM / VT 交接（真正的坑）

nested 后端下这些不需要考虑；上真机后：

1. 后端必须走 **libseat**（`seat_open` → DRM fd），不要自己 `open("/dev/dri/card0")` —— 那样拿不到 logind 的设备授权。
2. 收到 `SIGTERM`（greetd 关会话时发的）要**先 `seat_close`、落盘、再 `exit(0)`**。
   把 `signal_hook` / `signalfd` 接到 calloop 里（`EventLoop::run` 之前插入一个 source），不要在信号 handler 里直接 `exit`。
3. 两次会话之间 VT 不换（greetd 默认同一 VT），所以**别自己去 `VT_ACTIVATE`**；跳 VT 是 greetd 的事。
4. 若合成器在 greeter 模式下 panic → greetd 看到 greeter 进程退出 → **重新拉起** → 回到登录界面（不是黑屏卡死）。
   这条要实测：`kill -9 mojia-greeter` 和 `kill -9 mojia-comp` 都要回到登录界面。

---

## 6. `mojia-greeter` crate

### 6.1 依赖与进程结构

```toml
greetd_ipc = "0.10"          # 协议
gtk = { version = "0.9", package = "gtk4" }
gtk4-layer-shell = "0.5"     # 与 mojia-shell 同一套（见 DR-11）
serde / toml                 # 可选配置
```

**线程模型**：IPC 是同步阻塞的（`read_from` 会等用户输密码，可能等几分钟），
所以用一个**独立线程**持有 socket + GTK 侧 `async_channel`：

```
[GTK 主线程]  UI 事件 ──channel──► [ipc 线程] greetd  ←──回执──
              ▲                                    │
              └────────── async_channel ◄──────────┘
```

不要用 tokio 再套一层：`greetd_ipc` 的 sync codec + 一个线程就是最小实现（和 `mojia-shell/src/pam.rs` 里"PAM 放独立线程"是同一个理由）。

### 6.2 UI 状态机

```
Users ──选人──► Password ──回车──► Authenticating ──┬─► Starting（等窗口消失）
  ▲               ▲                                └─► Failed（清空输入、重新聚焦）──► Password
  └───"其他用户" / 取消 ──────────────────────────────────────────────────────────────┘
```

- **Users**：有多个可登录用户时显示头像网格（GNOME 的行为）；单用户直接进 Password。
- **Password**：圆形头像 + 全名 + `GtkPasswordEntry`（带 peek）+ 大号时钟（同锁屏，每秒刷新、不可见不重绘）。
- **Authenticating**：输入置灰、显示"验证中…"、**禁用所有按钮**（连点两次 `create_session` 会让 greetd 报错）。
- **Failed**：红色提示 + 清空 + 重新聚焦。文案自己写（原因见 §4.2 的坑）。
- **Starting**：**什么都不做**。不隐藏窗口、不改文案 —— 新会话会接管 VT，界面自然消失。
  自己主动 `hide()` 只会在慢机器上露出半帧黑屏。

### 6.3 用户列表从哪来（这一节最容易翻车）

| 来源 | 能拿到 | 拿不到 |
|---|---|---|
| **AccountsService**（`org.freedesktop.Accounts`，可选） | 全名、头像 `IconFile`、`SystemAccount`（过滤掉）、上次登录用户 | 没装就没有（容器/精简镜像） |
| `/etc/passwd` + `UID>=1000 && shell!=nologin` | 用户名、UID、shell | 全名、头像 |
| `~/.face` 直接读 | 头像 | **greeter 用户读不到** —— 别人的 home 通常 0700 |

结论：

1. **首选 AccountsService**，读不到就退化成 `/etc/passwd` + "首字母圆形头像"（不要画破图）。
2. **绝不 `open("~alice/.face")`**：这在开发机上能过（你 `chmod 755` 过 home），
   在真实系统上一定失败 —— 这类"只有开发机灵"的代码是登录界面最常见的 bug 来源。
3. 上次登录用户可以从 `~/.config/...`？不行（同上）。用 AccountsService 或直接默认第一个非系统用户。

### 6.4 外观从哪来

greeter 跑在 `greeter` 用户下，**没有用户 dconf**，所以 Shell 那套 `org.gnome.desktop.interface` 读不到也不该读。

| 项 | 方案 |
|---|---|
| 配色 | 内置深色（与锁屏同一份 CSS，直接复用 `mojia-shell` 的锁屏样式片段） |
| 壁纸 | `/usr/share/backgrounds/mojia/greeter.png` |
| 用户覆盖 | `/etc/mojia/greeter.toml`（root 所有，键：`wallpaper`、`logo`、`default_session`） |
| 字体/缩放 | 不做（保持 greeter 简单；`GDK_SCALE` 从 `/etc/mojia/session.toml` 的全局值读） |

### 6.5 键盘与输入法

- **键盘布局**：从 `/etc/default/keyboard`（`XKBLAYOUT`）初始化 xkb，登录界面**必须**能在本地布局下输入密码（非拉丁密码）。
- **布局切换**：先不做 UI，但要让合成器把当前布局交给 greeter（`wl_keyboard.keymap` 已经是这样，只要别像锁屏那样强行关输入法）。
- **输入法**：登录界面**不启动 IME**（用户还没登录，`mojia-ime-session` 属于用户会话）。
  代价：中日韩用户名/密码默认不能直接输 —— 与 GDM 一致，接受。
- **虚拟键盘**：`zwp_virtual_keyboard_v1` + `input-method-v2` 都有了之后再做（触摸平板）。列入 G4。

---

## 7. 打包与系统集成

### 7.1 组件清单

| 安装物 | 路径 | 谁提供 |
|---|---|---|
| `greetd` | `/usr/bin/greetd` | 发行版包（**不重新发明**） |
| `/etc/greetd/config.toml` | 见下 | `packaging/`（我们） |
| `/etc/pam.d/greetd` | `@include common-auth` 等 | 发行版包（我们只在文档里说怎么加指纹） |
| `mojia-comp`、`mojia-greeter` | `/usr/bin/` | 我们 |
| `/usr/share/wayland-sessions/mojia.desktop` | `Exec=mojia-session --drm` | 我们 |
| `greeter` 系统用户 | `useradd --system --home /var/lib/greetd` | `packaging/` |

### 7.2 `/etc/greetd/config.toml`

```toml
[terminal]
vt = 1

[default_session]
# 合成器以 greeter 模式启动，它自己拉起 mojia-greeter
command = "mojia-comp --greeter"
user = "greeter"

# 自动登录（可选；系统里已有 autologin 语义就只放这里，别在 compositor 里再做一套）
# [initial_session]
# command = "mojia-session --drm"
# user = "alice"
```

### 7.3 与 `mojia-session` 的接口

`mojia-session` 现在只有 `--nested`，DRM 分支是 `exit 2` 的 stub。
本文引入的约定是 **`mojia-session --drm`**（会话入口的正式形态），需要它做到：

1. 不再自己起 compositor 之前去连宿主（没有宿主了）。
2. `WAYLAND_DISPLAY` 用固定名（`mojia-0`）并 `import-environment` 给 systemd user 与 D-Bus。
3. 会话退出 = 进程组全部退出 = logind 会话结束 → greetd 重新拉 greeter（**不需要**我们通知 greetd）。
4. `XDG_SESSION_TYPE=wayland`、`XDG_CURRENT_DESKTOP=Mojia`、`DESKTOP_SESSION=mojia` 由 PAM 环境 + 这里补齐。

> 注销 = `mojia-session` 退出。**不要**实现"注销时去 `systemctl restart greetd`"——那会踢掉别人的会话。

---

## 8. 与锁屏的边界（最容易被合并错的地方）

| 维度 | 锁屏 `mojia-lock`（已有） | 登录界面 `mojia-greeter`（本文） |
|---|---|---|
| 何时出现 | 会话内、用户已登录 | 会话外、无人登录 |
| 谁认证 | 锁屏进程自己（`mojia-shell/src/pam.rs`） | **greetd**（greeter 只转发字符串） |
| PAM 服务名 | `login` | `greetd` |
| 认证通过后 | 发 `{"request":"unlock"}` 给合成器 | 发 `start_session` 给 greetd，本进程随即被杀 |
| 锁定的权威 | 合成器（`Mojia.locked`） | greetd（greeter 退出就重来） |
| 界面共享 | 时钟、头像、密码框样式**复用** | 同左（同一份 CSS + 同一套 widget 代码） |

**所以：复用 UI，不复用认证。** 把 `pam.rs` 抽象成"给 greeter 用"是一个坏主意，理由三条：

1. 权限不同：锁屏在用户会话里、能看到用户的 PAM 环境；greeter 在 `greeter` 用户下。
2. 服务名不同：迁就 greeter 就得把锁屏的 `login` 改成 `greetd`，那是倒退（`login` 的策略是真·系统登录策略）。
3. 崩溃语义不同：锁屏进程崩了以后必须保持锁定；greeter 崩了以后 greetd 会换一个新的。

—— 共享的是**视图层**，仅此而已。

---

## 9. 里程碑

| # | 目标 | 验收 | 阻塞 |
|---|---|---|---|
| **G0** | 管线摸底：`greetd` + `agreety`（greetd 自带的 Rust TUI greeter）在 QEMU/第二台机器上登进一个 TTY 会话 | 输密码 → 进 shell；`Ctrl+C` 重来；`journalctl -u greetd` 无报错 | 一台能跑 DRM 的机器 |
| **G1** | `mojia-comp --greeter`（nested 先验证）：greeter 当作普通客户端连进来，认领 `greeter` 角色、独占整屏、快捷键失效 | 嵌套会话里 `mojia-comp --greeter --command "mojia-shell --greeter-window"` 显示满屏且按 `Mod+*` 无反应 | — |
| **G2** | `mojia-greeter` 最小 UI：单用户 + 密码 + 失败提示；IPC 走 `greetd_ipc` 的 sync codec | 对着一个**假的 greetd**（脚本 socket，按协议回 `AuthMessage`/`Success`）跑通四种状态；密码错误 → 提示 → 重输 | — |
| **G3** | 真机：`mojia-session --drm` + DRM/KMS 后端 + libseat，从 greetd 登录进桌面，注销回到登录界面 | 连续 5 轮"登录–注销"，无黑屏、无残留进程、`loginctl list-sessions` 干净 | **`docs/04` M4 的 DRM 后端** |
| **G4** | 打磨：多用户列表（AccountsService 可选）、会话选择、键盘布局、多输出、虚拟键盘 | 各条单独验收 | — |
| **G5** | 打包：`greetd` 配置、`mojia.desktop`、`greeter` 用户、autologin、`/etc/pam.d/greetd` 文档 | 全新镜像开机直接进我们的登录界面 | G3 |

**G2 的假 greetd** 值得单独写出来（`mojia-greeter/tests/fake_greetd.rs`）：
它是唯一能在 CI 里测登录流程的方法，也是"协议我读对了没有"的判据。

---

## 10. 风险登记

| 风险 | 概率 | 影响 | 应对 |
|---|---|---|---|
| DRM/VT 交接出问题（黑屏、`EBUSY`、卡在 VT 1） | 高 | 高 | G0 先用 `agreety` 把 greetd 侧打通；§5.4 的 `seat_close` 顺序写死；保留一个 `Ctrl+Alt+F2` 的 getty 逃生口 |
| `greetd_ipc` 版本漂移（协议字段改名） | 中 | 低 | 锁版本；G2 的假 greetd 会第一时间报错 |
| 全名/头像读不到的权限坑 | 高 | 低 | §6.3：AccountsService 优先 + 降级到首字母 |
| 非拉丁密码/布局 | 中 | 中 | §6.5：只用 xkb 布局，不启 IME |
| greeter 崩溃后掉到黑屏而非登录界面 | 中 | 高 | §5.4 第 4 条要实测 `kill -9` 两种进程 |
| 安全：greeter 用户的攻击面 | 低 | 中 | greeter 只跑 GTK + 一个 socket；合成器在 greeter 模式下不映射其它 surface；`start_session` 的 `cmd` 走白名单 |
| 与 `mojia-session` 的 `XDG_*` 约定不一致 | 中 | 低 | §7.3 写成 checklist，G3 时逐条打勾 |

---

## 11. 明确不做

- **XDMCP / 远程登录 / 多 seat**：greetd 不管，我们也不管。
- **X11 会话**（`/usr/share/xsessions`）：Mojia 只有 Wayland 会话。
- **自研 PAM**：见 §2.2。
- **登录界面里的"关机/重启"按钮**：需要 root（logind 的 `PowerOff` 要 polkit 授权，greeter 用户没有）。
  GNOME 能做是因为它给 greeter 用户配了一条 polkit 规则。**我们先不做**，理由：登录界面只有"进去"一个动作，砍掉按钮反而少一类按钮状态；
  真需要时再加一条 `/usr/share/polkit-1/rules.d/` 规则（记在这里，别现编）。
- **指纹/智能卡 UI**：协议层已经能过（`AuthMessage(Info, …)`），但要不要显示"请按指纹"需要额外交互，M4 之后再说。
