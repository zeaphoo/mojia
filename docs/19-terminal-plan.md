# 19 · 终端（mojia-terminal）：方案与实施计划

> 状态：**规划中**（没有代码）。这一步先把选型、可移植性、样式对照、里程碑定死，
> 落地时按 T0 → T5 走。
>
> 相关：`docs/01-analysis.md` §4 曾把"自己的终端"列为非目标；这里是一次**有边界的反转**——
> 只做"外壳 + VTE 宿主"，不自研 VT 解析器（那是 alacritty/wezterm 的活）。

## 1. 需求

| 维度 | 要什么 |
|---|---|
| 功能 | 多窗口 / 多标签 / 分屏（可选）/ 搜索回看 / 链接点击 / 复制粘贴 / 配置文件 / 命令行参数 |
| 样式 | **对着 gnome-terminal 抄**：headerbar 里的标签条、深色 16 色调色板、overlay 滚动条、汉堡菜单 |
| 可移植 | 任意带 GTK4 + VTE 4 的发行版能编译能跑；不依赖 mojia 合成器、不依赖 mojia 私有 IPC |
| 可维护 | 纯逻辑（配色/键位/参数/配置）与 GTK 分离，能 `cargo test` 单测；UI 层薄 |
| 明确不做 | 自研 VT 解析器 / 自研渲染 / 六器（Kitty 图形协议、GPU 渲染、ligature 全套）/ 扩展 API |

为什么这次值得做：和"文件管理器/浏览器"不同，终端**几乎全部复杂度都在 VTE 里**。
gnome-terminal 主体约 1.5 万行 C，其中真正的终端行为是 libvte 提供的；我们只需要写
「窗口 + 标签 + 配置 + 快捷键 + 菜单」，这是 GTK4 里最成熟的一条路。

## 2. 技术选型（依赖版本已实测对齐）

| 决策 | 选择 | 理由 / 实测 |
|---|---|---|
| UI | GTK4 **4.12+**，手写 CSS | 与仓库其余部分同版本：`gtk4 0.11.5` / `glib 0.22.11`（见 `Cargo.lock`） |
| 终端控件 | **VTE 4（已定）**：`vte4 = "0.10"`（`vte-2.91-gtk4 ≥ 0.76`），见 §2.2 | 实测 `vte4 0.10.0` 依赖 `gtk ^0.11` / `glib ^0.22`，与本仓库**完全对齐**，不会出现"两份 gtk4/glib" |
| libadwaita | **已定：不用** | ① gnome-terminal 自己也不用 Adw，抄它就用 GTK 原语；② 本机只有 `libadwaita-1.so.0`（1.5）**没有 dev 头文件**，用就得再装/再编一个系统依赖；③ `AdwTabView` 要 Adw ≥ 1.2、`AdwToolbarView` ≥ 1.4，会把可移植下限从 GTK 4.14 抬到 Adw 1.4+。后续想换观感时作为独立 PR 评估 |
| 配置 | **TOML**（`~/.config/mojia/terminal/`） | 可移植、可 diff、可单测；GNOME 的 dconf schema 在非 GNOME 环境部署麻烦。**只读** GNOME 的 `gsettings` 作为默认值来源（字体、深色偏好、光标闪烁），不往里写 |
| 进程模型 | 第一版**单进程**（一个 `GtkApplication` 管多窗口多标签）+ GApplication 自带的单实例；T4 补命令行语义；**不做**常驻守护 | gnome-terminal 的 `--server` 是"窗口全关进程还活着"的守护模式，是三个概念里最重的一个。拆解与理由见 §2.3 |
| 语言/工程 | 沿用 workspace：edition 2021、`rust-version 1.79`、GPL-3.0-or-later | 与仓库一致 |

### 2.1 可移植性的两个档位

VTE 的 GTK4 分支在各发行版上的版本差得不小，所以把"用到的 VTE API"和 feature 档位绑死：

| 档位 | 系统依赖 | 能力 | 覆盖 |
|---|---|---|---|
| **推荐档**（默认） | GTK ≥ 4.12、VTE ≥ 0.76 | 全功能：`Pty::spawn_async`（0.76 新 spawn API）、正则搜索（`search_set_regex` + `search_find_next`）、超链接（`check_hyperlink_at`） | Ubuntu 24.04、Debian 13、Fedora 39+、Arch |
| **兼容档**（`--no-default-features`） | GTK ≥ 4.10、VTE ≥ 0.70 | 失去正则搜索（退化成"纯文本查找"要自己实现）、`spawn` 用旧接口 | Debian 12、Ubuntu 22.04 |

两档共用同一份 UI 代码，差异全部收在 `mojia-terminal` 的 `spawn` 与 `search` 两个小模块里，
用 `#[cfg(feature = "vte-0-76")]` 分叉，别把 `cfg` 撒得满仓库都是。

> 依赖树层面：`vte4` 的 `v0_76` feature 会通过 `system-deps` 去 `pkg-config` 校验
> `vte-2.91-gtk4 >= 0.76`，装不到就**编译期报错**（比运行期崩好）。

### 2.2 VTE 是哪个库（三个名字，别搞混）

| 层 | 名字 | 说明 |
|---|---|---|
| C 库 | **`libvte-2.91-gtk4`**（运行期 `libvte-2.91-gtk4.so.0`） | VTE 的 GTK4 分支，GNOME 出品，**LGPL-3+** |
| FFI | `vte4-sys 0.10` | 用 `pkg-config` 校验 `vte-2.91-gtk4 >= 0.76` |
| Rust | `vte4 0.10` | gtk-rs 官方绑定（`World/Rust/vte4-rs`），MIT |

**两个必须记住的坑**：

