# 22 · 设置中心（mojia-settings）——命名、边界与设计

> 一句话结论：**名字叫「设置」，crate 叫 `mojia-settings`（模型层 `mojia-settings-core`）；
> 它是 Shell 的「慢速面」，不是 Shell 的一部分。**
>
> Shell 负责"现在就要改一下"（状态指示 + Quick Settings + OSD）；
> 设置中心负责"我想弄明白，然后长期改好"（可解释、可搜索、低频但重要）。
> 磁盘、字体这些**不再各自成小工具**，而是它的一个 pane；
> 但**输入法引擎自己的首选项不吞**——系统只管"有哪些输入法、怎么切"，
> 不管"某一个输入法内部怎么工作"（§2.4）。

---

## 0. 为什么现在必须做

现状：配置散在 **6 种存储、5 个 crate、0 个共享 schema** 里，还有一批只能改代码的硬编码。

| 今天在哪 | 内容 | 谁读 | 用户怎么改 |
|---|---|---|---|
| `org.gnome.desktop.interface` | 主题/图标/字体/光标/深色/缩放 | 所有 GTK/adw 应用、portal、shell | `gsettings`/`dconf-editor`（得知道键名） |
| `org.gnome.desktop.session.idle-delay` | 空闲自动锁 | `mojia-shell/src/idle.rs` → 合成器 | 同上 |
| `~/.config/mojia/dock.conf` | Dock 自动隐藏 + 固定应用 | `mojia-shell/src/dock.rs` | 手写文件 + 重启 Shell |
| `~/.config/mojia/terminal/config.toml` | 终端 | `mojia-terminal-core` | 应用内偏好对话框 |
| `~/.config/mojia/web/config.toml` | 浏览器 | `mojia-web-core` | 手写文件（没有 UI） |
| `~/.config/mojia/ime/config.yaml` | 输入法 | `mojia-ime-*` | `mojia-ime-settings`（独立二进制） |
| **不存在**（硬编码） | 快捷键、面板布局、Vitals 间隔、时钟格式、壁纸、通知保留 | 各部门 | 改代码重编 |
| 计划中（docs/20 §5.6） | 文件管理器 `config.toml` | — | 还没有 |

三个后果：

1. **改不了**：快捷键、面板顺序、Dock 固定项、Vitals 采样间隔、壁纸全是编译期常量。
2. **发现不了**：`dock.conf` 是"读过源码才知道"的配置；`web/config.toml` 连入口都没有。
3. **看不全**：连我们自己排查问题都要翻五个文件、跑三条 `gsettings get`。

设置中心是这件事的**强制函数**：有了它，新功能才有地方"放配置"，而不是继续顺手加一个 conf 文件。
反过来，这也是为什么它必须**先定义好数据模型**再写 UI——否则只是把六个文件换成六个 pane，
问题一个没解决。

---

## 1. 命名：为什么是 settings 而不是 config / controls

### 1.1 候选对比（按"英文母语者的第一印象"打分，UI 名字最终会被翻译）

| 候选 | 第一印象 | 问题 | 结论 |
|---|---|---|---|
| `config` | 开发者词、文件名、`/etc` | 用户不会在应用网格里找 "config"；而且仓库里 `mojia-ime-config` 是**库**，同名会混淆 | ❌ |
| `controls` | 物理控件 / 媒体控制（media controls） | 复数像"控制器集合"，和 Shell 的快捷开关语义撞车 | ❌ |
| `control-center` | 2005–2015 年的系统面板集合 | **现代英语里 Control Center = iOS/macOS 的快捷开关面板**，正好是我们 Shell 要做的那块；`center` 还是美式拼写 | ❌ |
| `preferences` | macOS 旧称，偏"每个应用的偏好" | 我们有网络/电源/存储这类系统项，不只是偏好 | 备选（用于"应用"分段） |
| **`settings`** | 与 GNOME / Android / Windows 11 / macOS 13+ 一致 | 无 | ✅ |

现代 GUI 的用词已经把两件事分开了：

- **Settings**：慢、全、可搜索的配置（本设计）
- **Control Center / Quick Settings**：快的开关面板（Shell）

跟进这个名字还有一个实际好处：**用户搜索"设置"就能找到**，且中文译名不用纠结（GNOME 官方译法就是「设置」）。

### 1.2 定名

| 层 | 名字 | 说明 |
|---|---|---|
| 用户可见 | **设置**（英文 Settings） | 文档口语里叫「设置中心」，用来和 Shell 的「快速设置」区分 |
| 二进制 / crate | `mojia-settings` | 沿用 `mojia-files` / `mojia-web` / `mojia-terminal` 的约定 |
| 模型层 crate | `mojia-settings-core` | 沿用 `*-core` 的约定：无 GTK、可单测 |
| 应用 ID | `org.mojia.Settings` | 与 `org.mojia.Files` / `org.mojia.Web` 同族 |
| desktop | `data/applications/org.mojia.Settings.desktop` | `Categories=Settings;DesktopSettings;` + 中文 `Name[zh_CN]=设置` |
| 深链接 | `mojia-settings --pane appearance --highlight color-scheme` | 见 §7.2 |

**两个应用 ID，各管各的**（见 §2.4）：

| 谁 | 应用 ID | 管什么 |
|---|---|---|
| 系统设置 | `org.mojia.Settings` | **输入法框架**：装了哪些引擎、启用哪些、顺序、切换键 |
| 输入法自己的首选项 | `im.mojia.ImeSettings`（原 `im.mojia.Settings` 改名，避免和系统设置混淆） | **这个引擎的内部行为**：候选数、模糊音、简繁、词库 |

二进制仍然叫 `mojia-ime-settings`（IBus 引擎的 `setup` 属性是按**路径** spawn 它的，
见 `mojia-ime-ibus/src/ibus/engine.rs:420`，改二进制名反而会拆掉这条链）；
只改 GTK 应用 ID 这一行，顺带把两个 ID 的语义拉开。

> 顺带修正 docs/02 §2 的历史计划：`mojia-config` 与 `mojia-control-center` 不再单独建。
> `mojia-config` 的职责（schema 常量、默认值、校验）落在 `mojia-settings-core`；
> UI 就是 `mojia-settings`。

---

## 2. 三个面：谁负责什么

```
┌──────────────────────────────────────────────────────────────────┐
│ mojia-comp      策略与状态：布局、焦点、空闲、输出、壁纸渲染        │  ← 不做 UI
├──────────────────────────────────────────────────────────────────┤
│ mojia-shell     「现在就要改一下」                                 │
│                 顶栏指示（工作区/时钟/托盘/输入法/Vitals/磁盘/电池）  │
│                 Quick Settings（音量/亮度/勿扰/网络/蓝牙/锁屏/关机） │
│                 OSD、通知横幅、Dock                                  │
│                 ★ 同时也是 comp 的「设置入口」：把 dconf 的值翻译成   │
│                   ctl-socket 请求下发给合成器（今天 idle-delay 已经   │
│                   是这么走的）                                       │
├──────────────────────────────────────────────────────────────────┤
│ mojia-settings  「我要弄明白并长期改好」                            │
│                 普通 toplevel 窗口（不是 layer-shell！）             │
│                 侧栏 + pane + 搜索 + 深链接                          │
└──────────────────────────────────────────────────────────────────┘
```

### 2.1 三条判定规则

一个开关该放 Shell 还是设置中心：

1. **一天点几次以上？** 是 → Shell（音量、亮度、勿扰、Wi-Fi）。
2. **需要解释、有 3 个以上取值、或需要搜索才能找到？** 是 → 设置中心（主题、缩放、空闲时间、快捷键）。
3. **盲操作会不会出事？** 会（格式化磁盘、改时区、切用户）→ 设置中心，并加确认。

**规则 4（防漂移）**：两边**共用同一份键目录**（`mojia-settings-core`），
Quick Settings 不是"另一套配置"，只是同一批键的一个快捷视图。
Quick Settings 里的每一项都必须能跳到设置中心的对应位置（GNOME 的做法）。

### 2.2 为什么设置不是 Shell 的一部分

| 方案 | 问题 |
|---|---|
| 做成 layer-shell 全屏层（像 Overview） | 不能并排、不能被 Alt-Tab、不能截图/录屏、不能最小化；而且在别的桌面（nested 开发 / GNOME）里根本起不来 |
| 合并进 `mojia-shell` 进程 | Shell 崩了设置也没了；Shell 已经有面板/Dock/Overview/通知/锁屏，再塞 6k 行会变成第二个"上帝进程" |
| **普通 toplevel 应用（选定）** | 可多任务、可只跑它、可在 Xvfb 里截图做回归，`org.mojia.Settings` 单实例 |

### 2.3 硬规则：不许有"摆设开关"

设置里出现的每一行，**必须在当前版本对系统有可见影响**。
每个键在目录里都要声明 `applied_by`（`comp` / `shell` / `host-app`），
目录测试断言它非空（§9）。没接上的选项先不显示，不要发一半——否则用户会以为坏了。

反面例子（本机实测，都是"看起来能改其实改不动"）：

- `org.gnome.desktop.interface.font-antialiasing` / `font-hinting`：真源在 gnome-settings-daemon → fontconfig，
  我们没有 gsd → 写了没用。**pane 里不出现**。
- `org.gnome.desktop.interface.accent-color`：本机 schema（Ubuntu 24.04 / GNOME 46）**没有这个键**
  （`gsettings get` 报"没有这个键"），GNOME 47 才加。见 §4.4 的降级策略。
- `org.gnome.desktop.peripherals.keyboard.repeat`：Wayland 下按键重复是**合成器**的事
  （`wl_keyboard.repeat_info`），我们还没实现。→ 必须先补合成器，再显示这个选项。

### 2.4 框架 vs 插件：系统设置不管"某个插件的内部偏好"

这条边界不只适用于输入法，它决定了整个设置中心的边界：

| 系统设置拥有 | 插件（引擎/后端）自己拥有 |
|---|---|
| **有哪些**插件、启用哪些、顺序 | 它自己的行为细节 |
| 全局快捷键、默认项 | 该插件特有的选项（换一个同类插件就不存在了） |
| 状态与指示器 | 它自己的数据库/词库 |

判定问句：**"换一个同类插件，这个选项还存在吗？"**
不存在 → 属于插件，不属于系统设置。

具体到本仓库：

| 系统设置里 | 留在插件里 |
|---|---|
| 输入法：引擎清单、启用/顺序、切换键、指示器 | `mojia-ime-settings`：候选数、模糊音、简繁、词库（fcitx5 有自己的 config，IBus 有自己的 setup） |
| 存储：卷列表、挂载/卸载/弹出 | UDisks2/文件系统自己的参数 |
| 网络：连哪个 Wi-Fi、代理开关 | NetworkManager 连接配置的细节（将来再说） |
| 终端/文件/浏览器：**一条都不进**（v1） | 它们自己的 `config.toml` 与应用内偏好 |

实现上就是**委托**：系统设置里每个引擎一行，右侧一个「首选项…」按钮，
按引擎元数据里声明的 `setup` 命令 spawn 它——IBus 的 `component/*.xml` 本来就是这个惯例
（本机实测：`<engine>` 下的 `<setup>/usr/libexec/ibus-setup-libpinyin libpinyin</setup>`
连参数都带）。我们自己的 `data/ime/mojia.xml` 已经补上
`<setup>mojia-ime-settings</setup>`。

这样"加一个输入法引擎"不需要改设置中心的代码，"某个引擎加一个选项"也不需要。

---

## 3. 小工具去哪了（"不再作为独立工具"的具体含义）

| 今天的小工具 | 现在形态 | 去向 |
|---|---|---|
| 磁盘菜单（`shell/drives.rs`，394 行） | 顶栏 popover，只做挂载/卸载 | **popover 保留**（插 U 盘就要立刻挂载）；完整视图进 **设置 › 存储**（所有卷、占用、挂载点、弹出、SMART 只读）。不做 `mojia-disks` |
| Vitals（`shell/vitals.rs`） | 顶栏指示 | **指示保留**（实时性属于 Shell）；它的配置（间隔、显示哪几项）进 **设置 › 桌面与面板**。**不做**独立的系统监视器——设置页只显示"可改的值"，不放实时图表 |
| 输入法首选项（`mojia-ime-settings`，405 行） | 独立二进制 | **保留**——这是"某个引擎"的内部偏好（候选数/模糊音/词库）。系统设置只做 **设置 › 输入法** 的框架部分：引擎清单、启用与顺序、切换键，外加每行一个「首选项…」按钮 spawn 它（§2.4） |
| 字体 | 只有 `gsettings` 键 | **设置 › 外观 › 字体**（系统字体 / 等宽字体 / 缩放 / 光标大小 + 字体选择器）。**不做字体查看器**；"安装字体"只给一个"打开 ~/.local/share/fonts"按钮 + `fc-cache` 提示 |
| 时钟 / 农历 | 硬编码格式 | **设置 › 日期与时间**（24 小时制、秒、日期、星期、农历开关 → 复用 `org.gnome.desktop.interface.clock-*`） |
| 快捷键 | 硬编码 + `MOJIA_MOD_KEY` 环境变量 | **设置 › 键盘 › 快捷键**（录制 + 冲突检测；合成器改成从设置读，见 §4.5） |
| 托盘 / 剪贴板 / 通知 | 固定显示、DND 在内存里 | 开关进 **设置 › 桌面与面板 / 通知**；面板指示与勿扰按钮留在 Shell |
| 壁纸 / 主题 | 纯色背景 | **设置 › 外观**；合成器补"读图片 + 渲染背景" |
| 终端 / 文件 / 浏览器的偏好 | 各自的应用内对话框 / TOML | **v1 不动**（见 §4.3）：应用内改，设置中心只给"打开配置文件 / 在该应用中打开偏好" |
| 网络 / 蓝牙 / 声音 / 用户 | 无 | 设置中心新 pane，但**依赖 NM / BlueZ / PipeWire / polkit**，排在 S3（§8） |

一个判断口诀：**"它是 pane 还是 panel item？"**
需要解释、有多个值、要搜索 → pane；只需要一眼状态或一键切换 → panel item。
两条都不满足的东西（比如"独立的小应用"）默认不做。

---

## 4. 数据模型（本设计最重要的部分）

### 4.1 两层真源，只有一个写者

| 层 | 存哪 | 判定问句 | 例子 |
|---|---|---|---|
| **层 1：桌面级 / 跨进程** | dconf（gsettings） | **除了本应用，还有别的进程要读吗？** | 外观、字体、空闲、壁纸、快捷键、面板/Dock 布局 |
| **层 2：应用私有** | `~/.config/mojia/<app>/config.toml`（或 `.yaml`） | 只有本应用读，且希望可 diff / 可手写 / 可单测 | 终端的配色与快捷键、浏览器的下载策略、输入法词库选项 |

**为什么不统一到 dconf**：终端/文件/浏览器选 TOML 是**有意的**（docs/19、20、21 都写了理由：
可 diff、可移植、可单测、坏文件不覆盖）。强行 dconf 化会丢掉这些性质，还要给每台机器装 schema。
**为什么不统一到 TOML**：跨进程变更通知（inotify 每个进程一套）、portal 生态兼容、
`dconf-editor` 可见性都要自己造。dconf 已经免费提供。

**写者唯一**：每个键只有一个"存储 + 一组校验规则"（在 `mojia-settings-core` 里声明），
但**可以有多个 UI**（Quick Settings 和设置中心都写 `show-banners`）——它们调同一个 API。

### 4.2 schema 清单

**复用 `org.gnome.*`（兼容优先，docs/01 DR-4）**

| schema | 我们真正用到的键 | 读方 |
|---|---|---|
| `org.gnome.desktop.interface` | `color-scheme`、`font-name`、`monospace-font-name`、`document-font-name`、`text-scaling-factor`、`gtk-theme`、`icon-theme`、`cursor-theme`、`cursor-size`、`clock-format`、`clock-show-seconds`、`clock-show-date`、`clock-show-weekday`、`enable-animations` | 所有 GTK/adw 应用、portal Settings、shell |
| `org.gnome.desktop.session` | `idle-delay` | shell → comp（**已在用**） |
| `org.gnome.desktop.notifications` | `show-banners`（= 勿扰） | shell 通知守护 |
| `org.gnome.desktop.background` | `picture-uri`、`picture-uri-dark`、`picture-options`、`primary-color` | shell → comp（待实现） |
| `org.gnome.desktop.peripherals.keyboard` | `repeat`、`delay`、`repeat-interval` | comp（待实现 key repeat） |
| `org.gnome.desktop.peripherals.mouse` / `.touchpad` | `speed`、`natural-scroll`、`tap-to-click`、`left-handed`、`accel-profile` | comp（接 libinput 后） |
| `org.gnome.desktop.wm.keybindings` | `close`、`switch-windows`、`switch-windows-backward`、`switch-to-workspace-1..9`、`move-to-workspace-1..9`、`move-to-side-n/e/s/w`、`toggle-maximized`、`unmaximize` | shell → comp |
| `org.gnome.shell.keybindings` | `toggle-overview`、`screenshot` | shell → comp |

**自有 `org.mojia.*`（GNOME 没有对应语义的）**

| schema（`data/schemas/org.mojia.gschema.xml`） | 键 | 读方 |
|---|---|---|
| `org.mojia.shell` | `panel.mode`(separate\|merged)、`panel.position`(top\|bottom)、`panel.height`、`panel.left/center/right`（item id 数组）、`vitals.interval`、`vitals.items`、`notifications.retention`、`clock.show-lunar` | shell |
| `org.mojia.dock` | `enabled`、`position`、`autohide`(never\|intelligent\|always)、`pinned`（string array） | shell → comp（**autohide 已有链路**，见 §4.5） |
| `org.mojia.wm` | `layout`(stacking\|tiling)、`snap-threshold`、`animations`、`workspaces.dynamic`、`focus-mode`(click\|sloppy) | shell → comp |
| `org.mojia.wm.keybindings` | `quit-session`、`lock-screen`、`switch-input-source`、`close-window`（GNOME 语义不同的才放这里） | shell → comp |
| `org.mojia.ime` | `engines`（启用的引擎，有序）、`default-engine`、`switch-key`、`show-indicator` | mojia-session / 两个前端（切换键经 shell → comp） |
| `org.mojia.interface` | `accent-color`（**仅在系统 schema 缺键时**作为回退，见 §4.4） | shell/portal |

规则：**有同名同义的 GNOME 键就复用，否则才建自己的。** 不复制一份 `org.mojia.desktop.interface`——
两份真源必然漂移。

schema 文件放 `data/schemas/`，开发时 `scripts/env.sh` 里加：

```sh
export GSETTINGS_SCHEMA_DIR="$PWD/data/schemas:$GSETTINGS_SCHEMA_DIR"
# 改完 xml 要编译；CI 用 --strict 校验
glib-compile-schemas --strict --dry-run data/schemas
```

### 4.3 后端抽象

`mojia-settings-core` **不链接 GTK，也不链接 gio**：

```rust
pub enum Backend { Gsettings, Toml, Yaml }        // 只有元数据用途

pub struct KeyDef {
    pub id: KeyId,                 // "dock.autohide" / "interface.color-scheme"
    pub backend: Backend,
    pub schema: &'static str,      // 层 1
    pub key: &'static str,
    pub file: Option<FileSpec>,    // 层 2
    pub value: ValueType,          // Bool | Int(Range) | Double(Range) | Enum(&[&str])
                                   // | Str | Color | Font | Accel | Path | StrList | AccelList
    pub default: Value,
    pub apply: ApplyScope,         // Immediate | RestartApp | NextSession
    pub applied_by: AppliedBy,     // Comp | Shell | HostApp —— 防"摆设开关"
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub subtitle_zh: &'static str,
    pub subtitle_en: &'static str,
    pub keywords: &'static [&'static str],
    pub pane: PaneId,
    pub section: SectionId,
}
```

- **读取/写入**由 UI 层实现 `trait Store { fn get(&self, k: &KeyDef) -> Value; fn set(...); fn watch(...) }`：
  - `GioStore`：`gio::Settings`（必须在 GTK 主线程；`portal.rs` 的坑：`gio::Settings` 不是 `Sync`，
    所以**不要**把它塞进 zbus 接口，那边继续走 `gsettings` 子进程）。
  - `FileStore<T>`：用目标应用自己的 `*-core` 配置类型做 `serde` 读写
    （`mojia-terminal-core::config::Config`、`mojia-ime-config::Config`……），
    **校验逻辑只有一份**，不用在设置里复述一遍 schema。
- **层 2 的注释保护**：`serde` 写 TOML 会丢注释，而终端的契约是"首次运行写带注释的模板"。
  所以 v1 **不通过设置中心写应用的 TOML**，只提供"打开配置文件 / 打开该应用的偏好对话框"；
  真要在设置里编辑，就用 `toml_edit`（保留格式），作为独立 PR。
  输入法的 `config.yaml` 本来就是生成物（没有注释契约），可以直接写。
- **热应用**：层 1 靠 dconf 广播（免费）；层 2 由**读方**订阅（`GFileMonitor`/inotify）。
  设置中心写完只管弹 toast，不负责通知别人。

### 4.4 能力探测与降级

启动时探测三件事，并据此决定 pane 的内容（**不能在裸系统上崩**）：

| 探测 | 失败时的行为 |
|---|---|
| `gio::SettingsSchemaSource` 有没有 `org.gnome.desktop.interface` | 外观 pane 显示"缺少 gsettings-desktop-schemas" + 一条安装命令；其余 pane 照常 |
| 有没有 `accent-color` 键（GNOME 47+） | 退回 `org.mojia.interface.accent-color`；portal 的读取顺序保持一致（先看有没有 GNOME 键，再看自己的）。**我们的 portal 是我们自己实现的**（`shell/portal.rs`），所以这条路是合法的 |
| 能不能连上合成器控制面（`$XDG_RUNTIME_DIR/mojia-*.ctl`） | 依赖 comp 的项标灰并说明"在 mojia 会话中生效"；设置中心在 GNOME/Xvfb 里仍可打开、可截图、可测 |

### 4.5 已迁移：`dock.conf` → `org.mojia.dock`（S1a）

`dock.conf` 现在是"手写文件 + 重启 Shell 生效"，而 Dock 的布局本来就要在设置里改，
和"层 1"的判定完全吻合。迁移很小：`pinned`（string array）+ `autohide`（enum）。

- **不做兼容读**（已定）：迁移时直接删 `dock.conf`，不写"读旧文件"的过渡代码——
  用户就是我们自己，留一条兼容分支只会变成下一个没人敢删的包袱。
- Shell 侧改成 `gio::Settings::connect_changed` → 现有 `Request::SetDockAutohide` 下发（链路已存在）。
- 拖拽重排直接写 `pinned`（Dock 自己写，设置中心读，同一个键）。

### 4.6 链路图（图里前两条今天已经是通的，只是缺写端 UI；第三条是新增）

```
设置中心 ──写 dconf──► org.mojia.dock.autohide
                              │ dconf 变更经 D-Bus 广播
                              ▼
                        mojia-shell（gio::Settings::connect_changed）
                              │ Request::SetDockAutohide（已有）
                              ▼
                        mojia-comp（wm.update_dock_autohide，已有）

设置中心 ──写 dconf──► org.gnome.desktop.session.idle-delay
                              ▼
                        mojia-shell/src/idle.rs（已有）──IPC──► comp 空闲策略（已有）

设置中心 ──写 dconf──► org.gnome.desktop.interface.clock-*
                              ▼
                        mojia-shell/src/clock.rs（S0 新增）──► 顶栏时钟立即重排格式

设置中心 ──写文件──► ~/.config/mojia/ime/config.yaml
                              ▼
                        mojia-ime-wayland / -ibus：SIGHUP → 重新 load（**新增**；
                        今天的行为是"下次登录才生效"，这个洞本来就存在）
```

**合成器永远不读 dconf。** 它是 smithay 的纯 Rust 进程，不链接 glib；
所有设置经 **Shell 这一个入口**翻译成 ctl-socket 请求。好处：合成器没有 GSettings 依赖、
没有线程亲和问题、键值解析与归一化只在一处（可单测）。
代价：Shell 挂了设置也下发不了——但 Shell 挂了桌面本来就不能用，可接受。

---

## 5. 结构

```
crates/
  mojia-settings-core/       无 GTK、无 gio：KeyDef 目录、ValueType、校验、pane 注册表、
                             keymap（动作清单 + accelerator 解析）、搜索索引、诊断信息
  mojia-settings/            GTK4 + 手写 CSS：侧栏 + pane + 行控件库 + 录制器 + 截图模式
```

```
mojia-settings
├── main.rs            GtkApplication("org.mojia.Settings")，单实例，--pane/--highlight/--screenshot
├── window.rs          侧栏(GtkListBox) + GtkStack + 搜索框 + toast
├── widgets.rs         PrefsGroup / PrefsRow（标题+副标题+尾部控件）/ 提示条 / 空状态
├── store/
│   ├── gio.rs         GioStore：gio::Settings 的读写与 watch
│   └── file.rs        FileStore：任意 serde 文档的读写 + GFileMonitor
└── panes/
    ├── appearance.rs  外观（深色、强调色、主题、图标、光标、字体、缩放、动画）
    ├── datetime.rs    日期与时间
    ├── keyboard.rs    键盘：快捷键（录制 / 恢复默认 / 冲突提示）
    ├── keyboard.rs    键盘 + 快捷键录制
    ├── desktop.rs     面板与 Dock（items、位置、自动隐藏、pinned、Vitals）
    ├── ime.rs         输入法框架：引擎清单/顺序/切换键 + 每引擎「首选项…」委托（§2.4）
    ├── storage.rs     存储（UDisks2 详情）
    ├── power.rs       电源（空闲、息屏、电池只读）
    ├── notifications.rs
    ├── about.rs       版本 / GPU / 内核 / 合成器能力 / 复制诊断信息
    └── …              显示、声音、网络、蓝牙、应用、隐私、用户、可访问性（S1+）
```

### 5.1 不用 libadwaita（沿用 docs/19 §2 / docs/20 §2 / docs/21 §4 的决定）

本机只有 `libadwaita-1.so.0`（1.5）运行库，**没有 dev 头文件**；引进它就多一个系统依赖，
还要把可移植下限从 GTK 4.14 抬到 Adw 1.4+。而 adw 里真正省事的六个控件，GTK 4.14 自己都有：

| GNOME（Adw） | 我们（GTK 4.14 + CSS） |
|---|---|
| `AdwPreferencesPage/Group/Row` | `GtkScrolledWindow` + `GtkBox` + 自写 `PrefsGroup`/`PrefsRow`（CSS 类） |
| `AdwNavigationSplitView` | 侧栏 `GtkListBox` + `GtkStack`（窗口默认 960×700，最小 640） |
| `AdwFontDialog` | `GtkFontDialog`（4.10+，已有） |
| `AdwColorDialog` | `GtkColorDialog`（4.10+，已有） |
| `AdwShortcutRow` + 录制 | `GtkEventControllerKey` + 自写录制弹层（要处理"只剩修饰键"和 Esc 取消） |
| `AdwAboutDialog` | 自绘"关于" pane（正好放诊断信息，比 adw 的更有用） |
| `AdwToastOverlay` / `AdwBanner` | `GtkRevealer` + 内联提示条 |

因为 `mojia-settings-core` 不含 GTK，将来真要换 adw，只换 UI 层。

### 5.2 行控件的"mojia 味"：右键三件套

每一行右键菜单：**恢复默认 / 复制 `gsettings set` 命令 / 在文件中打开**（层 2 才有第三项）。
这既是给高级用户的出口，也是给我们自己的排障工具（issue 里贴一条命令就能复现），
还能让我们少做冷门选项——想做的人自己去 dconf 改，不必等 UI。

---

## 6. 信息架构

目录按"整台机器的设置"排，参考 GNOME 46 / Ubuntu 24.04 的控制中心：五组，
**已实装的面板可以点进去，没实装的也列出来但置灰、右侧标里程碑**。

理由：① 用户能看见这台机器将来能配什么；② 我们不会忘掉某块没做；
③ 置灰行点不动，所以不违反"不许有摆设开关"（§2.3）。

| 组 | pane | 名称 | 状态 | 后端 / 依赖 |
|---|---|---|---|---|
| 连接 | `network` | 网络 | **✅ S3** | NetworkManager + polkit（经 nmcli） |
| | `bluetooth` | 蓝牙 | **✅ S3** | BlueZ + `bluetoothctl`（配对走它自带的 agent） |
| | `sharing` | 共享 | S3 | portal ScreenCast / RDP |
| 设备与显示 | `display` | 显示器 | S3 | comp：output-management、gamma |
| | `sound` | 声音 | **✅ S3** | `pactl`（PipeWire 的 pulse 兼容层） |
| | `power` | 电源 | **✅ S2**（自动锁屏 + 电池只读；DPMS 待 comp） | `org.gnome.desktop.session` + `/sys/class/power_supply` |
| | `multitasking` | 多任务 | **✅ S2** | GNOME 的 `dynamic-workspaces` / `num-workspaces`，Shell 下发 comp |
| | `appearance` | 外观 | **✅ S0** | dconf（`org.gnome.desktop.interface`） |
| | `desktop` | 桌面与面板 | **✅ S1a** | `org.mojia.dock` |
| 应用 | `apps` | 应用 | **✅ S3** | `.desktop` + `mimeapps.list` + `autostart/` |
| | `notifications` | 通知 | **✅ S2** | `show-banners`（=勿扰）+ `org.mojia.shell` |
| | `search` | 搜索 | **✅ S3** | `org.mojia.shell` 的 `search-*`；索引 = 设置目录本身 |
| | `online-accounts` | 在线账号 | S4 | GNOME Online Accounts 等价物 |
| 输入与硬件 | `mouse` | 鼠标和触控板 | S2 | `org.gnome.desktop.peripherals.*`；comp 接 libinput |
| | `keyboard` | 键盘 | **✅ S1b** | `org.mojia.wm.keybindings` + 录制器 |
| | `ime` | 输入法 | **✅ S1c** | `org.mojia.ime` + 引擎 `component/*.xml` 的 `<setup>` |
| | `color` | 色彩 | S3 | ICC / colord |
| | `printers` | 打印机 | **✅ S4** | CUPS（`lpstat` / `lpoptions` / `cancel`，`LC_ALL=C`） |
| 系统 | `a11y` | 无障碍 | S4 | `org.gnome.desktop.a11y.*` |
| | `privacy` | 隐私与安全 | **✅ S2**（回收站 + 最近使用） | 本机 Trash 目录 + `recently-used.xbel` |
| | `region` | 区域与语言 | **✅ S3** | `org.mojia.session` 的 `language` / `timezone`，会话启动器导出 LANG/TZ |
| | `users` | 用户 | **✅ S4**（只读信息 + `passwd`） | accountsservice（gdbus，只读） |
| | `datetime` | 日期与时间 | **✅ S0** | `org.gnome.desktop.interface.clock-*` |
| | `about` | 系统信息 | **✅ S0** | `/proc`、GTK、ctl 快照 |

> **21 / 25 实装**（§26–§31：打印机、隐私、用户、无障碍、显示器）。剩下 4 个不是没排期，
> 而是前置件还不存在（做了就是摆设）——每个都写清了卡在哪儿：§25。

