# mojia

> 一个用 Rust + GTK4 编写的、GNOME 风格的 Linux 桌面环境（未来可能演进为完整发行版）。
>
> **单仓库**：合成器 / Shell / 会话 / 输入法（引擎 + IBus 前端 + Wayland 前端）/
> 维护工具都在这里。一次 `cargo build`、一次 `cargo test --workspace` 全部覆盖。

## 定位

| 维度 | 目标 |
|---|---|
| 体验基线 | GNOME Shell（顶栏 / Overview / 应用网格 / 动态工作区 / Quick Settings / 通知 / OSD） |
| 默认窗口模型 | **Stacking（浮动叠放）**，带边缘吸附；Tiling 作为**可切换的布局引擎**，不是默认 |
| 技术栈 | Rust（合成器与守护进程）+ GTK4 / libadwaita（Shell UI） |
| 显示栈 | 原生 Wayland 合成器（Smithay），XWayland 兼容 X11 应用 |
| 演进目标 | 会话 → 发行版镜像（可启动、可安装、可更新） |

## 文档

| 文档 | 内容 |
|---|---|
| [docs/01-analysis.md](docs/01-analysis.md) | 现状分析：GNOME 技术栈拆解、四条技术路线对比、关键决策、非目标 |
| [docs/02-architecture.md](docs/02-architecture.md) | 总体架构：进程模型、crate 划分、数据模型、协议、渲染、输入、设置、安全 |
| [docs/03-window-management.md](docs/03-window-management.md) | 窗口管理设计：布局引擎抽象、Stacking 与 Tiling 细节、状态机、边界情况 |
| [docs/04-roadmap.md](docs/04-roadmap.md) | 里程碑 M0–M7、验收标准、风险登记、度量指标 |
| [docs/05-references.md](docs/05-references.md) | Smithay 生态的参考实现清单：读什么、抄什么、按里程碑的阅读顺序 |
| [docs/06-m0-notes.md](docs/06-m0-notes.md) | **M0 实现记录**：怎么跑、实现结构、踩过的坑、已知限制 |
| [docs/07-m1-notes.md](docs/07-m1-notes.md) | **M1 实现记录**：dmabuf、吸附、动态工作区、MRU 焦点栈、纯逻辑分层 |
| [docs/08-shell-components.md](docs/08-shell-components.md) | **Shell 组件全景**：顶栏/Dock/桌面图标/托盘/剪贴板…以及"为什么不做扩展系统" |
| [docs/09-m2-notes.md](docs/09-m2-notes.md) | **M2 实现记录**：layer-shell、工作区、Shell 控制面、顶栏与 Dock |
| [docs/10-m3-popup.md](docs/10-m3-popup.md) | **M3（一）**：打通 `xdg_popup`（面板菜单、grab、Esc） |
| [docs/11-m4-lock.md](docs/11-m4-lock.md) | **M4（三）锁屏**：合成器权威的锁定状态、自研协议、PAM 认证与踩坑 |
| [docs/12-m4-shell-polish.md](docs/12-m4-shell-polish.md) | **M4（四）Shell 完善**：通知中心、Dock 右键菜单、空闲自动锁，以及两个隐蔽 bug |
| [docs/13-m4-dock.md](docs/13-m4-dock.md) | **M4（五）Dock**：自动隐藏（三策略）、拖拽重排；X11 焦点判定的坑 |
| [docs/14-m4-ssd.md](docs/14-m4-ssd.md) | **M4（六）X11 SSD**：自绘标题栏（标题文字 + 关闭/最大化 + 拖动 + 边框缩放） |
| [docs/15-capture-plan.md](docs/15-capture-plan.md) | **M4（七）截图**：`wlr-screencopy` 实现 + 方案调研（含垂直翻转的坑） |
| [docs/16-gap-analysis.md](docs/16-gap-analysis.md) | **整体盘点**：对照 GNOME / 扩展 / portal，还缺什么、按什么顺序补 |
| [docs/17-compositor-protocols.md](docs/17-compositor-protocols.md) | **合成器补课**：idle-inhibit（修"看视频锁屏"）、最小化、一打日常协议 |
| [docs/18-input-method.md](docs/18-input-method.md) | **输入法打通**：`text-input-v3` + `input-method-v2`、候选窗、X11 兜底转发 |
| [docs/19-terminal-plan.md](docs/19-terminal-plan.md) | **终端（mojia-terminal）规划**：VTE 4 选型、可移植档位、gnome-terminal 样式对照、里程碑 T0–T5 |
| [docs/21-web-browser-plan.md](docs/21-web-browser-plan.md) | **浏览器（mojia-web）规划**：WebKitGTK 6.0 + `webkit6 0.6` 绑定（本机已端到端跑通）、横排标签 + 标签组 + 平铺分屏、core/engine/ui 分层、W0–W6 里程碑、风险与性能预算 |
| [docs/20-file-manager-plan.md](docs/20-file-manager-plan.md) | **文件管理器（mojia-files）**：规划 + F0–F5 落地记录（gio 只在 core、Nautilus 46 实测对照、操作安全规则与“怎么安全地测”、桌面集成） |
| [docs/22-settings-plan.md](docs/22-settings-plan.md) | **设置中心（mojia-settings）规划**：命名（settings 而不是 config/controls）、与 Shell/Quick Settings 的三面边界、两层真源（dconf vs 应用 TOML）、schema 清单、pane 清单与 S0–S4 里程碑；**磁盘/字体/输入法不再各自成小工具，都变成 pane** |
| [docs/23-greeter-plan.md](docs/23-greeter-plan.md) | **登录管理器（mojia-greeter）**：Wayland 时代「DM」被拆成三段、为什么只写 greeter 而把认证/VT 交给 greetd、greetd 协议与坑、合成器 `--greeter` 模式、DRM/VT 交接、与锁屏的边界、G0–G5 |
| [docs/ime/README.md](docs/ime/README.md) | **输入法子系统的完整文档**（引擎、词典、配置、两个前端、安装） |