1. 本机装的是 **GTK3 版** `libvte-2.91.so.0`（crate 名 `vte3`）。名字只差 `-gtk4`，但**不能**
   给 GTK4 用 —— 这就是 §7 的硬阻塞（apt 里两个包名同样只差 `-gtk4`）。
2. crates.io 上的 **`vte`（0.11.1，本机 cargo 缓存里恰好就有）不是这个库**：那是 Alacritty
   抽出来的 **ANSI 解析器**（`alacritty/vte`），纯 parser，没有 PTY、没有网格、没有控件。
   写成 `vte = "0.11"` 的症状是"编译过、但根本没有终端控件可用"。

### 2.3 备选（按"我们还要自己写多少"排序）

| 方案 | 形态 | 语言/许可 | 我们还得写 | 判断 |
|---|---|---|---|---|
| **VTE 4** | **GTK4 控件**，成套：PTY、VT 解析、网格、选区、鼠标上报、OSC 8、正则搜索、IME 走 GTK | C / LGPL-3+ | 只写外壳 | ✅ **选它** |
| VTE 3 | GTK3 控件 | C / LGPL-3+ | 同上但要绑 GTK3 | ❌ 我们要 GTK4 |
| `alacritty_terminal 0.26` | Rust 库：PTY + 解析 + 网格 + 选区，**无渲染无控件** | Rust / Apache-2.0 | GTK4 自定义 widget + Pango/Cairo 渲染、键鼠、IME（`GtkIMContext`）、搜索高亮、重排 | 强，但等于"写第二个 Alacritty"（Zed 的内嵌终端就是这么干的） |
| `wezterm-term` | 同上，功能更全（sixel） | Rust / MIT | 同上 | ⚠️ **crates.io 上没有正式发布**，只能 git 依赖 |
| `vt100 0.18` | 纯解析器 | Rust / MIT | 连 PTY 和滚动历史都要自己搭 | ❌ 面向 TUI 嵌面板 |
| `libvterm`（Neovim 的） | C 状态机，无控件（`libvterm-dev 0.3.3`） | C / MIT | GTK widget + 整套渲染/输入 | ❌ 比 VTE 低一层 |
| `libtsm` | C 状态机（`libtsm-dev 4.0.2`，kmscon 用） | C / LGPL | 同上，且几乎停更 | ❌ |
| `libtickit` / `libtermkey` | 终端 I/O 抽象，不是模拟器 | C / MIT | —— | ❌ 不是一类东西 |
| `xterm.js` + WebKitGTK | JS 终端嵌浏览器内核 | JS / MIT | 桥接 PTY、输入法、性能 | ❌ 内存/延迟/IME 都吃亏 |
| QTermWidget / Konsole KPart | Qt 控件 | C++ / GPL | —— | ❌ GTK 应用塞不进去 |
| `portable-pty 0.9` | 只是 PTY 层（配套自绘路线用） | Rust / MIT | —— | 仅在换自绘时配套 |

**为什么不再往下走一层**：自绘路线真正贵的不是解析，而是
「网格 → Pango 排版（宽字符/属性切分）」+「选区（双击选词/三击选行/矩形/自动滚动/复制成 HTML）」+
「输入法（预编辑串定位、`content_hint` 转发 —— 正是 docs/18 在啃的东西）」+
「鼠标上报 1000/1002/1006、括号粘贴、`SIGWINCH` 重排」+「超链接/搜索高亮/伪无限回看」。
这 2000–3000 行正好就是 T0–T5 的全部工期。

**许可**：VTE 库 LGPL-3+、绑定 MIT，我们是 GPL-3.0-or-later，动态链接无问题
（gnome-terminal 也是 `Depends: libvte-2.91-0`）。

### 2.4 "单进程 / 单实例 / 常驻守护"是三件事

| 概念 | 含义 | 谁负责 |
|---|---|---|
| 单进程多窗口 | 一个 PID 里 N 个窗口、M 个标签、M 个 PTY | 我们的代码（第一版就是） |
| 单实例 | 第二次 `mojia-terminal` 不再起新进程，把 argv/cwd 转给已在跑的那个 | **`GtkApplication` 免费提供**：app-id 注册到会话总线，走 `org.gtk.Application.CommandLine` + `platform-data` |
| 常驻守护 | 窗口全关、进程还活着；PTY 存活，下次打开"秒开" | gnome-terminal 的 `--server`，要自己写 D-Bus 服务 + 生命周期 |

gnome-terminal 的 `--server` 属于**第三种**（顺带满足前两种）：主二进制是瘦客户端，把
"开窗口/profile/cwd/命令"发给 `org.gnome.Terminal` 后**自己立刻退出**。代价是：
① 多一个后台进程（内存、孤儿、systemd 里的僵尸）；② server 崩了所有终端一起没；
③ 调试要 attach 另一个进程；④ 单实例 + Wayland 激活顺序容易出"新窗口没焦点"（见 R4）。

**第一版**：一个进程，多窗口多标签，单实例与命令行转发靠 GApplication 白送 ——
本机 `libgio` 里已确认 `org.gtk.Application.CommandLine` 与 `platform-data` 存在，
`libgtk-4` 里也确认支持 `activation-token` / `desktop-startup-id`（GTK 自动透传）。
**唯一显式放弃的是**：关完最后一个标签进程就结束，PTY 一起没。

**T4 才补的**（不是补 daemon）：

1. `command-line` 信号里把 `--tab/--window/--working-directory/-e CMD/--` 解析成 `RunOptions`，
   交给已有实例执行；