> 体量：约 4.9k 行（含测试）。S2 之后每加一个面板都是"一个文件 + 一个 section"，
> 因为数据模型、行控件、搜索、深链接都已经在骨架里了。

## 7. 交互细节

### 7.1 搜索

`mojia-settings-core` 里维护一张扁平索引（每个键一行：中英标题、副标题、关键词、pane、section）。
匹配沿用 Overview 的风格（大小写无关子串 + 子序列），不引入新依赖。
结果点一下 → 跳到对应 pane 并**高亮该行**（滚动到可见 + 短暂描边）。

### 7.2 深链接

```
mojia-settings --pane=appearance --highlight=color-scheme
```

- Quick Settings 的齿轮 / 每一项的"详细信息" → 上面这条。
- `<Mod>+,` 打开设置（可选）。
- `--list-panes` 输出 pane id 与状态（给脚本和文档用）。
- `--size 980x1200` 调窗口尺寸（小屏；截图长页面时也用得上）。
- 作为 GApplication action 暴露（`org.mojia.Settings` 已运行时直接跳转，不新开窗口）。

### 7.3 录制快捷键

难点按顺序：①只剩修饰键时不能提交；②Esc 取消；③必须吃掉按键（否则 `<Super>q` 会把窗口关了）；
④冲突检测（同一个 accel 在另一个 action 上 → 提示"已用于 X，仍要使用吗"）；
⑤写回时保留我们**不认识**的 accel（GNOME 的键是数组，别人可能塞了 `<Mod>F9`），
实现方式：读出整个数组 → 只替换第一条 → 其余原样写回（有单测）。

### 7.4 字体 / 颜色

`GtkFontDialog`（带样例文本）和 `GtkColorDialog`。字体名沿用 Pango 描述（`Noto Sans 10`），
和 `org.gnome.desktop.interface.font-name` 的格式一致；等宽字体另有一个开关"跟随系统等宽字体"
（终端里已有 `use_system` 的先例）。

### 7.5 空状态与错误

- 没有该 schema → 行级提示，不整页崩。
- 写失败（dconf 只读 / 权限）→ 行尾红字 + toast，**保留用户输入**，不回弹。
- 依赖的服务不在（UDisks2 / NM / BlueZ）→ "该服务未运行" + 一条启动命令，不显示假数据。

---

## 8. 里程碑

| 里程碑 | 内容 | 验收（可执行） |
|---|---|---|
| **S0 骨架** | `mojia-settings-core` 目录 + `mojia-settings` 窗口/侧栏/搜索/行控件；`appearance`、`datetime`、`about` 三个 pane | ① 改深色/强调色/字号 → 任意 GTK 应用立即变；`gsettings get` 与 UI 一致 ② 搜索"字体/字号/dark"命中 ③ `xvfb-run -a ./target/debug/mojia-settings --pane=appearance --screenshot=/tmp/a.png` 出图 ④ `cargo test -p mojia-settings-core` 覆盖键目录不变式 |
| **S1 消灭硬编码** | `desktop`（Dock ✅ S1a）、`keyboard`（快捷键 ✅ S1b；重复速率随 comp）、`ime`（**框架** ✅ S1c：引擎清单/首选项委托，会话按清单拉起）；comp 当前需要：key repeat | ① 设置里改 Overview 键 → 立刻生效 ② Dock 自动隐藏改成 always → 立刻生效 ③ 输入法 pane 列出本机引擎，停用后**下次会话**不再拉起 ④ 点「首选项…」打开的**仍是引擎自己的对话框** |
| **S2 日常闭环** | `storage` ✅、`power` ✅（自动锁屏+电池）、`notifications` ✅；**待做**：壁纸（comp 读图渲染）、DPMS 息屏 | ① 插 U 盘 → 存储 pane 看到、挂载、在文件管理器打开 ② 空闲 N 分钟锁屏（策略由 dconf 下发，Shell 已在工作） ③ 勿扰在顶栏与设置里同源 ④ 换壁纸立即生效（待做） |
| **S3 生态依赖** | `apps` ✅、`sound` ✅、`network` ✅、`bluetooth` ✅、`region` ✅、`search` ✅、`display`、`sharing`、`color` | 每项都要"服务不在时不显示假数据"的负向测试 |
| **S4 特权与无障碍** | `users`、`privacy`、`a11y` | polkit 授权流程；不做则整段隐藏 |

S0 就能独立交付价值（改外观 + 关于/诊断），且**不碰合成器**——这是把风险切开的关键。

---

## 9. 测试策略（这个仓库的标准：能命令行跑、不碰用户真环境）

| 层 | 手段 |
|---|---|
| 键目录不变式（core 单测） | 每个 KeyDef：`applied_by` 非空、enum 默认值在枚举里、`pane` 存在、中英标题/关键词都非空、`schema` 与 `key` 非空且不自相矛盾；**同一个键不得出现在两个 pane** |
| schema 一致性（CI） | `glib-compile-schemas --strict --dry-run data/schemas`；再用 `gsettings --schemadir` + `list-keys` 断言我们声明的每个 `org.mojia.*` 键真的存在（缺键 = 测试失败，不是运行时才发现） |
| 校验/归一化（core 单测） | accel 解析（`<Super>Left`/`<Control><Shift>t`）、未知 accel 保留、数组替换只动一条、旧 `dock.conf` 迁移、`picture-uri` 的 `file://` 与裸路径 |
| dconf 写入（隔离） | `GSETTINGS_BACKEND=memory`（单测，不碰用户 dconf）；端到端用临时 profile：`XDG_CONFIG_HOME=$TMP DCONF_PROFILE=$TMP/profile` |
| 写入链路（不进 UI） | `mojia-settings --set=<键 ID>=<值>`：校验 → 写 dconf → **读回确认** → 打印等价的 `gsettings set` 命令。CI 用它验证"写进去真的等于读出来"（注意 `gio::Settings` 的写是异步的，一次性命令必须 `g_settings_sync()`，S0 踩过） |
| 文件后端（隔离） | `XDG_CONFIG_HOME` 指到临时目录（`mojia-terminal-core` 等已经支持，且各自有测试） |
| 截图回归 | `xvfb-run -a ./target/debug/mojia-settings --pane=X --screenshot=N.png`。**用 `GtkWidgetPaintable` + `GskRenderNode` 在进程内取图**，不依赖 X11 截屏，也不依赖合成器 |
| 磁盘（安全地测） | 模型对**录下来的** `GetManagedObjects` JSON 做断言（`drives.rs` 里 `volumes_from_objects` 已有这个形状）；挂载/卸载用 `loop` 设备 + 临时 UDisks2；**测试里禁止 `mkfs`/分区操作**，脚本里 grep 兜底 |
| 说明 | 与 `scripts/web-acceptance.py` 同一套路：一条命令、无头、可 CI。设置中心天然适合这个模式（纯 GTK，无合成器依赖） |

---

## 10. 风险与"不做"

| 风险 | 处理 |
|---|---|
| 变成"第二个上帝进程" | 每个 pane 独立文件、独立测试；core 不含 UI；`panes/` 之外不许出现业务逻辑 |
| 两套 UI 漂移（Quick Settings vs 设置） | 共用键目录；Quick Settings 只做"同一 KeyDef 的快捷渲染"；目录测试兜底（§9） |
| 摆了开关但没生效 | `applied_by` 必填 + 该 pane 的验收标准写"改完立刻生效"；没接上的不显示 |
| 系统没有 GNOME schema / 没有 dconf | 能力探测 + 行级降级；`about` 里能看见"缺什么" |
| 特权操作（格式化、时区、用户） | v1 一律不做需要 root 的事；不做需要 polkit 的写操作。**宁可少一块** |
| 破坏用户的注释 | 层 2 只读（§4.3）；要写就上 `toml_edit`，单独 PR |
| 多显示器 / 真实 DRM | `display` pane 排 S3，且 S3 前只显示"当前输出"（诚实，不假装） |
| i18n | v1 沿用仓库现状（中文字面量），但标题/副标题/关键词全部集中在 core，将来一次性提 gettext |

**明确不做**：内核参数/驱动管理、打印机（CUPS）、防火墙、分区/格式化、
字体查看器（字形表）、系统监视器（实时图表留在 Shell）、应用商店、
"控制中心"式的一屏 dashboard（那是 Quick Settings 的活）。

---

## 11. 需要同步修改的现有文档

| 文档 | 改什么 |
|---|---|
| `docs/02-architecture.md` §2 | `mojia-config` / `mojia-control-center` → `mojia-settings-core` / `mojia-settings` |
| `docs/02-architecture.md` §10 | "真源：dconf（唯一）" → "两层真源"（§4.1），并指向本文 |
| `docs/08-shell-components.md` | 补一句：面板 items / Dock / 时钟的配置入口在设置中心；Quick Settings 与设置共用键目录 |
| `docs/16-gap-analysis.md` | 第 4 节（gsd 系列）里 power/media-keys 的落地位置改为"设置中心 + Shell" |
| `docs/ime/README.md` | 补一句：系统设置 › 输入法只管引擎清单/顺序/切换键，**这个对话框仍是引擎自己的首选项**；应用 ID 改名 `im.mojia.ImeSettings` |
| `README.md` | 文档表加一行本文；"四个日常软件"→ 加上设置（第五个） |
| `data/applications/` | 新增 `org.mojia.Settings.desktop` |
| `scripts/env.sh` | 加 `GSETTINGS_SCHEMA_DIR`（指向 `data/schemas`） |

---

## 12. S0 落地记录（已实装）

![外观](images/s0-settings-appearance.png)

> `mojia-settings` 在 Xvfb 里跑出来的真实截图（不是设计稿）：
> 左：侧栏（分组 + 搜索）；右：外观 pane。下面两张是「日期与时间」和「关于」。
> 截图就是验收脚本产出的——`xvfb-run -a mojia-settings --pane=appearance --screenshot=…`。

![日期与时间](images/s0-settings-datetime.png)

![关于](images/s0-settings-about.png)

### 12.1 交付了什么

| 位置 | 内容 |
|---|---|
| `crates/mojia-settings-core` | 零依赖纯逻辑：`value`（类型+校验）、`key`+`catalog`（**键目录**，10 个键）、`panes`（3 个 pane）、`search`（扁平索引，中文子串 + ASCII 子序列）、`diagnostics`（可粘贴的纯文本） |
| `crates/mojia-settings` | GTK4 + 手写 CSS：侧栏/栈/搜索/toast、行控件库（开关、下拉、字体选择器、预设数值）、3 个 pane、`--pane/--highlight/--set/--screenshot/--list-panes` |
| `crates/mojia-shell/src/clock.rs` | 顶栏时钟改为读 `clock-*` 键并订阅变更（**这就是"改完立刻生效"的证明**；顺带把 12 小时制、秒、星期都接上了） |
| `data/applications/org.mojia.Settings.desktop` | 应用入口（`Categories=Settings`，中文名「设置」） |
| 测试 | **+57**（core 40、UI 12、shell clock 6）；`cargo test --workspace` 从 866 → 923 |

### 12.2 怎么跑

```bash
cargo build
./target/debug/mojia-settings                       # 打开设置
./target/debug/mojia-settings --pane=appearance     # 深链接
./target/debug/mojia-settings --list-panes          # 给脚本用
./target/debug/mojia-settings \
    --set=datetime.clock-show-seconds=true          # 不开窗口，写完读回确认
xvfb-run -a ./target/debug/mojia-settings \
    --pane=about --screenshot=/tmp/about.png        # 无头截图（CI 用）
```

在 mojia 会话里改「配色方案 / 字体 / 时钟」，效果应当**同时**出现在设置窗口自己、
其它 GTK 应用和顶栏时钟上——这三条分别验证了 portal、dconf、Shell 订阅三条链路。

### 12.3 踩到的坑（都写成了测试或代码注释）

1. **`gio::Settings` 的写是异步的**。`--set` 这种一次性命令如果不调 `g_settings_sync()`，
   进程一退出写就丢了——而读回（命中本地缓存）还会说"成功"。第一次实测就是这个假象：
   `gsettings get` 和我们的读回不一致。现在 `GioStore::sync()` 负责刷盘。
2. **`gio::Settings::new()` 在 schema 缺失时 abort 进程**。先 `SettingsSchemaSource::lookup`
   再构造；"裸系统上打开设置中心不能崩"是硬要求（§4.4）。
3. **返回 `impl Iterator` + 捕获参数生命周期需要 `use<'_>`**（新版本才有），
   而仓库的 MSRV 是 1.79。`catalog::by_pane/by_section` 干脆改成返回 `Vec`，
   还顺手加了 `pane_has_keys`。
4. **下拉框与"外部改动同步"会打成死循环**：`set_selected` 会发 `notify`，`notify` 又写回 dconf。
   每个控件一个 `Cell<bool>` guard，写回前先看 guard（`widget.rs`）。
5. **`GtkWidgetPaintable` + `GskRenderer` 能在 Xvfb 里出图**，不需要合成器、不需要 `xwd`——
   这条让设置中心可以像 `mojia-web` 一样做无头截图回归。

### 12.4 还没做（S1 剩余入口）

* **强调色 / 光标主题 / 动画开关**没进：前两个要 comp 配合（光标是合成器画的），
  最后一个要 comp 的动画框架——按"不许有摆设开关"（§2.3）先不显示。
* 输入法框架（`ime`）、存储（`storage`）两个 pane 排在 S1c/S2（快捷键已在 S1b 完成）。
  输入法那个 pane **不吞** `mojia-ime-settings`：一个是"系统里有哪些输入法"，
  另一个是"这一个输入法的内部偏好"，见 §2.4。
* 面板 items / 面板位置 / Vitals 间隔还差 comp 支持，等 S1 后面一起做。

---

## 13. S1a 落地记录：Dock 配置进 dconf

![桌面与面板](images/s1-settings-desktop.png)

> 第一个"改完立刻生效"的完整闭环：设置在 UI 里改 → 写 `org.mojia.dock` →
> dconf 广播 → `mojia-shell` 订阅 → 重画 Dock / 下发合成器。
> 没有任何新协议，也没有重启。

### 13.1 交付了什么

| 位置 | 内容 |
|---|---|
| `data/schemas/org.mojia.gschema.xml` | 第一个自有 schema：`org.mojia.dock` 的 `enabled` / `autohide`（带 `<choices>`，dconf 层就拒绝非法值）/ `pinned` |
| `scripts/env.sh` | 导出 `GSETTINGS_SCHEMA_DIR`，并在 xml 变过时 `glib-compile-schemas --strict`（产物进 `.gitignore`） |
| `crates/mojia-shell/src/dock_settings.rs` | Dock 配置的读写与订阅；**schema 不存在时退化成内存状态**（没装 schema 的开发机不崩，只是不持久化） |
| `crates/mojia-shell/src/dock.rs` | 删掉 `dock.conf` 的读写；`pinned` 的三种写入口（右键固定/取消、拖拽重排、设置中心）现在都写同一个键；`enabled` 直接控制 Dock 显示 |
| `mojia-settings-core` | 新 pane `desktop`（桌面与面板）+ 三个键（`pinned` 是第一个 `StrList`） |
| `mojia-settings` | 新控件 `str_list_row`（行内 ↑/↓/移除 + 下拉添加 + 外部改动重画）、`desktop` pane、`.desktop` 扫描（只要 `Name=`，跳过 `NoDisplay`/非 Application） |
| 测试 | +6（core 目录不变式自动覆盖新键；`dock_settings` 的兜底与去重；`desktop` 的解析与排序） |

`cargo test --workspace` 从 923 → **929**，clippy 干净。

### 13.2 一次性迁移（没有"兼容代码"）

按 §4.5 的决定，**不写读旧文件的分支**。做法是手工把值搬过去，然后删文件：

```bash
. scripts/env.sh
gsettings set org.mojia.dock pinned "['org.gnome.Calculator.desktop', 'org.gnome.TextEditor.desktop']"
gsettings set org.mojia.dock autohide 'intelligent'
rm ~/.config/mojia/dock.conf
```

这样做的好处：代码里没有"过渡期分支"，一年后不需要有人来考古。

### 13.3 坑

1. **`gio::Settings::new()` 在 schema 缺失时 abort**（S0 已知）。`dock_settings::open()`
   先 `SettingsSchemaSource::lookup` 再构造，失败就返回 `None` → 内存模式。
   症状是"能改但重启就没了"，日志里有一行 `Dock 配置 ... persistent=false`。
2. **`strv` 的类型**：`settings.strv()` 返回 `glib::StrV`，和 `Vec<String>` 不能直接互换；
   读用 `value().get::<Vec<String>>()`，写用 `set_strv(key, Vec<String>)`。
3. **gio-rs 没有绑定 `DesktopAppInfo`**（在 gio-unix 里）。为了一个应用列表去引 crate 不划算，
   自己扫 `.desktop` 的 `Name=`（顺便跳过 `NoDisplay=true` 和 `Type=Link`）。
4. **打包**：`data/schemas` 里的 xml 必须装到 `/usr/share/glib-2.0/schemas` 并跑
   `glib-compile-schemas`；开发期由 `scripts/env.sh` 顶替。session 由 `.desktop`
   直接启动时没有这个变量，所以这条不能只写在 env.sh 里。

### 13.4 下一步（S1b / S1c）

* **S1b 快捷键**：`org.mojia.wm.keybindings` + 一次性从 `org.gnome.desktop.*` 继承；
  合成器改成数据驱动（Shell 解析 accelerator → ctl-socket 下发），`keyboard` pane 带录制器。
* **S1c 输入法框架**：`org.mojia.ime`（engines/顺序/切换键）+ 引擎元数据 `<setup>` 委托。

---

## 14. S1b 落地记录：快捷键数据化 + 目录重排

![键盘](images/s1-settings-keyboard.png)

> 左边是重排后的目录：**五组、25 个面板**，没实装的置灰并标 S2/S3/S4；
> 右边每个动作一行，可以「录制」新组合键、恢复默认。
> 这张截图里的 31 个键位全部来自 `org.mojia.wm.keybindings`。

### 14.1 目录结构（回答"设置是给整台机器的"）

按 GNOME 46 / Ubuntu 24.04 的控制中心重排，五组：连接 → 设备与显示 → 应用 → 输入与硬件 → 系统。
**未实装的面板也登记在 `panes.rs` 里**，UI 置灰并显示里程碑；点不动，所以不是假开关。
详见 §6。

![未实装面板的提示](images/s1-settings-planned.png)

> `--pane=network` 打开的效果：面板置灰不可选，点了只会提示"在 S3 里实装"，
> 界面停在原来的面板上。

### 14.2 快捷键怎么走通

```
设置中心（录制 → gdk 名字 → 校验 parse_accel → 写 org.mojia.wm.keybindings）
        │ dconf 广播
        ▼
mojia-shell/keybindings.rs（读 31 个 as 键 → ctl-socket）
        │ Request::SetKeybindings
        ▼
mojia-comp/keymap.rs（解析 → (mods, keysym) → KeyAction 表）
        │ input.rs：精确匹配修饰键掩码 + raw keysym
        ▼
run_action(KeyAction)
```

关键决定：

| 决定 | 理由 |
|---|---|
| 动作/键位/解析器放 `mojia-settings-core`（零依赖） | 合成器不链接 GTK；三个进程必须对"`<Super>q` 是哪个 keysym"有同一个答案 |
| 合成器只认 `(mods, keysym)`，字符串解析都在 core | 不把 GDK 拖进合成器；也不把解析逻辑写两遍 |
| **首次运行继承一次** GNOME 的键位，用 `g_settings_get_user_value` 只取**用户改过**的 | 实时复用会把 GNOME 的 schema 默认值（`Super+Home`、空的 `move-to-side-*`）搬过来，直接毁掉 Mod+1 / Mod+← |
| 匹配是**精确**的（修饰键必须完全一致） | 旧代码 `Mod+Ctrl+Q` 也会关窗口，属于隐患 |
| 切换器改成"松开任何修饰键即确认" | 没有单一的 `mod_key` 了：Alt-Tab 松 Alt、Super-Tab 松 Super 都成立 |
| 空数组 = 解绑，**不回退默认值** | 用户清掉就是清掉，别偷偷塞回来 |
| `MOJIA_MOD_KEY` 仍然有效 | nested 开发时宿主占了 Super；替换发生在合成器解析时，gsettings 里存的还是 `<Super>` |

### 14.3 键盘测试的边界（按你的要求）

**不写会碰真实系统的测试**：没有任何测试去 `gsettings set` 快捷键、也没有测试模拟按键。
覆盖的都是纯函数：

* `mojia-settings-core`：动作 ID 唯一、默认键全部可解析、GNOME 风格字符串解析、
  规范化顺序、`<Super>` 替换、9 个工作区的元数据表
* `mojia-comp`：内置表查找（`Super+Q`、`Alt+Tab`、`Super+3`、`Shift+Super+3`）、
  替换 Super 后旧位置必须失效、wire 覆盖/解绑/未知动作上报、同键后者胜
* `mojia-shell`：动作 ↔ GNOME 键名的对应关系（纯数据）
* `mojia-settings`：无（UI 只做展示，逻辑都在 core）

手动验证留给真实会话：改一个键 → 立刻生效。刻意**没有**做成自动化。

### 14.4 还没做

* **按键重复**（`org.gnome.desktop.peripherals.keyboard` 的 repeat/delay）：需要合成器
  自己发 `wl_keyboard.repeat_info` 并定时重投按键。做完之后 `keyboard` 面板再加一组"输入"。
* 重复键位冲突只在录制时提示一句，不做强制（GNOME 也不强制）。
* 打印/区域/用户这类依赖外部服务的面板仍是 Planned（§6）。

---

## 15. S2 落地记录：存储 / 电源 / 通知

![存储](images/s2-settings-storage.png)

> 「存储」是这套设计里第一个**没有配置项**的面板：它只显示状态 + 执行动作。
> 系统卷（`/`、`/boot`）不给「卸载」按钮——那不是"保守"，是避免用户把机器点废。

![电源](images/s2-settings-power.png)
![通知](images/s2-settings-notifications.png)

### 15.1 交付了什么

| 位置 | 内容 |
|---|---|
| `crates/mojia-udisks`（新） | UDisks2 的最小封装：卷解析（纯函数）、容量、挂载/卸载、`query_filesystem_info` 占用。**Shell 磁盘菜单与设置中心共用**，删除 `shell/drives.rs` 里那套本地模型 |
| `shell/src/drives.rs` | 只剩 UI：顶栏菜单（快捷：挂载/卸载），数据与操作全部走 `mojia-udisks` |
| `settings/panes/storage.rs` | 卷列表 + 占用条 + 挂载/卸载/打开；系统卷只给「打开」；「刷新」按钮；UDisks2 不在时明确说"服务未运行" |
| `settings/panes/power.rs` | 自动锁屏（`idle-delay`，预设 从不/1/2/5/10/15/30 分钟）+ 电池只读信息（`/sys/class/power_supply`） |
| `settings/panes/notifications.rs` | 横幅开关（`show-banners`）+ 历史保留条数（`org.mojia.shell notifications-retention`） |
| `shell/src/notifications.rs` | 新增 `install_settings()`：**勿扰与顶栏铃铛同源**（都读写 `show-banners`），历史上限读 gsettings 并即时裁剪 |
| `data/schemas/org.mojia.gschema.xml` | 新增 `org.mojia.shell.notifications-retention` |
| 测试 | +7（udisks 解析/过滤/占用、电源状态翻译、系统卷判断），总共 **957** |

### 15.2 三个设计决定

1. **勿扰只有一个真源**：`org.gnome.desktop.notifications.show-banners`。
   顶栏铃铛的开关改成写这个键（`request_dnd`），设置中心的横幅开关写同一个键，
   dconf 广播后两边同步。之前勿扰只在内存里，重启会话就丢。
2. **系统卷不给卸载**：`/`、`/boot`、`/home` 这类只显示「系统卷 · 打开」。
   UDisks2 本来也会拒绝（busy），但让用户去试一次失败更糟。
3. **不提供格式化/分区**：要 polkit、要真机、风险极高，而且和"设置中心"的定位不符
   （那是磁盘工具的事）。这条写进了 §10 的"不做"。

### 15.3 坑

1. **dconf 的 uint32**：`idle-delay` 是 `u`，用 `i32` variant 写会静默失败（GLib 只打 critical）。
   现在写之前问 schema：`SettingsSchemaKey::value_type()`，`u` 用 `u32`、`x` 用 `i64`。
2. **`query_filesystem_info` 在 `gio::prelude::FileExt` 里**，只 import `gio` 会找不到方法。
3. **`g_settings_get_user_value` 的语义**（S1b 也用到）：它只返回"用户显式设置过"的值，
   用来做"只继承你改过的 GNOME 设置"，不会把 GNOME 的默认值搬过来。
4. 存储面板**不做**自动刷新：同步 D-Bus 调用放在主线程，插拔时靠「刷新」按钮；
   要自动的话得挂 UDisks2 的 `InterfacesAdded/Removed` 信号，属于下一轮。

### 15.4 还没做

* 壁纸（comp 读图渲染）与 DPMS 息屏：都要改合成器，留给下一批。
* 合盖/电源键策略（logind）、SMART 只读。
* 存储的自动刷新与"卸载前 flush"提示。

---

## 16. S1c 落地记录：输入法框架

![输入法](images/s1c-settings-ime.png)

> 上面是原生引擎（可停用、有「首选项…」），下面是**系统里装了但用不了**的 IBus 引擎。
> 这个分界就是 §2.4 那条规则：系统设置管"有哪些、启用哪些"，引擎管"自己怎么工作"。

### 16.1 交付了什么

| 位置 | 内容 |
|---|---|
| `mojia-settings-core/src/ime.rs` | 原生引擎注册表（id / 前端二进制 / `setup` 程序 / 中英描述）；`normalize_enabled`、`toggle`、`launch_plan`（纯函数，全有测试） |
| `data/schemas/org.mojia.gschema.xml` | `org.mojia.ime.enabled-engines`（有序；空 = 关掉输入法） |
| `settings/panes/ime.rs` | 「启用输入法」开关（StrList 成员映射）+ 引擎行（状态 + 「首选项…」spawn `mojia-ime-settings`）+ **IBus 组件扫描**（只读列表） |
| `mojia-session/src/ime.rs` | 读 `enabled-engines` → 等 Wayland socket → 按清单拉起前端；退出时收尸。**补上了 `--no-ime` / `--ime`**（帮助里写了、代码里一直没有） |
| 测试 | +15（引擎注册表/清单归一化/会话计划、IBus XML 解析与实体解码、布局组件过滤、session 参数解析） |

### 16.2 顺手修掉的一个真 bug

`README` / `docs/18` 一直写着"会话启动时自动拉起 `mojia-ime-wayland`"，
`--no-ime` / `--ime` 也写在帮助里——**但 `mojia-session` 里根本没有这段代码**，
参数解析也没有这两个分支（传进去会被当成"未知参数"）。S1c 把它补上了：
现在会话真的会等合成器 socket 就绪，然后按 `enabled-engines` 拉起前端。

没有 schema（开发机没 source `env.sh`）时**保守地按默认引擎拉起**——
输入法不能因为一个 schema 就没了。

### 16.3 坑

1. **IBus 的组件 XML 里混着 974 个"引擎"**：`simple.xml` 是 XKB 键盘布局，
   `ibus-engine-simple` 把每种布局都伪装成一个 engine（Abkhazian、Akan…）。
   过滤方式是看组件级 `<exec>`：`ibus-engine-simple` 整份跳过。
2. **不引 XML 库**：只读 `<name>/<longname>/<description>/<setup>/<exec>` 五个标签，
   顺带处理实体（`&#x62FC;` 这种在 symbol 里很常见）。解析失败就跳过，不猜。
3. **第三方引擎只能是只读列表**：它们要 `ibus-daemon`，Mojia 原生会话跑不了；
   给它们"启用"开关就是摆设（§2.3）。所以 UI 上分成「原生引擎」和「其他已安装」，
   后者明确写"需要 ibus-daemon"。
4. **`enabled-engines` 的生效范围是"下次会话"**：会话只在启动时读一次，
   所以目录里这个键标了 `NextSession`，UI 会加"（下次登录生效）"。

### 16.4 还没做

* 顶栏输入法指示（中/英 + 候选翻页）——需要引擎把状态发给 Shell（下一轮）。
* 引擎间切换键（等有第二个原生引擎）。
* 第三方引擎接入（把 `input-method-v2` 桥到 ibus/fcitx5 的引擎进程）——独立课题。

---

## 17. S3 第一批：应用（默认应用 + 自启动）

![应用](images/s3-settings-apps.png)

> 这一页没有 dconf 键：默认应用写 `mimeapps.list`，自启动写 `autostart/*.desktop`，
> 都是 xdg 既有规范。所以它展示了一个新形态——**只执行动作、不存配置**的面板**。

### 17.1 交付了什么

| 位置 | 内容 |
|---|---|
| `settings/panes/apps.rs` | 9 个常见角色的默认应用（浏览器/邮件/日历/音乐/视频/图片/文本/PDF/文件管理器），下拉里是该 MIME 的真实候选；自启动列表（系统 + 用户目录，同名覆盖）带开关 |
| 核心逻辑 | `rewrite_autostart`（禁用写 `Hidden=true`，启用加 `X-GNOME-Autostart-enabled=true`，**只动这两个键**）；`autostart_enabled` 按 XDG 规范判断；`desktop_name` 只看 `[Desktop Entry]` 段 |
| CLI | 新增 `--size <宽x高>`（小屏 + 截图长页面用） |
| 测试 | +8（自启动读写/组边界、名称解析、角色表完整性、`--size` 解析），总共 **980** |

### 17.2 设计点

1. **默认应用不复制 GNOME 的键**：真源就是 `mimeapps.list`。用
   `gio::AppInfo::set_as_default_for_type` 写它——和终端里 `xdg-mime default` 等价，
   所以用户在设置里改完，命令行工具看到的也是同一个结果。
2. **自启动的"禁用"是最小覆盖**：系统项（`/etc/xdg/autostart`）不动，只在
   `~/.config/autostart` 写一个 `Hidden=true` 的同名文件；重新启用就把它删掉。
   这样系统包升级时不会和我们的副本打架。
3. **写之前先看用户是否已有自己的副本**：有就原地改（保留其余键），没有才创建。
4. **改完重扫**：创建/删除覆盖文件会改变"哪些项存在"，所以整块重建（`Rc` 回调）。

### 17.3 还没做（S3 剩余）

* `display` / `sound` / `network` / `bluetooth` / `sharing`：都要外部守护
  （output-management/DPMS、PipeWire、NetworkManager、BlueZ、portal ScreenCast），
  按"服务不在就明说"的方式逐个接。
* `color`（ICC/colord）、`region`（locale/时区，要 polkit）、`search`（概览搜索范围）。
* 应用面板的"已安装应用"列表（当前只在概览里看）。

---

## 18. S3 第二批：声音

![声音](images/s3-settings-sound.png)

> 左边是真实的 HDMI 输出（默认 · 48%），右边是静音与滑块；
> 输入段只有一个"监视器"回环源，被过滤掉后显示"没有设备"——
> **不把回环源当成麦克风**，也不假装有设备。

### 18.1 交付了什么