## 当前状态

**M2 骨架完成**：合成器 + Shell（顶栏与 Dock）分成两个进程跑起来了（约 5200 行 Rust / Smithay 0.7 / GTK4）。

- 合成器：dmabuf、吸附、动态工作区、MRU 焦点栈、`zwlr_layer_shell_v1`、**工作区（work area）**、
  **`xdg_popup`（含 layer 父表面、grab、Esc 关闭）**
- Shell：顶栏（工作区指示 / 日期时钟 / **Vitals** / **托盘** / **磁盘菜单** / 窗口列表 popover）、
  底部 Dock（pinned + 运行中的应用）、**Alt-Tab 切换器**、
  **Overview（应用网格 + 搜索 + 窗口缩略图 + 跨工作区拖拽）**、**窗口尺寸/打开动画**
- **XWayland**（X11 应用，含键盘焦点、自绘标题栏 + 边框缩放）
- **截图**（`wlr-screencopy`：整输出 / 区域，grim 类工具可用）+
  **Dock 悬停缩略图** + **Alt-Tab 缩略图**+ **通知守护**（`org.freedesktop.Notifications`）
- **锁屏**（`Mod+L`，PAM `login` 服务认证，锁定后快捷键与点击全部屏蔽）
- **日常协议**：`idle-inhibit`（看视频不锁屏）/ `idle-notify` / 指针约束与相对指针 /
  快捷键抑制 / 主选区 / `xdg-activation` / 装饰协商 / X11 键盘抓取
- **中文输入**：`text-input-v3` + `input-method-v2`（合成器侧）+ 自研输入法
  （`crates/mojia-ime-*`，同一仓库）；候选窗由输入法自绘，会话启动时自动拉起
  （见 [docs/18](docs/18-input-method.md)、[docs/ime](docs/ime/README.md)）
- **最小化**（`Mod+H`，Dock 点已聚焦图标也可收起）
- **通知中心**（历史 + 未读角标 + 勿扰）、**空闲自动锁**（读 gsettings `idle-delay`）、
  **Dock 右键菜单**（切窗口 / 新建窗口 / 固定或移除）、**Dock 自动隐藏**、
  **Dock 拖拽重排**（这三件事现在写同一个键：`org.mojia.dock`）
- **设置中心**（`mojia-settings`，S0–S3）：侧栏按控制中心式分**五组 25 个面板**
  （未实装的置灰标里程碑），搜索 + 深链接；已实装外观 / 桌面与面板 / 键盘 / 输入法 /
  存储 / 电源 / 通知 / 多任务 / 隐私 / 声音 / 网络 / 蓝牙 / 打印机 / 应用 / 搜索 /
  区域与语言 / 无障碍 / 用户 / 日期与时间 / 系统信息；显示器只有夜灯（暖色叠加，
  分辨率等要等 output-management）。顶栏时钟、Dock、快捷键、勿扰都读 dconf
  里的同一批键，改完**立即生效**（见 [docs/22](docs/22-settings-plan.md)）