2. 激活 token 透传，保证新窗口能抢焦点（拿不到就退化成 `present()`）；
3. **（暂缓）** `.desktop` 里加 `DBusActivatable=true`，让 `gio launch` / 文件管理器 / Dock
   都走同一实例。启用前必须同时有：`data/dbus-1/services/org.mojia.Terminal.service`
   （绝对路径，装的时候生成）+ 应用接住 `GApplication::open`。缺任一样就不能写这个键——
   否则 `xdg-open` 会走 D-Bus 然后把文件扔掉（`docs/26` §9 有说明）；
4. **可选**：真需要"关窗口不杀 shell"时再做守护，且优先做成 systemd user socket activation
   （闲置可回收），而不是自己搞常驻。

## 3. 样式对照：gnome-terminal 到底长什么样

以下数值是从本机**已安装的 gnome-terminal 0.76 + gschema 里直接读出来的**，不是猜的。

### 3.1 配色（GNOME 默认 palette，16 色）

| # | 常规 | 亮色 |
|---|---|---|
| 0 黑 | `#171421` | `#5e5c64` |
| 1 红 | `#c01c28` | `#f66151` |
| 2 绿 | `#26a269` | `#33da7a` |
| 3 黄 | `#a2734c` | `#e9ad0c` |
| 4 蓝 | `#12488b` | `#2a7bde` |
| 5 品红 | `#a347ba` | `#c061cb` |
| 6 青 | `#2aa1b3` | `#33c7de` |
| 7 白 | `#d0cfcc` | `#ffffff` |

- 默认前景 `#d0cfcc`、背景 `#171421`（GNOME 主题）；本机 gnome-terminal 装的 Tango 旧档
  `bg=rgb(37,42,44)` / `fg=rgb(211,215,207)`，两套都要能在 profile 里选。
- 粗体默认"同前景色"（`bold-color-same-as-fg=true`），`bold_is_bright` 关。
- 光标：block、闪烁跟随系统（`org.gnome.desktop.interface cursor-blink`）。
- 字体：profile 里 `use-system-font=false` 时用 `Monospace 12`；true 时读
  `org.gnome.desktop.interface monospace-font-name`（本机是 `Ubuntu Sans Mono 13`）。
- 回看 10000 行；窗口默认 80×24。

### 3.2 布局与交互清单（验收时逐条打勾）

| 部分 | 行为 |
|---|---|
| 标题栏 | `GtkHeaderBar`：左侧「新建标签 +」与标签条，右侧菜单按钮（☰）+ 窗口按钮；标签条溢出时横向滚动 |
| 标签 | 活动标签与 headerbar 同色；可拖动重排；**拖出成新窗口**；中键关闭；右键菜单（重命名/关闭/移动/在新窗口打开） |
| 菜单 | 新建标签/窗口、分离标签、复制/粘贴、全选、查找、缩放（+/-/复位）、配置文件切换、首选项、快捷键、关于、退出 |
| 查找 | `Ctrl+Shift+F` 顶部滑出搜索条（`GtkSearchBar`），输入即高亮当前匹配、回车下一个、`Esc` 收；VTE 0.76 用正则 API |
| 终端区 | 无边框；`GtkScrolledWindow` + overlay 滚动条；内边距可配（默认 0，参考 `inner-border`） |
| 快捷键 | `Ctrl+Shift+T/N/W` 新建标签/窗口/关标签、`Ctrl+PageUp/Down` 切标签、`Ctrl+Shift+C/V` 复制粘贴、`Ctrl+Shift+Q` 退出、`Ctrl+±/0` 缩放、`F11` 全屏、`Ctrl+,` 首选项 |
| 鼠标 | 选中即进 PRIMARY（Wayland 走 VTE 自己）、中键粘贴 PRIMARY、双击选词/三击选行、`Ctrl+Shift+拖` 矩形选择、`Ctrl+滚轮` 缩放 |
| 链接 | `Ctrl+点击` 用 `gio::AppInfo` 打开；悬停显示手型 + URI；支持 OSC 8 |
| 标题 | VTE `window-title-changed` → 标签标题 + `GtkHeaderBar` 副标题；空标题回落成「用户@主机: 目录」 |
| 目录继承 | 读 `OSC 7` 的 cwd，新标签/新窗口从同一目录启动 |
| 退出 | 前台子进程退出即关标签；最后一个标签关掉就退出应用；有前台进程时关标签**不弹确认**（gnome-terminal 的默认，保持简单） |
| 排序 | 无（gnome-terminal 也没有标签排序设置） |

CSS 只有三件事：headerbar 与标签的合色、终端内边距、搜索条样式。全放在
`src/style.css`，`include_str!` 进来（和 `mojia-shell` 一样）。

## 4. 架构

```
crates/
  mojia-terminal-core/    纯逻辑，零 GTK，可单测
    profile.rs            Profile 数据模型 + 默认值 + 校验（颜色/字号/回看行数）
    theme.rs              16 色调色板、明暗主题、前景/背景对比度检查
    cli.rs                命令行参数 → RunOptions（--tab/--window/-e/--working-directory/--）
    keymap.rs             按键组合 → Action（快捷键表可配置）
    spawn.rs              shell 解析、TERM/COLORTERM 环境、argv 构造（不真的 spawn）
  mojia-terminal/         GTK4 二进制（bin: mojia-terminal）
    main.rs               GtkApplication + CSS + 单实例（T4 起走 D-Bus）
    window.rs             HeaderBar + 标签条 + 搜索条 + 全屏
    tabs.rs               标签生命周期、拖出/重排、标题
    term.rs               VTE 封装：spawn/watch_child/配色/字体/缩放/超链接
    search.rs             搜索条 ↔ VTE 正则 API（按 feature 分叉）
    menu.rs               汉堡菜单 + 右键菜单（GAction 驱动）
    prefs.rs              首选项窗口（Profile 编辑）
    config.rs             YAML/TOML 读写 + XDG 路径 + 首次运行生成默认
    actions.rs            GActions: new-tab / new-window / close / copy / paste / find / zoom …
```