| 位置 | 内容 |
|---|---|
| `crates/mojia-audio`（新） | `pactl -f json list sinks/sources` 的解析（纯函数）+ 设默认/音量/静音；`available()` 判断服务在不在 |
| `settings/panes/sound.rs` | 输出/输入两段：设备行（默认标记、静音、滑块 + 百分比、"设为默认"）、整段「刷新」 |
| 测试 | +6（JSON 解析、默认排序、监视器标记、百分比容错、摘要文案、坏 JSON 不崩）+ 1 个 `#[ignore]` 的**真实往返**测试 |

### 18.2 三个决定

1. **走 `pactl` 的 JSON，不链接 libpulse**：PipeWire 的 `pipewire-pulse` 和真 PulseAudio
   都支持 `-f json`，比解析人类可读输出稳；也不必把 C 依赖和线程模型拖进来。
   （和 `portal.rs` 里"gsettings 走子进程"是同一个取舍思路。）
2. **拖动不写盘**：滑块停 180ms 才发一次 `pactl set-volume`，并用代次号丢掉中间值——
   否则一次拖动会 spawn 几十个进程。
3. **监视器源不算麦克风**：`.monitor` 是回环，默认从输入列表里过滤（GNOME 也不展示），
   避免"麦克风列表里出现扬声器"这种困惑。

### 18.3 验证方式

* 单元测试只测纯解析（不需要音频服务）。
* 真实往返是**显式 `#[ignore]`**：`cargo test -p mojia-audio -- --ignored`
  ——本机实测 `48% → 20% → 恢复 48%`，写完读回一致，不留副作用。
  这样 CI 不会碰音频设备，人工验证又是真命令。

### 18.4 还没做

* **音量键与 OSD**：XF86AudioRaiseVolume/Lower/Mute 需要合成器拦截后通知 Shell，
  Shell 再画 OSD 并调 `mojia-audio`（下一批，和 Quick Settings 一起）。
* 每应用音量（PipeWire 的 stream 级路由）、设备 profile（HDMI 5.1/立体声切换）。
* 蓝牙音频设备的连接状态联动（依赖 BlueZ 面板）。

---

## 19. 音量键 + OSD（声音闭环）

![音量 OSD](images/s3-osd-volume.png)

> 这是 `scripts/osd-preview.sh` 生成的真截图：Xvfb + 假控制面 + `mojia-shell`，
> 不需要合成器。改 OSD 的 CSS 后跑一遍就能看出有没有弄坏。

### 19.1 链路

```
键盘 XF86AudioRaiseVolume/LowerVolume/Mute
        │ 合成器拦截（无修饰键，不进可配置的快捷键表）
        ▼
ipc::ServerMessage::MediaKey { key }      ctl-socket
        ▼
mojia-shell/src/osd.rs → mojia-audio（pactl）→ 音量 ±5% / 静音
        ▼
OSD 窗口（角色 `osd`，底部居中，1.4 秒后自己隐藏）
```

### 19.2 决定

| 决定 | 理由 |
|---|---|
| 媒体键**不进** `org.mojia.wm.keybindings` | 它们没有修饰键，是"系统键"不是"快捷键"；放进可配置表会让"录音键/亮度键"这类也往里挤 |
| 合成器只负责拦截 + 转发 | 合成器不碰音频（也就不会因为 PipeWire 卡住而卡住渲染循环） |
| 音量步进 5%、封顶 100% | `next_volume` 是纯函数，0 和 100 两端都有测试（防 `i16` 回绕） |
| 静音与音量**独立** | 按静音键不该顺手改音量；按音量键时也不自动取消静音 |
| OSD 用角色 `osd`（普通 xdg_toplevel + token） | 和面板/Dock 同一套机制：不占工作区、不拿键盘焦点、不 activated |

### 19.3 怎么验证（不需要合成器）

```bash
cargo build
sh scripts/osd-preview.sh /tmp/osd.png            # volume-up
sh scripts/osd-preview.sh /tmp/osd-mute.png mute  # 注意：会真的切换静音
```

脚本做了三件事：起 Xvfb、在 `$XDG_RUNTIME_DIR` 里造一个假的 ctl-socket 并周期发
`media_key`、用 `import` 截 `mojia:<token>:osd` 那个窗口。
（第一次跑踩了个坑：OSD 会调 `pactl`，而我们把 `XDG_RUNTIME_DIR` 换成了临时目录，
所以要显式给 `PULSE_SERVER`。）

真实会话里则是：按音量键 → 声音变化 + 底部 OSD 出现，1.4 秒后消失。

### 19.4 还没做

* **亮度键**（XF86MonBrightnessUp/Down）：要 comp 先有 gamma/背光控制；
  OSD 组件可以直接复用（换个图标和标签就行）。
* 媒体播放键（Play/Pause/Next/Prev）：要走 MPRIS，属于 Quick Settings 那一批。
* 每应用音量、输出设备切换的快捷键。

---

## 20. S3 第三批：网络

![网络](images/s3-settings-network.png)

> 真机数据：有线已连接 + IPv4/网关/DNS；无线网卡存在但 radio 关着，所以 Wi-Fi 段
> 老实说"已关闭"，并给一个开关；网卡名旁边写的是**中文类型**（无线/有线）。

### 20.1 交付了什么

| 位置 | 内容 |
|---|---|
| `crates/mojia-network`（新） | `nmcli -t` 的封装：状态、设备、Wi-Fi 列表、IPv4、开关 Wi-Fi、连接/断开；**terse 转义解析**（`\:`）、容器噪音过滤、信号排序去重全部是纯函数 |
| `settings/panes/network.rs` | 状态段（Wi-Fi 开关）+ Wi-Fi 段（连接 / 密码对话框 / 已连接标记 / 重新扫描）+ 设备段（连接、断开、IPv4 明细） |
| 测试 | +6（terse 转义、噪音过滤与排序、状态翻译、Wi-Fi 列表去重、IPv4 去重、空输出） |

### 20.2 决定

1. **走 `nmcli`，不直连 NetworkManager 的 D-Bus**：真正难的是 secret agent（密码弹窗）
   和 polkit 授权，`nmcli` 已经把这两条路铺好了；我们解析它稳定的 `-t` 输出即可。
   密码输入框是我们自己的（模态小窗），但**通过 nmcli 的参数**传给 NM，
   所以不需要实现 agent 协议。
2. **容器/虚拟化噪音必须过滤**：这台机器上 `device status` 有 20 多行
   （docker0、virbr0、十几条 veth）。规则：只留 `ethernet/wifi/wwan/bluetooth`，
   丢掉 `unmanaged` 和 veth/br-/virbr/docker/tun/tap。
3. **保留"不可用"的物理网卡**：`wlp4s0` 现在是 unavailable，但用户需要看到它、
   并且知道 Wi-Fi 是关着的——过滤掉它才是真的误导。
4. **默认不扫描**：列表用 `--rescan no`，避免每刷新一次都打扰无线；"重新扫描"按钮
   显式触发，并等 1.2 秒再读列表（扫描是异步的）。

### 20.3 还没做

* 代理（GNOME 有单独的代理页）、VPN、静态 IP／DNS 配置——属于 NM profile 的深处，
  现阶段只读展示。
* Wi-Fi 企业认证（802.1X）、隐藏网络手输 SSID。
* 顶栏 Quick Settings 的网络开关（同一份 `mojia-network` 可以直接复用）。

---

## 21. S3 第四批：蓝牙

![蓝牙](images/s3-settings-bluetooth.png)

> 真机数据：适配器已开启、三个设备已连接（含 FreeBuds）、三个已配对未连接。
> 每个设备按 `Icon:` 翻译成中文类型（音频 / 输入设备 / 蓝牙设备）。

### 21.1 交付了什么

| 位置 | 内容 |
|---|---|
| `crates/mojia-bluetooth`（新） | `bluetoothctl` 封装：适配器、已知设备（合并 `devices` + `devices Paired` + 每个设备 `info`）、开关/可发现、连接/断开/配对/移除/扫描；解析全部是纯函数 |
| `settings/panes/bluetooth.rs` | 适配器段（开关 + 可发现 + 扫描按钮）+ 设备段（已连接/已配对/未配对 + 对应按钮 + 移除前确认） |
| `widget::confirm` | 通用确认对话框（移除配对用；后面删除类操作可以直接复用） |
| 测试 | +5（适配器/设备/`info` 解析、畸形行、类型翻译） |

### 21.2 决定

1. **配对交给 `bluetoothctl`**：BlueZ 的 `Pair()` 要注册 agent 处理 PIN/确认，
   `bluetoothctl` 内置了 agent；我们只负责发起和展示错误，不自己实现配对协议。
2. **阻塞操作一律放后台线程**：扫描 10 秒、配对最多 20 秒。用
   `std::sync::mpsc` + `glib::timeout_add_local(250ms)` 轮询，主线程不冻住。
   （不引 tokio：这里就是"跑个命令等结果"。）
3. **设备状态要一次问清楚**：`devices` 只给地址+名字，`Paired`/`Connected`/`Icon`
   都在 `info` 里。设备数一般 < 20，逐个 `info`（每次约 20ms）是可接受的。
4. **移除要确认**：这是少数会丢用户数据（配对信息）的操作，弹确认框，
   文案写清"下次使用需要重新配对"。

### 21.3 验证边界

* 单测只覆盖解析（不连任何设备）。
* **刻意没有配对/连接的真实测试**：这里连着真实的鼠标/耳机，自动化点一下就会
  改变用户设备状态。手动验证：改适配器开关、扫描、对已配对设备点连接/断开。
* 截图是真机上"只读"路径产出的（没有触发任何操作）。

### 21.4 还没做

* profile 切换（A2DP/HFP）、codec、电量显示。
* 隐藏设备/黑名单、`Trusted` 管理。
* 顶栏 Quick Settings 的蓝牙开关（`mojia-bluetooth` 可直接复用）。

---

## 22. S2 收尾：多任务（工作区）

![多任务](images/s2-settings-multitasking.png)

### 22.1 为什么不是"摆设开关"

动态工作区一直在工作（`Workspaces::normalize` 末尾留一个空工作区、空工作区自动回收）。
如果只是加一个「工作区数量」数字，它会被 `normalize` 下一次调用立刻覆盖——
**那就是典型的摆设**。所以这一批先给 `mojia-wm::Workspaces` 加了"固定模式"：

| 层 | 改动 |
|---|---|
| `mojia-wm/src/workspace.rs` | `fixed: Option<usize>`；`set_fixed`；`normalize` 在固定模式下只夹紧 `active` 不动数量；`ensure` 在固定模式**不扩容**（否则窗口会被搬到不存在的工作区、彻底看不见） |
| `mojia-comp` | `Request::SetWorkspaces { dynamic, count }` → `set_fixed` + `normalize_workspaces` + `publish_state` |
| `mojia-shell/src/workspaces.rs`（新） | 读 `org.gnome.mutter` 的 `dynamic-workspaces` 与 `org.gnome.desktop.wm.preferences` 的 `num-workspaces`，任何一边变了就下发 |
| 设置 › 多任务 | 一个开关 + 一个 2–12 的数字 |

键**复用 GNOME 的键**（不是自造的 `org.mojia.wm.workspaces`）：用户从 GNOME 切过来设置还在，
`gsettings get org.gnome.mutter dynamic-workspaces` 也能直接验证。

### 22.2 边界

* 动态模式下「工作区数量」不生效——照 GNOME 的做法保留控件并在副标题写明，
  而不是把它禁用掉（用户得知道"为什么这个数字没反应"）。
* 布局引擎（平铺/叠放）、吸附动画仍然没有：那是 comp 的场景/渲染工作，不在这页。

---

## 23. S3 搜索：概览也能搜设置

![搜索](images/s3-settings-search.png)

### 23.1 交付

| 位置 | 内容 |
|---|---|
| `org.mojia.shell`（新键） | `search-apps`、`search-settings`、`search-mode`、`search-limit` |
| `mojia-shell/src/search.rs`（新） | 读四个键；`matches()`（包含 / 有序子序列）；`settings_hits()`；`open_pane()` |
| `overview.rs` | 概览变成两段：应用网格（FlowBox）+ 设置结果（ListBox，带"面板 › 分组"面包屑）。回车先开应用，没应用就开第一条设置 |
| 设置 › 搜索 | 四个键的界面 + 一句"回车/点击会跳转并高亮" |

### 23.2 关键决定

1. **设置索引复用设置中心自己的目录**（`mojia-settings-core::search`），所以
   "概览能搜到的"和"设置里能搜到的"永远一致，不存在两份索引漂移。
2. **索引是扁平的、无状态的**：没有历史、不落盘、不发网络请求。`limit` 是硬上限，
   因为概览是"扫一眼就走"的地方。
3. **命中就跳转，不复制 UI**：`mojia-settings --pane=X --highlight=key`，
   和 S0 定的深链接一致（`open_pane` 先试 PATH，再退到同目录兄弟二进制，方便 `cargo run`）。
4. **空查询不显示设置**：否则一打开概览就是十几行设置，把应用挤没了。

### 23.3 验证

单测覆盖匹配与命中（`settings_hits("蓝牙")` 非空、`limit` 生效、每个 `key_id` 都能在目录里查到）。

视觉回归靠新加的 `scripts/overview-preview.sh`：Xvfb + 假控制面（发一条
`{"event":"overview","open":true}`）+ `import` 截窗口，**不需要合成器**——
和 `osd-preview.sh` 同一套路。`MOJIA_OVERVIEW_QUERY` 用来预填搜索词。

```
sh scripts/overview-preview.sh /tmp/ov.png          # 只有应用网格
sh scripts/overview-preview.sh /tmp/ov2.png 蓝牙     # 应用 + 设置两段
```

| 空查询（应用网格） | 搜"蓝牙"（整页命中，标题不重复） |
|---|---|
| ![](images/s3-overview-apps.png) | ![](images/s3-overview-settings.png) |

踩到的两个小坑：
* 假控制面的 socket 名必须叫 `$XDG_RUNTIME_DIR/<WAYLAND_DISPLAY>.ctl`（Shell 按这个名字找）；
* 整页命中的 `title` 和面包屑相同，重复显示两遍"蓝牙"，已经在渲染时跳过。

---

## 24. S3 区域与语言

![区域与语言](images/s3-settings-region.png)

### 24.1 决定：改会话，不改系统

GNOME 的区域面板调 `localectl set-locale` / `timedatectl set-timezone`，那需要 polkit，
而且改的是**整台机器**。我们换了条路：

| 键 | 谁应用 | 怎么应用 |
|---|---|---|
| `org.mojia.session language` | `mojia-session` | 启动时读出来 `LANG=...`（下次登录生效） |
| `org.mojia.session timezone` | `mojia-session` | 启动时读出来 `TZ=...`（只影响本会话的进程） |

好处：不需要授权、不碰别人的会话、可测；代价：系统级的 `localectl`/`timedatectl` 值不变，
所以面板上**并列显示"系统当前值"（只读）**，把两者的差距摆在明处。

* 读 dconf 用 `gsettings` 子进程（`mojia-session` 至今零 glib 依赖，`session/src/region_env.rs`）。
* `parse_gvariant_string` 只认带单引号的字符串；`'auto'` = "别设这个变量"。
* 解析 `localectl status` / `timedatectl show` 在 `mojia-settings-core::region`，纯函数带测试。
* UI 用 `str_options_labeled_row`：**显示的文字和存下去的值分开**
  （下拉显示"中文（中国） — zh_CN.UTF-8"，存 `zh_CN.UTF-8`）。
  这一条是被坑出来的：`str_options_row` 会把显示文字当值写进 dconf，`LANG` 就会变成一句中文。

### 24.2 顺手修的 bug

网络面板第一次打开时日志里有
`nmcli ... "general", "--escape", "yes"` → `不能理解参数 "--escape"`（然后靠 fallback 才拿到数据）。
`nmcli general` 不接受 `--escape`，字段名也是 `WIFI` 而不是 `GENERAL.WIFI`。已改成一个调用。

---

## 25. 剩下的面板：卡在什么上（还剩 4 个）

不是"不想做"，是**做了就是摆设**（违反 §2.3）。每个都写清楚前置件：

| 面板 | 前置件 | 具体缺什么 |
|---|---|---|
| `display` 的分辨率/刷新率/旋转 | comp：output-management | 要先有 `zwlr_output_management_v1`（或被设置的私协议）。当前 comp 只有 winit 后端（一个窗口），这些值由宿主决定。**夜灯已经落地**（§30，暖色叠加近似） |
| `sharing` 共享 | gnome-remote-desktop（或自研 RDP）+ portal ScreenCast | `grdctl` 在但 `gnome-remote-desktop` 服务不在，没有 ScreenCast portal 后端。**文件共享**那条路也试过：`net usershare add` 直接报 "You do not have permission to create a usershare"（本机用户在 `sambashare` 组之外，且 `usershares` 目录 0700 root）——面板只会显示"没权限" |
| `color` 色彩 | comp：ICC LUT + colord 会话 helper | `colormgr` 能列设备/配置文件（本机有 AOC 的 EDID 配置文件），但 Wayland 下没人把 ICC 应用到输出上——分配了也不会有任何变化 |
| `mouse` 鼠标和触控板 | comp：接 libinput | 指针加速/点按点击/自然滚动是 `libinput` 设备级配置；comp 只有 winit 后端，拿不到 libinput device |
| `a11y` 的干涉类（高对比度/屏幕阅读器/鼠标键） | 需要 Shell 或合成器消费 | `high-contrast` 由 GNOME Shell/Adwaita 消费；Orca 要 AT-SPI；鼠标键/停留点击要在 comp 的输入分发里实现。光标大小/闪烁已经落地（§29） |
| `online-accounts` 在线账号 | Goa / Google API | 按用户要求先不做 |

> 顺序建议：**display 先做 comp 的 gamma**（夜灯 + 亮度 OSD 是用户每天感知最强的），
> 再做 output-management；`color` 跟着 gamma 一起（同一张 LUT）；`mouse` 等 DRM 后端接
> libinput 之后一起做（那时 udev 后端本来就要遍历设备）。

---

## 26. S4 打印机：CUPS 队列 + 任务

![打印机](images/s4-settings-printers.png)

> 真机数据：`PDF`（CUPS-PDF 虚拟队列）+ 两台 Pantum（一台网络 `@Pantum-2071BA.local`）。
> 系统和用户都没有默认打印机，所以三行都显示「设为默认」。

### 26.1 为什么现在能做（之前标 S4 是低估了）

打印**不需要合成器**：CUPS 是系统服务，`lpstat` 是纯客户端。之前把它归到 S4 是因为
"添加打印机要 root"，但**列出队列 / 看任务 / 取消 / 改自己的默认**都不需要授权。
现在把边界划清楚，只做不需要授权的那部分。

| 位置 | 内容 |
|---|---|
| `crates/mojia-printers`（新） | `lpstat -p -d`（状态+默认）、`lpstat -l -p <名字>`（描述/位置/连接）、`lpstat -o`（任务）、`lpoptions -d`（用户级默认）、`cancel`（取消任务） |
| 设置 › 打印机 | 队列段（状态 + 描述 + 「设为默认」）+ 任务段（ID/队列/用户/大小/时间 + 「取消」，带确认）+ 「打开 CUPS 管理界面（631）」 |

### 26.2 三个决定

1. **一律 `LC_ALL=C`**。本机 `lpstat` 输出是中文（"目前空闲。从 … 开始启用"），
   按中文解析等于把系统 locale 焊进代码。设 C 之后 `printer X is idle.  enabled since …`
   是稳定的，解析函数可以纯函数测试。
2. **默认打印机写用户级**（`lpoptions -d` → `~/.cups/lpoptions`），不是 `lpadmin -d`
   （系统级，要 admin 授权）。这也是 GNOME 打印对话框里"默认"的实际含义：
   只影响你自己。改动只落在自己的家目录，可逆。
3. **增删队列引导到 631**，不自己实现一遍 CUPS 管理界面。CUPS 自带网页界面是
   WebKit 能打开的普通网页，`mojia-web http://localhost:631` 就行。

### 26.3 验证

8 个解析单测（含 `disabled` 不能被 `contains("enabled")` 骗了、`stopped` 带原因行、
任务 ID 里带 `-` 要按最后一个 `-` 切队列名）。真实数据用只读路径截图，没有点「取消」。

---

## 27. S2 隐私：回收站 + 最近使用

![隐私](images/s2-settings-privacy.png)

> 真机数据：回收站空着；`recently-used.xbel` 里 336 条（GTK 文件选择器攒的）。

### 27.1 只做真能删的东西

普查之后，隐私面板里我们能**真的生效**的只有两件：

| 段 | 做什么 | 怎么实现 |
|---|---|---|
| 回收站 | 显示条目数/大小、清空 | 复用 `mojia-files-core::ops::trash`（本机 `$XDG_DATA_HOME/Trash`，9 个真实 IO 测试已经在跑）；这次新加 `trash_stats_now()` |
| 最近使用的文件 | 显示条数、清空 | 数 `recently-used.xbel` 里的 `<bookmark `（不引 XML 解析器：文件可能正被别的进程写） |
| 屏幕 | 只放一句"自动锁屏在电源里" | 不重复造第二个开关 |

**不摆空开关**：位置服务、相机/麦克风权限、剪贴板历史在我们的栈里都还不存在，
这一页一个字都不提它们。

### 27.2 细节

* 两个动作都**不可撤销**，都过确认框；`可清空回收站` 的按钮在回收站为空时是灰的。
* 清空后**就地刷新**副标题和按钮状态（不是只弹个 toast 就完事）。
* `count_bookmarks` 用 `"<bookmark "`（带空格）计数——`<bookmark:application` 里也有
  `<bookmark`，带空格才不会多算；这条有测试守着。
* `trash_stats_now()` 递归求大小但**不跟符号链接**（否则可能顺着链接绕到 `/`）。

---

## 28. S4 用户：账户信息 + 走系统的 passwd

![用户](images/s4-settings-users.png)

> 真机数据：`ubuntu`（管理员）、上次登录 2026-12-03 17:00、登录 415 次。

### 28.1 只读 + 一个真动作

| 段 | 内容 | 为什么这么做 |
|---|---|---|
| 账户 | 头像、全名、`@用户名`、账户类型、上次登录、登录次数 | accountsservice 的 `Properties.Get`（系统总线**读**不需要授权） |
| 密码 | 「更改密码…」→ `mojia-terminal -e passwd` | 凭据一行都不经过我们：PAM 对话、强度检查、`pam_unix` 全由系统处理 |
| 说明 | 为什么没有内嵌表单/编辑框 | 写 `RealName`/`IconFile`/`Password` 要 polkit（`change-own-user-data`），Mojia 还没有 polkit agent |

### 28.2 两个实现细节

1. **不用 `GetAll`**。它的输出是嵌套 GVariant
   （`{'InputSources': <[{'xkb': 'us'}...]>}`），用字符串啃必错。改成每个属性一次
   `Properties.Get`，输出永远是 `(<值>,)` 一种形状，解析函数在
   `settings-core::accounts`（5 个单测，含"拒绝其它形状"）。
2. **头像先看文件在不在**。`IconFile` 只是路径，本机的 `/home/ubuntu/.face` 已经被删了；
   直接 `Picture::for_filename` 会得到一块空白。所以 `is_file()` 不成立就退回
   `avatar-default-symbolic`。

---

## 29. S4 无障碍：光标

![无障碍](images/s4-settings-a11y.png)

### 29.1 只放真的会被消费的键

| 键 | 谁消费 | 生效时机 |
|---|---|---|
| `cursor-size` | 会话启动器导出 `XCURSOR_SIZE` → comp 自绘光标；GTK 应用自己读 dconf | 下次登录 |
| `cursor-blink` | GTK 的输入框（`GtkSettings` 监听 dconf） | 立即 |
| `cursor-blink-time` | 同上（100–2500ms） | 立即 |

这一批顺手把 `mojia-session` 的 `region_env` 改名成 `user_env`：它现在管的是
"会话级环境"（`LANG` / `TZ` / `XCURSOR_SIZE`），不再只是区域。
`parse_gvariant_string` 也跟着支持了裸数字（`i` 型键的输出是 `24` 不是 `'24'`）。

### 29.2 明确不做的

高对比度、屏幕阅读器（AT-SPI/Orca）、鼠标键/停留点击：都要 Shell 或合成器先消费
对应的键。这一页里"还没做"那一段**只解释不摆开关**——点了没反应比没有更糟。

---

## 30. S3 显示器：夜灯（暖色叠加）

![显示器](images/s3-settings-display.png)

| 关（CLEAR_COLOR） | 开（2000K） |
|---|---|
| ![](images/s3-night-light-off.png) | ![](images/s3-night-light.png) |

> 两张都是真机跑 `mojia-comp --shell` 截的 X11 root。
> 上面那条不变暖的面板是**测试环境**的产物，见 §30.4。

### 30.1 为什么是"叠加"而不是 gamma

真正的夜灯改的是输出的 gamma 曲线（每通道一条 LUT，由 DRM CRTC 或渲染管线应用）。
我们没有 DRM 后端（comp 只有 winit），拿不到 gamma，于是退一步：**在场景最上层叠一层
半透明暖色**。能在 `mojia-wm` 里写成纯函数、能单测、能立刻看到效果。

代价写在面板上：叠加会整体抬亮（黑不够黑），所以 alpha 上限压到 0.3——
宁可暖得不够，也不要糊成一片。色温 6500K 以上直接不叠加。

### 30.2 数据流

```
设置 › 显示器  ──写──▶  org.mojia.wm: night-light-enabled / night-light-temperature
                              │
                     Shell nightlight.rs（监听 changed）
                              │  Request::SetNightLight { temperature }（0 = 关）
                              ▼
                     comp: state.night_light → mark_dirty()
                              │
                     scene.rs 末尾叠 SolidColorRenderElement（预乘 alpha）
```

键放在 `org.mojia.wm`（不是 GNOME 的 `org.gnome.settings-daemon.plugins.color`）：
那个 schema 是 gsd 的，本机没装；而真正画出来的是我们的合成器。

### 30.3 三个踩到的坑（都留了注释）

1. **坐标**：用 `output_geo`（space 里的窗口几何）当叠加矩形，顶部留给面板的 40px
   不在其中 → 表现为"桌面变暖、面板不变暖"。改用 `output.current_mode().size`（物理像素）。
2. **预乘 alpha**：Smithay 的 GLES 渲染器按 `ONE, ONE_MINUS_SRC_ALPHA` 混合，
   给未预乘的 `[1.0, 0.72, 0.45, 0.3]` 会得到一整块不透明橙色（第一版就是这样）。
   现在函数返回预乘值，并有单测守着 `通道 ≤ alpha`。
3. **必须 `mark_dirty()`**：色温是纯视觉状态，不请求重绘的话要等下一次输入才变。

### 30.4 测试环境的坑（很重要）

一开始把 comp 的 `XDG_RUNTIME_DIR` 指到临时目录，结果：dconf 的 **读**路径是
shm 数据库（`$XDG_RUNTIME_DIR/dconf/user`），指到空目录后 gio 读到的永远是默认值——
表现是"changed 信号来了，但读出来还是旧值"，很容易误判成通知机制坏了。
现在测试脚本用真实 `XDG_RUNTIME_DIR`，只把 socket 名区分开。

另外截图里**面板不变暖**不是 bug：测试里我们给整棵树设了 `GDK_BACKEND=x11`
（comp 的 winit 需要），于是 **Shell 也变成了 X11 客户端**（`xwininfo` 能看到
`mojia:…:panel` 是独立 X 窗口，压在 comp 窗口上方）。真实会话里 Shell 是 Wayland
客户端，会被同一层暖色覆盖。

---

## 31. 显示器的输出枚举：只读 sysfs（不需要 DRM master）

![显示器](images/s3-settings-display.png)

> 真机：`U27U2G6R4B`（AOC，2023 年，60×34 cm）在 `HDMI-A-1`，14 个可选分辨率，
> 另外 3 个连接器空闲。刷新率是从 EDID 里算出来的，不是瞎猜。

### 31.1 为什么先做这一步

"显示器"面板之前只有夜灯，分辨率/旋转一律"等 DRM 后端"。但有个事实值得单独拎出来：

> **读输出信息不需要 DRM master。** `/sys/class/drm/<card>-<连接器>/` 下的
> `status` / `enabled` / `modes` / `edid` / `dpms` 普通用户就能读。

所以这一批先做"看得见"：新 crate `mojia-display` 只读 sysfs + 解析 EDID，
完全不碰 master、不打扰正在跑的 Xorg/合成器。**改**分辨率仍然要等合成器的
output-management（那需要 DRM 后端），这一页也就没有"点了没反应"的控件。

### 31.2 sysfs 给不了的：刷新率

`modes` 文件只列分辨率，同一分辨率重复出现（每行一个刷新率，但不说多少）：

```
3840x2160 3840x2160 3840x2160 … 1920x1080 1920x1080 1920x1080 … 640x480
```

于是刷新率只能从 **EDID 的时序**里算：

| 来源 | 得到什么 |
|---|---|
| 4 条详细时序（DTD，18 字节） | 首选模式 + 精确刷新率（像素时钟 ÷ (h_total×v_total)） |
| 8 条标准时序（2 字节） | 宽 =(b0+31)×8，宽高比看 b1 高两位，刷新 =(b1&0x3f)+60 |
| established 位图（3 字节） | 17 个固定的 VESA 模式（含 1024×768 的 87/75/70/60） |
| 描述符 0xFC / 0xFF | 型号名 / 序列号字符串 |

对不上的分辨率（这块屏的 1280×1024 只在 CEA 扩展块里）就老实显示"刷新率未知"——
不猜、不套 60Hz。

### 31.3 顺带纠正的两个认知

1. **`enabled` 常常是 `disabled`**，但屏幕上明明有画面：它反映的是"内核自己有没有在用
   这个连接器"，Xorg/宿主合成器接管时就是这样。UI 上写清楚，别让用户以为显示器坏了。
2. **EDID 里的尺寸是厘米且经常不准**：这块屏写 60×34 cm（27" 对角线），
   而 colord 里读到的 EDID 摘要也是同一份。我们如实显示，不做"英寸"换算。

### 31.4 验证

`mojia-display` 9 个单测，全部用**这台机器真实的 256 字节 EDID**做夹具：
厂商码 `05e3 → AOC`、型号 `U27U2G6R4B`、生产周 41/2023、首选模式 3840×2160@60、
标准时序里的 1920×1080@60、established 里的 1024×768 四档刷新率，
以及"1280×1024 查不到刷新率"这条负向断言。另外用假 sysfs 目录测了枚举
（`card1` 目录要被跳过、未连接排后面、没 EDID 就退回连接器名）。

### 31.5 下一步（DRM 后端的第一步）

枚举能跑通之后，DRM 后端可以按同样顺序推进：**先只读**（render node 上建 GBM/EGL，
验证 NVIDIA 的 EGL 能起来），**再接管一个 VT**。真接管时才需要 logind 的
TakeControl，而且要换到另一个 VT——详情见 docs/04 的 M4。

---

## 32. DRM 后端第一步：在 render node 上验证 EGL/KMS（不需要 master）

> 这一节不是设置面板，而是"下一步能不能做"的证据。