- **输入法框架**：`org.mojia.ime.enabled-engines` 决定会话拉起哪些原生引擎；
  设置里列本机已装的 IBus 引擎（只读，需要 ibus-daemon）。**引擎内部偏好仍在
  `mojia-ime-settings`**——系统管框架，引擎管自己
- **DRM 后端（第一/二阶段）**：`mojia-comp --drm-check` 只读自检（libseat 会话 + udev +
  DRM/GBM/EGL + connector/CRTC/mode，可在桌面里直接跑）；`--drm-takeover` 在自己的 VT 上
  真的设模式并做页翻转（红/绿/蓝三帧）
- **DRM 探针**：`cargo run -p mojia-comp --example egl-probe` / `--example drm-probe`
  在不拿 DRM master 的前提下验证 EGL/GLES、KMS 枚举、GBM 分配与渲染目标矩阵
  （本机 NVIDIA 的结论：EGL 可用、`gbm_surface` 渲染链路已跑通，
  但 EGLImage renderbuffer 不可用——DRM 后端按 gbm_surface 写，见 docs/22 §32–§35；
  `--example drm-flip` 与 `mojia-comp --drm-takeover` 均已在自有 VT 上实测到
  **真 modeset + 页翻转**；`mojia-comp --drm` 已经把 DRM 接进合成器本体
  （能出桌面 + 输入），见 docs/22 §40–§60）
- **跑一次 DRM 会话只要两条命令**（普通用户，自己的 VT 上）：
  `scripts/go-drm.sh [--command 程序]` 起会话（自动清残留 Shell、开会话总线、
  设看门狗、开快照），退出后 `scripts/drm-report.sh` 提炼日志要点并给出 PNG 快照
  （输出只有 ASCII，VT 控制台能看）
- **三条"一条命令出结论"的 VT 自检**（都不用按键，看门狗自己退出）：
  `scripts/boot-check.sh` 只验**起得来**（输出接管 → 第一帧 modeset → 帧循环 →
  Shell 面板/Dock 变组件 → 每屏配置落地 → org.mojia.* schema 可见）；
  `scripts/tty3-check.sh` 验截图（dmabuf + toplevel）；
  `scripts/dpms-check.sh` 验熄屏（DPMS off/on）、`scripts/multioutput-check.sh`
  验**扩展桌面**（两块屏各接管、桌面变宽、每屏一个面板、每屏配置落地）。
  四条都只输出 ASCII（VT 控制台没有中文字形），最后一行是 `RESULT: PASS/FAIL`；
  都支持 `*_VERDICT_ONLY=1` 复看已有日志
- **显示器**：`mojia-display` 只读 `/sys/class/drm` + 解析 EDID（厂商/型号/生产周/
  分辨率与刷新率），**不需要 DRM master**，所以不打扰正在跑的会话；夜灯由合成器叠一层暖色
- **存储**：`mojia-udisks` 把 UDisks2 封装抽出来，顶栏磁盘菜单与设置中心共用；
  系统卷只读（不给卸载），不提供格式化/分区
- **音量键 + OSD**：合成器拦截 `XF86Audio*` 键 → Shell 调 `mojia-audio`（pactl）→
  底部居中 OSD；`scripts/osd-preview.sh` / `scripts/overview-preview.sh`
  不需要合成器就能截图回归（OSD / 概览搜索）
- 两者通过 unix socket 控制面交换窗口列表与工作区状态
- 空闲 CPU = 0，clippy 干净

> **仓库现在有五个"日常软件"**：桌面（合成器 + Shell）、终端（`mojia-terminal`）、
> 文件管理器（`mojia-files`）、浏览器（`mojia-web`，W0–W6 已收口）、
> 设置中心（`mojia-settings`，S0 已完成）。
> `cargo test --workspace` 现在是 **1050 个测试**；`mojia-web` 的端到端验收脚本是
> `python3 scripts/web-acceptance.py`（无头 Xvfb，19/19）；
> 设置中心的截图回归是 `xvfb-run -a ./target/debug/mojia-settings --pane=about --screenshot=/tmp/a.png`。