**关键约定**

1. `mojia-terminal-core` 不 `use gtk`，颜色用 `(r,g,b)` 自己实现 `from_hex`/`to_hex`，
   这样 `theme.rs`/`cli.rs`/`keymap.rs` 在无显示环境也能跑测试。
2. 所有用户操作走 **GAction**（`app.new-tab`、`win.close-tab`…），
   菜单、快捷键、D-Bus 请求三处共用同一套 action，不写三份逻辑。
3. VTE 的异步性收在一处：`term.rs` 暴露 `spawn(&self, opts, cb)`，
   成功回调里 `watch_child`；`child-exited` 信号决定"关标签还是关窗口"。
4. 每个标签一个 `TerminalPage`（`gtk::Box<终端 + 可选的搜索覆盖层>`），
   窗口只持有 `Vec<TerminalPage>` 与状态的单一来源（避免 GTK 回调里互相 borrow panic——
   `mojia-shell` 已经踩过 `RefCell already borrowed`）。

## 5. 配置文件（已落地）

位置：`$XDG_CONFIG_HOME/mojia/terminal/config.toml`（默认 `~/.config/mojia/terminal/`）。
首次运行写一份带注释的模板；解析失败**不覆盖**用户文件，退回内置默认值并报警。

```toml
[window]
columns = 80
rows = 24
scrollback_lines = 10000        # 0 = 无限

[font]
name = "Monospace 12"
use_system = false              # true 时读 gsettings 的 monospace-font-name

[theme]
scheme = "auto"                 # auto | light | dark（auto 跟 gsettings color-scheme）
preset = "gnome"                # gnome | tango
bold_is_bright = false
cursor_shape = "block"          # block | ibeam | underline
cursor_blink = "system"         # system | on | off
allow_hyperlink = true
opacity = 1.0                   # 0.3–1.0

# 留空 = 按 scheme 自动选：深色 #d0cfcc on #171421 / 浅色 #171421 on #ffffff
# foreground = "#d0cfcc"
# background = "#171421"

[shell]
command = ""
login_shell = false
term = "xterm-256color"

# 键位：留空 = 内置的 gnome-terminal 默认；只写要改的
# [keys]
# "copy" = "<Control><Shift>c"
```

两条实现决定：

1. **颜色用 `Option<String>`**：没写就按 `scheme` 选默认，写了就赢。
   首选项保存时如果颜色正好等于"该 scheme 的自动值"，就写回 `None` ——
   否则一旦保存过，以后改 scheme 颜色就不跟着变了。
2. **键位表以内置默认值打底**，配置文件只覆盖提到的动作（`Config::keymap()`），
   所以用户写一条 `"copy" = "ctrl+insert"` 不会把其它默认键位弄丢。

## 6. 里程碑

| # | 内容 | 产出/验收 | 估时 |
|---|---|---|---|
| **T0** | 打通依赖 + 最小 demo（窗口 + `Terminal` + spawn `$SHELL`） | ✅ **已完成**：依赖落地到 `scripts/`，代码入库，验收与四个坑见 §7.3 | 0.5 天 |
| **T1** | 窗口骨架：headerbar + 标签条 + 新建/关闭/切换、标题联动、`child-exited` 关标签、汉堡菜单、GAction 骨架 | ✅ **已完成**（标签条没用 GtkNotebook，见 §7.4） | 2 天 |
| **T2** | Profile/主题/字体：TOML 配置读写 + 首选项窗口 + 浅色/深色 + 系统字体 + 透明度 | ✅ **已完成**，见 §7.5 | 2 天 |
| **T3** | 日常交互：搜索条、超链接（`Ctrl+点击`）、复制粘贴/PRIMARY、右键菜单、缩放、`OSC 7` 目录继承、拖出标签、拖入文件 | ✅ **主体完成**（搜索/链接/右键菜单/复制粘贴/缩放/目录继承）；**拖出标签、拖入文件留到 T3b**（见 §7.6） | 2 天 |
| **T3b** | 分离标签（→ 新窗口，进程不中断）、拖文件进终端粘贴转义后的路径 | ✅ **已完成**（分离走 `Ctrl+Shift+D` + 标签右键菜单；拖入已验证到转义层） | 1 天 |
| **T4** | 命令行 + 单实例：`--tab` / `--window` / `--working-directory` / `-e CMD` / `--`、D-Bus `org.mojia.Terminal`（server 端窗口复用）、`.desktop` + AppStream + `xdg-terminal-exec` | `mojia-terminal --tab` 在已有窗口里开标签；`gio launch` 的 `Terminal=true` 程序能进来 | 1.5 天 |
| **T5** | 打磨与发布：空闲 CPU=0 验证、深色/浅色、HiDPI、`cargo clippy` 干净、单测、打包（deb/AUR 配方，可选 Flatpak） | `cargo test --workspace` 通过；`mojia-shell` 的 Dock 能固定并启动它 | 2 天 |

总计约 **10 天**（按每天 4 小时算 ≈ 3 周），代码量估 2500–3500 行 Rust（不含测试）。
T0/T1 完成即可日常自用；T2 之后才"像 gnome-terminal"。

### 6.1 与 mojia 桌面的衔接（T4 一起做）

1. `data/applications/org.mojia.Terminal.desktop` + 图标（沿用 `assets/` 的圆环体系）。
2. `mojia-shell` 的 Dock/Overview 通过 `.desktop` 自动发现，不需要改代码；
   顺手加 `Ctrl+Alt+T` 快捷键（合成器侧还是 Shell 侧，T4 时定）。