写 `display` 面板时定下的顺序是：**先只读、再接管**。第一步里最关键的未知数是
"这台机器的 GPU 能不能在我们的代码里跑起 EGL/GLES"——NVIDIA 闭源驱动在
Wayland 合成器上历来是最容易卡住的地方。所以在动手写 DRM 后端之前先做了个探针：

```sh
cargo run -p mojia-comp --example egl-probe
```

本机（NVIDIA 580.178.04，X11 会话正开着）的真实输出：

```
EGL 设备：3 个
  [0] drm=Some("/dev/dri/card1") render=Some("/dev/dri/renderD128")
  [1] drm=Some("/dev/dri/card1") render=Some("/dev/dri/renderD128")
  [2] drm=None render=None
✓ GLES 已加载，能力：[Instancing, Renderbuffer, Blit, _10Bit, Fencing, ExportFence, Debug]
dmabuf 格式：672 种（DRM 后端要靠它们做零拷贝上屏）
✓ 离屏渲染（清屏 + 提交）成功
✓ 读回成功：256x256
KMS：4 个 connector / 4 个 CRTC / 0 个 framebuffer
  connector HDMIA · 已连接 · 模式 33 个 · 首选 3840x2160@60
  connector DisplayPort · 未连接 · 模式 0 个
  connector DisplayPort · 未连接 · 模式 0 个
  connector DisplayPort · 未连接 · 模式 0 个
结论：这个 GPU 上的 EGL/GLES + 离屏渲染可用 → DRM 后端有戏。
```

### 32.1 探针为什么安全

* 只用 render node / EGL 设备枚举，**不拿 master**；
* 渲染目标是自己分配的离屏纹理（`GlesTexture`），不碰屏幕；
* KMS 部分只发 `GETRESOURCES` / `GETCONNECTOR`（`force_probe = false`），
  不设模式、不做页翻转；
* 失败了就是进程退出，正在跑的 Xorg 一点感觉都没有。

### 32.2 三个结论

1. **NVIDIA 这条路通**：GLES 能力齐全（Instancing/Blit/10Bit/Fencing/ExportFence），
   672 种 dmabuf 格式，离屏渲染 + 读回都成功。
2. **KMS 查询不需要 master**：4 个 connector / 4 个 CRTC 都读到了，HDMI 上 33 个模式、
   首选 3840×2160@60——也就是说 DRM 后端"枚举 → 选模式"这段可以先写出来验证，
   真正接管屏幕（`drmSetMaster` + 页翻转）留到最后一步。
3. **EGL 设备要按路径挑，别取第一个**：本机 3 个设备里有 2 个都映射到
   `card1`/`renderD128`，还有一个两个路径都是 `None`（软件/其它厂商的实现）。
   DRM 后端必须按 `drm_device_path`/`render_device_path` 精确匹配。

### 32.3 下一步（按风险从低到高）

1. `DrmDevice` + `GbmDevice` + EGL display 串起来（还是只读，不设模式）；
2. 在**自有 VT**（`Ctrl+Alt+F3` 登录）上接管一个输出：一次页翻转、画个纯色；
3. 接 logind 的 pause/resume（VT 切换、锁屏时释放设备）；
4. 输入（libinput）、热插拔、多输出、硬件光标、DPMS。

第 2 步才开始碰显卡，也是唯一需要"换个 VT 再跑"的一步；失败只影响那个 VT。

---

## 33. DRM 第二步：GBM + EGL 链路的实测结论（NVIDIA 有坑）

`cargo run -p mojia-comp --example drm-probe` 把 DRM 后端真正要用的那条链串起来：

```text
/dev/dri/card1 ──▶ GbmDevice ──▶ EGLDisplay(GBM 平台) ──▶ EGLContext ──▶ GlesRenderer
                       └───────▶ GbmAllocator ──▶ scanout 缓冲 ──▶ 当渲染目标？
```

本机结果（NVIDIA 580.178.04，Xorg 会话仍开着）：

```
✓ EGLDisplay（GBM 平台）就绪
✓ EGLContext + GlesRenderer 就绪
  ✗ ARGB8888 linear  绑定失败：Failed to bind Framebuffer（导入纹理：可以）
  ✗ ARGB8888 implicit …
  ✗ ABGR8888 / XRGB8888 / XBGR8888 / 4K … 全部同样失败
```

### 33.1 结论：不是我们的代码写错，是 NVIDIA 的限制

| 环节 | 结果 |
|---|---|
| GBM device + GBM 平台的 EGL display/context | ✓ 都起来了（`EGL_KHR_platform_gbm` 有） |
| gbm 分配的 dmabuf → 当**纹理**导入 | ✓ 采样可以 |
| 同一块缓冲 → 当**渲染目标** | ✗ 全部失败 |

原因在 smithay 的实现上：`impl Bind<Dmabuf> for GlesRenderer` 用的是
`EGLImageTargetRenderbufferStorageOES`（把 EGLImage 绑成 **renderbuffer** 再挂到 FBO）。
NVIDIA 的 EGL 支持 EGLImage **纹理**，但不支持 EGLImage **renderbuffer**——
所以换格式（ARGB/ABGR/XRGB/XBGR）、换修饰符（linear/implicit）、换尺寸（256/1080p/4K）
都没用，失败点完全一致。

### 33.2 因此 DRM 后端要这么写（NVIDIA 上唯一可行的路）

```text
gbm::Surface（驱动管理的 back buffer 环）
   ↓ EGLNativeSurface（自己实现，~30 行 unsafe）
EGLSurface（window surface）──▶ GlesRenderer 渲染（Bind<EGLSurface> 是常规路径）
   ↓ eglSwapBuffers
gbm_surface_lock_front_buffer() ──▶ gbm::BufferObject ──▶ dmabuf ──▶ KMS 页翻转
```

* 渲染目标是驱动自己给的 back buffer，**不经过 EGLImage**，NVIDIA 完全支持（
  Wayland 合成器在 NVIDIA 上都是这么跑的）；
* smithay 0.7 **没有** `EGLNativeSurface for gbm::Surface` 的实现，需要我们在
  `backend/drm.rs` 里补一个（调 `ffi::egl::CreatePlatformWindowSurfaceEXT`，
  `smithay::backend::egl::ffi` 是公开的）；
* 顺带说明：这条路绕开了 smithay 的 `Bind<Dmabuf>`，也就是绕开了它的
  "把客户端 dmabuf 当渲染目标" 能力——我们本来也不需要（客户端缓冲只采样，不渲染）。

### 33.3 两个探针现在的分工

| 探针 | 干什么 | 是否需要 master |
|---|---|---|
| `examples/egl-probe` | EGL 设备枚举、GLES 能力、离屏纹理渲染+读回、KMS 资源查询 | 否 |
| `examples/drm-probe` | GBM + GBM 平台 EGL、scanout 缓冲分配的格式/修饰符矩阵 | 否 |

两个都能在**正在使用的桌面里**随便跑，不影响当前会话——这也是它们存在的意义。

---

## 34. DRM 第二步（续）：gbm_surface 路径跑通了

§33 发现 smithay 的 `Bind<Dmabuf>`（EGLImage renderbuffer）在 NVIDIA 上不可用之后，
探针里补了一条正解并验证成功：

```
cargo run -p mojia-comp --example drm-probe

-- 1) gbm_surface → EGL window surface → dmabuf --
  ✓ 整条链路成功：锁定的前缓冲 1920x1080 · 格式 AR24 · 修饰符 Invalid · 1 个平面
    渲染目标是驱动自己给的 back buffer（真 GL 表面），不经过 EGLImage

-- 2) 对照：smithay 的 Bind<Dmabuf>（EGLImage renderbuffer）--
  ✗ AR24/AB24/XR24/XB24 × linear/implicit × 1080p/4K —— 9 个组合全失败（纹理导入都可以）
  → 这条路在本机不可用，DRM 后端别用 Bind<Dmabuf>
```

### 34.1 这条链做了什么

| 步骤 | API |
|---|---|
| 建 surface | `GbmDevice::create_surface(1920,1080, ARGB8888, RENDERING\|SCANOUT)` |
| 建 EGL 表面 | 自己实现的 `EGLNativeSurface for gbm::Surface`（~20 行 unsafe） |
| 渲染 | `renderer.bind(&mut egl_surface)` → `render` → `clear` → `finish/wait` |
| 提交 | `EGLSurface::swap_buffers(None)` |
| 取缓冲 | `gbm_surface_lock_front_buffer()` → `GbmBuffer::from_bo` → `export()` → dmabuf |

### 34.2 两个必然踩到的坑（都留了注释）

1. **config 必须支持 window surface**。`EGLContext::new(&display)` 用的是默认要求，
   选出的 config 没有 `EGL_WINDOW_BIT`，`eglCreateWindowSurface` 直接报
   **`EGL_BAD_CONFIG`（0x3005）**——第一次就是卡在这里，看起来像"驱动不支持 GBM"。
   正解：`EGLContext::new_with_config(&display, gl_attrs, PixelFormatRequirements::_8_bit())`
   （先 10bit 再退 8bit），和 smithay 的 winit 后端完全一致。
2. **gbm_surface 必须和 EGLDisplay 用同一个 gbm device**。我一开始用两个
   `GbmDevice`（各开一次 fd）分别建 display 和 surface，`eglCreateWindowSurface`
   照样失败。顺序要反过来：先 `create_surface`（它自己持有 device 引用），
   再把 `gbm` move 给 `EGLDisplay::new`。

### 34.3 还剩什么

| 步 | 内容 | 碰不碰显卡 |
|---|---|---|
| 3 | CRTC/plane 组合 + `drmSetMaster` + 一次页翻转（在自有 VT 上） | **碰** |
| 4 | logind pause/resume（VT 切换、锁屏释放设备） | 碰 |
| 5 | libinput 输入、热插拔、多输出、硬件光标、DPMS | 碰 |

渲染路径已经验证，剩下的是"把 dmabuf 交给 KMS"和"会话/输入"的工程活。

---

## 35. DRM 第 3 步：真正接管输出 + 页翻转（VT 上实测通过）

在 tty3（自己的 VT）里跑 `cargo run -p mojia-comp --example drm-flip`，本机输出：

```
OK   DRM master acquired
OK   output: connector HDMI -> crtc crtc::Handle(63) @ 3840x2160@60
OK   two dumb buffers ready (3840x2160, XRGB8888)
OK   framebuffers: red=framebuffer::Handle(151) green=framebuffer::Handle(152)
OK   set_crtc done -> the screen should be RED now
OK   page_flip -> GREEN
OK   page_flip -> RED
OK   CRTC turned off, display handed back
```

屏幕上依次看到 **红 → 绿 → 红**。这是整条链路第一次全部打通：

| 环节 | 结果 |
|---|---|
| 在自有 VT 上成为 DRM master（X 被 logind revoke） | ✓ |
| 读 CRTC / encoder / connector 拓扑 | ✓（`crtc::Handle(63)` + `encoder::Handle(128)`） |
| dumb buffer + `add_framebuffer` | ✓（3840×2160 XRGB8888） |
| `set_crtc` 真正设模式（整屏上色） | ✓ |
| `page_flip` 翻到另一块 fb | ✓ 两次 |
| 收尾：关 CRTC + 释放 master | ✓ |

### 35.1 已知的"黑屏一段时间"，以及为什么

跑完后 tty3 会**黑一会儿**，按 `Ctrl+Alt+F2` 再回来（或者切走再切回）就恢复。
原因有两层，都必须由**真后端**解决，而不是探针：

1. `fb` 是 **per-client** 的：X 之前建的 framebuffer 属于 X 的 fd，我们看不到也用不了
   （3a 里 `资源：… 0 framebuffer` 就是这个意思），所以"退出时把 X 的画面还回去"做不到。
2. 控制台（fbcon）的恢复需要把 VT 切回 **KD_TEXT** 模式，这个 ioctl 要
   `CAP_SYS_TTY_CONFIG`。正确做法不是自己去 ioctl，而是用 **libseat（logind）**：
   `TakeControl` / `pause` / `resume` 由 logind 帮我们做 VT 模式切换和主设备交接。

所以 3b 的收尾只是"关掉 CRTC 走人"，属于探针的诚实折中；真后端用 libseat 就不需要手切 VT。

### 35.2 下一步：真后端（不再是探针）

| 块 | 内容 | 依赖已就绪 |
|---|---|---|
| 会话 | `LibSeatSession`（`backend_session_libseat`）：TakeControl、pause/resume、VT 切换 | 否，需加 feature + udev |
| 枚举 | `UdevBackend` + `DrmDevice` 热插拔 | 否，需加 feature |
| 输出 | connector/CRTC/plane 选择 + `use_mode` + 我们验证过的 gbm_surface 渲染路径 | **是**（§33/§34） |
| 帧循环 | `DrmEventSource` 等 vblank 驱动，而不是 sleep | 否 |
| 输入 | libinput 逐设备 → Seat | 否 |

顺便：现在有了 master，**夜灯的 gamma LUT 也能做了**（`drmModeCrtcSetGamma`），
可以把 §30 的"叠加一层暖色"近似换成真正的逐通道 gamma——`color` 面板也就能落地。

### 35.3 探针的两条规矩（踩出来的）

1. **控制台只输出 ASCII**：tty3 的字体没有中文字形，中文全是 `?????`。
2. **探针不改状态超过几秒**：`set_crtc` / `page_flip` 之后立刻收尾，
   失败恢复路径永远是 `Ctrl+Alt+F2`（VT 切换由内核处理，不依赖我们的进程）。

---

## 36. DRM 第一阶段：会话 + 设备 + 输出枚举（`--drm-check`）

DRM 后端的代码从这一节开始进仓库（不再是 `examples/` 探针）：
`crates/mojia-comp/src/backend/drm.rs`。

### 36.1 分阶段的原因

| 阶段 | 内容 | 需要 master / 自己的 VT |
|---|---|---|
| **1（本次）** | libseat 会话、udev 枚举 GPU、DrmDevice/Gbm/EGL、读 connector/CRTC/mode | 不需要 |
| 2 | `use_mode` + 页翻转 + vblank 循环 | 需要 |
| 3 | pause/resume（VT 切换）、热插拔、多输出、libinput | 需要 |

第一阶段刻意不接管屏幕，所以它**能在正在使用的桌面里直接跑**：

```bash
./target/debug/mojia-comp --drm-check
```

本机输出（真机）：

```
OK   libseat session ready (seat = seat0)

GPU 57857: /dev/dri/card1
  opened via direct fd (check mode) · EGL/GLES ready · 672 dmabuf formats
  HDMIA        connected     crtc=-      modes=33  preferred=3840x2160@60
  DisplayPort  disconnected  crtc=-      modes=0
  ...

OK   1 GPU(s), 4 connector(s), 1 connected
Note: crtc=- is expected without DRM master
```

### 36.2 三个实测发现

1. **logind 会拒绝 `TakeDevice`**（`Failed to open device: Operation not permitted`），
   因为 Xorg 正拿着这个设备。自检因此有一条退路：直接 `open()` 设备（ACL 允许），
   但**只够查询**——真正接管输出时必须由 logind 交设备，这一步留到第二阶段在自有 VT 上跑。
2. **非 master 看不到 CRTC**：内核只对 master 报告 connector 当前绑定的 CRTC，
   所以 `crtc=-` 是正常现象（3a 里在 tty3 当 master 时能读到 `crtc::Handle(63)`）。
3. **EGL 从直接打开的 fd 也能起来**（672 种 dmabuf 格式），说明渲染器的初始化
   不依赖 master——只有"上屏"才需要。

### 36.3 输出必须是 ASCII

`--drm-check` 的所有文案都是英文：它经常在 VT 上跑（第二阶段就只能在 VT 上跑），
而控制台字体没有中文字形（§35.3 的坑）。

### 36.4 代码结构

```
backend/drm.rs
├── DrmManager::new(seat, allow_direct_open)   // 会话 + udev + 每块 GPU
│   └── open_gpu(path)                         // session.open → Gbm → EGL → GlesRenderer
├── read_outputs(&Card)                        // 只读 KMS 拓扑（不拿 master）
└── check(seat)                                // --drm-check 的实现
```

`Card` 是一个只有 `AsFd + drm::Device + ControlDevice` 的薄包装，
用意是"只读查询"和"能改状态的 `DrmDevice`"在类型上分开，别不小心动到别人的屏幕。

---

## 37. DRM 第二阶段：接管输出 + 页翻转（`--drm-takeover`）

第一阶段只读；这一阶段真的 `use_mode` 并把画面翻上去。代码仍在
`crates/mojia-comp/src/backend/drm.rs`：

```
--drm-takeover
├── DrmManager::new(seat, /* allow_direct_open */ false)   // 必须由 logind 交设备
├── 选一块"会话授权 + 有已连接输出"的 GPU
├── DrmDevice::create_surface(crtc, mode, &[connector])
└── 3 帧：gbm_surface 渲染 → dmabuf → framebuffer_from_dmabuf → PlaneState
       第 1 帧 commit(allow_modeset=true)；第 2、3 帧 page_flip
```

屏幕上依次是 **红 → 绿 → 蓝**，每帧 0.9 秒，然后退出（`DrmDevice` 的 Drop 会把
CRTC 恢复到接管前的状态）。

### 37.1 为什么必须自己的 VT

`DrmManager::new(..., false)` 不允许退化直接打开：`session.open` 被拒绝就直接失败。
在桌面里跑的输出是：

```
FAIL no GPU with an active connected output (and session-granted fd)
     run this on your own VT: Ctrl+Alt+F3, log in, then run again
```

这正是我们想要的——**不猜、不硬来**。

### 37.2 每帧都新建一块 gbm_surface

正常合成器会复用 back buffer 环（`lock_front_buffer` / `release_buffer` 配对）。
冒烟测试里"每帧新建一块 surface"是刻意的：省掉释放时序，三次分配的开销可以忽略，
换来的是一旦失败能立刻定位到是哪一步。

### 37.3 还没做的（第三阶段）

* **vblank 事件**：现在用 `sleep` 等，真后端要靠 `DrmEvent`（不然帧率与刷新率脱钩）。
* **damage 跟踪**：只重绘脏区，现在是整屏清。
* **pause/resume**：VT 切走时 `session.pause`（`LibSeatSessionNotifier` 的
  Enable/Disable 事件），回来时重新 `use_mode` 并整屏重绘。
* **热插拔**：udev monitor fd 挂到 event loop。
* **多输出 / 硬件光标 / DPMS**。

---

## 38. DRM 第二阶段：第一次上机的结果与修的两处

第一次在 tty3 上跑 `--drm-takeover` 的结果：

```
WARN smithay::backend::drm::device::fd: Unable to become drm master, assuming unprivileged mode
OK   output: HDMIA crtc=crtc::Handle(63) mode=3840x2160@60
OK   DrmSurface created (plane::Handle(52))
FAIL render to dmabuf: EGL context 没有 pixel format
WARN Unable to clear state: Failed to commit on clear_state (Permission denied)
ERROR Failed to restore previous state. Error: Permission denied
```

两个问题，一个是我这边的 bug，一个是环境/权限：

### 38.1 已修：EGL context 没有 pixel format

`open_gpu` 里用的是 `EGLContext::new(&display)`——它选出来的 config 可能**没有
`EGL_WINDOW_BIT`**，于是：

* `pixel_format()` 返回 `None` → 建 window surface 拿不到参数（直接报错）；
* 就算绕过去，`eglCreateWindowSurface` 也会 `EGL_BAD_CONFIG`（§34 踩过同样的坑）。

改成和 `drm-probe` 一致：`new_with_config(..., PixelFormatRequirements::_10_bit())`，
失败退 `_8_bit()`。**同一个坑踩了两次，这次把它写进了代码注释。**

### 38.2 待查：`Unable to become drm master`

即使在自己的 VT 上（而且 `sudo` 也一样），`drmSetMaster` 仍然失败，
随后 `DrmSurface` 的 clear/commit 全部 `Permission denied`，Drop 时的 restore 也失败。

现在 `--drm-takeover` 不再盲目往下走，而是把每块 GPU 的状态打出来：

```
FAIL no GPU ready for takeover. Details:
  GPU 57857: via=libseat master=false drm_device=false connected_outputs=1

  hint 1: run on your own VT (Ctrl+Alt+F3, log in) - not inside the desktop
  hint 2: do NOT use sudo - logind gives the device to the session, not to root
  hint 3: if master=false everywhere, X may still hold it; switch VT again
```

并且 `open_gpu` 里现在会**自己先试一次 `drmSetMaster`**（用 dup 的 fd，成功即共享同一
file description）：
* 成功 → 建 `DrmDevice`，`master=true`，可以接管；
* 失败 → 若允许回退，直接 `open()` 再试一次；都不行就记下原因（`tracing::debug`）。

这样下次运行的输出就能区分"会话给的 fd 不被信任"和"整台机器上此刻没人能当 master"。

### 38.3 经验

* `DrmDevice` **只在 master 时创建**：它是唯一会保存/恢复 CRTC 状态的东西，
  用非 master 的 fd 建它，Drop 时一定报 `Permission denied`（这次的两个 ERROR 就是它）。
* 诊断信息要一次打全（fd 来源、master、drm_device、已连接输出数 + 三条 hint），
  否则用户要往返好几次才能定位（这次就跑了两趟）。

---

## 39. DRM 第二阶段：第一帧真的上屏了（红 → 绿），第三帧挂在 EGL surface 切换

`sudo` 下（新的二进制）跑 `--drm-takeover`：

```
OK   libseat session ready (seat = seat0)
OK   device: libseat fd, master=true
OK   output: HDMIA crtc=crtc::Handle(63) mode=3840x2160@60
     renderer pixel format = Some(24)
OK   DrmSurface created (plane plane::Handle(52))
OK   modeset+commit RED (3840x2160)      <-- 屏幕真的变红
OK   page_flip GREEN (3840x2160)         <-- 屏翻转成功，屏幕变绿
ERROR [EGL] 0x300d (BAD_SURFACE) eglSwapBuffers ... is not current draw surface
FAIL render to dmabuf: swap_buffers 失败
```

### 39.1 里程碑

**NVIDIA 上，用我们自己的代码：`create_surface` → 渲染 → `framebuffer_from_dmabuf`
→ `commit(allow_modeset)` → `page_flip` 全部成功。** 屏幕上确实出现了红、绿两帧。
DRM 后端"能上屏"这件事到此没有未知数了。

### 39.2 第三帧为什么挂：EGL 的 current surface

我们为了绕开 `lock_front_buffer`/`release_buffer` 的时序，**每帧新建一块 gbm_surface +
EGLSurface**。于是：

* 第 1、2 帧：`renderer.render()` 内部会把目标 surface 设成 current，`swap_buffers` 正常；
* 第 3 帧：新 surface 还没被设成 current，`eglSwapBuffers` 直接
  `EGL_BAD_SURFACE`（"is not current draw surface"）。

修法很直接：建完 `EGLSurface` 之后、渲染之前，显式
`egl_context.make_current_with_surface(&egl_surface)`。已改。

### 39.3 master 判定的修正

`sudo` 能拿到 master（root），非 root 那次是 `master=false`。但 `drmSetMaster` 返回
错误不代表没有 master——logind 的 `TakeDevice` 可能已经替我们设过。所以判定改成两步：

1. 先 `drmSetMaster`（成功即 master）；
2. 失败就复核：**能读到 connector 的 current encoder 就是 master**
   （内核只对 master 报告这个字段，§36.2 发现的反向利用）。

这样"logind 已经给了 master 但我们又调了一次 drmSetMaster"不会被误判成失败。

### 39.4 收尾时的一个 ERROR

```
ERROR Failed to restore previous state. Error: Invalid argument (os error 22)
```

`DrmDevice` 的 Drop 在恢复它记录的初始状态时失败（`EINVAL`）。原因是我们的
`commit` 用了 `allow_modeset=true` 并换了模式/缓冲，和它记录的状态对不上。
真后端会自己管理状态机（每次 commit 都完整描述 CRTC+plane+connector），
不再依赖 Drop 兜底——这一点先记着，别在冒烟测试里纠结。

---

## 40. DRM 第二阶段完成：三帧真的上屏了

```
OK   device: libseat fd, master=true
OK   output: HDMIA crtc=crtc::Handle(63) mode=3840x2160@60
     renderer pixel format = Some(24)
OK   DrmSurface created (plane plane::Handle(52))
OK   modeset+commit RED (3840x2160)
OK   page_flip GREEN (3840x2160)
OK   page_flip BLUE (3840x2160)
Done. Press Ctrl+Alt+F2 to go back to the desktop.
```

屏幕上依次出现 **红 → 绿 → 蓝**。DRM 后端"能上屏"这件事到此**没有未知数了**：
会话 → 设备 → 输出 → GBM 渲染 → KMS framebuffer → atomic commit → 页翻转，全链路跑通。

### 40.1 这次跨过的三道坎（按踩的顺序）

| 坎 | 现象 | 原因 | 修法 |
|---|---|---|---|
| config 没有 `EGL_WINDOW_BIT` | `EGL context 没有 pixel format` / `EGL_BAD_CONFIG 0x3005` | `EGLContext::new()` 的默认要求 | `new_with_config` + `PixelFormatRequirements`（§34、§38） |
| 每帧换 surface 没切 current | `eglSwapBuffers: EGL_BAD_SURFACE ... not current draw surface` | 新建的 `EGLSurface` 不是 context 的当前 draw surface | 渲染前 `make_current_with_surface`（§39） |
| `drmSetMaster` 报错但其实是 master | `master=false` 但 CRTC 可读 | logind 的 `TakeDevice` 可能已经替我们设过 master | 失败后复核"能否读到 connector 的 current encoder"（§39.3） |

### 40.2 还欠一件事：非 root 的 master

这次两次成功都是 `sudo` 跑的（root 直接 `drmSetMaster`）。真实会话里合成器必须以
**用户**身份跑，master 应该由 logind/libseat 在 `TakeDevice` 时授予
（libseat 的 logind 后端在设备激活时会调 `drmSetMaster`）。

需要在 tty3 上以**普通用户**再跑一次确认。如果那时 `master=false`，说明 libseat
没有替我们设 master，退路有两条：

1. 自己调 `logind` 的 `Session.TakeControl`（要 polkit，代价大）；
2. 先用直接打开的 fd（ACL 允许，已验证可行）跑通体验，master 的事留到做
   "真正的会话集成"时处理——**但要记进文档，不能假装它不存在**。

### 40.3 收尾的两个 ERROR（真后端不该有）

```
ERROR Failed to restore previous state. Error: Permission denied (os error 13)
ERROR Failed to drop drm master state. Error: Invalid argument (os error 22)
```

`DrmDevice` 的 Drop 在恢复它记录的初始状态、以及释放 master 时报错。冒烟测试里
我们 `commit(allow_modeset=true)` 换了模式和缓冲，和它记录的初始状态对不上；
真后端自己管理状态机（每次 commit 完整描述 CRTC+plane+connector + damage），
并且**在 Drop 之前先把 CRTC 交还**（或干脆交给 logind 的 session pause 流程）。

---

## 41. 非 root 拿不到 master：根因线索（libseat 没激活会话）与下一步

上一节留下的问题：`sudo` 能上屏，普通用户 `master=false`。这一节把诊断做扎实。

### 41.1 找到了关键线索

`LibSeatSession::is_active()` 在桌面里读出来是 **false**。读 smithay 的实现后确认：

```rust
fn is_active(&self) -> bool { internal.active.load(...) }     // 只有处理过 Enable 才为 true
// EventSource::process_events:
//   seat.dispatch(0)  ← 真正驱动 libseat 的内部事件循环
//   SeatEvent::Enable => active = true; ...
```

也就是说：**notifier 不 dispatch，libseat 就不会认为会话 active，也就不会替我们调
`drmSetMaster`**。而我们之前把 notifier 拿在手里却从没 dispatch 过——
这解释了两件事：`is_active()==false`，以及非 root 下 `drmSetMaster` 只能自己来、然后被拒。

现在 `DrmManager::new` 会建一个临时 calloop event loop、把 notifier 插进去、
dispatch 最多 600ms 等它变 active，然后再去开设备。桌面里仍然是 `active=false`
（预期：那里的 session 不是我们的），要看真结果必须在 tty3 上以普通用户跑。

### 41.2 诊断输出已经做到"一次看全"

* `--drm-takeover` 现在把完整输出同时写进 `~/mojia-drm.log`
  （VT 上控制台输出会被 fbcon 重绘弄乱，文件才可靠）；
* 失败时打印每块 GPU 的 `via / master / drm_device / connected_outputs`，
  以及 `notes`（libseat 打开失败原因、`drmSetMaster` 的 errno、`is_master` 复核结果）；
* 四条 hint，其中第 4 条专门针对"libseat 没激活会话"这一种。

### 41.3 如果 tty3 上仍然 `master=false`

那就说明 libseat/logind 这条路在本机不可用，退路按"代价从低到高"：

| 方案 | 代价 | 说明 |
|---|---|---|
| 直接打开的 fd 当 master | 低 | ACL 允许（已实测可行），但**绕过了会话边界**：VT 切换、锁屏时设备不会被回收。只能用于开发/冒烟 |
| `sudo` 跑 | 低 | 已验证可上屏；但合成器以 root 跑是明确的安全反模式，只能当测试手段 |
| 真正做会话集成 | 高 | `logind` 的 TakeDevice + PauseDevice/ResumeDevice 信号 +
  自己处理 KD_GRAPHICS/KD_TEXT；这一步本来就排在第三阶段 |

**结论（诚实版）**：DRM 渲染与上屏已经验证完毕；剩下的"以普通用户身份拿到 master"
属于**会话集成**问题，不是渲染问题。它必须在实现 pause/resume 时一起解决，
而不是绕过去。

---

## 42. 非 root 通了！只剩 swap 前的那次 current 切换

普通用户在 tty3 上跑（`8b145d7` 之后的二进制）：

```
INFO libseat 会话状态 active=true
OK   libseat session ready (seat = seat0)
     session active = true
OK   device: libseat fd, master=true
OK   output: HDMIA crtc=crtc::Handle(63) mode=3840x2160@60
OK   DrmSurface created (plane plane::Handle(52))
OK   modeset+commit RED (3840x2160)
OK   page_flip GREEN (3840x2160)
ERROR [EGL] 0x300d (BAD_SURFACE) eglSwapBuffers ... is not current draw surface
FAIL render to dmabuf: swap_buffers 失败
```

### 42.1 结论一：非 root 的 master 问题解决了

`§41` 的那个推断是对的：**dispatch 了 notifier，`is_active` 变 true，libseat 就替我们
`drmSetMaster` 了**。之后 `master=true`（用 CRTC 可见性复核出来的；smithay 那条
"Unable to become drm master" 是它自己又调了一次 `drmSetMaster` 得到的 EINVAL，
不是真的没拿到）。

所以 **DRM 后端可以以普通用户身份跑**，不需要 root，也不需要绕过会话边界。
这一条比"能上屏"更重要——它决定了这条路在真实会话里成立。

### 42.2 结论二：第三帧的根因是 `finish()` 把 current 切走了

读 smithay 的 `GlesFrame::finish_internal()`：它会调 `renderer.cleanup()` 清理延迟释放的
资源，而清理路径里有 `self.egl.make_current()`——**surfaceless 的 make_current**，
于是当前 draw surface 变成 `EGL_NO_SURFACE`，紧接着 `eglSwapBuffers(our_surface)`
就报 `BAD_SURFACE`。