```bash
sh scripts/setup-deps.sh    # 一次性：编译系统缺失的 gtk4-layer-shell 到 ~/.local/mojia
. scripts/env.sh             # 同时把 data/schemas 编成 GSETTINGS_SCHEMA_DIR（org.mojia.* 要用）
cargo build

# 起会话：合成器 + Shell + 输入法（同一个 target/，自动拉起 mojia-ime-wayland）
MOJIA_MOD_KEY=ctrl ./target/debug/mojia-session
cargo test --workspace        # 桌面 + 输入法 + 终端 + 文件管理器 + 浏览器 + 设置，1050 个测试
```

![M2](docs/images/m2-shell.png)

| 快捷键（`<Mod>` 默认 Super） | 作用 |
|---|---|
| `<Mod>`+左键拖动 / 右键拖动 | 移动（拖到边缘吸附、顶部最大化）/ 右下角缩放 |
| `<Mod>`+← → ↑ ↓ | 左半屏 / 右半屏 / 最大化 / 还原 |
| `<Mod>`+Tab | MRU 切换窗口（+Shift 反向） |
| `<Mod>`+1..9 / +Shift+1..9 | 切工作区 / 把窗口搬过去 |
| `<Mod>`+Q / `<Mod>`+Escape | 关闭窗口 / 退出合成器（都可在 设置 › 键盘 里改） |

> 顶栏的工作区点、Dock 的图标都可以直接点；面板弹出菜单（popover）还没打通，见 docs/09。

> nested 跑在 GNOME 里时 Super 会被宿主占用，用 `MOJIA_MOD_KEY=ctrl`（或 `--mod-key`）。

下一步：顶栏输入法指示（中/英 + 候选翻页）、`content_hint`、`delete_surrounding_text`；
M3 剩余项（panel items / 壁纸 / 剪贴板历史）见 docs/16。

终端 `mojia-terminal` 的 **T3 完成**（GTK4 + VTE 4，标签 + 快捷键 + TOML 配置 + 首选项 + 深浅色 + 搜索/链接/右键菜单 + 标签分离）：

```bash
. scripts/env.sh
cargo build
./target/debug/mojia-terminal            # 交互 shell
./target/debug/mojia-terminal -e htop    # 或直接跑命令
```

快捷键：`Ctrl+Shift+T/N/W`（标签/窗口/关标签）、`Ctrl+PageUp/Down`（切标签）、
`Ctrl+Shift+C/V`（复制/粘贴，`Ctrl+C` 仍然是 SIGINT）、`Ctrl+±/0`（缩放）、
`Ctrl+,`（首选项）、`Ctrl+Shift+F`（查找）、`F11`（全屏）；
右键菜单里有复制/粘贴/全选/打开链接/清屏重置，`Ctrl+点击` 打开超链接；
`Ctrl+Shift+D` 或标签右键可把标签分离到新窗口（进程不中断），文件拖进终端会粘贴转义后的路径。

配置在 `~/.config/mojia/terminal/config.toml`（首次运行自动生成带注释的模板）；
`scheme = "auto"` 跟随系统深浅色。下一步 T4（单实例 `--tab` / 默认终端注册），
路线见 [docs/19-terminal-plan.md](docs/19-terminal-plan.md)。

文件管理器 `mojia-files` 的 **F6 完成**（[docs/20](docs/20-file-manager-plan.md)）：
GTK4 + `gio`（`gio` 只在 `mojia-files-core` 里，UI 层零 gio 文件系统 API），
可独立运行、日常可用的文件管理器 —— 列表/图标双视图、标签页、地址栏补全、排序菜单、
typeahead、`Ctrl+H`；新建/重命名/回收站（含还原/清空）/永久删除/撤销；
复制/剪切/粘贴/拖拽 + 传输队列、进度条与取消、冲突对话框；
**`Ctrl+F` 递归搜索、属性（目录大小可取消）、批量重命名（模板+预览+整批撤销）**；
`org.freedesktop.FileManager1`、`--select`、侧栏设备、`.desktop`。

```bash
cargo run -p mojia-files                          # 主目录
cargo run -p mojia-files --select ~/notes.txt     # 打开所在目录并选中
sh scripts/files-sandbox.sh                       # 一次性沙箱里试所有破坏性操作
sh scripts/install-files.sh                       # 装成当前用户的文件管理器（~/.local）
cargo test -p mojia-files-core                    # 128 个测试（含回收站真实 IO），不需要 display
```