3. 终端**不**接 `mojia` 的控制面 IPC —— 保证脱离 mojia 也能跑。
   唯一可选的是"新窗口请求激活"用 `xdg-activation` token（见风险 R4）。

## 7. 依赖准备（**已打通**：无 root 路径已落地到 `scripts/`）

本机的真相：`/usr/lib` 里只有 GTK3 版的 `libvte-2.91.so.0`，
**没有 `libvte-2.91-gtk4`（运行库与 dev 都没有）**，`pkg-config vte-2.91-gtk4` 直接失败
→ 这是 T0 唯一的硬阻塞。现在已解决，结论如下。

### 7.1 三条路，以及为什么最后走了第三条

| 路线 | 做法 | 结果 |
|---|---|---|
| A. apt 装 | `sudo apt install libvte-2.91-gtk4-dev` | ❌ 本机**失败**：`libvte-2.91-gtk4-0` 依赖 `libvte-2.91-common (= 0.76.0-1)`，而系统里是 `-updates` 的 `0.76.0-1ubuntu0.1`；`libgnutls28-dev` 同理（候选 `3.8.3-1.1ubuntu3` vs 已装 `.4`）。根因是 `/etc/apt/sources.list.d/ubuntu.sources` 里 **`Suites: noble` 只有 release pocket**，索引还停在 2024-04-25 |
| B. 源码编 | VTE 0.76 tarball + `meson -Dgtk3=false` 到 `$MOJIA_DEPS` | 可行（编译依赖实测齐全：meson 1.3.2 / ninja 1.11 / gperf 3.1 / libpcre2-dev / libfribidi-dev / libgtk-4-dev 4.14 / libglib2.0-dev 2.80），但要 2–4 分钟；留作后备 |
| **C. 取 .deb 解包**（已落地） | 临时 apt 索引（`noble noble-updates noble-security`）→ `apt-get download libvte-2.91-gtk4-dev libvte-2.91-gtk4-0` → `dpkg -x` 到 `$MOJIA_DEPS/usr` → 改 `.pc` 的 `prefix` | ✅ 264 KB、2 秒、不需要 root；`scripts/setup-deps.sh` 已自动做这套 |

> A 路线在有 root 的机器上仍然最省事，但**必须先把 `-updates` / `-security` 加进 `Suites`
> 再 `apt update`**，否则精确等号依赖（`= 0.76.0-1`）必然打架。这是 apt 源配置问题，
> 和选 VTE 无关。

`scripts/env.sh` 现在会把 `$MOJIA_DEPS/usr/lib/$ARCH-linux-gnu/{pkgconfig,}` 同时塞进
`PKG_CONFIG_PATH` 和 `LD_LIBRARY_PATH`。

### 7.2 T0 探针实测记录（vte4 0.10 + GTK4 0.11.5 + VTE 0.76.0）

一个 40 行的探针（`GtkApplication` + `vte4::Terminal` + `Pty::new_sync` + `spawn_async`）
在本机 X11（`DISPLAY=:1`）跑通：

```
PROBE: spawned pid=Pid(492980)
PROBE: child exited status=0 pty=false
```

四条踩出来的事实，落地时按这个写：

1. **`vte4::Regex` 有两种 purpose，用错直接被断言拦下。**
   `for_match()` 是给 URL / OSC 8 检测用的；搜素必须用
   `Regex::for_search(pat, PCRE2_MULTILINE)`，而且 **flags 必须含 `0x400`（PCRE2_MULTILINE）**，
   否则 VTE 只警告不生效：
   `runtime check failed: (regex == nullptr || _vte_regex_has_multiline_compile_flag(regex))`。
2. **`spawn_async` 的 `envv: &[]` 等于“继承父环境”**（实测子进程 124 个变量与父进程完全一致）。
   所以要注入 `TERM`/`COLORTERM`/`VTE_VERSION` 时，必须**自己拼一份完整环境**
   （`std::env::vars()` + 覆盖），不能指望“只追加”。
3. **`watch_child(pid)` 必须手动调**，否则收不到 `child-exited`，子进程变僵尸。
   信号里 `terminal.pty()` 已经是 `None`（VTE 自己清掉了），别拿它判断“是否还在跑”。
> **修正（T0 落地时发现）**：这条只对 **pty 级**（`Pty::spawn_async` + `set_pty`）成立。
> 用**终端级** `Terminal::spawn_async()` 时 VTE 自己登记了 child watch，
> 再调一次会导致重复 `waitid` 与 `ECHILD` 警告。见 §7.3。

4. **运行期要 `LD_LIBRARY_PATH`**（库不在系统目录），`.pc` 的 `prefix` 不改会把 `-I`
   指到 `/usr/include` 下并不存在的目录。两条都由 `scripts/env.sh` +
   `scripts/setup-deps.sh` 兜住。

cargo 侧无障碍：`vte4 0.10` 直接可拉，实测编译通过、无 glib/gtk 版本冲突。
离线机器仍然要 `cargo vendor`（README 已记这条约束）。

### 7.3 T0 落地记录（代码已入库）

| 位置 | 内容 |
|---|---|
| `crates/mojia-terminal-core/src/theme.rs` | 两套 16 色调色板（GNOME / Tango）、`#rgb`·`rgb()` 解析、WCAG 对比度 |
| `crates/mojia-terminal-core/src/profile.rs` | profile 模型 + gnome-terminal 默认值 + 校验 |
| `crates/mojia-terminal-core/src/cli.rs` | `--tab/--window/-e/--/-t/-w/-M/-F` 解析（手写，语义对齐 gnome-terminal） |
| `crates/mojia-terminal-core/src/keymap.rs` | `<Control><Shift>t` / `ctrl+shift+t` → Action；`Ctrl+C` 不是复制 |
| `crates/mojia-terminal-core/src/spawn.rs` | shell 解析、登录 shell 的 argv、环境注入、wait 状态解码 |
| `crates/mojia-terminal/src/main.rs` | GtkApplication + HeaderBar + ScrolledWindow + 窗口生命周期 |
| `crates/mojia-terminal/src/term.rs` | profile → VTE 属性、`spawn_async`；所有 VTE 相关的坑收在这里 |