前两帧为什么没事？因为那时 `cleanup()` 没有待清理资源，不会切 surfaceless；
第三帧开始有前两帧的 EGLImage/纹理要回收，才触发。

修法：`swap_buffers` 之前**再 `make_current_with_surface` 一次**（已改）。
长期做法是"一块 gbm_surface 反复用 + lock/release 配对"，那时 current 只在开始时切一次。

### 42.3 仍然会看到的收尾错误

```
ERROR Failed to restore previous state. Error: Permission denied (os error 13)
```

`DrmDevice` 的 Drop 在恢复初始状态。冒烟测试里我们换了模式和缓冲，它记录的初始状态
已经对不上；真后端自己管状态机、并在 Drop 前把 CRTC 交还（或走 session pause 流程）。

---

## 43. 第三帧还是挂：换成"一块 surface 反复用" + 加构建标记

第二次上机（`5152d18` 之后）第三帧仍然 `EGL_BAD_SURFACE`，说明"swap 前再切一次
current"没解决问题。与其继续猜 EGL 的状态机，不如换成**真后端的做法**：

```text
一块 gbm_surface + 一个 EGLSurface（整个生命周期只有这一对）
  每帧：make_current → render → clear → finish → swap → lock_front_buffer → 翻页
        → 等这一帧上屏 → 释放（GbmBuffer 的 Drop 调 gbm_surface_release_buffer）
```

为什么之前那版会挂（现在可以确定这不是主要矛盾，但确实是设计问题）：

* 每帧新建一块 `gbm_surface`+`EGLSurface`，然后**在它还是 current 的时候把它销毁**
  （`render_to_dmabuf` 返回时 `EGLSurface` 就被 drop 了）；
* EGL 的 "current surface" 是**每个 context 一个**，反复销毁/重建很容易踩到
  "已经销毁的 surface 还是 current" 这类状态，第三帧才暴露；
* 而 `GlesFrame::finish()` 里的 `cleanup()` 又会 `make_current()`（surfaceless），
  进一步搅乱状态。

复用一块 surface 之后，`current` 只需要在开头切一次（每帧仍确认一次，成本可忽略），
缓冲回收交给 `GbmBuffer` 的 Drop（gbm crate 内部就是 `gbm_surface_release_buffer`）。

### 43.1 顺手加的：构建标记

之前两次上机我没法确认"跑的是不是改完的二进制"，这轮加了：

```
== DRM takeover test v0.1.0 (modeset + page flip, needs its own VT) ==
   build tag: takeover-4 (reuse one gbm_surface)
```

每次改这段输出就说明二进制变了——省得来回确认。

---

## 44. DRM 第二阶段收官：**普通用户**、三帧、单 surface、全过

```
== DRM takeover test v0.1.0 (modeset + page flip, needs its own VT) ==
   build tag: takeover-4 (reuse one gbm_surface)

INFO libseat 会话状态 active=true
OK   libseat session ready (seat = seat0)
     session active = true
OK   device: libseat fd, master=true
OK   output: HDMIA crtc=crtc::Handle(63) mode=3840x2160@60
OK   DrmSurface created (plane plane::Handle(52))
OK   frame source ready (one gbm_surface reused)
OK   modeset+commit RED (3840x2160)
OK   page_flip GREEN (3840x2160)
OK   page_flip BLUE (3840x2160)
```

**普通用户**（没有 sudo）、屏幕 红 → 绿 → 蓝。到这里 DRM 的"能力验证"全部结束：

| 环节 | 状态 |
|---|---|
| libseat 会话 + logind 授权 + `is_active` | ✅ |
| 非 root 成为 DRM master | ✅（dispatch notifier 之后 libseat 替我们做的） |
| connector/encoder/CRTC/模式选择 | ✅ |
| GBM + EGL（GBM 平台）+ GlesRenderer | ✅ |
| 单 surface 复用 + `lock_front_buffer` → dmabuf | ✅ |
| `framebuffer_from_dmabuf` → atomic commit（modeset） | ✅ |
| `page_flip` | ✅ |

### 44.1 单 surface 复用是这次的关键

上一版每帧新建 `gbm_surface`＋`EGLSurface`，并在它**还是 current 的时候销毁**，
第三帧必然 `EGL_BAD_SURFACE`。换成"一对 surface 用到死"之后一次通过——
这也正是真后端要的结构（一输出一对 surface，`lock`/`release` 配对）。

### 44.2 顺手把 sleep 换成 vblank 事件（`takeover-5`）

`DrmDeviceNotifier` 插进会话事件循环，每帧 `dispatch` 等 vblank（带 500ms 超时，
拿不到就退回 sleep 并打日志）。这样第三阶段的帧循环已经有了原型：

```
每帧：渲染 → swap → lock_front_buffer → commit/page_flip
      → dispatch 等 vblank → 释放上一帧的缓冲
```

### 44.3 还剩一个无害的收尾错误

```
ERROR Failed to restore previous state. Error: Permission denied (os error 13)
```

`DrmDevice` 的 Drop 试图恢复"接管前的状态"，而我们中途做过 `allow_modeset` 的 commit，
它记录的状态已经失效。真后端会自己管理状态机（每次 commit 完整描述
CRTC+plane+connector，并带 damage），不依赖 Drop 兜底。冒烟测试里就让它报吧。

### 44.4 下一步（第三阶段，不再需要人工验证）

1. 把 `FrameSource` + `DrmOutput` 抽成 `backend/drm.rs` 的输出对象，接进 `state`/`scene`：
   渲染 `scene_elements`（窗口、layer surface、光标）而不是纯色；
2. `LibSeatSessionNotifier` 的 Enable/Disable → pause/resume（VT 切走时释放设备）；
3. udev 热插拔 + 多输出；
4. libinput 输入（现在只有 winit 后端有输入来源）；
5. 有 master 之后：夜灯换成真 gamma LUT（`drmModeCrtcSetGamma`），`color` 面板可落地。

---

## 45. 第三阶段第一刀：`mojia-comp --drm`（合成器真的用 DRM 出图）

能力验证完之后，把 DRM 接进合成器本体：

```bash
# tty3 上（普通用户）
./target/debug/mojia-comp --drm --shell --command gtk4-demo
```

### 45.1 做了什么

| 步骤 | 说明 |
|---|---|
| 会话 | `LibSeatSession` 的 notifier **直接插进合成器的事件循环**；Enable/Disable → resume/pause |
| 设备 | 只能由会话交设备（`OpenMode::Session`），拿不到 master 就直接报错 |
| 输出 | `Output::new` + `create_global` + `map_output`，mode 来自 DRM（含刷新率），`Transform::Normal` |
| dmabuf | `init_dmabuf` 从 winit 后端提到 `backend/mod.rs`，两个后端共用 |
| 帧 | DRM 的 notifier 插进事件循环：**vblank 到达且 `state.needs_redraw` 时才渲染**（空闲 0 帧/秒） |
| 首帧 | 主动渲染一次并 commit（vblank 来源于页翻转，不先翻一次就永远等不到事件） |
| resume | VT 切回来立刻重绘一帧（暂停期间没有翻转，也就没有 vblank） |
| 光标 | 自带箭头（还没有输入，见下） |

渲染路径就是把 winit 那段换成"渲染进 EGL window surface"：

```
scene_elements(...) → OutputDamageTracker::render_output → swap_buffers
   → lock_front_buffer → framebuffer_from_dmabuf → PlaneState
   → 首帧 commit / 之后 page_flip
```

### 45.2 现在**没有输入**

libinput 还没接，所以键盘鼠标都不工作。这一版的意义是"**能看见**"：Shell 面板、
Dock、`--command` 起的窗口都能画出来，验证的是渲染与合成链路，不是交互。

### 45.3 还没做（按顺序）

1. **libinput**（`backend_udev` 已经打开，需要把设备事件喂给现有 `Seat`）；
2. 热插拔（udev monitor 已经在 `DrmManager` 里，但要接 `UdevEvent`）；
3. 多输出；
4. damage 跟踪（现在是 `age = 0` 整屏重绘）；
5. 截图（`capture_region` 暂时返回 Err）；
6. 有 master 之后：夜灯换真 gamma LUT（`drmModeCrtcSetGamma`）。

---

## 46. 第一次跑 `--drm`：黑屏 + **切不回 VT**（必须记住的教训）

### 46.1 为什么 Ctrl+Alt+F2 会失效

这是我们自己造成的，不是内核坏了：通过 **libseat/logind `TakeControl`** 之后，VT 处于
`VT_PROCESS` 模式——**VT 切换请求必须由会话控制器（也就是我们的进程）ack**。
如果事件循环卡在某个回调里（例如 `eglSwapBuffers` 等缓冲、或者渲染死锁），
ack 就永远发不出去，于是：

* 屏幕黑着；
* `Ctrl+Alt+F2` 没反应；
* 但机器本身没事（其他 VT 的 X 还在）。

**结论：任何会接管 VT 的程序，都必须有"自己一定会退出"的保险，且在 bring-up 阶段就要有。**

### 46.2 这一轮加的两个保险

1. **看门狗**（默认 90 秒，`MOJIA_DRM_WATCHDOG=<秒>` 可调，`0` 关闭）：
   到点 `process::exit(0)`。进程一死，logind 收回设备、控制台恢复，
   `Ctrl+Alt+F2` 立刻可用。bring-up 阶段建议 `MOJIA_DRM_WATCHDOG=20`。
2. **帧循环改成定时器**（8ms）而不是 vblank：

   原来 vblank 事件来自**页翻转**。如果某一帧没有脏区我们就不翻，于是**再也收不到
   vblank 事件**——循环断掉，第一帧黑屏之后永远不会再画（这就是"黑屏"的直接原因）。
   现在改成"每 8ms 看一眼 `needs_redraw`，脏了才渲染"，空闲时不做任何渲染。

### 46.3 恢复办法（下次再遇到）

| 手段 | 说明 |
|---|---|
| 短按电源键 | ACPI → systemd 干净关机 |
| `Ctrl+Alt+Del` | 内核直接触发重启，不依赖 VT 切换 |
| `Alt+SysRq+K` | 杀掉当前 VT 上的所有进程（需要 `kernel.sysrq` 打开） |
| 另一台机器 ssh 进来 `pkill -f 'mojia-comp --drm'` | 最温和 |
| 长按电源 5 秒 | 最后手段（硬断电） |

### 46.4 另外

* 这一版**没有输入**，所以进了黑屏也没有键盘可用——所以看门狗不是"锦上添花"，
  是**必需品**。
* `--drm` 的日志仍然只打 stdout；下次应该也写到文件（VT 上控制台输出会被 fbcon 搅乱），
  这一条记在待办里。

---

## 47. `--drm` 的日志：默认写文件 + 关键步骤打点

VT 上的控制台输出会被 fbcon 重绘弄乱（黑屏时更是完全看不到），所以：

* `mojia-comp --drm` 默认把 tracing 输出写进 **`~/mojia-drm.log`**；
* `MOJIA_LOG_FILE=/path/to.log` 可以指定别的路径（其他模式也生效）。

打点位置（都是 `info`，正常跑一遍就能看出卡在哪一步）：

```
DRM 看门狗已就绪（到点自动退出） watchdog_secs=90
libseat 会话就绪
接管输出 connector=HDMIA width=3840 height=2160 refresh=60
输出已映射到 space
DrmHandle 已挂到 state.backend
第一帧已上屏（modeset）          <-- 关键：这一行出现说明真的画出东西了
```

之后每翻一帧是 `debug`（`MOJIA_DEBUG=mojia_comp=debug` 才看得到），
所以正常日志不会无限增长。

---

## 48. 黑屏的真正原因：**framebuffer 在页翻转完成前就被销毁了**

日志显示一切正常：第一帧 modeset 成功、Shell 连上、XWayland 起来、三个窗口建好……
但屏幕是黑的。问题在 `render()` 的收尾：

```rust
surface.page_flip([plane], true)?;   // 异步：事件在一帧之后才来
// 然后函数结束，framebuffer / GbmBuffer / dmabuf 全部 drop
```

KMS 的页翻转是**异步**的。提交之后立刻销毁 framebuffer，CRTC 就指向一个已销毁的 fb——
表现正是"第一帧正常（modeset 是同步生效的），之后全黑"。

修法：把上一帧的资源**留在 `DrmRuntime::held` 里，直到下一帧提交成功才释放**。
这就是真后端里"in-flight buffer"的概念，只是我们用最朴素的方式表达。

### 48.1 顺手加的观测

* 每 60 帧打一条 `info`（`帧循环在跑 frames=N`）：不需要 debug 日志也能判断帧有没有在走；
* 之前只在 `debug` 打"翻了一帧"，而默认过滤器是 `mojia_comp=info,warn`，什么都看不到。

### 48.2 到目前为止，DRM 后端踩过的坑一览（都是"能跑但不显示"那一类）

| 现象 | 原因 |
|---|---|
| `EGL_BAD_CONFIG 0x3005` | config 没有 `EGL_WINDOW_BIT` |
| 第三帧 `EGL_BAD_SURFACE` | 每帧新建并销毁 current surface |
| 第一帧后永远不再画 | vblank 驱动的循环在没有脏区时断掉 |
| **第一帧正常、之后全黑** | **页翻转完成前销毁了 framebuffer** |
| `Ctrl+Alt+F2` 失效 | 接管 VT 后没 ack 切换请求（需要看门狗兜底） |

---

## 49. 桌面出来了，但上下颠倒：`Transform::Flipped180`

第二次跑 `--drm`：**Dock 出现了**（第一帧 + 后续帧都正常），但整个桌面上下颠倒。

原因：GL 的帧缓冲原点在**左下**，而 KMS 扫的是自顶向下的像素。winit 后端早就解决了
这件事——它给 output 声明 `Transform::Flipped180`，于是 `OutputDamageTracker` 渲染时
先把场景翻过来画，上屏就是正的。DRM 后端我照抄成 `Transform::Normal` 就翻了。

**记一笔**：`Transform` 在这里不是"显示器物理旋转"，而是"渲染目标与扫描方向怎么对应"。
两个后端都必须是 `Flipped180`，因为两者的共同点是"用 GL 画、由别人扫描"。

---

## 50. 输入：libinput 接进来了（含一个只有 DRM 才暴露的缺口）

### 50.1 接法

```rust
let mut context = Libinput::new_with_udev(LibinputSessionInterface::from(session.clone()));
context.udev_assign_seat(&seat)?;
event_loop.insert_source(LibinputInputBackend::new(context), |event, _, state| {
    state.process_input_event(event);          // ← 和 winit 完全同一个入口
})?;
```

关键点：`Mojia::process_input_event<I: InputBackend>` 本来就是泛型的，
所以 winit 和 libinput 是**同一个输入分发入口**——快捷键、吸附、Dock 悬停、
锁屏、切换器全都不用改。设备是通过会话的 `open`/`close` 拿到的
（`LibinputSessionInterface` 就是给 `Session` 类型套的一层壳）。

### 50.2 只有 DRM 才暴露的缺口：相对位移

`process_input_event` 原来只处理 `PointerMotionAbsolute`——因为 winit 给的就是绝对坐标。
libinput 的鼠标/触摸板给的是 **`PointerMotion`（相对位移）**，原来的 `_ => {}` 直接把它丢了，
表现会是"键盘能用、鼠标不动"。

补了 `on_pointer_motion_relative`：

* 把 delta 累加到当前指针位置，并**夹在输出范围内**（不然指针能跑出屏幕再也回不来）；
* 之后走和绝对位移完全相同的流程：标题栏悬停、Dock 自动隐藏、Overview 拖动、
  `relative_motion`（给游戏/远程桌面）、`motion`、`frame`、`mark_dirty`。

### 50.3 现在 DRM 会话应该"能用"了

| 能力 | 状态 |
|---|---|
| 出图（面板/Dock/窗口） | ✅ |
| 键盘（快捷键、切工作区、打字） | ✅ 走同一入口 |
| 鼠标（移动/点击/滚轮） | ✅ 补了相对位移 |
| 触摸板点按/自然滚动 | 取决于 libinput 默认配置（还没接设置面板的 `org.gnome.desktop.peripherals.*`） |
| 热插拔输入设备 | libinput 自己处理 udev，无需我们介入 |

### 50.4 待办

* udev **DRM** 热插拔（多显示器/插拔屏幕）仍没接；
* 截图（`capture_region` 返回 Err）；
* damage 跟踪（现在整屏重绘）；
* 夜灯换真 gamma LUT。

---

## 51. gtk4-demo 不显示 / Dock 内容不更新：忘了发 frame callback

DRM 第一次跑起来之后的现象：鼠标能动、但**点不动**、**gtk4-demo 不显示**、
**面板/Dock 像冻住**。

根因：`render()` 画完帧、翻完页，就结束了——**没有给客户端发 frame callback**。
Wayland 客户端（尤其是 GTK）提交一帧之后会等 `wl_surface.frame` 回调再画下一帧；
我们不发，它们就永远停在"首次映射时画的那一帧"：

* 面板/Dock 的内容不再更新（看起来像"卡住"）；
* 新窗口（gtk4-demo）映射后不再提交内容 → 看不到；
* 点击/快捷键即使生效了，界面也不重画 → 看起来"没反应"。

winit 后端一直有这段（`send_frame` 给 space 里的窗口 + layer surface），DRM 漏了。
现在照抄进 `DrmRuntime::render()`：先给窗口和 layer surface 发 frame callback，
再 `space.refresh()` / `popups.cleanup()`，最后提交。

### 51.1 顺带加的观测

`on_keyboard` 里加了一条 `debug`（keycode + state）。排查输入问题时用：

```bash
MOJIA_DEBUG=mojia_comp=debug MOJIA_DRM_WATCHDOG=60 ./target/debug/mojia-comp --drm --shell
```

日志里能看到 `指针按键`（本来就有）和 `键盘按键`——有这两条说明事件到了合成器，
没有就是 libinput 那层的问题。

---

## 52. `scripts/drm-session.sh`：一条命令起 DRM 会话

```sh
scripts/drm-session.sh                        # 顶栏 + Dock
scripts/drm-session.sh --command gtk4-demo    # 再加一个窗口
```

脚本只做三件容易忘的事：

1. `MOJIA_DRM_WATCHDOG=60`（到点自动退出，控制台必定能恢复）；
2. `MOJIA_DEBUG=mojia_comp=debug,warn`（VT 上控制台输出会被 fbcon 搅乱，
   日志写 `~/mojia-drm.log`）；
3. 固定带 `--shell`。

构建由开发侧（agent）在同一个工作副本里完成，使用者只需要在 tty3 上跑这一条。

---

## 53. 日志定案：**页翻转是"一次一个"的**，我们每 8ms 提交一次

用户贴回来的日志里刷满了：

```
WARN 渲染帧失败 err=DRM access error: Page flip commit failed
     on device `Some("/dev/dri/card1")` (Device or resource busy (os error 16))
```

一行行看下来，所有"怪现象"都是同一个原因：

| 现象 | 解释 |
|---|---|
| Dock 盖在鼠标上 | 屏幕停在某一帧旧画面（新帧提交被拒） |
| gtk4-demo 不显示 | 它的首帧提交被拒，之后再没成功过 |
| 点击"没反应" | 点击其实到了（日志有 `指针按键`），但界面不重画 |
| 只有 `Super+2` 看着有反应 | 那一次刚好赶上一次成功提交（日志里 `切换工作区 from=0 to=1`） |
| `Super+3/4/5` 没反应 | 事件都到了（`切换工作区 from=1 to=2`、`to=3`），只是没画出新帧 |

根因：**KMS 同时只允许一个 in-flight 页翻转**。我们的 8ms 定时器每 tick 都渲染 + 提交，
第二个提交就 EBUSY。之前"帧循环在跑 frames=60"是因为**计数在提交失败前就加了**，
所以数字好看但屏幕没更新——这条日志本身就有误导性。

修法：
1. `DrmRuntime.pending_flip`：提交成功置位，**vblank 事件回来才清**；
   置位期间 `render()` 直接返回（定时器继续 tick，但什么都不提交）。
2. 帧计数只在**提交成功后**增加。
3. 渲染失败日志限流（同一类错误 2 秒一次）——否则 5000 行日志把真正的问题埋了。

这同时也是"输入没反应"的最终解释：**事件链路一直是好的**（`键盘按键`/`指针按键`
都在日志里），坏的是"画不出来"。

---

## 54. 三个现象的分别定位（不要混在一起猜）

### 54.1 `gtk4-demo` 根本不存在

```
$ command -v gtk4-demo
（没有输出）
$ grep 启动客户端 ~/mojia-drm.log
INFO mojia_comp: 启动客户端 cmd="gtk4-demo"
```

`--command` 只是 spawn 了 `sh -c gtk4-demo`，命令不存在时**我们不会报错**（这是缺陷）。
这台机器上装的是 `gnome-text-editor` / `gnome-calculator` / `gnome-clocks`。
下一版：spawn 后检查退出码并打日志。

### 54.2 键盘事件这次一条都没有

上一轮（12:54）有 `键盘按键 KeyCode(133)`（Super）与 `KeyCode(11/12/13/14)`（2/3/4/5），
工作区切换也真的发生了（`切换工作区 from=0 to=1 / to=2 / to=3`）——
也就是说**快捷键链路是通的**，只是"没画出新帧"让人以为没反应。
但最新一轮（13:24）`键盘按键` **一条都没有**：键盘设备这次没被 libinput 打开/上报。
这条要单独查（见 §54.4 的诊断）。

### 54.3 指针：点击位置全在 y≈0，而 Dock 在 y=2104

```
命中测试 location=(3106.6,   0.0)
命中测试 location=(2928.2,  17.6)
命中测试 location=(3793.8,   0.0)
命中测试 location=(   0.0,   1.4)
命中测试 location=( 701.2, 301.6)
命中测试 location=(1205.7, 643.3)
```

Dock 的逻辑矩形是 `(1848, 2104, 143, 48)`，而点击记录的 y 全部集中在 0–643。
两种可能：**（a）指针 y 被翻转/缩放**，或**（b）用户点的其实是顶栏**（顶栏 3840×34 在 y=0）。
无论哪种，"点 Dock 没反应"都可疑地一致——所以先做一件事：**把指针轨迹打出来**。

`MOJIA_POINTER_TRACE=1` 时每 15 个移动事件打一条：

```
指针轨迹 delta_x=… delta_y=… logical=(x, y) screen_if_flipped=(x, H-y)
```

用户只要做三件事就能定性：把指针移到**右下角**停一下、移到**左上角**停一下、再点一次 Dock。
右下的 `logical` 如果接近 (3840, 2160) → 坐标没翻；如果是 (3840, 0) → y 翻了。

### 54.4 下一步的诊断命令

```sh
MOJIA_POINTER_TRACE=1 scripts/drm-session.sh --command gnome-text-editor
```

---

## 55. 用日志把"点击不到 Dock"拆开：坐标是对的，问题在方向

最新一轮日志（`MOJIA_POINTER_TRACE` 那次）给出决定性数据：

```
命中测试 location=(1912.9, 2121.8)   ← Dock 矩形是 (1848, 2104, 143, 48)
命中测试 location=(1917.9, 2120.0)
命中测试 location=(1906.6, 2114.2)
命中测试 location=(1909.9, 2109.0)
命中测试 location=(1926.1, 2105.4)
命中测试 location=(1939.8,    0.0)   ← 另一个表面（面板）
```

**指针坐标没问题**：五次点击的 y 全部落在 Dock 的 48px 高度内，`pointer_focus`
也确实换成了 Dock 的表面。而最后一次 y=0.0 命中的是**另一个** surface——说明
"屏幕最上面"在我们的逻辑坐标里是 y=0。

结论：**逻辑坐标 → 屏幕的映射是竖着翻的**（面板在 y=0，看起来在底部；Dock 在 y=2104，
看起来在顶部）。用户点"看到的 Dock"（屏幕顶部）时，逻辑坐标是 y≈2105 —— 两边都对，
只是**画出来的东西翻了一遍**。这也解释了"光标看起来被压在别的层下面"。

### 55.1 这一版做了什么

1. `MOJIA_DRM_TRANSFORM=flipped|normal` 可切换输出变换，默认 **normal**；
   启动时 `info!(?transform, "输出变换")`。一次运行就能确定哪个方向是对的
   （上一轮之所以"看着正常"，很可能是因为当时还没有 frame callback，屏幕是旧帧）。
2. 每 60 帧的 info 增加 `cursor_elements=N`：**N=0 就说明光标根本没画出来**，
   而不是"画在下面"。
3. `--command` 现在会等子进程退出并打日志：

   ```
   WARN 客户端已退出（非 0）——命令是否存在？ cmd="gtk4-demo"
   ```

   （`gtk4-demo` 在这台机器上不存在，以前完全静默。）

---

## 56. 定案：DRM 必须 `Flipped180`（这次的判断终于有依据）

上机对照实验（其它条件都一样，只切换 `MOJIA_DRM_TRANSFORM`）：

| 变换 | 画面 | 指针 | Dock 点击 |
|---|---|---|---|
| `normal` | **上下颠倒**（面板在下、Dock 在上） | 逻辑坐标正确（点 Dock 时 y≈2105 落在它的矩形里） | ✅ 能点（因为用户点的是"看到的 Dock"） |
| `flipped` | 正常 | 与画面对齐 | 待确认（上一轮观察时帧还没修好，不可信） |

结论：**`Flipped180` 是对的**。

原因一句话：GL 帧缓冲原点在左下，KMS 扫描是自顶向下；`OutputDamageTracker` 会按
output 的 transform 把场景翻过来画，`Flipped180` 正好抵消这件事。
`Normal` 时"画出来的东西翻、指针坐标不翻"，于是用户看到的位置和逻辑坐标是反的
——这正是"点 Dock 没反应、光标像在别的层"的真正来源。

默认改为 `Flipped180`；`MOJIA_DRM_TRANSFORM=normal` 可以复现那个颠倒的画面。

### 56.1 教训（写下来免得再犯）

上一轮我把 `Flipped180` 当成"修复上下颠倒"改回去/改过来，但**当时帧根本没在刷新**
（没有 frame callback、满屏 EBUSY），我是在一张过期画面上下的判断。
从此以后：**先让帧稳定刷新，再调视觉参数**；否则任何"看起来对/不对"都不可信。

---

## 57. 不再让用户描述屏幕：帧快照 + 两层会话修复

这一轮做了一件早该做的事：**自己看帧**。

### 57.1 帧快照（`MOJIA_SNAPSHOT`）

`backend::snapshot_frame` 把整屏（含光标、夜灯）画进离屏纹理并写成 **PPM**（零依赖，
`python3 -c`/ImageMagick 都能转 PNG）。两个后端共用同一份代码，所以快到"改完就能验"。

- `MOJIA_SNAPSHOT=<目录>`：开启
- `MOJIA_SNAPSHOT_FRAMES=90,150,...`：抓固定帧号（默认）
- `MOJIA_SNAPSHOT_EVERY=250`：**环形缓冲** `snap-0..3.ppm`，每 250 帧覆盖一格
  —— 这样"任何时刻退出，盘上都是最近几秒"，不用掐着点抓
- `MOJIA_POINTER_AT=x,y`：把光标钉到某个逻辑坐标（每秒一次、共 8 秒）。
  这台机器没有 xdotool，而合成器的指针位置只有输入事件能改。

**踩到的坑**：第一版用 `OutputDamageTracker` 渲染离屏帧，结果整张图只有 clear 色
——tracker 会问每个元素"上次提交以来有什么脏区"，光标那种内存缓冲在**新建的**
tracker 眼里答"没有脏区"，于是什么都不画。改成直接 `frame.clear` + 逐元素
`element.draw(..., damage=整块矩形, ...)`，并在 `finish()` 后 `wait()`，
快照就对了。

后来这里加了一个更有用的模式（§59）：同一次运行**两种路径各写一张**
（`snap-N.ppm` 手写 / `snap-N-dmg.ppm` 走 tracker），两张逐字节对比。

**验证结果**（nested 后端，无头）：面板在顶部、计算器窗口居中、Dock 在底部，
**光标压在 Dock 图标之上**（z 序正确）。截图见 `/tmp/snap3/zoom.png`。

### 57.2 "点 Dock 有反应但没有窗口"——没有会话总线

VT 上只登录 shell 时没有 `DBUS_SESSION_BUS_ADDRESS`，GTK 程序一启动就
`Cannot autolaunch D-Bus without X11 $DISPLAY` 然后退出。真 GNOME 会话里这条是
session 提供的。`scripts/drm-session.sh` 现在：

- 没有总线就 `exec dbus-run-session -- "$0" "$@"` 自己起一个；
- 补 `XDG_RUNTIME_DIR`；
- 启动时打印总线地址（没有就明说"程序会启动失败"）。

### 57.3 Shell 的日志也要进同一个文件

以前只有合成器写 `MOJIA_LOG_FILE`，`mojia-shell` 写 stderr —— 而 VT 上的 stderr
被 fbcon 搅乱，等于没有。于是"点 Dock 没窗口"这种**完全发生在 Shell 侧**的失败
一个字都看不到。现在 Shell 也追加写同一个文件，并且：
- `MOJIA_DEBUG` 里没提 `mojia_shell` 时自动补 `mojia_shell=info`；
- `desktop_entry::launch` 会等子进程退出，非 0 就
  `WARN 应用启动后立刻退出（有会话总线吗？）`。

`--command` 同理（`WARN 客户端已退出（非 0）——命令是否存在？`）。

---

## 58. 从真帧和真日志里挖出来的四件事

用 §57 的快照 + 日志把上一轮 DRM 会话(3840x2160, 60s)彻底过了一遍。

### 58.1 光标其实画对了

按快照里光标的位置和日志里 `Dock 唤出判定 pos=...` 逐帧对照：

```
14:28:20.233  日志 pos=(3128, 929)      快照里光标在 (3130, 930)   ✅ 一致
frame-300     日志 pos=(2341,1694)      快照里光标在 (2343,1692)   ✅ 一致
```

所以"光标位置"和"渲染"是同步的，**问题不在坐标**。

### 58.2 真凶之一：底部 2px 会"吞掉"指针更新（两个后端都有）

`reveal_dock_if_needed()` 的返回值语义是"这次移动算我处理了"，调用处写成了：

```rust
if self.reveal_dock_if_needed(pos) { return; }   // ← 再也不更新指针了
```

指针一进入屏幕底部 `DOCK_REVEAL_HEIGHT = 2` 像素，`pointer.motion()` 就被跳过：
光标卡住不动、点击用的是**旧坐标**（想点 Dock 变成点桌面）、而且不 `mark_dirty`
所以整屏也不再重绘。用户看到的就是"光标还停在下面就上不去、点 Dock 没反应"。
改成只做副作用（唤出/收起 Dock），指针该更新就更新。

### 58.3 真凶之二：主循环整整卡了 32 秒

```
14:28:21.376  ... Dock 唤出判定 ...
14:28:53.324  ... Dock 唤出判定 ...      ← 中间 31.95 秒一条日志都没有
```

而且日志里**没有** `会话被挂起（VT 切走）`，所以不是 VT 切换，是事件循环真的被阻塞了。
这一段正好是"快捷键要等好几秒才有反应"。