快捷键一览：`Ctrl+T/W`、`Ctrl+PageUp/Down`、`Ctrl+1/2`、`Ctrl+±/0`、`Ctrl+L`、`Ctrl+F`、
`Ctrl+H`、`Ctrl+A`、`Ctrl+C/X/V`、`Ctrl+Z`、`Ctrl+I`、`F2`、`Delete`、`Shift+Delete`、
`Ctrl+Shift+N`、`Alt+←/→/↑`、`F5`。

安全边界（都有测试）：拒绝根/家目录/系统目录、路径不许有 `..`、**不覆盖**同名、
复制**先暂存再发布**、同卷移动是原子 rename、跨卷移动是"暂存复制→发布→删源"、
替换是"先挪开再删，失败就放回"、符号链接只动链接本身、回收站失败绝不降级为永久删除、
删除类操作二次确认、批量重命名**先出计划再动手**（非法名/重名/已存在都在计划阶段拒掉）。
测试与图形验证**全部在临时目录/沙箱 HOME 里**跑，真实 `~/.local/share/Trash` 全程为 0。

明确没做的（见 docs/20 §21.5）：Tracker 全文搜索、树形列视图、压缩包浏览、
未挂载卷的 polkit 挂载、拖到文件夹行上（gtk-rs 0.11 无法从控件反查行）。

![F6](docs/images/f6-files.png)

浏览器 `mojia-web` 的 **W6 部分完成**（W0–W5 已可用）（[docs/21](docs/21-web-browser-plan.md)）：GTK4 + **WebKitGTK 6.0**
（`webkit6 0.6` 官方绑定，与仓库同一份 `gtk4 0.11` / `glib 0.22`）。布局同 Chrome/Firefox：
**第一排是标签页块**（标签组、点击切换、`✕` 关闭、`+` 新建、放不下横向滚动、窗口按钮同排），
**第二排是工具栏**（后退/前进/刷新·停止 + 地址栏补全 + ☆ 收藏 + 侧栏开关）。

- 标签：`Ctrl+T/W`、`Ctrl+Tab` / `Ctrl+Shift+Tab`、`target=_blank` 自动开新标签；**标签搜索 `Ctrl+Shift+E`**
- **会话恢复**：关窗（或 `Ctrl+Q`）落盘，下次启动还原窗口/标签/当前标签；坏文件改名 `session.json.bad`，不静默丢
- **单实例**：再敲一次 `mojia-web URL` 不开新进程，直接在当前窗口开标签（GApplication 命令行转发）
- 地址栏判定：URL / 搜索 / 本地路径 / `mailto:` 交给系统 / `javascript:` 绝不执行；`mojia://start` 起始页（快速拨号）
- 键位表在 `mojia-web-core::command`（40 条命令，窗口用 `EventControllerKey` 派发）：
  `Ctrl+L`、`Alt+←/→`、`Ctrl+R`、`Ctrl+=/-/0`、`Ctrl+F`、`Ctrl+P`、`Ctrl+Shift+N`、`Ctrl+Q`
- **标签组**：`Ctrl+Shift+G` 把当前标签成组；组头色片可折叠（成员不占位置、`Ctrl+Tab` 跳过），
  ▾ 菜单里改色/改名/关闭组/解散组；组随会话保存
- **侧栏四面板**（`F9` 开关）：书签 JSON（`Ctrl+D` 收藏）、历史 SQLite（搜索/单条删除/清空）、
  下载（进度 + 失败原因，落到 `~/Downloads` 并自动去重名）、笔记（`Ctrl+Shift+K`，存成 `notes/*.md`）