验收（本机 X11，`DISPLAY=:1`）：

```
PTY 尺寸        24 80
子进程环境      xterm-256color | truecolor | 7600 | /home/ubuntu
child-exited    退出码 7（原始 wait 状态 1792）
应用退出码      0，无 GLib 警告
core 单测       39 个通过；clippy 干净
```

![T0](images/t0-terminal.png)

**四个新坑**（全部写进了代码注释）：

1. **GApplication 会把命令行再解析一遍。** 我们自己解析完再调 `app.run()`，
   GApplication 拿 `std::env::args()` 又解一次，`-e` / `--` 直接被判成 unknown option。
   必须 `app.run_with_args(&["mojia-terminal"])`。
2. **终端级 `spawn_async` 不要再调 `watch_child`**（见上方修正）。
3. **`child-exited` 的 status 是原始 wait 状态**：退出码 7 传过来是 `1792`。
   低 7 位是信号号，为 0 时高 8 位才是退出码 → `spawn::decode_wait_status()`（带单测）。
   直接当退出码用会得到 1792 这种"神秘状态码"。
4. **GTK4 下 VTE 没有"按字符数"的几何提示**（`gtk_window_set_geometry_hints` 已被移除）。
   `set_size(80, 24)` 不会变成尺寸请求；不自己算的话窗口按 GTK 默认尺寸开，
   网格会变成 37×2。正确做法：`char_width()/char_height()` × 行列 + 标题栏实测高度，
   然后 `set_default_size()`。**别用 `set_size_request()`**：那是"最小尺寸"，用户就缩不小了；
   而且撤掉请求时窗口会塌成一条。

T1 接上：标签条（`GtkNotebook` 放进 headerbar）、GAction 骨架、快捷键接线、
`Ctrl+Shift+T/W`、关最后一个标签即退出。

### 7.4 T1 落地记录（标签 + GAction + 快捷键）

![T1](images/t1-tabs.png)

| 位置 | 内容 |
|---|---|
| `mojia-terminal/src/window.rs` | 窗口骨架、标签条、标签生命周期、GAction、菜单、快捷键 |
| `mojia-terminal-core/src/keymap.rs` | 新增 `Action::action_name()`（Action → `win.*`/`app.*`）与 `KeyPress::to_accel()` |

**标签条没用 `GtkNotebook`。** gnome-terminal 的标签是长在标题栏里的，和「＋」、汉堡菜单、
窗口按钮同一行；GTK4 里把 notebook 塞进 headerbar 会把终端内容也塞进去。所以改成：

```
GtkHeaderBar
├─ pack_start : 「＋」按钮（list-add-symbolic）
├─ title_widget: GtkScrolledWindow → GtkBox(.tab-strip) → 每标签一个 GtkToggleButton(标题+关闭)
└─ pack_end   : GtkMenuButton（gio::Menu → win.*/app.* action）
内容 = GtkStack，每个标签一页（VTE in ScrolledWindow）
```

代价：重排/拖出要自己写（T3）；收益：视觉与 gnome-terminal 一致。

验收（xdotool 真按键，全部实测）：

```
Ctrl+Shift+T   ×2   → 打开 tab-1 / tab-2
Ctrl+Page_Up/Down   → 切换（含循环）
Ctrl+Shift+C        → 复制（不再变成 SIGINT）
Ctrl+plus / Ctrl+0  → 缩放 / 复位
F11                 → 全屏 → 还原（1656x1312 → 3840x2160 → 1656x1312）
Ctrl+Shift+W   ×3   → 逐个关标签 → 最后一个关掉后进程退出
```

**两个坑**：

1. **`Rc<TermWindow>` 被 drop 掉 = 所有回调查无此人。** `open_window()` 里
   `let term_window = TermWindow::new(..)` 返回后 Rc 就没了，而信号/动作回调只持有 `Weak`，
   于是"窗口正常显示、打字正常，但任何快捷键和菜单都没反应"。
   修法：`thread_local` 里存活跃窗口的强引用，`connect_destroy` 时移除（见 `LIVE_WINDOWS`）。
   这类 bug 的症状极具误导性——像是快捷键没注册。
2. **`GtkShortcutController`（Global scope）在本机 GTK 4.14 上完全不触发。**
   窗口级 `EventControllerKey`（Capture 阶段）能正常收到按键，所以快捷键走后者：
   GDK keyval/state → core 的 `KeyPress` → `Keymap` → `win.*`/`app.*` action。
   捕获阶段返回 `Stop`，`Ctrl+Shift+C` 才不会漏给 VTE 变成 `Ctrl+C`。

T2 接上：TOML 配置读写（`~/.config/mojia/terminal/`）、首选项窗口、
浅色/深色、透明度（需检测 ARGB visual）、系统字体读取。

### 7.5 T2 落地记录（配置 + 首选项 + 深浅色）

| 位置 | 内容 |
|---|---|
| `mojia-terminal-core/src/config.rs` | TOML schema、模板、`to_profile()`/`keymap()`、原子保存（19 个测试） |
| `mojia-terminal/src/state.rs` | 进程内共享状态：配置 / profile / 键位表 + 「配置变了」订阅 |
| `mojia-terminal/src/prefs.rs` | 首选项窗口：字体、主题、调色板、前景/背景、透明度、回看、列/行、光标 |
| `mojia-terminal/src/term.rs` | `apply_opacity()`：`set_clear_background` + 一次性全局 CSS provider |