为此加了三个证据源：
- `mojia-idle-tick` 线程现在兼当看门狗：主循环 2 秒没进展就
  `WARN 主循环卡住了 stalled_ms=...`（**从另一个线程写**，卡住时也能落盘）；
- DRM 每帧记 `render_ms / swap_ms / flip_ms`，超过 100ms 报 `这一帧很慢`；
- 60 帧的 info 现在带 `pointer=(x,y)` 和 `renders=N`。

### 58.4 顺手修的：快照抓两次

`frames` 只在页翻转成功后 +1，同一帧号会被抓两次（日志里 `frame-90` 出现两遍）。
改用独立的 `renders` 计数。

### 58.5 窗口"在 space 里但看不见"要有据可查

`scene` 现在对每个窗口打：

```
DEBUG mojia_comp::scene: 渲染窗口 location=... w=360 h=504 elements=1
```

`elements=0` 就是客户端没提交可用 buffer（或被 dmabuf 导入挡掉），
`w=1 h=1` 就是根本没被 configure —— 一眼分清，不用再猜。

---

## 59. 真正的根因：`scene_elements` 的叠放顺序是反的

用户说"光标还是在 Dock 下方"，我前几轮把方向全查错了（坐标、变换、z 序、会话总线），
因为**我只用自己手写顺序渲染的快照去看，而那正是唯一正确的那条路径**。

### 59.1 一步到位的对比实验

同一帧、同一份元素列表，两条绘制路径各出一张图：

| 路径 | 结果 |
|---|---|
| `snap-N.ppm`（手写：按列表顺序） | 光标可见、Dock 在窗口之上 ✅ |
| `snap-N-dmg.ppm`（`OutputDamageTracker`，**真实屏幕**） | **光标整个消失**、窗口把 Dock 盖住 ❌ |

### 59.2 原因

`OutputDamageTracker::render_output` 的契约是"**前到后**（front-to-back）"：
它 `for element in render_elements.iter().rev()` 从列表末尾往前画，并在遍历过程中
累积不透明区域判断"后面的元素是不是被前面挡光了"。

而 `scene_elements` 一直是按**后到前**压的（背景 → 窗口 → Shell 组件 → 顶层层 →
IME → 光标 → 夜灯）——语义正好相反。于是屏幕上：

- 光标最先画、窗口后画 → **光标被窗口/ Dock 盖住**（"光标在下面"）
- 窗口后画 → **窗口压住 Dock**（看起来像"Dock 点不到"）
- 元素一旦被判定完全被遮挡，tracker 直接跳过 → 光标干脆整个不画

**为什么这么难发现**：背景、窗口、面板之间大多不重叠，顺序错了画面看起来"基本正常"；
只有光标压在 Dock/面板上才暴露，于是很容易被误诊成"指针坐标不对""z 序没配好"。

### 59.3 修法

`scene_elements` 返回前统一 `reverse()`，明确文档化成"返回前到后"；
手写快照反着遍历（`elements.iter().rev()`）。两个后端、截图（`capture_region`）
全都走同一个列表，一次修好。

验证：两条路径渲染结果**逐字节相同**，且光标压在 Dock 之上。

### 59.4 自动化兜底：`scripts/render-order-check.sh`

```sh
scripts/render-order-check.sh
# 渲染顺序自检通过：4 帧，两条绘制路径逐字节一致
```

脚本跑一次嵌套会话（`xvfb-run`，不需要真显卡），把光标钉在 Dock 上，
抓 N 帧、`cmp` 两版快照。顺序一旦再被改错，它会直接失败
（已验证：把 `reverse()` 去掉 → "没有抓到任何可比的快照" / 不一致）。

---

## 60. "只有一个点"和"点了很慢"：三处各自独立的毛病

### 60.1 calculator 不显示，屏幕上一个点

日志里：

```
DEBUG wm: 注册窗口 id=1 workspace=0 rect=1x1+1470+760
DEBUG wm: publish_state windows=1 detail=[(1, "org.gnome.Calculator", "Calculator")]
DEBUG scene: 渲染窗口 location=(1470,760) w=1 h=1 elements=0     ← 就这一条，之后再没有
```

xdg-shell 的规矩：浮动窗口的尺寸由客户端定，但它要**先收到我们的初始 configure**
才画。以前初始 configure 是在 `handle_commit` 里"补发"，而那个函数靠
`space.elements()` 找窗口 —— 窗口若正好被工作区可见性逻辑 unmap 掉，就找不到，
configure 永远发不出去，客户端一直等，屏幕上就只有 1x1 的"点"。

修法两处：

1. `register_window` 里**立刻**发初始 configure（`send_configure()` 无尺寸），
   不等客户端 commit；
2. `handle_commit` 兜底时改成从 `windows` 列表按 surface 找，不再依赖 space；
3. 顺带：初始 rect 不再用 `window.geometry()`（那时是 1x1），退回估算尺寸
   900×640，首次 commit 后由 `set_client_size` 改成客户端真实尺寸。

### 60.2 GLib 定时器全都没在跑（`SourceId` 被 drop）

```rust
glib::timeout_add_local(Duration::from_secs(2), move || { ...; ControlFlow::Continue });
```

这行**什么都不会发生**：`timeout_add_local` 返回 `SourceId`，而 `SourceId` 的 Drop
会移除这个 source。返回值被丢掉 = 定时器立刻被取消。

Shell 里只有时钟（`panel.rs`）保存了 `SourceId`，其余全都中招：
`vitals`（CPU/内存/温度）、夜灯、锁屏计时、空闲抑制、通知超时。
表现就是"右上角的数字永远不动"。

修法：新增 `crates/mojia-shell/src/timers.rs`，把 `SourceId` 存进 static
（`forever` / `once`），所有调用点改用它。

### 60.3 僵尸 Shell 占着 application id

`org.mojia.Shell` 是 GTK 单实例。合成器退出后，以前 Shell 只打一行
`与合成器的连接结束` 就继续活着（窗口已经无效）。下次启动 comp 时，
新 Shell 会 **activate 到旧进程**然后自己退出 —— 桌面上没有可用的面板/Dock，
点图标自然"没反应/很慢"。

修法：控制面一断就 `app.quit()`。另外 Shell 连接控制面加了 5 秒重试（以前一次
`ECONNREFUSED` 就退出，取决于它和 `ControlServer::bind` 谁先跑到）。

### 60.4 新增的两个"慢"证据源

- Shell 主线程看门狗：`timeout(100ms)` 打心跳，另一个线程盯着，
  超过 600ms 没动就 `WARN Shell 主线程卡住了 stalled_ms=…`（GTK 主线程被同步调用
  按住时定时器不触发，所以判据有效；前 3 秒搭界面阶段不计）。
- 合成器窗口自检：每 10 秒报一次"还没出现在屏幕上"的窗口，附带
  `mapped / minimized / client=尺寸 / rect / configured`，
  一眼区分"没 configure / 没 buffer / 被 unmap"。
- 托盘里所有同步 D-Bus 调用统一走 `call_timed`：超时压到 500ms（以前 1000~2000ms），
  超过 120ms 就 `WARN 托盘 D-Bus 调用很慢`。

### 60.5 教训

`pkill -f "target/debug/mojia-shell"` 会匹配到**自己那条 bash 命令行**，
把自己杀掉（退出码 143、日志文件都没生成）。以后一律 `pkill -x mojia-shell`。
这个坑让我误判了两轮"心跳不触发"。

---

## 61. 两条命令跑一次 DRM 会话

VT 上打字麻烦，所以把流程固化成脚本（控制台只输出 ASCII）。

### 61.1 `scripts/go-drm.sh [--command 程序]`

1. 清掉残留的 `mojia-shell`（它占着 `org.mojia.Shell`，不清的话新 Shell 会
   activate 到旧进程然后自己退出，桌面上就没有面板/Dock）；
2. 准备快照目录（默认 `/tmp/mojia-shots`，`MOJIA_SNAPSHOT_EVERY=250` ≈ 4 秒一张，
   环形覆盖 `snap-0..3`）；
3. 把 `mojia_comp` 和 `mojia_shell` 的 debug 都写进 `~/mojia-drm.log`；
4. 交给 `drm-session.sh`（会话总线 / XDG_RUNTIME_DIR / 看门狗 / `--drm --shell`）。

### 61.2 `scripts/drm-report.sh`

退出后跑它，输出：会话参数、帧循环最后一条（`frames/renders/pointer`）、
按项目统计的问题计数（`window_never_drawn` / `shell_stall` / `slow_frame` /
`tray_dbus_slow` / `client_exited` …）、去重后的 WARN 列表、
`窗口还没出现在屏幕上` 的最后几条（带 `mapped/configured/client` 字段）、
残留进程数、快照清单，并把 PPM 转 PNG。

最后还会做**渲染顺序自检**：`snap-N.ppm` 与 `snap-N-dmg.ppm` 逐字节比对
（见 §59.4），不一致直接打 `render order: MISMATCH`。

日志里的中文会被剥掉只留 ASCII —— VT 控制台字体没有中文字形，中文全是 `?`。

---

## 62. lag 的两个真原因（都在 DRM 帧循环里）

用户的报告是"界面 lag 严重、光标有些地方移不过去、有时乱飘"。报告脚本给出的第一个
硬数字是 **31.5 fps（31.7 ms/帧）**，而且 idle 时也在跑 —— 那就不是"画得慢"，
而是"根本不该画的时候也在画"。

### 62.1 `needs_redraw` 从来没人消费

```rust
if !state.needs_redraw { return again; }   // 有脏就往下走
runtime.render(state);                      // ← 但没人把 needs_redraw 置回 false
```

winit 后端在 Redraw 里会 `state.needs_redraw = false`，DRM 这边忘了。于是标记
永远为真：**每 8ms 都发起一次整屏渲染**（4K 单帧 ~30ms），空闲时 CPU/GPU 也满载，
鼠标一动就掉帧。

现在定时器在渲染**前**消费标记，并且先看 `pending_flip`
（上一帧还没翻回来就不抢着画，脏标记留着下一 tick 用）。
另外 `render()` 末尾不再清标记 —— 渲染过程中（`send_frame` 之后）客户端可能又提交了
新内容，在那里清掉就把那帧丢了。

### 62.2 动画永远不结束（DRM 漏了 `tick_animations`）

`register_window` 会给新窗口挂一个 170ms 的放大动画。winit 后端在每帧 Redraw 里
`state.tick_animations(now)` 推进它，**DRM 的 render 里没有这一行**。结果动画永远
停在"92% 缩放"的中间态：每帧都算"还在动"，窗口一直走 transform 分支渲染。

（这也解释了上一轮那个 `window_never_drawn` 的误报：走 transform 分支时不打
"渲染窗口"日志，看起来像从没画过。）

### 62.3 damage 跟踪：`age` 不再是 0

`render_output(..., age, ...)` 的 `age` 是"这块 buffer 上一次被写是几帧前"。
一直传 0 就是"内容未知，整屏重画"。现在：

- `age = MOJIA_DAMAGE_AGE`（默认 2；gbm_surface 默认双缓冲，2 是最保守的正确值）；
- 每 60 帧强制一次 `age = 0` 全画，任何累积误差都不会变成永久残影；
- 鼠标移动时 tracker 只标脏"光标旧位置 + 新位置"两小块，帧时间从 30ms 降到几毫秒。

### 62.4 指针问题的诊断（还没定性，先给证据）

新增每秒一条：

```
DEBUG mojia_comp::input: 指针统计（每秒） relative=… absolute=… clamped=… max_delta=… at=(x,y)
```

读法：
- `clamped > 0` → 光标撞到输出边界（"某些地方移不过去"）
- `absolute > 0` 同时 `relative > 0` → 两个设备用不同方式报坐标，互相拽（"乱飘"）
- `max_delta` 很大（>200）→ 有一次巨大跳变

同时 `InputEvent::DeviceAdded` 会打 `输入设备已接入 name=… pointer=… touch=…`，
先看清这台机器上到底有几个指针设备。

`scripts/drm-report.sh` 现在直接给 `frame rate` 和 `pointer stats` 两段。

---

## 63. 光标画不出来的两个原因（都不是"坐标")

用户在 DRM 上看到"光标到处都是一团糟"。我自己去翻 `/tmp/mojia-shots` 的快照
（同一台机器，直接能读），在指针记到的位置放大 —— **什么都没有**。而日志说
`cursor_elements=1`：元素在，但画不出来。

### 63.1 纹理上传时 EGL context 还没指向这块 surface

DRM 的 `render()` 顺序原来是：

```
1. pointer_element.render_elements(...)   ← 第一次调用要上传纹理
2. scene_elements(...)
3. make_current_with_surface(egl_surface)  ← 到这里 context 才切过来
4. bind + render_output
```

`MemoryRenderBuffer` 的纹理上传需要 current context；在第 1 步那个 context 不是我们
这块 gbm surface，上传落空，元素就永远是空的（日志里 `cursor_elements=1` 一切正常）。
winit 后端没这个问题（它是先 `bind()` 再建元素），所以嵌套里一直看得见光标。

修法：把 `make_current_with_surface` 提到所有元素创建之前。

### 63.2 内置回退箭头是个 64×64 的大画布

`/usr/share/icons/default` 只有一个 `index.theme`（写 `Inherits=DMZ-White`），
**没有 cursors 目录**。以前只试 `$XCURSOR_THEME`（默认 "default"），必然失败 →
退回内置箭头资源：那是 64×64 的 RGBA，箭头只占左上 32×32，剩下全透明。
画出来的形状/尺寸都不对（截图里是"◁▷"这种怪东西）。

修法两处：
- 候选主题列表：`$XCURSOR_THEME` → `Adwaita` → `DMZ-White` → `hicolor`，谁先成功用谁
  （本机现在是 `光标主题已加载 theme=Adwaita`，箭头形状正常）；
- 内置回退只上传有内容的 32×32 块。

### 63.3 已经查清但**不是** bug 的两件事

- 会话后期屏幕全黑：日志里 `切换工作区 from=0 to=3` —— 用户自己按了 Super+3，
  工作区 3 是空的。窗口在 `mapped=false`，这是设计行为。
- `window_never_drawn` 报警：`space` 里有窗口、画出来了，但 `rendered` 计数是 0。
  那个插入计数被我某次改动弄丢了（只剩 `contains` 没有 `insert`），已补回。
  它只影响自检的可信度，不影响画面。

---

## 64. "点工作区要等 3-5 秒" 和 "光标像撞墙"

### 64.1 工作区按钮每次快照都被销毁重建

`rebuild_workspaces()` 原来每次 `Panel::update()` 都把 4 个按钮全删了重造。
而 `update()` 每次快照都会调（实测 0.67 次/秒）。GTK 的 `clicked` 需要 press 和
release 落在**同一个按钮实例**上 —— 用户按下之后只要来一次快照，按钮就被销毁，
这次点击直接丢掉。表现就是"点工作区图标没反应，得点好几次/等好几秒"。

改成**增量更新**：`workspace_count` 不变就只 `add_css_class/remove_css_class`，
按钮实例永远不销毁。

验证手段也补上了：`MOJIA_CLICK_AT=x,y` 会在启动后第 2、4 秒注入两次真实的
press/release 序列（这台机器没有 xdotool）。本地实测：

```
注入点击：按下 location=(40, 20)
DEBUG mojia_shell::panel: 点击工作区指示 index=1
DEBUG mojia_comp::wm: 切换工作区 from=0 to=1     ← 间隔 3ms
```

### 64.2 "一堵墙"：先分清是边界还是别的设备在推

`指针统计（每秒）` 现在带上 `edge=(x_max, y_max, w, h)`，能看出到底撞在哪条边；
另外按设备分开统计位移：

```
指针分设备统计（每秒） devices=["YICHIP Wireless Device Mouse: n=120 dx=+340 dy=-12",
                                 "Kensington Eagle Trackball Mouse: n=8 dx=-95 dy=0"]
```

这台机器上有 **6 个带 pointer 能力的设备**（两个无线鼠标 + 一个轨迹球 + 键盘的
鼠标接口 + 两个 Consumer Control）。如果 `dx` 出现反方向的一整段，那就是它在把
光标往回拽。

### 64.3 顺手：日志噪声降级

`Dock 唤出判定` 每个指针事件都打一条 debug，实测 **283 条/秒**（60 秒的日志 5MB）。
降到 `trace`。这类热路径日志本来就该是 trace。

---

## 65. 60fps 达标；"撞墙"其实是光标被裁成一条线

用户这次的数据：

```
interval_ms=16  render_us=582  swap_us=298  flip_us=271  vblank_ms=16  vblanks=60
```

**稳定 60fps，4K 全屏重绘 0.58ms**。之前 30fps 的根源（vblank 后还等 8ms 定时器、
`needs_redraw` 没人消费、动画不 tick）全部消掉了。工作区点击也快了（增量更新生效）。

### 65.1 "一堵墙" = 屏幕右边缘，但光标被裁成 1 列像素

```
clamped=436  at=(3839, 1117)  edge=(3839, 2159, 3840, 2160)
```

逻辑上就是推到屏幕最右（3840 宽的最后 1 列）。而快照里数光标像素：

```
snap-0  right cluster bbox x 3839 3839 y 1141 1157 n 17    ← 只有一列像素！
```

因为夹取边界用的是 `geo.w - 1`，光标箭头 24px 宽，**几乎整只都在屏幕外**，
屏幕上只剩一条 1px 的竖线。用户看到的自然是"撞到墙、光标没了、像被往左拽"，
而且不同高度撞墙时那条线的位置看起来"不一样"。

修法：夹取时按光标自己的尺寸留余量（`PointerElement::physical_size()`，
由 `load_cursor` 把位图尺寸一起带上来），现在整只箭头都在屏幕内：

```
光标 bbox x 1256 1267（屏幕宽 1280）  ← 完整可见
```

`MOJIA_POINTER_AT` 的调试注入也走同一套夹取规则，否则"调试画面"和"真机"不一致。

### 65.2 顺手：组件不算"找不到 id 的窗口"

`space` 里有 2 个元素（面板、Dock）在 `wm.windows` 里找不到，因为它们是 Shell 组件。
自检排除它们，不再天天报 `space 里有窗口在 wm 里找不到 id unknown=2`。

---

## 66. 把指针移动"只由鼠标决定"（照 anvil 的结构重排）

用户的原话最准：**"光标移动应该只受鼠标影响，不应该受别的东西影响。"**

以前的 `on_pointer_motion_*` 是这样写的：

```
1. update_header_hover(pos)        // 副作用
2. reveal_dock_if_needed(pos)      // 副作用
3. if overview_drag { ...; return }   ← 这里就 return 了
4. pointer.motion(...)             // 位置更新排最后
```

于是"位置更不更新"取决于**指针当时在哪个区域、命中了哪个分支** —— 这就是
"光标在左上角/某些地方卡住不动"这种看起来毫无规律的 bug。

现在按 anvil（smithay 参考合成器）的结构重排，顺序固定：

```
1. 算位置（夹取）→ pointer.relative_motion → pointer.motion → pointer.frame
   **这一段绝不允许 return**
2. mark_dirty
3. 副作用：标题栏悬停 / Dock 唤出 / 概览拖动（只影响界面）
```

绝对位移那条路径同样重排（它原来也是副作用在前）。

另外：
- 夹取现在按光标自身尺寸留余量（推到边也整只可见）。
- `指针位置被改写` 的阈值从 1px 放宽到 2px（1px 是取整误差，误报过一次）。
- `指针统计` 增加 `stalled`：**收到位移但位置没变**的次数。这就是"卡住"的直接指标，
  下次再出现，看这个数字和 `clamped` 的关系就能定性。

## 67. 日志本身也是卡顿源，以及 Shell 日志终于不打架了

- `MOJIA_DEBUG` 默认改成 **info**（原来是 debug）。实测 debug 级别的指针日志
  **283 条/秒**、一分钟 5MB —— 格式化 + 写盘本身就是主循环上的负担。
  要调问题时再显式 `MOJIA_DEBUG=mojia_comp=debug,warn`。
- Shell 的日志**单独一个文件**（`mojia-shell.log`）：之前两个进程往同一个文件
  各持一个 fd 追加，tracing 的写入会**交织**，行被打断，grep 什么都抓不到
  （所以我一度以为"Shell 一条日志都没有"）。`drm-report.sh` 现在两个文件都读，
  并新增 `click -> switch latency` 一段：点击工作区到真正切换用了多少毫秒。

  本地实测：`0 ms (click -> switch)`。
- 合成器启动 Shell 前先 `pkill -x mojia-shell`：`org.mojia.Shell` 是 GTK 单实例，
  残留的旧 Shell 会让新实例 activate 到它然后自己退出 —— 屏幕上留下的是**连着
  已死控制面的旧面板**，点哪都没反应，而新 Shell 侧一条日志都没有。
- DRM 后端不支持截图 → Shell 的缩略图抓失败一次就停用，不再每次悬停都尝试。

---

## 68. 让"工作区切换慢"变成可测量的两个数字

用户说"工作区切换依然很慢，点 Dock 图标还行"。上一轮 report 里这一段是空的：

```
=== click -> switch latency ===
no click recorded (Shell may not have received it)
```

原因很蠢：我把 `点击工作区指示` 写成了 **debug** 级，而默认日志级别改成了 info
（§67），于是它根本不出现 —— 不是没点，是看不见。

修：
- `点击工作区指示`（Shell）和 `切换工作区`（合成器）都提到 **info** —— 都是低频
  事件（用户一天点几次），info 完全合适；
- 合成器在 `switch_workspace` 里计时，超过 20ms 报
  `切换工作区很慢（合成器侧）`；
- Shell 在 `Panel::update` 里给重建控件计时，超过 50ms 报
  `面板重建很慢（Shell 侧）`；
- 启动时打印 `快照设置 dir=… every=… frames=…`（"为什么没有快照"一眼可查）。

这样下一次 report 会直接给三样东西：`click -> switch` 的毫秒数，以及两侧谁慢。
本地实测仍是 `0 ms (click -> switch)`，所以"慢"要么发生在 Shell 点击之前
（主线程卡住，看 `Shell 主线程卡住了`），要么在切换之后的画面刷新上。

---

## 69. DRM 桌面这一轮收尾：从"能不能用"到"用着正常"

用户的最终反馈是"感觉 OK"。这一轮的最终数字：

```
click -> switch latency: 0 ms
interval_ms 26~43（vblank 26~43），render_us 0.3~1.6ms，swap/flip 各 0.3ms
点击工作区指示 index=1 / index=2 都记录到了，切换 0ms
problems: 空（没有窗口未绘制、没有 Shell 卡住、没有慢帧）
```

### 69.1 这一轮一共修掉的东西（按发现顺序）

| # | 症状 | 真因 |
|---|---|---|
| 1 | 整屏上下颠倒 | 输出变换要 `Flipped180`（GL 原点在左下，KMS 自顶向下） |
| 2 | 光标像在别的层下面 | `scene_elements` 返回"后到前"，而 `OutputDamageTracker` 要"前到后" |
| 3 | 点 Dock 没反应 | 底部 2px 的唤出判定 `return` 掉了指针更新 |
| 4 | 点 Dock 出不了窗口 | VT 上没有会话总线（GTK 起来就自杀） |
| 5 | 屏幕上一个点 | 初始 configure 靠 `space` 找窗口，窗口被 unmap 时永远发不出去 |
| 6 | 右上角数字不动 | GLib 定时器的 `SourceId` 被 drop → 定时器立刻被移除 |
| 7 | 面板行为异常 | 残留 Shell 占着 `org.mojia.Shell`，新实例 activate 到它就退出 |
| 8 | 光标完全不显示 | 纹理上传发生在 `make_current_with_surface` 之前 |
| 9 | 光标形状怪 | `/usr/share/icons/default` 没有 cursors 目录，一直用 64×64 的内置回退 |
| 10 | 30fps | vblank 后还等 8ms 定时器才开工，每帧错过后一个刷新周期 |
| 11 | idle 也在满载 | `needs_redraw` 从来没人置回 false；DRM 还漏了 `tick_animations` |
| 12 | 光标推不到边/被裁成一条线 | 夹取用的是 `宽-1`，24px 宽的箭头几乎整只在屏幕外 |
| 13 | 某些区域光标卡住 | 副作用写在位置更新之前，中间还有 `return` |
| 14 | 点工作区要等好几秒 | 按钮每次快照都被销毁重建，press/release 落不到同一个实例上 |
| 15 | 日志里看不到 Shell | 两个进程往同一个文件各持 fd 追加，行被交织打断 |

### 69.2 留下的"可验证手段"（比修 bug 本身更重要）

- `MOJIA_SNAPSHOT` + `MOJIA_SNAPSHOT_EVERY`：环形快照，自己看帧，不让用户描述屏幕；
- `MOJIA_POINTER_AT` / `MOJIA_CLICK_AT`：没有 xdotool 也能把光标钉住、注入真实点击序列；
- `scripts/render-order-check.sh`：两条绘制路径逐字节比对（顺序反了立刻失败）；
- `scripts/drm-report.sh`：会话参数 / 帧率 / 帧耗时（含 vblank 间隔）/ 指针统计
  （clamped、stalled、按设备）/ click→switch 延迟 / 两份日志的关键行；
- `Shell 主线程卡住了` / `主循环卡住了` / `这一帧很慢` / `指针位置被改写`：
  四个看门狗覆盖了"卡、慢、被改写"三类问题。

经验写在 §56.1 和 §62：**先让帧稳定刷新，再调视觉参数**；**先量数字，再改代码**。
这一轮前 6 个 bug 里有 4 个是因为"看的是过期帧/没有数字"而误判的。

### 69.3 还没做的（按价值排）

1. **damage 跟踪**（现在每帧全屏重绘，4K idle 时也 1~2ms）：需要自己管理 swapchain
   才能拿到正确的 buffer age；
2. **截图**（`wlr-screencopy` 在 DRM 后端还是 `failed`）：Shell 的缩略图、概览预览都依赖它；
3. **多输出 / 热插拔**；
4. **夜灯换真 gamma LUT**（`drmModeCrtcSetGamma`，现在有 master 了）→ 解锁 `color` 面板；
5. **libinput 设备级配置**（加速度、滚轮速度）→ 解锁 `mouse` 面板。

---

## 70. 夜灯换真 gamma LUT + 鼠标面板落地（21/25 → 23/25）

用户点了两件事：夜灯真 gamma、libinput 设备级配置。两块都做完了。

### 70.1 夜灯：真 gamma LUT

以前是"在场景最上层叠一层半透明暖色"——这是**近似**，代价写在
`mojia_wm::night_light` 的注释里：会抬亮黑位（黑不够黑），色温越低越明显。

现在有了 DRM master，可以改 CRTC 的 gamma 查找表：

- `mojia_wm::night_light::gamma_ramp(temperature, size)`：纯计算，色温 → 三条
  `u16` 曲线。做法是"把白点往暖色挪、再把最大通道归一化成 1"，
  **只改色相不改亮度**（亮度是「亮度」该管的事）。
- `mojia-comp` 里的 `GammaController`：`drm` crate 要求调用方自己实现 `Device`
  trait（它只给 trait），所以有一个 `GammaCard(DrmDeviceFd)` 的小包装；
  用 `crtc.gamma_length()` 拿到硬件 LUT 长度，`set_gamma()` 写入。
- **去重**：`applied: Option<u32>` 记住上次写入的色温，色温没变就不重复 ioctl。
- **失败要能退回**：写失败（或 CRTC 没有 gamma 通道）就把 `night_light_gamma`
  置回 false，`scene` 立刻恢复"叠加暖色"——用户不会看到"夜灯开了却没反应"。
- **VT 切回来要重写**：内核在会话切换时可能复位 CRTC 状态，`ActivateSession`
  里把 `gamma_dirty` 置真，下一帧重写一次。

`scene.rs` 里那层叠加现在有个前提：`if state.night_light_gamma { return; }` ——
两种实现只能有一个在生效，否则等于做两遍（画面明显偏橙）。

### 70.2 鼠标与触控板：复用 GNOME 的键 + libinput

- 键目录新增 7 个键，全部复用 `org.gnome.desktop.peripherals.{mouse,touchpad}`：
  `speed` / `accel-profile` / `natural-scroll` / `left-handed` / `tap-to-click`，
  触控板另有自己的 `speed` / `natural-scroll`（libinput 本来就是按设备配的）。
- `mojia-shell/src/pointer.rs`：监听这两个 schema，变化就下发
  `Request::SetPointerSettings`（带一份"上次下发的值"做去重，gsettings 一次改动
  会触发多个 signal，没必要连发）。
- `mojia-comp`：`Mojia::note_input_device()` 在**具体后端**里登记
  `libinput::Device`（泛型的 `I::Device` 没有 `Clone`，这是唯一能列出来的类型），
  `apply_pointer_settings()` 把设置喂给每个设备：
  `config_accel_set_profile` / `config_accel_set_speed` /
  `config_scroll_set_natural_scroll_enabled` / `config_left_handed_set` /
  `config_tap_set_enabled`。热插拔的新设备也会立刻跟上。
- **触摸板判定**：libinput 没有单独的 "Touchpad" capability（触摸屏也有 Touch），
  判据用 `config_tap_finger_count() > 0`。

### 70.3 面板：21 → 23 个已实装

- **`color`（色彩）**：夜灯（真 gamma）+ 显示器只读列表（连接状态/型号/分辨率/
  刷新率）。ICC 明确不做（要 colord 和完整色彩管理管线）。
- **`mouse`（鼠标和触控板）**：新增 `widget::double_slider_row`（滑块 + 右侧
  `+0.19` 这种带符号读数），因为速度是 -1..1 的连续值，微调器不好用。
- 夜灯从 `display` 挪到 `color`：同一件事不摆两处。`display` 现在只剩输出的
  只读信息（并明确写清"为什么不能改分辨率"——没有 output-management 写接口）。

测试：`mojia-settings-core` 62 通过（含"每个键必须属于真实 section"、
"ready 面板清单"两个兜底），`mojia-wm` gamma 4 个纯函数测试（中性温度不生成 LUT、
增益归一化、单调性、暖色下 b<g<r）。

---

## 71. DRM 后端截图（`wlr-screencopy`）——从"点了必失败"到真的出图

之前 DRM 后端的 `capture_region` 直接 `Err("DRM 后端暂不支持截图")`：Dock 的悬停
缩略图、概览预览全都在靠它，所以那两个功能在 DRM 会话里等于没有。

### 71.1 一条渲染路径，快照和截图共用

新增 `backend::render_scene_into_texture()`：把整个输出（含光标、夜灯）画进一块
离屏纹理。快照（PPM）和截图（像素）都从它出发，顺序/变换/光标只有一处实现。

再往上：
- `capture_region_frame(region)`：读回某个逻辑区域，**y 从底边量**
  （GL 纹理原点在左下，只按"从上往下"的 y 去取会拿到画面另一头，踩过）；
- `capture_into_dmabuf(dmabuf)`：先渲到纹理再整张贴进客户端 dmabuf
  （多一次全屏 blit，换来"不用把渲染逻辑写两遍"）；
- `snapshot_frame` / `render_snapshot`（PPM）也改成基于同一函数。