- **命令面板 `F2`**：搜索全部 40 条命令、`↑↓` 选择、`Enter` 执行（与键盘走同一个 `run_command`）
- **真正的 `mojia://` 内部页**：`mojia://start`（快速拨号）、`mojia://about`；进历史、进补全
- **地址栏补全**：已开标签 / 书签 / 历史 / 搜索四类打分，`↑↓` + `Enter` 直接打开
- **书签导入/导出**（Netscape HTML，Chrome/Firefox 通用）、**历史搜索/删除/清空**
- **权限默认拒绝**：弹窗询问（允许/拒绝/**记住这个站点**），记住才写 `permissions.json`；
  **外链**（`mailto:`/`magnet:`）与**证书错误**都走询问/交系统，不在页面里执行
- **下载真能用**：响应阶段判 MIME → 落到 `~/Downloads`（重名自动去重），面板里能取消/重试/打开/移除
- **隐私窗口**：`--private` 或 `Ctrl+Shift+N`；ephemeral 会话，不写历史/会话/权限，标题带 `[隐私]`
- **页内查找 `Ctrl+F`**：输入即查，Enter/Shift+Enter 前后跳，显示「共 N 处」
- **默认浏览器**：`sh scripts/install-web.sh`（`--set-default` 会调 `xdg-settings`）
- **打印 `Ctrl+P`**：走 WebKit 的打印对话框（打印机 / 打印到文件 / PDF）
- **下载另存为**：`config.toml` 里 `[downloads] ask = true` → 每次下载弹系统「另存为」；
  `dir` 可改下载目录（默认 `~/Downloads`，重名自动去重）
- **看视频不锁屏**：页面在出声时调 `GtkApplication::inhibit(IDLE)`（GNOME 的
  SessionManager 或 portal），没声音立刻释放
- **悬停缩略图**：鼠标在标签上停 400ms 弹出该页缩略图（snapshot 缩到 320 宽）
- **标签休眠**：`[memory] max_live_tabs`（默认 8）超了就把"最久没看、且不是固定/没出声/不在分屏"
  的标签页面释放掉，标签变暗，点回去自动重载；命令面板里还有手动 `tab.discard`
- **缩略图缓存**：每个标签的缩略图按"id + 内容版本"缓存 16 张，换页才失效，悬停再看不重复抓图
- **隐私窗口一眼可辨**：淡紫工具栏 + 「隐私」胶囊 + 状态栏「· 隐私窗口」
- **左右分屏（Firefox Split View 那种两栏）**：`Ctrl+Shift+S` 进出，标签右键也能进；
  拖分隔条调比例、`Ctrl+Shift+←/→` 或点栏切焦点（焦点栏描蓝边）、点第三个标签就换掉焦点那一栏；
  比例与焦点随会话恢复；关掉分屏里的标签会自动退出分屏
- `--engine stub`：没有 WebKit 或没有显示器时也能跑外壳（标题带 `[stub]`），用于 UI 回归与截图

```bash
cargo build -p mojia-web
./target/debug/mojia-web example.com          # 补 https://
./target/debug/mojia-web 'rust 生命周期'       # 走默认搜索引擎
./target/debug/mojia-web --engine stub --stub-title 冒烟   # 假页面（标题带 [stub]）
MOJIA_WEB_TABS=8 ./target/debug/mojia-web example.com     # 一次开 8 个标签（验收钩子）
MOJIA_WEB_HOME=/tmp/sandbox ./target/debug/mojia-web        # 配置/会话/缓存整体搬到临时目录

# 本机（X11 + NVIDIA 无 GBM/EGL）运行时要加这个，否则引擎初始化直接 abort：
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./target/debug/mojia-web https://example.com/
```

![W1](docs/images/w1-web-tabs.png)

标签搜索（`Ctrl+Shift+E`，输入即过滤，`Enter` 切换、`Esc` 关闭）：

![W1 tab search](docs/images/w1-web-tabsearch.png)

左右分屏（`Ctrl+Shift+S`，右栏是焦点栏）：

![W3 split](docs/images/w3-web-split.png)

打印（`Ctrl+P`，走系统打印对话框）：

![W6 print](docs/images/w6-web-print.png)

下载「另存为…」（`config.toml` 里 `ask = true`，走系统 portal 的保存对话框）：

![W6 save as](docs/images/w6-web-saveas.png)

隐私窗口（`--private` / `Ctrl+Shift+N`，工具栏淡紫 + 「隐私」标记 + 状态栏提示）：

![W6 private](docs/images/w6-web-private.png)

悬停缩略图（每个标签的页面小图，带缓存）：

![W6 thumb](docs/images/w6-web-thumb.png)

页内查找（`Ctrl+F`，右下角显示命中数）：

![W6 find](docs/images/w6-web-find.png)

权限弹窗（默认拒绝，可记住这个站点）：

![W5 permission](docs/images/w4-web-permission.png)

下载面板（真的下到了 `~/Downloads`，带打开/移除）：

![W4 downloads](docs/images/w4-web-downloads.png)

标签组 + 侧栏（这里是历史面板，`Ctrl+H`）：

![W2 panels](docs/images/w2-web-panels.png)

地址栏补全（标签 / 书签 / 历史 / 搜索四类）：

![W2 suggest](docs/images/w2-web-suggest.png)

分层和文件管理器同款纪律：`grep -rn webkit6 crates/mojia-web/src` 必须为空（WebKit 只在 engine），
`grep -rn 'gtk::' crates/mojia-web-core/src` 必须为空（纯逻辑可无显示单测，现在 48 个）。
W6 剩余项（鼠标手势、下载断点续传）见 docs/21 §24.3；
DevTools 受发行版 WebKit 构建限制（Ubuntu 的包里没带 inspector 前端），命令已接通。

## 代码结构

```
crates/
  # 桌面
  mojia-geom/      几何 + 纯计算（零依赖，可单测）
  mojia-wm/        吸附 / 动态工作区 / MRU 焦点栈 / Managed（只依赖 mojia-geom）
  mojia-comp/      合成器：smithay 后端、输入、渲染、协议、layer-shell、控制面 IPC
  mojia-shell/     Shell UI（GTK4 + layer-shell）：顶栏、Dock、概览、锁屏
  mojia-session/   会话入口：环境变量、D-Bus/systemd 导入、合成器 + 输入法生命周期
  # 终端（见 docs/19-terminal-plan.md）
  mojia-terminal-core/ 终端纯逻辑：调色板 / profile / 命令行 / 键位 / 启动参数（零 GTK）
  mojia-terminal/      终端 UI（GTK4 + VTE 4，bin: mojia-terminal）
  # 文件管理器（见 docs/20-file-manager-plan.md）
  mojia-files-core/  文件管理器平台层 + 纯逻辑：gio 枚举/属性/回收站 + 排序/面包屑/历史（零 GTK）
  mojia-files/       文件管理器 UI（GTK4，bin: mojia-files；Cargo.toml 里没有 gio）
  # 浏览器（见 docs/21-web-browser-plan.md）
  mojia-web-core/    浏览器纯逻辑：地址栏判定/补全、键位与命令表（40 条）、标签组、左右分屏模型、
                     会话、书签（含 HTML 导入导出）、历史 SQL、权限、内部页 HTML、XDG 路径
                     （零 GTK、123 个单测）
  mojia-web-engine/  引擎层：Engine trait + WebKitEngine（唯一 use webkit6 的地方）+ StubEngine
  mojia-web/         浏览器 UI（GTK4 + 手写 CSS，bin: mojia-web；Cargo.toml 里没有 webkit6）：
                     多标签/标签组、左右分屏（GtkPaned）、侧栏四面板、命令面板、地址栏补全、
                     页内查找、隐私窗口、权限/证书弹窗；`rusqlite` 只在这里
  # 输入法（见 docs/ime/README.md）
  mojia-ime-core/    引擎核心（librime 架构的 Rust 实现）
  mojia-ime-config/  配置 + XDG 路径（~/.config/mojia/ime）
  mojia-ime-session/ 前端无关的 Session：按键进、Action 出、View 投影
  mojia-ime-ibus/    IBus 前端（GNOME/KDE，bin: mojia-ime-engine）
  mojia-ime-wayland/ Wayland 前端（zwp_input_method_v2 + 自绘候选窗）
  mojia-ime-cli/     词典编译 / 数据检查
  mojia-ime-settings/GTK4 首选项
data/            systemd / wayland-sessions / ime（IBus component、mini 词典）
docs/            01..18 设计文档 + docs/ime/ 输入法文档
scripts/         env.sh / setup-deps.sh / demo.sh / install-ime.sh
```

## 环境要求（构建）

Ubuntu 24.04 已验证具备：GTK4 4.14、wayland-server、libinput、libdrm、gbm、EGL/GLESv2、libseat、meson/ninja。
**`libgtk4-layer-shell` 系统里没有**，用 `scripts/setup-deps.sh` 编译到 `~/.local/mojia`（不需要 root）。
> 注意：本机当前无外网，落地代码时需要 `cargo vendor` 预置依赖。

## 许可证

计划：二进制（合成器 / 会话 / greeter）GPL-3.0-or-later，公共库 crate 双许可 MIT/Apache-2.0。