![浅色](images/t2-light.png)
![首选项](images/t2-prefs.png)

验收（全部实测）：

```
首次运行        → 写出 templates 模板（带注释，1439 字节）
Ctrl+,          → 首选项弹出；勾「使用系统等宽字体」→ 保存
保存后          → config.toml 变成 use_system = true（原子写，无 .tmp 残留）
立刻生效        → 终端字体当场变成 Ubuntu Sans Mono（不用重启）
scheme = "dark" → 标题栏 + 终端一起变深色（gtk_application_prefer_dark_theme 跟着走）
坏配置          → 退回默认值，原文件一字不动，stderr 有 warning
```

**五个坑**：

1. **首选项窗口内容被裁掉**：`GtkScrolledWindow` 默认不把子控件的自然高度传给窗口，
   于是窗口只有 100 多像素高，只露出第一个段落标题。
   要 `propagate_natural_height(true)`。
2. **"没改颜色"被写成了具体颜色**：首选项把所有控件都读回来写进配置，
   于是 `foreground/background` 从 `None` 变成 `#171421/#ffffff`，
   之后再切 `scheme` 就不生效了（颜色被写死了）。修法：等于「该 scheme 的自动值」时写回 `None`。
3. **GTK 4.10 起 `widget.style_context().add_provider()` 已废弃**。
   改成"一个 display 级 provider，改内容时 `load_from_string()` 重载"——
   同一 profile 下所有标签的透明底色本来就一样，一个 provider 就够。
4. **GDK4 没有"查询 visual 是否带 alpha"的接口**，所以透明度不做探测，
   直接走 CSS 的 `rgba()` + `set_clear_background(true)`：支持就透，不支持就是不透明（静默退化）。
5. **`gio::Settings::string()` 需要 `use gio::prelude::*`**，否则报"方法不存在"，
   看起来像 API 变了。

T3 接上：搜索条（`Regex::for_search` + `PCRE2_MULTILINE`，坑见 §7.2）、
超链接 `Ctrl+点击`、右键菜单、`OSC 7` 目录继承（已实现一半）、拖出标签成新窗口。

### 7.6 T3 落地记录（搜索 / 链接 / 右键菜单）

| 位置 | 内容 |
|---|---|
| `core/src/search.rs` | 字面量转义成 PCRE2 模式、`PCRE2_MULTILINE`/`CASELESS` 标志（4 个测试） |
| `src/search.rs` | 查找条：`GtkSearchEntry` + 上/下 + `Aa` + 关闭，`Ctrl+Shift+F` 开关 |
| `src/menu.rs` | 右键菜单（复制/粘贴/全选/打开链接/查找/清屏重置）、`Ctrl+点击` 开链接、悬停手型 |
| `src/window.rs` | 页面结构变成 `Box(查找条 + 终端)`；新增 `win.find` / `win.select-all` / `win.clear` / `win.open-link` |

![查找](images/t3-search.png)
![右键菜单](images/t3-menu.png)

验收（全部实测）：

```
Ctrl+Shift+F → 查找条滑出、自动聚焦；输入 keyword-3 → 当场高亮并跳到匹配
Enter / ↑↓    → 下一个 / 上一个（wrap_around 打开，到底回到顶部）
Esc           → 收起并清掉正则（隐藏页上的高亮不会残留）
Ctrl+点击链接 → 记录「打开链接 uri=...」（假 scheme 会走到「打开链接失败」分支）
右键链接      → 弹出菜单，含「打开链接」；空白处右键则没有这一项
```

**三个坑**：

1. **`check_hyperlink_at` 只会认 OSC 8 链接**，不会自己去匹配屏幕上的 URL 文本；
   要认普通 URL 得用 `check_regex_array_at`（T3b 再做）。测试时用
   `printf '\033]8;;scheme://x\033\\文字\033]8;;\033\\'` 造链接。
2. **VTE 的选区手势会抢走 `released`**：我们挂在终端上的 `GestureClick` 默认在 bubble 阶段，
   松开时事件已经被 VTE 认领，`released` 根本不触发。
   修法：`set_propagation_phase(Capture)` + 在 **pressed** 里就把序列 `Claimed`。
3. **`current_event_state()` 在 released 里可能是 0**（修饰键读不到）。
   Ctrl 的判定要在 pressed 阶段做并记住，别指望 released。

**作业清单状态**：搜索 ✓、链接 ✓、复制/粘贴（`Ctrl+Shift+C/V` + 右键）✓、
缩放 ✓、清屏重置 ✓、`OSC 7` 目录继承（代码已通，缺一个会发 OSC 7 的 shell 做实测）；
**拖出标签成新窗口 / 拖入文件粘贴路径**留到 T3b（需要跨窗口搬 `GtkStack` 页 + window 生命周期，
工作量比前几项大，先保证主线可用）。

### 7.7 T3b 落地记录（分离标签 / 拖入文件）

| 位置 | 内容 |
|---|---|
| `core/src/quote.rs` | `shell_quote` / `quote_paths`：单引号包裹 + `'\''` 转义（7 个测试） |
| `src/window.rs` | `Owner` 间接层、`detach_tab` / `adopt_tab`、`win.detach-tab`、标签右键菜单、`DropTarget` |
| `src/menu.rs` | `show_tab_menu()`：分离到新窗口 / 关闭标签页 |

![分离标签](images/t3b-detach.png)
![标签右键菜单](images/t3b-tab-menu.png)

验收（实测）：