DRM 侧只需要 `prepare_capture_context()`（把 EGL context 切到自己的 gbm surface，
上一帧 `finish()` 会切成 surfaceless，§42/§43），然后 `try_borrow_mut` 拿渲染器。
渲染进行中借用会失败 —— 这时回 `failed` 让客户端重试，不阻塞帧循环。

### 71.2 怎么验证（不靠肉眼）

`MOJIA_CAPTURE_DUMP=<目录>` 把截图拿到的像素原样存成 PPM。验证方法是**逐字节比对**：

```
capture_region(310, 200, 360, 504)  ==  full_frame.crop((310, 200, 670, 704))
完全相同
```

即"截图 = 整屏快照的同一块"，区域数学、y 翻转、变换全对。同时 Shell 侧日志
从"抓缩略图失败"变成 `显示缩略图预览 visible=true`。

### 71.3 顺手：悬停预览每秒重抓一次

Dock 会随快照重建子控件，重建出来的按钮又收到一次 enter 事件 —— 于是"鼠标停在
图标上"会**每秒重新截图一次**（日志里 1 秒一条）。加了 `preview_shown` 记住
"正在预览谁"，同一图标不重复抓；`rebuild` 开始时先 `stop_preview()`
（popover 挂在要销毁的 cell 上），否则重建之后鼠标还停在同一图标却再也不出预览。

实测：悬停一次 → `抓图: 1  截图完成: 1  失败: 0`。

---

## 72. DRM 后端：输出可以拔插了（`Option<DrmOutput>` + udev 事件源）

以前 `DrmRuntime` 把"这台机器"和"这个输出"的字段混在一起（`surface`/`source`/
`size`/`damage`/`held`/`pending_flip`…），后果是**显示器一拔就没法恢复**：

- 拔线：合成器继续往一个已经不存在的 CRTC 提交 → `EBUSY` 刷屏，屏幕停在最后一帧
- 插回来：没有任何代码去重新 modeset，只能重启合成器

改动：

1. **`struct DrmOutput`**：把一个输出的全部状态收进去（surface / frame source /
   Output / size / damage tracker / held 帧资源 / pending_flip / 统计）。
   `DrmRuntime.output: Option<DrmOutput>` —— 没有输出就是一个明确的 `None`，
   而不是一堆"半死"字段。
2. **`attach_output()` / `detach_output()` / `refresh_outputs()`**
   - `attach_output`：`create_surface` → 建 `Output` + 挂到 `space` → `FrameSource`
     → damage tracker。首次启动和热插拔**走同一段代码**（否则两条路会悄悄分叉）
   - `detach_output`：`space.unmap_output` + drop 掉整个 `DrmOutput`
   - `refresh_outputs`：和 `read_outputs()`（sysfs，经 `control_fd`）对账 ——
     当前输出的 connector 不在了就摘，没有输出就挑一个已连接的接上
3. **udev 变成事件源**：以前 `UdevBackend` 只在启动时用来找 GPU 路径，
   现在 `insert_source(udev, ...)`，`Added/Changed/Removed` 都触发一次对账。
4. vblank 回调按 **crtc** 找对应输出（`out.surface.crtc() != crtc` 就忽略），
   避免把别人的 in-flight 标记清掉。
5. `FrameSource::new` 的签名从 `&mut Gpu` 改成 `(&mut GlesRenderer, &GbmDevice)` ——
   热插拔的时候没有 `Gpu` 那个临时结构可用。

### 72.1 为什么还不是"两块屏扩展桌面"

窗口管理（`mojia-wm`）还是**单输出模型**：`work_area()` 取第一个输出、窗口的
`rect` 是全局逻辑坐标、工作区没有"属于哪个输出"的概念。真多输出要先设计
"窗口属于哪个输出 + 每个输出一套工作区"，那是另一个话题。

所以现在插上第二个显示器会**镜像**到同一个位置（同一个 `space` 位置叠加显示），
不会出现"窗口掉进看不见的区域"这种更糟的情况。等 WM 支持多输出，这里的
`position` 一行就能改成 `(primary.width, 0)` 排开。

### 72.2 怎么验证

**这部分可以在真机上验**（不像多输出需要两块屏）：拔掉 HDMI 线再插回去，日志里应该看到

```
热插拔：当前没有可用输出（等显示器插上）      ← 拔掉
输出已接管并映射到 space connector=HDMIA 3840x2160  ← 插回
热插拔：接上新输出
```

`scripts/tty3-check.sh` 跑一次之后 grep `热插拔|输出已接管|输出已摘除` 就能看出这条链路
有没有跑起来（我把看门狗调到 60 秒，够拔插一次）。

---

## 73. 把「色彩」「鼠标」两页补完整（23/25 → 仍然是 23，但两页真的能用了）

这两页之前是"能打开、有控件"，但各有一处**没真正生效**的地方，这轮补齐。

### 73.1 色彩：夜灯走真 gamma（补上 CRTC LUT 的接线）

（§70 已实现，这轮补的是验证链）`color` 页的两个键 → Shell 下发 `SetNightLight`
→ 合成器 `GammaController::apply()` 写 `drmModeCrtcSetGamma`。
日志里现在能直接看到：

```
夜灯：gamma LUT 可用（CRTC 支持 gamma 通道）
gamma LUT 已更新 temperature=2700
```

拿不到 gamma 通道的会话（嵌套后端）会自动退回"叠加暖色"，并且
`scene::push_night_light` 里有 `if state.night_light_gamma { return }` ——
两种实现互斥，不会做两遍（做两遍画面会明显偏橙）。

### 73.2 鼠标：设置真的应用到设备上了（这是真 bug）

真机日志里只有这一行：

```
INFO mojia_comp::input: 指针设置下发完成 devices=0
```

`devices=0` —— 也就是说**鼠标速度、自然滚动这些设置一个设备都没应用**。
根因：libinput 的初始 `DeviceAdded` 事件要等事件源第一次 dispatch 才出来，
而 Shell 往往在那之前就把设置发过来了；某些时序下这批初始事件还会被别的
dispatch 吃掉。现在 `udev_assign_seat()` 之后自己 `dispatch()` 一次、
把 Device 事件读干净，确定性地枚举"已经在座上的设备"：

```
INFO mojia_comp::input: libinput 初始设备枚举 devices=12
INFO mojia_comp::input: 指针设置下发完成 devices=12 names=["Compx DAREU Receiver", ...]
```

### 73.3 鼠标页补齐 GNOME 的那几项

新增 4 个键（全部复用 `org.gnome.desktop.peripherals.*`，语义一致）：

| 键 | 落到 libinput |
|---|---|
| `mouse.middle-click-emulation` | `config_middle_emulation_set_enabled` |
| `mouse.touchpad-middle-click-emulation` | 同上（触控板三指轻点） |
| `mouse.touchpad-click-method`（default/areas/fingers） | `config_click_set_method` |
| `mouse.touchpad-disable-while-typing` | `config_dwt_set_enabled` |

`default` 一律交回设备自己的默认值（`config_click_default_method`）——
"设备默认"和"我强制 adaptive"是两件事，不能混。

面板截图：`docs/images/s4-settings-mouse-full.png`（本机实测值：click-method
真的是 `'fingers'`，面板显示「多指」，和 dconf 一致）。

### 73.4 剩下的两页

- `sharing`（S3）：阻塞在系统侧 —— 没有 gnome-remote-desktop、没有 ScreenCast
  portal；`net usershare add` 实测 `You do not have permission`（用户不在
  sambashare 组，`/var/lib/samba/usershares` 是 0700 root）
- `online-accounts`（S4）：按用户要求先不做

---

## 74. `wlr-output-management`：终于有了"能真改分辨率"的写接口

### 74.1 为什么之前这一页只能读

`display` 页之前是纯只读，理由写在代码注释里：**没有写通道**。分辨率/刷新率/
旋转/缩放这四件事在 Wayland 上没有 `wl_output` 请求可用，只有
`zwlr_output_manager_v1`（wlroots 生态的事实标准，`wlr-randr`、`wdisplays`、
`kanshi`、`nwg-displays` 都用它）。

### 74.2 落地了什么

四个接口全部实现（`crates/mojia-comp/src/handlers/output_management.rs`）：

| 接口 | 做法 |
|---|---|
| `zwlr_output_manager_v1` | 建 global（v4）；绑定后立刻广播全部头 + `done(serial)` |
| `zwlr_output_head_v1` | 名字/描述/物理尺寸/make/model/位置/变换/缩放/当前模式；`adaptive_sync` 如实报 `Disabled`（我们没接 VRR） |
| `zwlr_output_mode_v1` | DRM 后端把连接器报告的**全部** KMS 模式都挂到 `Output` 上（`Output::add_mode`），客户端才能列出所有分辨率 |
| `zwlr_output_configuration_v1` | `test` 只校验、`apply` 才落地；成功后重新广播状态 + 新 serial |

`apply` 在 DRM 后端是**真的重新 modeset**：

```
DrmSurface::use_mode(kms_mode)          ← 内核真换模式
FrameSource::new(size)                  ← gbm_surface 尺寸是建的时候定的，必须换一块
OutputDamageTracker::from_output(...)   ← 几何变了，伤害跟踪要重建
Output::change_current_state(...) + space.map_output(...)
```

三条约定（都是踩过/会踩的坑）：

1. **serial 单调递增**。客户端把 `create_configuration(serial)` 里带的 serial 和最新的比，
   不等就说明它在看过期状态 → 必须 `cancelled`。不递增的话 `wdisplays` 会拿旧值
   覆盖别人刚改好的东西，表现为"改完立刻弹回去"。
2. **`test` 不能改任何东西**（只校验 + 回 `succeeded`/`failed`）。
3. **不允许关掉最后一个输出**。只有一块屏时 `wlr-randr --output X --off` 会黑屏，
   而且**没法用键盘救回来**（敲命令的客户端就在那块黑屏上）。直接 `failed`。

捆绑的另一个修复：`OutputInfo` 多了 `all_modes`，首次接管（bootstrap）和
`attach_output` 两条路都把全部模式挂上去 —— 这两条路之前只有首选模式。

### 74.3 验证工具：`mojia-capture-test --outputs`

本机没装 `wlr-randr`，所以自己写了个最小客户端（`crates/mojia-capture-test/src/outputs.rs`，
ASCII only，会跑在 VT 上）：

```
WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --outputs
WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --outputs --set-scale 2
WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --outputs --set-transform 90
WAYLAND_DISPLAY=mojia-0 ./target/debug/mojia-capture-test --outputs --set-mode 1920x1080@60
```

嵌套会话实测（xvfb）：

```
serial = 1
[0] mojia-0 (Mojia - Nested - mojia-0) phys 0x0mm enabled=true pos=(0, 0) transform=flipped180 scale=1.00
    current: 1280x800@60.000Hz
    mode: 1280x800@60.000Hz (preferred)
-> set_scale 2
test: OK
apply: OK
after: mojia-0 current 1280x800@60.000Hz transform=flipped180 scale=2.00     ← serial 也涨了
...
-> set_custom_mode 999x999@0
test: FAILED                                                                 ← 不存在的模式，校验拦住
```

**客户端踩的坑**：`blocking_dispatch()` 在没有事件时**永久阻塞**，写在旁边的
deadline 永远轮不到检查 —— 探针第一次跑就挂死了。wayland-client 0.31 没有同步版
`poll_dispatch`，所以自己 `poll(2)` socket，可读了再 `blocking_dispatch`。

### 74.4 还没接的：设置中心里的那几个控件

写通道已经通了，但"用户在设置中心点一下"这条链路还没接完，需要：

1. catalog 新增 `display.resolution` / `display.transform` / `display.scale`
   （`AppliedBy::Comp + Shell`，不给摆设开关）
2. Shell 监听这三个键 → 控制面 `Request::SetOutputConfig`
3. 合成器把连接器名（`HDMI-A-1`）对到 `Output`（`mojia-drm-HDMI-A-1`）后
   调同一份 `Mojia::apply_output_changes`（**和协议那条路共用**，不写第二份）

接之前这一页继续只读 —— 点了没反应比没有更糟。

---

## 75. 键盘页多了一个动作：截图（`<Print>`）

截图这件事之前只有协议、没有入口。现在 `KeyAction::Screenshot` 进入共用动作清单
（`mojia-settings-core::keymap`），三个进程同时看到它：

| 进程 | 用途 |
|---|---|
| 设置中心 | 键盘页里出现「截图」一行，可以录制新键 / 恢复默认 |
| `mojia-shell` | 下发键位、执行截图 UI |
| `mojia-comp` | 匹配真实按键 → 控制面 `ServerMessage::Screenshot` |

默认键是**裸 `Print`**（GNOME 的写法）。这里踩了一个解析器的坑：`<Print>`
会被当成"未知修饰键"（尖括号里只放修饰键），必须写 `Print`。顺带给
`Accelerator` 加了 `modifierless_ok()`：普通字母/数字**必须**带修饰键
（否则打字就会被当成快捷键），但 `Print` 和 `F1..F12` 允许不带 —— 测试
也相应放宽，不再要求"每个默认键都有修饰键"。

实现与实测见 docs/15-capture-plan.md §12。

---

## 76. 「显示器」页真的能改了：分辨率 / 方向 / 缩放

§74 把写通道（`zwlr_output_manager_v1`）做出来了，但设置中心这一页还是只读的，
理由写在代码注释里："点了没反应比没有更糟"。这一节把最后三步接完。

### 76.1 整条链

```text
设置页（三个下拉）
  → org.mojia.wm: display-resolution / display-transform / display-scale
  → Shell 监听（mojia-shell/src/display_settings.rs）→ Request::SetDisplayConfig
  → 合成器 apply_display_config → Mojia::apply_output_changes
  → DRM: DrmSurface::use_mode + 重建 gbm_surface + 重建 DamageTracker
```

关键：**和 `wlr-output-management` 共用同一份 `apply_output_changes`**。两条入口
（客户端点名字 / 设置中心的主输出）一套实现，不写第二份。

### 76.2 为什么分辨率的下拉是"扫出来的"

可选模式取决于插着的显示器，写成静态枚举是不可能的。这里直接读 sysfs
（`mojia-display`：读它不需要 DRM master，也不打扰正在跑的会话），第一项固定是
**「自动（显示器首选）」**，值就是字符串 `auto`。

gsettings 里就是普通字符串 `1920x1080@60` —— 换台显示器也不会因为枚举失配而炸掉，
最多是"这个模式不存在"，合成器会明确说哪一行：

```
WARN 显示器配置应用失败 err=mojia-0 没有 1024x768 这个模式
```

### 76.3 方向：用户方向 vs 内部方向（这一节是重点）

DRM 后端必须让输出带一层**翻转**（GL 帧缓冲原点在左下，KMS 自顶向下，见 §56）。
于是"用户看到正常"时 `Output` 上挂的是 `Flipped180`。这会带来两个坑：

1. `wl_output` / `wlr-randr` 会显示 `flipped180` —— 用户以为是镜像模式
2. 用户在 `wlr-randr` 里点"normal"，屏幕立刻上下颠倒

所以现在分两个概念，换算只在一个地方做（`backend::flip_compose`，**自反**函数）：

| 用户方向 | `Output` 内部方向 |
|---|---|
| `normal` | `Flipped180` |
| `90` | `Flipped270` |
| `180` | `Flipped` |
| `270` | `Flipped90` |

- `OutputChange.transform` 与 `wl_output` 事件里一律是**用户方向**
- 后端在落地时 `compensate_transform()`（DRM = `flip_compose`，winit = 恒等）
- `wlr-output-management` 报告时反向再算一次（同一个自反函数）
- `MOJIA_DRM_TRANSFORM` 也从"内部方向"改成"用户方向"（`normal`/`90`/`180`/`270`）

`flip_compose` 有单测覆盖：8 个方向两两复合、自反性（`f(f(x)) == x`）。

### 76.4 三个键一起下发

`apply_output_changes` 的语义是"一批改动一起落地"。分辨率改了要重建 gbm_surface，
方向和缩放再各来一次就是第二次 modeset（会黑一下）。所以 `Request::SetDisplayConfig`
每次带**整份**配置，合成器一次算完 —— 顺手解决了"刚启动时三个键怎么送"。

Shell 那边有去重（`last` 比较），一次 gsettings 改动触发的多个 signal 不会连发。

### 76.5 实测（xvfb 嵌套会话）

```
== 初始 ==
[0] mojia-0 enabled=true pos=(0, 0) transform=normal scale=1.00

== gsettings set display-scale 1.5 ==
[0] ... transform=normal scale=1.50            ← serial 也涨了（2）

== gsettings set display-transform 90 ==
[0] ... transform=90 scale=1.50                ← 报的是**用户方向**，不是 Flipped180

== gsettings set display-resolution 1024x768 ==
[0] ... 还是 1280x800                           ← 嵌套后端没有这个模式
WARN 显示器配置应用失败 err=mojia-0 没有 1024x768 这个模式
```

**没验的**：DRM 上的真 modeset（`use_mode`）和 90°/270° 旋转后画面是否正、
坐标是否跟着转。这两件必须上真机（`wlr-randr`/设置中心都行），
`docs/22 §74.4` 的清单里记着。

---

## 77. 多输出的地基：每块屏有自己的工作区

### 77.1 为什么先做这个

三条待办互相之间是**依赖**关系，不是一个批次：

```
多输出（输出模型）
├── 空闲息屏 / DPMS      → 没有多输出只能"全部关掉"，有了才知道哪块屏该关
├── 每屏独立设置          → display.* 现在只作用于主输出；多输出后是 outputs/<connector>/scale
└── wlr-output-power     → 协议本身就是 per-output 的
```

所以顺序是先做"输出模型"，否则后面三件都要返工。

### 77.2 模型层（`mojia-wm`）：窗口属于哪块屏

以前只有一个 `work_area()`（取第一个输出）。现在：

| 方法 | 语义 |
|---|---|
| `output_areas()` | 每块屏各自的工作区（几何 − layer 独占区 − 组件独占区） |
| `work_area()` | **主输出**的工作区（布局类代码用：面板/Dock 放哪） |
| `output_area_for(rect)` | 一个窗口该落进哪块屏：**交集面积最大** → 指针所在 → 主输出 |

两个细节：

1. **面板/Dock 只扣主输出**。Shell 只建一份组件，第二块屏若上下也各空一条，
   看起来像 bug。所以 `component_reserved()` 只对主输出生效。
2. **交集为 0 时跟着指针**。窗口在两块屏之间拖动时交集是 0，此时"跟指针走"
   才符合直觉；指针也不在任何一块里（刚插拔完）就选最近的那块。

`pick_output_area()` / `intersection_area()` 是纯函数，7 个单测覆盖：
并排布局选屏、跨界取大面积、无交集退回指针、空输出列表。

### 77.3 渲染层（`DrmRuntime`）：`Option<DrmOutput>` → `Vec<DrmOutput>`

这是这次改动最大的一处：

- **每块屏一个 `DrmOutput`**：自己的 gbm_surface、damage tracker、in-flight flip
- `render()` 保留"每帧一次"的活（`frames_total`、窗口自检、gamma、动画推进、快照），
  然后 `for index in 0..outputs.len()` 调 `render_output(state, index)`
- 一块屏渲染失败**不拖死别的屏**（拔线瞬间那块 CRTC 没了）
- **vblank 按 CRTC 找屏**（`out.surface.crtc() == crtc`），不再假设只有一块
- 帧定时器的"上一次还没翻回来"改成 `outputs.iter().any(|o| o.pending_flip)`
- 热插拔从"摘掉唯一输出/接上一个"改成**逐连接器对账**：谁断了摘谁，谁新插接谁
- 新屏的位置 = **已有输出的最右边**（扩展桌面，不再镜像到 (0,0)）

### 77.4 顺手修掉两个真 bug

**（1）嵌套后端的桌面会上下颠倒**

`display.*` 接线（§76）之后，Shell 一启动就下发 `display-transform=normal`。
当时 `winit::compensate_transform` 是恒等（我以为翻转补偿只有 DRM 需要），
结果内部方向被改成 `Normal`，嵌套会话整个桌面倒过来。

根因：`Flipped180` 不是"DRM 专属"——**两个后端的 `Output` 都挂 `Flipped180`**
（`winit.rs` 的 `change_current_state` 里写死的）。所以补偿必须两个后端都做。

**（2）多输出时截图会截错屏**

`capture_region()` 以前只有 `region` 参数，而 `wlr-screencopy` 的区域是
**输出内部坐标**。有两块屏时，(0,0) 属于第一块，想让二号屏截图就会去截一号屏。

现在接口带上 `output`：`capture_region(state, output, region, include_cursor)`，
DRM 侧按 `Output` 找到对应 `DrmOutput`、并把它自己的 EGL surface 设为 current
（`prepare_capture_context_for(index)`）。`wlr-screencopy` / `ext-image-copy-capture`
两条路都改了。

### 77.5 单屏回归（xvfb）

```
[0] mojia-0 enabled=true pos=(0, 0) transform=normal scale=1.00
快照：面板在顶部、Dock 在底部（方向正确）
截图回归：15021 字节 PNG，内容正常
渲染顺序自检：4 帧，两条绘制路径逐字节一致
```

### 77.6 还没做的（下一步按依赖排）

1. **第二块屏上的 Shell 组件**：现在面板/Dock 只在主输出；第二块屏没有面板
   （可以接受，但要在文档里说清，别让人以为是 bug）
2. **每屏独立设置**：`display.*` 三个键升级成 `outputs/<connector>/…`（要先把
   gsettings 的 relocatable schema 设计好）
3. **空闲息屏 / DPMS**：多输出之后才能"哪块屏该关"；DRM 侧要写 connector 的
   `DPMS` 属性（`DrmSurface` 没暴露，得自己用 drm crate 设）
4. 真机验证：拔插第二块屏、`wlr-randr` 排左右顺序

---

## 78. 每块屏都有自己的面板（多输出的第二步）

§77 把输出模型做好了，但那时候面板/Dock 还只建在主输出上——第二块屏只有一片
空白桌面。这一节把"组件挂到哪块屏"这条链补上。

### 78.1 握手：标题里带 `#连接器名`

我们的 Shell 组件一直是"用标题声明角色"的普通 `xdg_toplevel`
（等价 layer-shell 的 namespace，见 `surface.rs`）。多输出就在后面加一段：

```text
mojia:<token>:panel            ← 主输出（老写法，仍然支持）
mojia:<token>:panel#HDMI-A-1   ← 挂在这块屏上
```

合成器侧 `parse_component_title()` 拆出来，`Component.output` 记住它。
选这条路而不是新协议/共享内存，是因为它不改任何既有协议、也不引入第二份状态；
解析器有 5 个单测（含"token 不对 = 有人冒充面板"和"`#` 后面空着"）。

### 78.2 Shell：每块屏一个面板，跟着插拔走

- `monitors::connector_names()` 用 **GDK** 的 `GdkMonitor::connector()` 枚举
  （GTK 自己就是 Wayland 客户端，`wl_output` 事件它已经收好了——再开一条控制面
  消息问同一件事就是把状态维护两遍）
- 面板列表放 `Rc<RefCell<Vec<(连接器名, Panel)>>>`，`sync_panels()` 和当前显示器
  对账：缺的建、没了的 `close()`
- `display.monitors().connect_items_changed(...)` → 插拔时自动重新对账
- **拿不到连接器名时只建一个面板**：老的 GDK / 后端没实现 xdg-output 时，
  N 块屏各建一个 `None` 面板会全叠在主输出上，看起来像"面板重影"

Dock 仍然只有一个（在主输出）。这是有意的：GNOME 默认也是顶栏跟屏走、
Dash 只在那块主屏上。**不是漏做**。

### 78.3 合成器：布局与工作区都按屏算

| 位置 | 以前 | 现在 |
|---|---|---|
| `component_rect()` | 一律用主输出几何 | 按组件自己的屏（`output_rect_named`） |
| `component_reserved_on(output)` | 全局一个 `(top, bottom)` | **按屏**算：二号屏只扣它自己的面板 |
| `output_areas()` | 主输出扣、别的屏吃满 | 每块屏各扣各的 |
| 自动隐藏让位 | 挪到主输出下方 | 挪到**自己那块屏**下方 |
| `scene_elements()` | 所有组件都画 | 只画属于这块屏的（`None` = 主输出的组件） |

最后一条是必须的：画 A 屏时把 B 屏的组件也画进去，坐标已经落在画面外，
更糟的是命中测试会以为它在 A 屏上。

### 78.4 实测（单屏回归，xvfb）

```
INFO mojia_shell::monitors: 枚举显示器（每块屏一个面板） monitors=1 names=[Some("mojia-0")]
快照：面板在顶部、Dock 在底部，内容正常
截图：PNG 正常
渲染顺序自检：4 帧两条路径逐字节一致
```

**没验的**：真的插上第二块屏。需要真机（或者 `modprobe vkms` 造虚拟输出，
本机没权限）。要确认的三件事：
1. 两块屏上各有一个面板，都能点开菜单
2. 二号屏上的窗口最大化后**留在二号屏**（§77 的 `output_area_for`）
3. 拔掉二号屏 → 它的面板消失，一号屏不变

---

## 79. 每块屏独立配置（多输出第三步）

§76 那三个键（`display-resolution` / `display-transform` / `display-scale`）有个
硬伤：它们只作用于**主输出**。两块屏时，第二块屏用设置中心永远改不了 ——
那不是"少个功能"，是"多屏用户被卡死"。

### 79.1 存储：一个字符串键，不是每屏一个 schema

每块屏一组配置，键的数量随插着的显示器变化。两条路：

| 做法 | 代价 |
|---|---|
| 每屏一个 relocatable schema（`/org/mojia/outputs/HDMI-A-1/scale`） | `KeyDef` 是 `&'static`，路径是运行期拼的 → 搜索、诊断、恢复默认、`GioStore` 缓存全要改成 (schema, path)；目录测试（"每个键都要有 applied_by"）也没法覆盖动态键 |
| **一个字符串键装整张表** | 值不是"人直接写的"，但 `gsettings get` 里一眼能看懂，且**全部逻辑是纯函数** |

选后者。GNOME 自己的先例也是这个方向：每显示器布局放在
`~/.config/monitors.xml`（文件）而不是 dconf —— 同样是因为"按显示器动态生成键"
在 dconf 里不划算。

格式（`org.mojia.wm display-monitors`）：

```text
*=auto,normal,1.0;HDMI-A-1=1920x1080@60,normal,1.5;DP-1=auto,90,1.0
```

- `连接器名=分辨率,方向,缩放`，`;` 分隔
- `*` 是**所有屏的默认值**（没有单独条目的屏用它）
  - 用 `*` 而不是 `all`：`BTreeMap` 按字典序写回，`*` 排最前，`gsettings get`
    第一眼看到的就是默认值
- 分辨率 `auto` = 显示器首选；方向 `normal`/`90`/`180`/`270`

### 79.2 `mojia_settings_core::outputs`（纯逻辑，8 个单测）

| 函数 | 作用 |
|---|---|
| `parse(spec)` | 容错解析：坏条目跳过、缺项补默认、空串也给一张 `*` 表 |
| `serialize(map)` | 稳定顺序写回（同一份配置来回写不会抖动） |
| `resolve(map, connector)` | 自己的条目 → `*` → 内置默认 |
| `update(map, connector, setting)` | 改一块屏，保留其它屏 |
| `OutputSetting::sanitized()` | 非法值退回默认（**用户在 dconf 里手抖，不该让整块屏消失**） |

### 79.3 三处接线

- **设置中心**：显示器页顶部多一个「显示器」选择器，下面三项只作用于选中的那块屏
  - 分辨率选项来自 sysfs（模式取决于插着的显示器）
  - 写入时 `update()` 整张表再写回字符串键
  - 外部改动（`gsettings set` / 别的工具）→ `store.watch` 刷新控件
- **Shell**（`display_settings.rs`）：读整张表 + `monitors::connector_names()`
  → 展开成 `Vec<OutputConfig>` → `Request::SetDisplayConfig { outputs }`；
  显示器插拔（`monitors().items-changed`）也重新下发，新屏立刻拿到配置而不是停在
  KMS 默认模式
- **合成器**（`wm.rs::apply_display_config`）：连接器名 → `Output`
  （`components::connector_name()` 去掉 `mojia-drm-` 前缀），**一批**提交给
  `apply_output_changes`（逐条提交会让同一块屏 modeset 两次，中间黑一下）

### 79.4 实测（xvfb，单屏当两块用）

```
初始            → transform=normal scale=1.00
gsettings set display-monitors '*=auto,normal,1.0;mojia-0=auto,90,1.5'
                → transform=90 scale=1.50（serial 涨到 2）
comp 日志       → 显示器配置已应用 outputs=1
```

`outputs=1` 是"这次真正落到几块屏上"—— 配置里写了不存在的连接器会跳过并打 debug，
而不是整批失败。

### 79.5 迁移

老的三个键（`display-resolution` / `display-transform` / `display-scale`）**删掉了**，
不保留兼容层（DR：不写兼容代码）。dconf 里残留的值没人读，`gsettings reset-recursively
org.mojia.wm` 可清。

**没验的**：两块真实显示器各用不同分辨率/缩放。要真机。

---

## 80. 空闲熄屏（DPMS）

多输出做完之后，"哪块屏该关"才有意义，所以这一件排在最后。

### 80.1 熄屏 ≠ 锁屏

| | 锁屏 | 熄屏 |
|---|---|---|
| 目的 | 安全（离开工位不让人看） | 省电（显示器别一直亮着） |
| 回来时要什么 | **密码** | 碰一下键鼠 |
| 键 | `org.gnome.desktop.session idle-delay`（复用 GNOME） | `org.mojia.wm screen-blank-delay` |

两者独立，可以只要一个、也可以用不同的超时。默认熄屏是 **0（从不）** ——
写屏失败时不该让人对着黑屏干等，用户自己开。

### 80.2 DRM 侧：写 connector 的 `DPMS` 属性

`DrmSurface` 把 CRTC/plane 包得很好，但**没有** DPMS 接口（wlroots 有
`wlr_output_set_dpms`）。我们走的是 legacy 提交路径（`drmModeSetCrtc`），所以
用同样是 legacy 的 `drmModeConnectorSetProperty` 改 `DPMS` 属性，语义一致。

属性名和取值**不是猜的**：

```rust
props = card.get_properties(connector)      // 内核报的属性表
info  = card.get_property(handle)           // 按名字找 "DPMS"
values.values()                             // 按枚举名找 "On" / "Off"
card.set_property(connector, handle, raw)   // 用内核给的原始数值写
```

不同驱动给的原始数值不一定一样，所以按**名字**匹配而不是写死数字。

熄屏期间：这块屏**不渲染、不提交 flip**（CRTC 不接受提交，画了也白耗 GPU），
动画也不推进。亮屏时把 `flipped` 清掉 —— 下一帧走完整 modeset 而不是 page_flip，
因为熄屏后 CRTC 状态已经被动过了。

写失败（驱动没这个属性 / ioctl 拒绝）→ 明确 warn，屏幕**保持原状**，绝不假装关了。

### 80.3 嵌套后端：做不到真熄屏