```
Ctrl+Shift+D（或标签右键 →「分离到新窗口」）
  → 日志「拖出标签 tab=tab-0」，出现第二个窗口，原窗口剩 tab-1
  → 新窗口里终端内容原样保留（tab-0 line 1..6）
  → 在新窗口里 `echo detached-input-ok > /tmp/detached-ok` 成功 → PTY 与输入都没断
拖文件到终端 → 路径经 shell_quote 后喂给终端（转义逻辑 7 个单测覆盖）
```

**核心设计：标签的「归属窗口」要能改。**

标签上的信号回调原先直接捕获 `Weak<TermWindow>`，一旦把标签搬到新窗口，
回调仍然指向旧窗口（会去改旧窗口的标题/关旧窗口的标签）。改造成：

```rust
type Owner = Rc<RefCell<Weak<TermWindow>>>;   // Tab 字段
```

回调在**触发时**才 `owner.borrow().upgrade()`，搬家用一行 `*tab.owner.borrow_mut() = Rc::downgrade(&new_window)`。
比断开重连所有 signal handler 简单，也不用记 handler id。

搬家的动作本身很短：从旧 `GtkStack` 里 `remove` 页面、从旧 strip 里 `remove` 标签按钮，
再把两者塞进新窗口 —— **VTE 控件没被销毁，所以 PTY / 子进程 / 滚动历史全都活着**。

**三个坑**：

1. **`GtkGestureDrag` 挂在 `GtkToggleButton` 上完全不触发**（GTK 4.14 实测：中键、右键手势都正常，
   唯独 drag 收不到 `drag-begin`，Capture/Bubble 阶段都试过）。
   所以 T3b 的「拖出」先用两条**确定性**路径：`Ctrl+Shift+D` 和标签右键菜单。
   真正的鼠标拖出留到以后用 `GtkDragSource` 重做（它专为 DnD 设计，不会和按钮的点击手势打架）。
2. **在 `pressed` 里直接 `popover.popup()` 会被同一次点击立刻关掉**。
   挪到 `glib::idle_add_local_once` 里弹就好（标签右键菜单就是这么救回来的）。
3. **Wayland 下没法指定新窗口的位置**（没有窗口坐标的概念），
   分离出来的窗口位置交给合成器，不要试图"落在鼠标处"。

## 8. 风险登记

| # | 风险 | 影响 | 应对 |
|---|---|---|---|
| R1 | `libvte-2.91-gtk4` 本机缺失 | ~~阻塞 T0~~ **已解除** | `scripts/setup-deps.sh` 走 .deb 解包（无 root），源码编译作后备 |
| R2 | VTE 0.76 的 spawn 改成了异步 `Pty::spawn_async`（不再是 `Terminal::spawn`） | 回调层级变深，容易在回调里再 borrow 状态 | `term.rs` 一个函数收口；回调只发 `spawned`/`failed` 事件给窗口层 |
| R3 | 标签拖出/溢出滚动 GTK 没有现成实现 | 已按计划降级 | 溢出用 `GtkScrolledWindow` 包标签条 ✅；拖出改成 `Ctrl+Shift+D` + 标签右键菜单 ✅（`GtkGestureDrag` 实测不触发，改用 `GtkDragSource` 是后续项） |
| R4 | `--tab` 打到常驻 server 时，Wayland 下新窗口**不会自动获得焦点** | 体验 bug | T4 传 `xdg_activation` token（`--activation-token`），拿不到就退化成 `present()` |
| R5 | 透明背景需要合成器给 ARGB visual；mojia 合成器目前对 `alpha` 的支持没验证过 | 透明要么黑边要么无效 | 检测 `gdk::Surface` visual 是否支持 alpha，不支持就静默关掉该选项 |
| R6 | 输入法：VTE 走 GTK 的 `text-input-v3`，mojia-ime 的 Wayland 前端要能挂上 | 中文打不出来 | T1 就先用本机 IBus 验证一遍，再到 mojia 会话里验证；候选窗位置（`content_hint`）已知是待补项（见 docs/18） |
| R7 | 渲染一致性：X11 与 Wayland、HiDPI 分数缩放下的字宽/行高 | 网格错位 | T0 就测 `1.5x` 缩放；必要时用 `set_cell_width_scale`/`cell_height_scale` 微调 |
| R8 | 单测覆盖不到 UI（GTK 需要 display） | 回归靠手测 | 纯逻辑全进 `mojia-terminal-core`；UI 用 `--smoke` 自检模式（spawn `printf '\033[31mok\033[0m'; exit 0` 后校验 `child-exited`），可放进 `#[ignore]` 集成测试 |

## 9. 验收脚本（T1 结束后每次回归都跑）

```bash
# 1. 终端行为
ls --color=always; echo $TERM; stty size; tput colors        # 期望 xterm-256color / 256
vim +'set bg?' +q; htop -d 5                                 # 全屏程序与 SIGWINCH
printf '\e]7;file://host/tmp\e\\'                            # 新标签应继承 /tmp
# 2. 输入法
echo 中文输入测试
# 3. 空闲
top -p $(pgrep -f mojia-terminal)   # 静置 60s，CPU 应 ≈0%
# 4. 构建
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## 10. 开放问题（T2/T4 前定）

1. 首选项用独立窗口还是"就地弹出"（gnome-terminal 用独立窗口）？倾向独立窗口，代码简单。
2. 要不要跟随系统深色模式自动切 palette（`color-scheme`）？倾向要，但 T2 再开。
3. `Ctrl+C` 是否允许配成复制（会牺牲中断）？倾向**不提供**，只支持 `Ctrl+Shift+C`。
4. 分屏（`tmux` 之外的 `Ctrl+Shift+D`）要不要做？gnome-terminal 不做；先不做。
5. 单实例 server 是"总是常驻"还是"有窗口才活"？gnome-terminal 是常驻（`--server`），
   我们倾向**有窗口才活**，退化成"第二个进程把请求发给已有进程后退出"。