`winit` 后端没有 DPMS 可写，只能"画黑"：scene 在 `screen_off` 时返回空元素列表，
清屏色换成纯黑，动画不推进 → 黑屏之后**不再重绘**（不然每帧都在画一张全黑图）。
碰键鼠立刻恢复。日志里写明"嵌套后端没有 DPMS，只能画黑"，不假装。

### 80.4 判定逻辑抽成纯函数

`should_blank(idle, delay, inhibited, already_off)`：四个事实决定熄不熄。
拆出来是因为"差一秒不熄、到点才熄""看视频时绝不熄""已经黑了别重复设"
这三种边界**必须**能测，而不是靠人盯屏幕等一分钟。3 个单测覆盖。

### 80.5 实测（xvfb，嵌套）

```
INFO mojia_shell::idle: 下发熄屏超时 seconds=60
INFO mojia_comp::wm:    熄屏超时已设置 seconds=60
INFO mojia_comp::wm:    调试钩子：强制熄屏
INFO mojia_comp::wm:    屏幕电源 off=true
INFO mojia_comp::backend::winit: 嵌套后端没有 DPMS，只能画黑 on=false
INFO mojia_comp::wm:    调试钩子：强制亮屏
INFO mojia_comp::wm:    屏幕电源 off=false
```

熄屏窗口内截一张整屏：整幅是清屏色、**没有任何窗口/面板**（确认场景真的空了）。

### 80.6 真机怎么验：`scripts/dpms-check.sh`

```sh
# 在 Ctrl+Alt+F3 的文本 VT 上，以普通用户：
cd ~/workspace/mojia && scripts/dpms-check.sh
```

它用 `MOJIA_SCREEN_OFF_TEST=<秒>` 起一次 DRM 会话（默认第 20 秒熄屏、第 23 秒亮回），
然后从日志里读结论，输出 ASCII 的 PASS/FAIL：

- `PASS DPMS off` / `PASS DPMS on`：属性真的写进去了
- `FAIL ... reason: this connector has no DPMS property`：驱动不支持（例如 vkms）
- `FAIL ... reason: 写 DPMS=Off 失败：...`：ioctl 被拒（权限/会话状态）

看门狗设成"亮屏后 10 秒"，脚本自己结束，你回到原来的桌面。

**没验的**：真机上的 DPMS（需要跑上面那条脚本）。

---

## 81. 启动自检（`scripts/boot-check.sh`）+ 两个顺带修掉的真 bug

改完这一大堆（多输出、每屏配置、DPMS）之后，第一个该问的问题是"**它还起得来吗**"。
以前只能靠"跑一次 go-drm 然后盯着看"，现在有脚本给结论。

### 81.1 七项检查

| # | 检查 | 判据（日志行） |
|---|---|---|
| 1 | 输出接管 | `输出已映射到 space` / `输出已接管并映射到 space` |
| 2 | 第一帧 modeset | `第一帧已上屏` |
| 3 | 帧循环 | `帧循环在跑 frames=N`（N > 0） |
| 4 | Shell 起来 + 枚举显示器 | shell 日志 `枚举显示器 monitors=N` |
| 5 | 面板/Dock 变成组件 | `提升为 Shell 组件 role=panel/dock` |
| 6 | 自有 schema 可见 | shell 日志里**没有** `找不到 org.mojia` |
| 7 | 每屏配置落地 | `显示器配置已应用 outputs=N` |

第 5 项以前是 `debug!`，脚本 grep 不到 → 改成 `info!`：组件就三四个，一次启动打三四行，
换来的是"桌面上到底有没有东西"的硬证据。

第 6 项是这次新加的，因为它对应一个**静默失效**的真 bug（见 81.3）。

嵌套后端（xvfb）跑出来的日志没有 1~3 那三行，脚本会标 `SKIP` 而不是误报 FAIL
（判据：日志里有没有 `backend::drm`）。所以这个脚本自己也能离线复看：
`BOOT_CHECK_VERDICT_ONLY=1 MOJIA_LOG_FILE=<日志> scripts/boot-check.sh`

### 81.2 用法（VT 上，普通用户）

```sh
cd ~/workspace/mojia && scripts/boot-check.sh
```

默认跑 25 秒（`BOOT_SECONDS=25`），看门狗到点退出，最后一行 `RESULT: PASS/FAIL`。
日志写 `~/mojia-boot.log`（**不和 go-drm 抢** `mojia-drm.log`）。

### 81.3 顺带修掉的 bug（1）：`--drm-check` 会清空上一次的会话日志

`main.rs` 先按 `MOJIA_LOG_FILE` 打开日志文件（`File::create` = truncate），
然后才看 `--drm-check`。于是"跑完自检 → 再去看报告"时，**日志只剩一行**
（那行还是 `--drm-check` 自己打的 `libseat active=false`）。

这是我在写自检脚本时被自己坑到的：verdict 里 5 项全 FAIL，查下去发现日志被清空了。

修法：`--drm-check` / `--drm-takeover` 是**只读诊断**，日志一律走 stderr，
不碰 `MOJIA_LOG_FILE`。

### 81.4 顺带修掉的 bug（2）：VT 会话里 `org.mojia.*` schema 可能根本不可见

Shell 用 gsettings 读 `org.mojia.wm`（每屏配置、熄屏、夜灯、快捷键…）。
`schema` 没装到系统目录时，只有 `. scripts/env.sh` 过才有 `GSETTINGS_SCHEMA_DIR`。
而 `drm-session.sh` 之前**没有** source 它 —— 在干净的 VT 会话里，Shell 只会打一条
`找不到 org.mojia.wm` 的 warn，然后**静默退化**（设置中心改的东西全不生效），
非常难查。

修法：`drm-session.sh` 开头 source `scripts/env.sh`（顺带保证 `gschemas.compiled`
是最新的）。自检脚本第 6 项专门盯这条。

### 81.5 顺带补的功能：启动时接管**全部**已连接输出

bootstrap 只接管"找到的第一块"（历史原因：那时只支持单输出），其余的靠 udev 的
`Changed` 事件 —— 于是"开机就插着两块屏"只能亮一块，要等下次插拔。
现在 bootstrap 之后立刻 `refresh_outputs()` 一次，把其余连接器一并接管
（日志：`多输出：启动时接管了全部显示器 outputs=2`）。

### 81.6 实测（xvfb，verdict-only 模式）

```
PASS  shell up, monitors=1 (one panel each)
PASS  components promoted: 3 (panel + dock expected)
      role="panel" output="mojia-0" rect=1280x34+0+0
      role="notifications" output="-" rect=1x1+0+0
      role="dock" output="-" rect=1x1+0+0
PASS  org.mojia.* schemas visible to the shell
PASS  显示器配置已应用 outputs=1
RESULT: PASS -- session came up cleanly
```

**没验的**：真机上 1~3 三项（要跑 `scripts/boot-check.sh`）。

---

## 82. 真机自检暴露的两个 bug：连接器名 `HDMIA`、帧循环日志太稀

`scripts/boot-check.sh` 第一次在真机上跑（nvidia + 3840×2160），七项里挂了两项：

```
PASS  outputs mapped: 1
PASS  first frame flipped (modeset done)
FAIL  frame loop never reported
PASS  components promoted: 3
      role="panel" output="mojia-drm-HDMIA" rect=3840x34+0+0      ← 线索在这
FAIL  shell pushed display config but the compositor never applied it
```

### 82.1 `HDMIA` —— 连接器名少了序号

`read_outputs()` 里写的是 `format!("{:?}", info.interface())`，`drm` crate 的 Debug
对 HDMI-A 给出 **`HDMIA`**（没有序号）。后果有两个，都是真问题：

1. **两块 HDMI 屏会同名** —— 多输出直接撞车（`Output::name()` 相同，`space` 里
   两块屏的键撞在一起）
2. **和 sysfs / 设置中心的 `HDMI-A-1` 对不上** —— 于是"每屏配置"这条链静默不生效：
   Shell 下发 `mojia-drm-HDMIA`，合成器拿它去和 `mojia-drm-HDMIA` 比……而设置中心
   写进键里的是 `HDMI-A-1`，用户配的那块屏永远找不到

修法：用 `interface().as_str()` + `interface_id()`，也就是内核和 sysfs 的写法：

```rust
format!("{}-{}", info.interface().as_str(), info.interface_id())   // HDMI-A-1
```

### 82.2 连接器名归一化（三个来源，一种写法）

同一块屏在三个地方有不同称呼：

| 来源 | 写法 |
|---|---|
| 内核 / sysfs / 设置中心 | `HDMI-A-1` |
| 我们的 `wl_output` 名字 | `mojia-drm-HDMI-A-1` |
| GDK `GdkMonitor::connector()` | 原样返回我们的名字 |
| （旧 bug 遗留） | `HDMIA` |

`outputs::normalize_connector()`：去掉 `mojia-drm-` 前缀、只留字母数字、转小写。
`resolve()` / `update()` / 组件布局 / scene 归属判断 / `apply_display_config`
全部走它。`update()` 还会顺手清掉"同一块屏的另一种写法"的旧条目，避免表里两份打架。

单测覆盖：三种写法命中同一条目、`update` 替换旧写法、不同屏绝不能相等
（`HDMI-A-1` ≠ `HDMI-A-2`）。

### 82.3 帧循环日志：60 帧太稀

`render_output` 只在**每 60 帧**打一条"帧循环在跑"。但我们的空闲设计是"没有脏区
就不画"——桌面静下来后只剩面板时钟一秒一帧，25 秒的会话到不了第 60 帧，
日志里一条都没有（自检误报 FAIL，我自己也被这条误导过一次）。

改成 **60 帧 或 5 秒**，先到先打。空闲时 1 秒 1 帧 = 5 秒一条，占用可忽略；
忙的时候仍然是 1 秒一条。

### 82.4 现在的期望结果

真机上重跑 `scripts/boot-check.sh`，七项应该全 PASS：

```
PASS  outputs mapped: 1
PASS  first frame flipped (modeset done)
PASS  frame loop running (frames=N)
PASS  shell up, monitors=1 (one panel each)
PASS  components promoted: 3
      role="panel" output="mojia-drm-HDMI-A-1" ...
PASS  org.mojia.* schemas visible to the shell
PASS  显示器配置已应用 outputs=1
RESULT: PASS -- session came up cleanly
```

`显示器配置已应用 outputs=1` 这一条尤其值得看：它说明"每屏配置"在真机上真的
落地了（以前因为名字对不上，一直静默跳过）。

---

## 83. `frames=2`：心跳日志，把"画面卡住"变成可判定的

真机自检全绿之后，盯上一个数字：**25 秒的会话只提交了 2 帧**。
对照嵌套会话（20 秒 12+ 帧，面板 CPU/内存指示每 2 秒刷一次），这个数字不对。

麻烦在于：屏幕停在最后一帧时**看起来是正常的**（桌面就在那儿），
日志里也没有任何错误 —— 只有"帧循环在跑"那条报告不再出现。而那条报告
本身就是"有帧才打"，所以"没有帧"和"卡住了"分不开。

### 83.1 心跳

`Mojia::heartbeat_tick()`（1 秒 tick 里调，每 5 秒真打一条）**不管有没有渲染都打**：

```
INFO mojia_comp::wm: 心跳 frames=9  pending_flip=false needs_redraw=false windows=0 components=3
INFO mojia_comp::wm: 心跳 frames=11 pending_flip=false needs_redraw=false windows=0 components=3
INFO mojia_comp::wm: 心跳 frames=13 pending_flip=false needs_redraw=false windows=0 components=3
```

四个字段各自回答一个"卡在哪"：

| 字段 | 含义 | 卡住时的样子 |
|---|---|---|
| `frames` | 累计已提交帧数 | 不增长 = 没在出帧 |
| `pending_flip` | 有没有未完成的页翻转 | 一直 true = **vblank 没回来** |
| `needs_redraw` | 有没有待画的脏区 | 一直 true = 有人标脏但没人画 |
| `components` | 组件数（面板/Dock） | 变 0 = Shell 掉线 |

**主循环死了**（心跳根本不出现）和**主循环活着但画面卡住**（心跳有、frames 不动）
现在能直接分开 —— 这两种情况的下一步完全不同。

### 83.2 自检加了一项"画面还在动吗"

判据：Shell 的 CPU/内存指示每 2 秒刷一次 → 心跳之间 frames **必须**增长（5 秒 ≥ 1 帧）。

```
PASS  screen alive: frames 11 -> 13 (panel repaints)
```

失败时直接给出最可能的原因（`pending_flip=true` 的心跳条数、"vblank 停了"）。

### 83.3 这也解释了 `frames=2`

如果重跑后心跳显示 `frames` 不增长、且 `pending_flip=true`，那就是首帧之后
vblank 事件源没了（`§69` 那类老毛病）。如果 `frames` 在增长、只是 60 帧那条
报告没出现，那 `frames=2` 只是"空闲时几乎不画"的正常表现（每分钟一帧都有）。

这条日志以后所有 VT 自检都留着看 —— 比屏幕截图便宜，而且能自动化。

---

## 84. `frames` 卡住 = Shell 掉线（把"冻住的桌面"变成可判定的）

心跳第一版在真机上给出：

```
心跳 frames=8 pending_flip=false needs_redraw=false windows=0 components=3
（连续 5 条，frames 一直是 8）
```

三个事实合起来排除了"渲染卡死"：没有 in-flight flip、没有待画脏区、组件计数还是 3。
也就是说**没有人在标脏** —— 而嵌套会话同时刻是 5 秒 2~3 帧（面板 CPU/内存每 2 秒刷）。

剩下的解释只有一个：**Shell 进程没了**。组件窗口还挂在 `components` 里（僵尸），
屏幕上停着它死前的最后一帧 —— 于是桌面"看起来正常"，实际是张照片。

（顺带说明为什么以前查不出来：`spawn_shell()` 里 `child.spawn()` 的返回值被丢掉了，
合成器从来没有观察过 Shell 的退出。）

### 84.1 心跳多两个字段

```
心跳 frames=13 pending_flip=false needs_redraw=false windows=0 \
     components=3 mapped=3 panel_mapped=true ctl_clients=1
```

| 字段 | 掉线时的样子 |
|---|---|
| `mapped` | 组件有没有真的上屏（认成组件 ≠ 画出来） |
| `panel_mapped` | 面板本身画出来没有（false = 屏幕上一个像素都没画） |
| `ctl_clients` | 控制面客户端数（正常 = 1；**0 = Shell 没了**） |

`ctl_clients` 是关键：它由 `ControlServer` 的连接表算出来，和"窗口还在不在"无关，
所以 Shell 一崩就能立刻看见。

### 84.2 组件上屏也打日志

`组件已上屏（mapped） role=panel rect=1280x34+0+0 output=mojia-0`

"认成组件"（`提升为 Shell 组件`）和"画出来"（这一条）是两件事：
前者只说明标题解析对了，后者说明 configure 落地、surface 真的 map 了。
自检 accordingly 加了一项。

### 84.3 自检新增三项

- `screen alive: frames 11 -> 14`（心跳间 frames 必须涨）
- `shell still attached to the control socket`（`ctl_clients >= 1`）
- `no panic / Gdk fatal in the shell log`（扫 `panicked at` / `Gdk-Message`）

失败时会直接把 Shell 日志最后三行贴出来 —— 不用再去翻文件。

---

## 85. 从来没发过 `wl_surface.frame` 回调（这是"桌面冻住"的根因）

心跳把范围缩到"**客户端不提交 buffer**"：`mapped=3 panel_mapped=true ctl_clients=1`
但 `frames` 不动。于是去查协议实现 —— 一个刺眼的发现：

```sh
grep -rni "frame_callback|send_frame" crates/mojia-comp/src   # → 什么都没有
```

**我们从来没给任何客户端发过 frame callback。** 而 GTK4 的帧时钟
（`GdkFrameClock`）就是靠它驱动重绘的：客户端改界面 → 调 `wl_surface.frame()`
要回调 → 回调到了才真正画。不发回调 = 客户端画完第一帧就永远等下去。

这也解释了为什么这个坑藏了这么久：

- 嵌套后端（winit/llvmpipe）里 GTK 会走别的路径强制重绘，看起来正常；
- 真机（4K + nvidia + dmabuf）上它就稳稳地冻住 —— **屏幕停在一张"正常"的桌面上**，
  没有报错、没有崩溃，只有时钟和 CPU 指示不再变化。

### 85.1 修法

`scene::send_frame_callbacks()`：每块屏渲染完，给它上面**所有**窗口、Shell 组件、
layer surface 发 `send_frame`（throttle = ZERO，我们本来就是"有脏才画"，再压一层没意义）。

`scene::has_pending_frames()`：还有客户端在等回调吗（表面缓存状态里的
`frame_callbacks` 非空）。

DRM 的 4ms 定时器里加一条：没有脏区但**有人等回调** → 主动标脏出一帧
（`debug!` 打一条"有客户端在等 frame callback，主动出一帧"）。
嵌套后端同样加了一个 20ms 的"叫醒"定时器。

于是循环闭合：客户端要回调 → 我们出一帧并发回调 → 客户端画 → commit → 我们又出一帧。

### 85.2 顺带加的诊断：`commits`

心跳多了 `commits`（累计收到的 `wl_surface.commit` 次数）。和 `frames` 一起看，
"画面冻住"立刻能定位到是哪一段：

| 现象 | 结论 |
|---|---|
| `commits` 涨、`frames` 不涨 | 我们的脏区/渲染路径坏了 |
| `commits` 也不涨 | 客户端自己没在画（等 frame callback / 被别的机制卡住） |

自检也据此分开报错，不再只有一句"screen frozen"。

### 85.3 期望

真机上重跑：

```
心跳 frames=.. commits=..   ← 两个都要涨
```

如果 `commits` 仍然不涨，日志里会出现
`有客户端在等 frame callback，主动出一帧` —— 那说明客户端等到了回调却没画，
下一步就查 GTK 那边的 buffer 分配（dmabuf）去了。

---

## 86. Shell 侧心跳 + 主循环看门狗（"客户端不提交"再细分一层）

`commits=6` 也冻住了 —— 客户端的 buffer 提交完全停了。但合成器侧只能看到这一点，
分不清是：

1. Shell 的主循环被某个阻塞调用堵住了（定时器全都不跑）
2. 主循环在跑，但界面内容没变（那本来就不该重绘）
3. 主循环在跑、内容也变了、GTK 就是不提交（帧时钟/buffer 分配的问题）

所以给 Shell 自己也加了诊断（`crates/mojia-shell/src/diag.rs`）：

### 86.1 10 秒心跳

```
INFO mojia_shell::diag: Shell 心跳 vitals=11 clock=2 monitors=1 panels=1 last_vitals=CPU 9%  MEM 25%  54°C
```

| 字段 | 卡住时的样子 | 说明 |
|---|---|---|
| `vitals` | 不涨 | GTK 主循环**被堵住**（2 秒一次的定时器都不跑）|
| `clock` | 不涨 | 同上（10 秒一次，别拿一次采样下结论）|
| `last_vitals` | 一直一样 | 定时器在跑但**内容没变** → 不重绘是正常的 |

### 86.2 主循环看门狗（带面包屑）

和合成器那边同一个套路：**另开一个线程**盯着主循环计数（glib 1 秒定时器加一）。
主循环被堵住时，跑在主循环里的定时器自己不可能报"我卡住了"，所以必须从外面看。

```
WARN mojia_shell::diag: Shell 主循环卡住了 stalled_ms=8000 phase="vitals" uptime_s=42
```

`phase` 是面包屑（`diag::phase("vitals")` / `"clock"`）：直接告诉你**卡在哪个回调里**，
省掉一轮"先怀疑、再打日志"的来回。

### 86.3 自检新增一项

`PASS shell main loop alive (vitals=11 clock=2)`；卡住时会打出 `stalled_ms` 和 `phase`。

---

## 87. Shell 活着、内容在变、但就是不提交（碎成一地的线索）

`a721b95` 的 Shell 心跳给出决定性信息：

```
Shell 心跳 vitals=6  clock=1 ... last_vitals=CPU 29% MEM 29% 57°C
Shell 心跳 vitals=11 clock=2 ... last_vitals=CPU 43% MEM 31% 58°C
```

- `vitals` 在涨 → **GTK 主循环活着**，2 秒定时器在跑
- `last_vitals` 在变 → **界面内容真的变了**
- 可合成器那边 `commits` 冻住 → **GTK 更新了 label 却没提交 buffer**

也就是问题不在我们这侧的脏区/渲染，而在"客户端把画好的东西交出来"这一步。

### 87.1 心跳再补两个字段

```
心跳 frames=13 commits=11 wakes=0 pending_frames=false ...
```

| 字段 | 含义 |
|---|---|
| `wakes` | 我们因为"有人在等 frame callback"主动出帧的次数 |
| `pending_frames` | 心跳那一刻还有没有客户端在等回调 |

三种组合直接指向三个不同的修法：

| `commits` | `pending_frames` | 结论 |
|---|---|---|
| 在涨 | — | 我们的脏区/渲染路径坏了 |
| 不涨 | `true` | 客户端在等回调、我们没送到 → 修叫醒 |
| 不涨 | `false` | 客户端根本没在要回调 → **GTK 自己卡在 GL/dmabuf 初始化** |

嵌套会话里稳定是 `wakes=0 pending_frames=false`（GTK 要画就直接提交，不等回调）——
所以这个字段本身不制造流量，只在出问题时才有值。

### 87.2 两个"一变量"实验

**实验 A：`MOJIA_FORCE_REDRAW_MS=100`** —— 每 100ms 无条件标脏。
把"合成器是否主动出帧"这个变量固定下来。如果桌面立刻活了（时钟/CPU 开始跳），
问题在叫醒；如果还是死的，问题在客户端。

**实验 B：`GDK_DEBUG=gl-disable`** —— 让 GTK **不用 GL**（退回 SHM 绘制）。
这是分辨"GTK 的 GL/dmabuf 初始化在 nvidia 上卡住"最省事的一刀：
GL 关掉还活 → 问题在 dmabuf 那条路（我们广播的格式/修饰符、feedback、或 nvidia 的分配）。

`boot-check.sh` 在"screen frozen"分支里现在会直接把这两条建议打出来，
不用再去猜。

---

## 88. 根因：DRM 渲染后从来不 `flush_clients()`

排查链（能不能一步到位？很难 —— 这条是被五轮"排除法"逼出来的）：

| 证据 | 排除掉的可能 |
|---|---|
| `mapped=3 panel_mapped=true ctl_clients=1` | Shell 崩了 / 组件没上屏 |
| `vitals` 在涨、`last_vitals` 在变 | Shell 主循环被堵 / 界面没变化 |
| `wakes=0 pending_frames=false` | 客户端在等 frame callback（我们没送到）|
| `GDK_DEBUG=gl-disable` 一样冻 | GTK 的 GL/dmabuf 初始化卡住 |
| `gtk=…=3840x38 mapped=true visible=true` | GTK 认为窗口没上屏 / 分配不到空间 |
| `GDK_DEBUG=frames` 只印第 0 帧 | GTK 侧一切正常（它确实只画了一帧）|

剩下的唯一解释：**客户端画了第一帧之后，再也拿不到自己的 buffer。**

### 88.1 为什么拿不到 buffer

客户端提交 buffer 后，我们要在渲染完把它 **release** 回去 ——
smithay 的渲染元素 drop 时会调 `wl_buffer.release()`。

`wl_buffer.release()` 和 `wl_callback.done()` 都只是**排进 socket 缓冲区**，
必须由我们 `flush` 出去。而我们的 `flush_clients()` 只在一个地方：

```rust
// state.rs：display fd 可读的事件源里
display.dispatch_clients(state);
display.flush_clients();
```

于是 DRM 后端死锁了：

```
客户端等 buffer release  →  我们等客户端发请求（才有 fd 可读事件）
                        ↑______________________________|
```

面板/dock/通知各 2~3 块 buffer，正好对应 `commits=6` 之后就彻底安静。

winit 后端一直是**渲染完就 flush** 的（`winit.rs` 里那一行），所以嵌套会话
从头到尾看不出这个问题 —— 这就是它藏了这么久的原因。

### 88.2 修法

`DrmRuntime::render()` 在逐屏渲染之后 flush 一次：

```rust
if let Err(err) = state.display_handle.flush_clients() {
    tracing::warn!(%err, "flush 客户端失败");
}
```

一行。顺便在注释里写清为什么（以后谁想删掉它，注释比 commit message 更近）。

### 88.3 顺带修了自检的一处误判

`boot-check` 原来用 `commits > 0` 判断"客户端在提交"，而 `commits=6 > 0`
永远成立 —— 于是把"完全冻住"报成"客户端在提交、我们的渲染路径坏了"。
改成看**两次心跳之间的增量**。

### 88.4 这次排查留下来的永久资产

- 合成器心跳：`frames / commits / wakes / pending_frames / pending_flip /
  needs_redraw / mapped / panel_mapped / ctl_clients`
- Shell 心跳：`vitals / clock / gtk=尺寸+mapped`
- Shell 主循环看门狗（另开线程，带 phase 面包屑）
- `MOJIA_FORCE_REDRAW_MS` / `GDK_DEBUG=gl-disable` 两个一变量开关

以后再遇到"画面不动"，按 `boot-check` 的 verdict 逐条看，不用再靠人肉描述。

---

## 89. 收尾：真机确认 + 自检的两处误报

`flush_clients()` 补上之后，真机（nvidia / 3840×2160 / HDMIA）第一次看到帧在涨：

```
心跳 frames=13 commits=11 wakes=0 pending_frames=false ... ctl_clients=1
心跳 frames=15 commits=13 ...
心跳 frames=18 commits=16 ...
```

面板的 CPU/内存/温度终于开始跳了。剩下的两个 FAIL 都是**自检脚本自己**的问题：

### 89.1 `frames=None` 把帧循环检查带偏

```log
INFO mojia_comp::backend: 快照设置 dir=None every=None frames=None
```

脚本用 `grep -o "frames=[0-9]*"`（`*` 允许零个数字）取 `tail -1`，于是这行的
`frames=`（后面是 `None`）也能匹配，把真正的数字挤掉 —— 判定成"从来没报过帧循环"。

修法：`grep -oE "frames=[0-9]+"`（至少一位数字）**并且**只认「帧循环在跑」这一行。

### 89.2 正常退出被当成崩溃

```log
Gdk-Message: 15:42:50.450: Error reading events from display: Broken pipe
```

这是合成器退出时 Shell 必然打的一条收尾信息。脚本原来把所有 `Gdk-Message` 都算
崩溃。改成排除这一条之后才算。

### 89.3 自检脚本本身现在有"回归测试"

用两份手工造的日志验证过（不依赖真机）：

- **健康形态**（真机那次的日志）：13 项全 PASS
- **冻住形态**（把 frames/commits 钉死在 8/6）：`screen frozen` 失败，
  并且给出正确分支 —— "clients are NOT committing and NOT waiting → 客户端自己卡住"

```sh
# 复看一份日志（不起会话）
BOOT_CHECK_VERDICT_ONLY=1 MOJIA_LOG_FILE=<日志> scripts/boot-check.sh
```

### 89.4 这轮排查沉淀下来的东西

| 资产 | 用途 |
|---|---|
| 合成器心跳 9 个字段 | 帧/提交/回调/翻转/组件/控制面，一眼定位"卡在哪一段" |
| Shell 心跳（vitals/clock/gtk=尺寸+mapped） | 区分"主循环堵了"和"界面没变化" |
| Shell 主循环看门狗（另一线程 + phase 面包屑） | 卡住时直接告诉你卡在哪个回调 |
| `MOJIA_FORCE_REDRAW_MS` / `GDK_DEBUG=gl-disable` | 两个一变量实验，快速切分嫌疑 |
| `boot-check.sh` 13 项 | 一条命令给出 PASS/FAIL |

以前"桌面冻住"只能靠人形容"时钟不动了"，现在一条命令能把范围缩到一格。

---

## 90. 多输出自检：`scripts/multioutput-check.sh`

多输出这条路（§77–§79）全是**单屏回归**，双屏从来没验过。插上第二块屏之后：

```sh
cd ~/workspace/mojia && scripts/multioutput-check.sh
```

六项，都从日志判定（ASCII，最后一行 `RESULT: PASS/FAIL`）：

| 检查 | 判据 |
|---|---|
| 两块屏都接管 | `输出已接管并映射到 space` ×≥2 |
| 桌面**变宽**（不是镜像） | `desktop_width` > 最宽的单块屏 |
| 每块屏一个面板 | `提升为 Shell 组件 role="panel"` ×≥2 且 Shell `monitors=2` |
| 面板各按各的宽度提交 | 两个 panel 的 `client_w` 不同（3840 / 1920）|
| 每屏配置落地 | `显示器配置已应用 outputs=2` |
| 多输出下帧还在动 | 心跳 `frames` 两次采样递增 |

第一条就是"镜像 vs 扩展"的分水岭：`desktop_width` 必须**大于**单块屏最宽的那个，
等于它就是叠在 (0,0) 的镜像（§77 之前的行为）。

脚本支持 `MOUT_VERDICT_ONLY=1 MOJIA_LOG_FILE=<日志>` 离线复看 —— 和
`boot-check.sh` 一样，两份手工日志（双屏 / 单屏）验证过判定分支。

---

## 91. 没有第二块显示器时怎么验多输出：`MOJIA_VIRTUAL_OUTPUT`

多输出那条链（§77–§79：每屏工作区、每屏一个面板、每屏独立配置）在只有一台
显示器时完全没法验。所以给嵌套后端加了一个**只给自检用的虚拟输出**：

```sh
MOJIA_VIRTUAL_OUTPUT=1920x1080 \
  ./target/debug/mojia-comp --socket vt --shell
```

它做了什么：

- 造一个真的 `Output`（`wl_output` + `zxdg_output` 事件都是真的），映射到 `(1280, 0)`
- **没有 scanout**：画不到宿主窗口上（所以你看不到第二块屏的画面）
- Shell 的 GDK 会看到 `monitors=2` → 建第二个面板；合成器按多输出逻辑把它摆到
  `x=1280`；每屏配置下发也变成 `outputs=2`

实测（xvfb）：

```
输出已映射到 space connector="mojia-0" width=1280 height=800
输出已接管并映射到 space（虚拟输出，仅供自检） connector="VIRTUAL-1" width=1920 height=1080
多输出：桌面已加宽 outputs=2 position_x=1280 desktop_width=3200
提升为 Shell 组件 role="panel" output="mojia-0"         rect=1280x34+0+0
提升为 Shell 组件 role="panel" output="mojia-virtual-1" rect=1920x34+1280+0
组件已按尺寸提交 role="panel" client_w=1920   ← 两块面板各按各的宽度提交
组件已按尺寸提交 role="panel" client_w=1280
显示器配置已应用 outputs=2
Shell 心跳 ... monitors=2 panels=2 gtk=mojia-0=1280x38 mapped=true,...
```

`scripts/multioutput-check.sh` 的六项判定对着这份日志跑是 **PASS**，
脚本会额外提示"这次用的是虚拟输出，真·双屏仍需硬件"。

**能验**：窗口归属（`output_area_for`）、每屏工作区（面板/Dock 只扣自己那块屏）、
每屏一个面板的创建/布局/提交、每屏独立配置的解析与下发。
**不能验**：第二块屏的真实 scanout、拔插、`wlr-randr` 排左右。
