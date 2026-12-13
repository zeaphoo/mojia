# 21 · 浏览器（mojia-web）：方案与实施计划

> 状态：**规划中**（没有产品代码）。本机已跑通两个探针：一个手写 FFI（结论：**不需要**走这条路），
> 一个用官方 `webkit6` 绑定（结论：**整条链路都通，能出像素**）。证据在 §2.3。
>
> 相关：`docs/01-analysis.md` §4 曾把"自己的浏览器"列为非目标；这是一次**有边界的反转**，
> 边界同终端（[docs/19](19-terminal-plan.md)）、文件管理器（[docs/20](20-file-manager-plan.md)）：
> **只做"外壳 + 引擎宿主"，不自研排版引擎、不自研 JS 引擎**。

## 0. 结论先行

| # | 决策 | 一句话理由 |
|---|---|---|
| 1 | 引擎 = **WebKitGTK 6.0**（GTK4 API），本机 2.52.6 | 唯一"能跑现代网站 + 许可干净（LGPL/BSD）+ 与 GTK4 同源"的引擎；§2 |
| 2 | 绑定 = **`webkit6 = "0.6"`**（gtk-rs 官方，MIT） | 它的 `gtk4 ^0.11 / glib ^0.22` 与本仓库**完全对齐**，不会有第二份 GTK；§2.2 |
| 3 | 系统依赖 = 免 root 抽 `libwebkitgtk-6.0-dev` 的 `.pc`（脚本化，§2.4） | 本机没装 dev 包 → `pkg-config webkitgtk-6.0` 失败 → `webkit6-sys` 编译期报错；抽出来就好，不需要 root |
| 4 | UI = **GTK4 4.12 + 手写 CSS**，不用 libadwaita；**横排标签栏**（不做竖排） | 与仓库其余部分一致；本机没有 adw dev 头（docs/19 §2 论证过） |
| 5 | 架构 = **core（纯逻辑）/ engine（webkit6）/ ui（GTK4）**，依赖纪律同 `mojia-files` | `webkit6` 只许出现在 engine；core 零 GTK、可无显示单测；engine 层是**安全代码**（无需自己写 unsafe） |
| 6 | UI 形态 = **横排标签 + 标签组 + 平铺分屏 + 侧栏面板 + 命令面板** | 保留 Vivaldi 的"分组/平铺/侧栏/命令"，去掉竖排与工作区（见 §5.2） |
| 7 | 进程模型 = 单实例 `GtkApplication`；多进程由 WebKit 自己管 | 我们**不**自研进程模型（§3） |
| 8 | 历史 = **SQLite**（`rusqlite` + `bundled`） | 10 万条以上还要"边输边补全"，JSON 全量加载撑不住；§6 |

> 前一版设计这里写的是"自写 ~500 行 mini-sys"。**那是错的**，原因见 §2.3 的"修正记录"。

## 1. 需求

| 维度 | 要什么 |
|---|---|
| 功能 | 多窗口 / 多标签 / **标签组** / **平铺分屏** / 地址栏补全 / 书签 / 历史 / 下载 / 查找 / 缩放 / 打印 / DevTools / 隐私窗口 |
| 形态 | 对着 Vivaldi 抄骨架，但**标签栏横排**：标签组、侧栏面板（书签/下载/历史/笔记）、快速命令（F2）、状态栏 |
| 可移植 | 任意带 GTK4 ≥ 4.12 + WebKitGTK 6.0 ≥ 2.44 的发行版能编译能跑；不依赖 mojia 合成器私有协议，只**可选**增强 |
| 可维护 | URL 判定/补全/会话/标签组/命令/手势 全是**纯函数**，能 `cargo test`；UI 层薄；engine 层只有一份 WebKit 知识 |
| 安全 | 权限默认拒绝、下载要确认、外链不在内部打开、隐私窗口用临时网络会话 |
| 明确不做 | 自研排版/JS/网络栈、同步账号、邮件/日历/RSS、扩展商店、内置 VPN、密码管理器（只调 libsecret 存，不自研） |

为什么现在做：终端（T3）与文件管理器（F6）已"日常可用"，桌面上缺的**最后一块日常软件**就是浏览器。
"浏览器"这个词的重量几乎全在引擎里，我们只写外壳 —— 与写终端（VTE 宿主）是同一类活。

## 2. 引擎与绑定

### 2.1 四个候选

| 方案 | 形态 | 语言/许可 | 我们还得写 | 判断 |
|---|---|---|---|---|
| **WebKitGTK 6.0 + `webkit6`** | GTK4 控件 `WebKit.WebView`，成套：网络、解析、排版、JS、GPU 合成、下载、权限 | C/C++ + Rust 绑定 / **LGPL-2.1+ / BSD / MIT** | 只写外壳 | ✅ **选它（已端到端跑通）** |
| WebKitGTK 4.1 + `webkit2gtk` | 同一份引擎的 **GTK3 API**，绑定现成 | 同上 | 外壳，但整个 UI 得退回 GTK3 | ❌ 仓库全是 GTK4；GTK3 下没有 libadwaita、没有 GTK4 的 `ListView`/手势，且两套 GTK 不能同进程 |
| Servo + Verso | 纯 Rust 引擎 + 自带外壳 | Rust / MPL-2.0 | 兼容性工作 | ⚠️ 长期最有前途，现在还到不了"能跑日常站点"；接口留好了（§4.2） |
| CEF / Chromium / QtWebEngine | 嵌 Blink | C++ / BSD / LGPL | 90MB+ 二进制 + 胶水 + 打包（Qt 还要把 Qt 拖进来） | ❌ 与"单仓库 `cargo build` 全绿"的工程模型冲突 |
| 自研引擎 | —— | —— | 排版/JS/网络/GPU 十年 | ❌ 非目标（§12） |

### 2.2 两个 API 变体 + 三个 crate 名，别搞混

| 层 | GTK3 版 | **GTK4 版（我们要的）** |
|---|---|---|
| 运行库 | `libwebkit2gtk-4.1.so.0` | `libwebkitgtk-6.0.so.4` |
| `pkg-config` | `webkit2gtk-4.1` | `webkitgtk-6.0` |
| GObject 命名空间 | `WebKit2` | `WebKit` |
| Rust 绑定 | `webkit2gtk = "2.0"`（依赖 **`gtk 0.18` = GTK3**） | **`webkit6 = "0.6"`**（依赖 `gtk4 0.11` / `glib 0.22`） |

> `webkit2gtk-4.1` 里的 "4.1" 是 **WebKit 的 API 版本**，不是 GTK 版本；`webkitgtk-6.0` 里的 "6.0"
> 才是"给 GTK4 用的那套"。装错了的症状是"编译过了，但控件和窗口不在一个 toolkit 里"（永远嵌不进去）。

`webkit6 0.6.1` 的依赖（从 crate 的 `Cargo.toml` 里读出来的，不是猜的；`cargo tree` 实测解析结果同名）：

```
webkit6 0.6.1 → gtk4 0.11 · gdk4 0.11 · glib 0.22 · gio 0.22
                soup3 0.9 · javascriptcore6 0.6 · webkit6-sys 0.6
```

等于 `mojia-terminal`/`mojia-files` 用的那套（`gtk4 0.11.5` / `glib 0.22.11`）→ **依赖树里只有一份 GTK4**。
`webkit6-sys` 用 `system-deps` 只校验 `webkitgtk-6.0`，并且代码里是**预生成绑定**（`build.rs` 里没有 bindgen，
只有 `system_deps::Config::probe()`）；feature 档位 `v2_42 / v2_44 / … / v2_52` 把版本下限从 **2.40** 往上抬。
我们用 `v2_44`。

### 2.3 本机实测（含一条"修正记录"）

**修正记录（重要）**：前一版设计写"GTK4 版 WebKit 没有 Rust 绑定，只能自写 mini-sys"，
理由是"本机 cargo 缓存里没有绑定 + `pkg-config webkitgtk-6.0` 失败"。
**这个结论是错的**，错在两处：①把"离线缓存里没有"当成了"crates.io 上没有"（本机其实能联网）；
②把"缺 dev 包"当成了"缺绑定"。真相是：

| 检查 | 命令 | 结果 |
|---|---|---|
| 绑定**存在** | `curl -sI https://static.crates.io/crates/webkit6/webkit6-0.6.1.crate` | ✅ **HTTP 200**（gtk-rs 官方，仓库 `gitlab.gnome.org/World/Rust/webkit6-rs`，MIT） |
| 版本对齐 | `webkit6 0.6.1` 的 `Cargo.toml` | ✅ `gtk4 ^0.11 / glib ^0.22`，与仓库一致 |
| rustc 要求 | `edition = "2024"` | ⚠️ 需要 **rustc ≥ 1.85**（本机 1.97.1）；workspace 里给这个 member 单独写 `rust-version = "1.85"` |
| 缺的是**开发文件** | `pkg-config --modversion webkitgtk-6.0` | ❌ 本机只有运行库 `libwebkitgtk-6.0.so.4`（WebKit **2.52.6**），没有 `.pc` |
| 免 root 补齐 | `apt-get download libwebkitgtk-6.0-dev libjavascriptcoregtk-6.0-dev` + `dpkg -x` | ✅ 两个包共 237KB；改 `.pc` 的 `prefix` + 补两个 `.so` 软链后 `pkg-config` 正常（§2.4） |
| **本机现状（W0 期间）** | `pkg-config --modversion webkitgtk-6.0` | ✅ **已装 `libwebkitgtk-6.0-dev` 2.52.6**，`cargo build` 直接通过，脚本退化成"别的机器上的兜底" |
| **端到端跑通** | `cargo build` + 加载 `https://example.com/` | ✅ 标题 `Example Domain`、进度 0.1→1.0、**截图里是真实页面**（含中日韩与 RTL 字体） |
| 运行期环境 | 不加环境变量 | ❌ 引擎初始化直接 `Could not create GBM EGL display: EGL_NOT_INITIALIZED. Aborting`（这颗 NVIDIA 没有 GBM/EGL） |
| 同上，加 `WEBKIT_DISABLE_DMABUF_RENDERER=1` | | ✅ 正常渲染（GTK4 自己也会退回 cairo renderer，见日志里的 `Gsk-Message: Failed to realize renderer … 无法创建 GL 上下文`） |
| 网络 | `crates.io` / `cn.archive.ubuntu.com` | ✅ 都能连（README 里"本机当前无外网"那句已过期） |

顺带解释了另一件事：之前那个**手写 dlopen 探针白屏**（第一版设计里记成了"环境限制"），
实际上是那次实验自己作的（设了 `hardware-acceleration-policy=NEVER` 等组合）。
**同一台机器、同一个 `.so`、用 `webkit6` crate 就能出像素** → 绑定层与渲染环境都不是风险项了。

### 2.4 系统依赖：两条路，脚本化（本机已走第 1 条）

1. **有 root**（正常发行版用户）：

   ```bash
   sudo apt install libwebkitgtk-6.0-dev     # Debian/Ubuntu
   sudo dnf install webkitgtk6.0-devel       # Fedora
   ```
2. **没有 root**（开发机沙箱、CI）：`scripts/setup-web-deps.sh` 做下面这件事（已实测，本机没装 dev 包时就是这么跑通的；装了之后脚本自己会跳过）：

   ```bash
   D=~/.local/mojia-webkit6; mkdir -p "$D/deb" && cd "$D/deb"
   apt-get download libwebkitgtk-6.0-dev libjavascriptcoregtk-6.0-dev
   for f in *.deb; do dpkg -x "$f" "$D/root"; done
   L="$D/root/usr/lib/x86_64-linux-gnu"
   # dev 包里的 .so 是"指向 .so.N 的软链"，指向的本体在系统目录 → 补一根直接指向本体的软链
   ln -sf /usr/lib/x86_64-linux-gnu/libwebkitgtk-6.0.so.4 "$L/"
   ln -sf /usr/lib/x86_64-linux-gnu/libjavascriptcoregtk-6.0.so.1 "$L/"
   # .pc 里的 prefix 还是 /usr（头文件在 /usr/include 但没装）→ 改成解压目录
   sed -i "s|^prefix=/usr|prefix=$D/root/usr|; s|^libdir=.*|libdir=$L|" "$L"/pkgconfig/*.pc
   ```

   然后 `export PKG_CONFIG_PATH="$L/pkgconfig:$PKG_CONFIG_PATH"`（写进 `scripts/env.sh` 的同类位置）。
   顺手提醒：`webkit6-sys` 用的是**预生成绑定**（不跑 bindgen），所以严格说只要 `.pc` 能找到、
   `-lwebkitgtk-6.0` 能解析就够；但两个 dev 包一共 237KB，没必要省。

### 2.5 可移植档位

| 档位 | 系统依赖 | crate feature | 能力 |
|---|---|---|---|
| **推荐档**（默认） | GTK ≥ 4.12、WebKitGTK 6.0 ≥ **2.44** | `webkit6 = { version = "0.6", features = ["v2_44"] }` | 全功能：`NetworkSession::new_ephemeral`、`WebView::snapshot`、`hardware-acceleration-policy` |
| **兼容档** | GTK ≥ 4.12、WebKitGTK 6.0 ≥ **2.40** | `features = []`（sys 的基线就是 2.40） | 缺 `v2_44+` 的几个新 API：隐私窗口退化成"独立数据目录 + 退出清目录"，缩略图退化成标题首字母 |

两档差异只允许出现在 `mojia-web-engine/src/compat.rs` 一处，别把 `cfg` 撒满仓库。
`webkit6-sys` 用 `system-deps` 在**编译期**校验 `pkg-config webkitgtk-6.0 >= 2.40`（feature 档抬得更高），
装不到就报错，比运行期崩好 —— 错误信息里要提示"跑 `scripts/setup-web-deps.sh`"。

## 3. 进程与线程模型

```
┌───────────────────────── mojia-web（我们，单进程，GTK 主线程）─────────────────────────┐
│ GtkApplication (org.mojia.Web)                                                        │
│   ├─ Window 1 ─ TabBar(横排) / UrlBar / PaneArea / Sidebar / StatusBar                │
│   │    └─ PaneArea → SplitNode 树 → 叶子 = Tab → WebKit.WebView（每标签一个 view）      │
│   └─ Window 2 ─ …                                                                     │
│ core: Tab/Group/Session/Omnibox/Command/Gesture（纯逻辑，无 GTK）                       │
└──────────────────────────────────────┬────────────────────────────────────────────────┘
                                       │ 引擎内部 socket
        ┌──────────────────────────────┴──────────────────────────────┐
   ┌────▼─────────────┐        ┌──────────────────┐        ┌──────────▼─────────┐
   │ WebKitWebProcess │◄──────►│ WebKitWebProcess │        │ WebKitNetworkProcess│
   │ （页面 A 的 DOM） │  IPC   │ （站点隔离/进程池）│       │ （HTTP/TLS/缓存）   │
   └──────────────────┘        └──────────────────┘        └────────────────────┘
```

要记住的六件事：

1. **渲染/合成不归我们**：页面在 WebProcess 里排版光栅化，UIProcess 只合成图层；
   GTK4 的 `snapshot()` 拿到的就是合成好的纹理 —— 我们**不做自绘 web 内容**。
2. **标签 ≠ 进程**：WebKit 自己决定 WebProcess 的复用与隔离（`ps` 里看到一两个 WebProcess 是正常的）。
   "标签休眠"只能**销毁 view**，不能指定进程。
3. **一切 WebKit 调用只能在 GTK 主线程**（GObject 不是线程安全的）。core 里的重活（历史查询）走
   `async-channel` + 后台线程，结果回主线程 —— 与 `mojia-files` 的 reader 线程同款。
4. **不做常驻守护**：一个 `GtkApplication` 管所有窗口，`--new-window` / `--new-tab` 走 GApplication
   单实例转发（`--new-window` / `--new-tab` 走 GApplication）。**注意**：`.desktop` 里**不写**
   `DBusActivatable=true` —— 见 `docs/20` §9.3 的说明，没有 `.service` + `::open` 处理时它是负资产。
5. **空闲 CPU = 0** 是硬指标：没有轮询定时器；进度条信号驱动；动画用 `gtk::Revealer` + 一次性
   `frame-clock` tween（不用 libadwaita，就没有 `AdwAnimation`）。
6. **崩溃隔离**：`web-process-terminated` → 在该标签位置显示"页面崩溃，重新加载"，不影响其它标签。

## 4. 架构

### 4.1 crate 划分：**webkit6 只在 engine**

```
crates/
  mojia-web-core/     纯逻辑，零 GTK：
                      url 判定与规范化 / omnibox 补全打分 / 标签与标签组 / 分屏树(SplitNode) /
                      会话序列化与恢复 / 命令注册表与解析 / 键位表 / 鼠标手势状态机 /
                      书签 / 历史 schema 与查询（SQL 也在这里，但不碰 rusqlite 连接）/
                      下载文件名分配 / 权限记忆
  mojia-web-engine/   唯一允许 use webkit6 的地方：
                      Engine trait / WebKitEngine（安全代码，约 300 行）/ StubEngine / compat.rs
  mojia-web/          唯一允许写 GTK 的地方：bin: mojia-web
                      window / tabbar / urlbar / panel / statusbar / command palette / 主题 CSS
```

依赖纪律（和 `mojia-files` 一样，一条 `grep` 就能验收）：

```bash
# 1) UI 层不许碰引擎实现
grep -rn 'webkit6' crates/mojia-web/src | grep -v 'mojia_web_engine'   # 必须为空
# 2) 引擎层不许碰 GTK 控件（gdk/glib 可以，WebKit 本来就要）
grep -rn 'gtk::' crates/mojia-web-engine/src                          # 必须为空
# 3) core 层不许碰 GTK，也不许碰 sqlite 连接（只有 SQL 文本）
grep -rn -e 'gtk::' -e 'rusqlite' crates/mojia-web-core/src           # 必须为空
# 4) 只有 UI 层可用 unsafe（理想情况：0 处）
grep -rn 'unsafe' crates/mojia-web-engine/src crates/mojia-web-core/src
```

### 4.2 Engine trait（双实现：真引擎 + stub，后者是为了能无头测）

```rust
// mojia-web-engine/src/lib.rs（示意）
pub trait Engine {
    fn new_tab(&mut self, profile: Profile) -> TabId;
    fn close_tab(&mut self, tab: TabId);
    fn navigate(&mut self, tab: TabId, url: &Uri);
    fn load_html(&mut self, tab: TabId, html: &str, base: Option<&Uri>);
    fn back_forward(&mut self, tab: TabId, delta: i32);
    fn reload(&mut self, tab: TabId, bypass_cache: bool);
    fn stop(&mut self, tab: TabId);
    fn set_zoom(&mut self, tab: TabId, factor: f64);
    fn find(&mut self, tab: TabId, text: &str, forward: bool) -> FindState;
    fn eval(&mut self, tab: TabId, js: &str);
    fn download(&mut self, tab: TabId, url: &Uri);
    fn snapshot(&mut self, tab: TabId) -> Option<RgbaImage>;   // 标签缩略图（悬停用）
    fn focus(&mut self, tab: TabId);
    fn widget(&self, tab: TabId) -> gtk::Widget;               // 嵌进 GtkBox/Paned 用
    fn events(&self) -> Receiver<EngineEvent>;
}

pub enum EngineEvent {
    LoadChanged  { tab: TabId, state: LoadState },       // started/redirected/committed/finished
    TitleChanged { tab: TabId, title: String },
    UriChanged   { tab: TabId, uri: String },
    Progress     { tab: TabId, fraction: f64 },
    FaviconChanged { tab: TabId, icon: Option<Vec<u8>> },
    NewWindowRequested { from: TabId, uri: String },     // → core 决定：新标签 / 新窗口 / 入组
    DecideNavigation   { tab: TabId, uri: String, kind: NavKind },
    DownloadRequested  { url: String, suggested: String },
    PermissionRequested { origin: String, kind: PermissionKind },
    Crashed { tab: TabId },
}
```

- `WebKitEngine`：把 `webkit6` 的信号翻译成 `EngineEvent`（`connect_load_changed` / `connect_create` /
  `connect_decide_policy` / `connect_permission_request` / `connect_download_started` …），
  全部是**安全代码**，不需要自己写一行 `unsafe`。
- **`StubEngine`**（`--engine stub`）：每个标签返回一个显示假页面的 `GtkWidget`，事件由命令行注入。
  用途：①无显示器 CI 里跑 UI 回归；②`cargo test -p mojia-web` 能测"切标签/分屏/命令面板"；
  ③排查"是引擎的锅还是我们 UI 的锅"。窗口标题带 `[stub]`，`--help` 里显眼，避免误判。
- 换引擎（比如将来 Verso）只需要再写一个实现 —— 但**别为抽象而抽象**：这个 trait 的首要理由是
  "让 UI 能在没有 WebKit 的环境里被测"。

### 4.3 数据模型（core，全部可序列化）

```rust
pub struct Session { windows: Vec<Window>, active: usize }

pub struct Window {
    tabs:  TabStrip,          // 顺序 + 固定区 + 组
    panes: PaneNode,          // 分屏树（§5.5）
    active_pane: PaneId,
    sidebar: SidebarState,
}

pub struct TabStrip { items: Vec<StripItem> }              // 横排：一个线性列表就够
pub enum StripItem  { Single(TabId), Group(TabGroup) }     // 组出现在条上的位置 = 组的锚点位置

pub struct TabGroup { id: GroupId, name: Option<String>, color: GroupColor,
                      collapsed: bool, tabs: Vec<TabId> }   // **只有两级**：组 → 标签

pub struct Tab { id: TabId, url: Uri, title: String, pinned: bool,
                 muted: bool, discarded: bool, last_active: Timestamp }

pub enum PaneNode { Leaf(StripItem), Split { axis: Axis, ratio: f32,
                                            a: Box<PaneNode>, b: Box<PaneNode> } }
```

三条不变量（core 里用 property-style 测试守着）：

1. `TabStrip` 里每个 `TabId` 出现**恰好一次**；`PaneNode` 的叶子都指向存在的 `StripItem`；
2. 关掉组里最后一个标签 → 组消失；组只剩一个标签 → 自动解散成普通标签（设置项，默认开）；
3. `ratio` 永远在 `0.1..=0.9`（拖到边是**折叠**，单独用一个 flag 表示，不靠 `ratio` 表达 0/1）。

### 4.4 数据流：一次"地址栏回车"

```
GtkEntry activate(ui)
  → core::omnibox::classify(input) -> Action::{Navigate(Uri) | Search(engine, q) | Command(..) | Local(path)}
  → core::session::tab_for_navigation(active, action) -> (TabId, Placement)  // 复用/新标签/入组
  → Engine::navigate(tab, url)                                             // engine 层
  → WebKit 信号 → EngineEvent 流 → core 更新 Tab → ui 刷新 TabBar / UrlBar
```

关键：**"新标签还是复用当前标签、要不要入组"是 core 的决定**（浏览器之间的行为差异几乎都在这里），
engine 只负责"把这个 URL 喂给那个 view"。

## 5. UI 设计

### 5.1 布局拆解（横排标签）

> **已落地（W0/W1）**：第一排 = 标签页块（在 `GtkHeaderBar` 里，窗口按钮同排，可拖动），
> 第二排 = 工具栏（后退/前进/刷新 + 地址栏），下面才是页面区与状态栏。见 §16.1 的截图描述。

```
┌───────────────────────────────────────────────────────────────────────────────────┐
│ [▾组1]  [A][B]  │ [C]│ [D][E] │ [+]            ← tab strip（可滚动 + 溢出箭头）   │
├───────────────────────────────────────────────────────────────────────────────────┤
│ [◀][▶][⟳] [ 地址栏 / 搜索 ························ ] [☆][⤓][⛶][⋯]                │  toolbar
├──────┬────────────────────────────────────────────────────────────────────────────┤
│ 面板 │ pane 1（tab A）                  │ pane 2（tab B）                          │
│ 书签 │                                  │                                          │
│ 下载 │                                  │                                          │
│ 历史 │                                  │                                          │
│ 笔记 │                                  │                                          │
├──────┴────────────────────────────────────────────────────────────────────────────┤
│ 状态栏：链接地址 / 加载进度 / 缩放 / 隐私窗口标记                                  │
└───────────────────────────────────────────────────────────────────────────────────┘
```

### 5.2 Vivaldi 功能对照：抄什么、不抄什么

| Vivaldi 功能 | 我们 | 理由 |
|---|---|---|
| 垂直标签栏 | ❌ **不做**（你的决定） | 横排对绝大多数用户更熟；也省掉"悬停浮层展开"那一堆边界 |
| **标签栈 Tab Stacks** | ✅ **已落地**：横排**标签组**（色片 + 组头 + 可折叠；▾ 菜单里改名/改色/关闭/解散） | 分组是真需求；横排下用"组头 + 下拉"表达，不做树 |
| **平铺分屏 Tab Tiling** | ✅ `PaneNode` 二叉树 | 拖到 pane 边缘分割；grid 用"先横后竖"两步拖出来 |
| **侧栏面板**（书签/下载/历史/笔记） | ✅ **已落地 4 个**（书签 JSON / 历史 SQLite / 下载进度 / 笔记 md） | Qt 式 web panel 不做 |
| **快速命令 F2** | ✅ **已落地** | 同一张命令表喂键盘、面板、按钮、手势（W6） |
| **鼠标手势** | ⚠️ W6（默认关） | 状态机在 core，可单测；默认关是怕误触 |
| **快速拨号** | ✅ **已落地**：真正的 `mojia://start` 协议（不是 `load_html` 临时方案），另有 `mojia://about` | 内部页走 `WebContext::register_uri_scheme` |
| **标签休眠** | ✅ W6 | 销毁 view、保留元数据 + 快照 |
| **页面主题色** | ✅ W5 | `<meta name=theme-color>` → 状态栏/工具栏染色（保守，不做全窗染色） |
| **标签栏位置可配（顶/底/左/右）** | ❌ 只做顶部 | 配置项爆炸收益低 |
| **双标签栏 / 多层标签** | ❌ | 同上 |
| **工作区/标签栈绑工作区** | ❌ **不做**（你的决定） | 浏览器不该和窗口管理器的概念耦合 |
| **邮件 / 日历 / RSS** | ❌ | 不是浏览器的事 |
| **同步账号 / 扩展商店** | ❌ | 需要服务端；扩展先只做用户脚本注入 |
| **链式命令 Command Chains** | ⚠️ W6+ | 数据模型先留（命令可带参、可串），UI 后做 |
| **分屏同步滚动** | ❌ | 没有对外 API，得注入 JS，副作用大于收益 |

### 5.3 横排标签栏细节（决定成败的十条）

| 参数 | 取值 | 备注 |
|---|---|---|
| 高度 | 36px（紧凑 30px） | 与 GTK4 `Notebook`/`ListView` 的行高一致 |
| 宽度策略 | **已落地**：12–20 字符的自适应宽度 + `set_size_request(176, -1)` 下限；放不下就横向滚动 | 不做 Chrome 那种"无限缩小到 30px"的无障碍灾难；W2 再补"低于 140px 只显 favicon" |
| 溢出 | **已落地**：`GtkScrolledWindow` 横向滚动（不压缩、不换行）；W2 补滚轮横滚与"切标签时自动滚到可见" | 滚轮横滚要 `EventControllerScroll` 拦 |
| 固定标签 | 只显 favicon，宽 40px，恒在最左，不可排序进组 | 不可关闭（要关先取消固定） |
| 组 | 色片（6 色）+ 可编辑名字；折叠成胶囊「3 ▸」；点胶囊弹 popover 列表 | 组只有两级，不做嵌套组 |
| 组锚点 | 组在条上的位置 = 第一个子标签的位置；拖出所有子标签则组消失 | 这就是"横排版的标签栈" |
| 新建 | 最后一个标签右侧的 `+`，跟随滚动 | 双击条空白处也新建 |
| 关闭 | 悬停/当前标签常显关闭按钮；中键关闭 | `Ctrl+Shift+T` 撤销栈保留 10 个 |
| 拖拽 | 同层排序 / 拖入组 / 拖出组 / 拖出窗口（新窗口）/ 拖到 pane 边缘（分屏） | 命中区计算全在 core |
| 缩略图 | 悬停 400ms 弹 popover 显示 `snapshot` | W6；默认关（有性能代价） |
| 标签搜索 | `Ctrl+Shift+E` 浮层（fuzzy 匹配标题/URL，可切"只看本组"） | Vivaldi 的 killer feature，成本极低 |
| 右键菜单 | 关闭/关闭其它/关闭右侧/新建成组/加入组/固定/静音/复制 URL/分离到新窗口 | —— |

### 5.4 标签组的语义（对齐 Chrome 的组 + Vivaldi 的栈）

- 新建标签时若来源是组内标签的链接 → 默认入**同一组**（设置可关）。
- 组状态（名字/颜色/折叠）随会话持久化；折叠状态**不入历史**、只入会话。
- 关组 = 关所有子标签（> 3 个要确认）；**允许"一个标签的组"**（Chrome 也这样，否则 `Ctrl+Shift+G` 会立刻解散）；
  组里 0 个标签时才自动删除。
- 折叠的组：成员标签不占标签条位置；`Ctrl+Tab` 会跳过它们；把某个成员激活（标签搜索/组菜单）会自动展开组。
- 组的颜色是"标签底色 + 4px 顶边"，不染整行（横排下整行染色会盖掉当前标签的区分度）。

### 5.5 左右分屏（Firefox Split View；**已落地**）

**只做左右两栏，不做上下、不做田字、不做 `PaneNode` 树。** 收窄的原因很直白：
"要同时看两个页面"是真需求，而上下分屏/嵌套分割带来的是命中区、比例嵌套、折叠恢复一整串复杂度，
收益远小于成本；真要上下排布，开两个窗口更省事（桌面本来就有窗口平铺）。

```
┌───────────────────────────────┬───────────────────────────────┐
│  左栏：标签 A 的页面           │  右栏：标签 B 的页面           │
│                               │        （蓝框 = 焦点栏）       │
└───────────────────────────────┴───────────────────────────────┘
```

模型（`core::splitview`，两栏 + 比例 + 焦点，10 个单测）：

```rust
pub struct SplitView { pub left: TabId, pub right: TabId, pub ratio: f64, pub focus: Side }
```

- 不变量：`left != right`；`ratio ∈ 0.2..=0.8`（拖到边框也不会把一栏拖没）；
  任一栏的标签被关掉 → 分屏结束，另一栏回到整页；
- 标签条仍然只有一根；分屏里的两栏**共用**标签条，没有"每栏一个标签条"（否则同一标签出现在两处）。

交互（都是实测过的）：

| 操作 | 结果 |
|---|---|
| 标签右键 →「在左侧/右侧分屏」 | 这一栏放被点的标签，另一栏放当前标签 |
| `Ctrl+Shift+S` | 进入/退出分屏（只有 1 个标签时会自动开一个起始页放另一栏） |
| 点某一栏 / `Ctrl+Shift+←`、`Ctrl+Shift+→` | 焦点切到那一栏（蓝框跟着走，地址栏/标题跟着切） |
| 拖中间分隔条 | 调比例（实时写进会话，重开还是这个比例） |
| 在分屏状态下点第三个标签 | **换掉焦点那一栏**的页面（Firefox 的行为），标签不丢 |
| 关掉分屏里的标签 / `Ctrl+W` | 分屏结束，另一栏回到整页 |
| 关窗再开 | 分屏两栏、比例、焦点栏都从 `session.json` 恢复 |

### 5.6 侧栏面板（4 个）

| 面板 | 数据源 | 交互 |
|---|---|---|
| 书签 | `bookmarks.json` | 树形、拖拽排序、右键编辑、地址栏 ☆ 添加 |
| 下载 | 内存 + `downloads.json` | 进度/取消/重试/"在文件夹中显示"（调 `org.freedesktop.FileManager1`，`mojia-files` 已实现） |
| 历史 | `history.sqlite` | 按天分组 + 搜索 + 删除单条/区间 |
| 笔记 | `~/.local/share/mojia/web/notes/*.md` | 纯文本 + Markdown 预览；"选区存为笔记"（需注入 JS，W4） |

侧栏位置：左/右/浮层三态，宽度可拖（180–480），存 `config.toml`。

### 5.7 地址栏语义（core 纯函数，必须有一打测试）

`classify_input(&str, &SearchEngines) -> Action`：

| 输入长相 | 判定 | 动作 |
|---|---|---|
| 含 `://` 且 scheme 在白名单（http/https/file/about/mojia） | URL | 直接导航 |
| 含 `://` 但 scheme 未知（`javascript:` 等） | 搜索（带提示） | 防粘贴注入 |
| `localhost` / `127.0.0.1` / `::1` / 带端口 | URL（补 `http://`） | 开发常用 |
| `mailto:` / `magnet:` | 交给系统（`gio::AppInfo`） | 不在内部打开 |
| 含空格的路径（`/home/a/b c`、`~/x`） | `file://`（`~` 展开 + percent-encode） | 本地文件 |
| 形如域名（含 `.`、无空格、TLD 合法） | URL（补 `https://`，失败再降级问一句） | —— |
| 其它 | 搜索 | 当前搜索引擎 |

补全 `omnibox::suggest`：输入 ≥3 字符开始；来源 = 已开标签（权重 4）/ 书签（3）/ 历史（frecency）；
打分与排序是纯函数、稳定、有 20+ 单测。**不做**边输边发请求（搜索建议默认关）。

### 5.8 命令系统 / 键位 / 手势

```rust
pub struct Command { pub id: &'static str, pub title: &'static str,
                     pub args: ArgsSpec, pub key: Option<KeyChord> }
// ("tab.new", "新建标签", None, "<Ctrl>t")  ("group.new_from_selection", "把选中的标签成组", None, None)
```

- 解析 `core::command::parse("<Ctrl>Shift+t")` → `KeyChord`（修饰键顺序无关、大小写无关），有单测。
- 执行：`ui` 收到 chord → 查表 → 调 `Engine` / `core` / `ui` handler；键位表可由 `config.toml` 覆盖。
- 手势：`core::gesture::Machine`（`(state, dir) -> (state, Option<Command>)`），默认集
  `L→后退 / R→前进 / DR→关标签 / UD→新标签`；默认关，`config.toml` 里开。

### 5.9 主题

- CSS 变量集中在一个 `style.css`：`--mojia-bg / --fg / --accent / --tab-active-bg / --group-1..6`。
- 深浅色读 `gio::Settings("org.gnome.desktop.interface").color-scheme`（`mojia-terminal` 已这么做），
  不读 `GTK_THEME`（不可靠）。
- 页面 accent 的坑：`theme-color` 可以是任意 CSS 颜色，直接染 UI 会出现对比度不足；
  规则：只在已通过对比度检查的深浅两档里应用，否则丢弃；用 `blake3(origin+color)` 做缓存 key。

### 5.10 三个"和 mojia 桌面联动"的想法（不含工作区）

1. **标签进 Overview**：实现只读的 `org.mojia.Web.Tabs`（D-Bus：列表 + `Activate(tab_id)`），
   `mojia-shell` 的 Overview 搜索能搜到**打开的标签**并切过去（现在只能搜窗口）。
2. **复用几何层**：pane 拖拽的"边缘 20% 命中区"就是 `mojia-geom` 的 `Rect::contains` / 边缘距离那套
   纯数学（零依赖）；吸附*策略*在 `mojia-wm`，core **只依赖 `mojia-geom`**，不依赖 `mojia-wm`。
3. **看视频不锁屏**：把 `is-playing-audio` / 页面活跃度接到合成器的 `idle-inhibit`（docs/17 已实现）。
   浏览器是最需要这条协议的应用；GNOME Web 在这件事上依赖 portal，我们是自己人，可以更稳。

## 6. 数据与存储

XDG 路径（`MOJIA_WEB_HOME` 可整体重定向 —— 测试用）：

| 内容 | 路径 | 格式 | 理由 |
|---|---|---|---|
| 配置 | `~/.config/mojia/web/config.toml` | TOML（首次运行写带注释的模板） | 可 diff、可手改；目前只有 `[downloads] ask/dir`（`core::config`，6 个单测） |
| 会话（关窗 + 每 15s 脏则写） | `~/.local/state/mojia/web/session.json` | JSON + **原子写**（`.tmp` → fsync → rename） | 崩溃恢复；损坏时改名 `session.json.bad` 并开空白会话，**不静默丢** |
| 书签 | `~/.local/share/mojia/web/bookmarks.json` | JSON（树） | 人可读、可同步、与 session 同一个写入器 |
| **历史** | `~/.local/share/mojia/web/history.sqlite` | **SQLite（WAL）+ `rusqlite`（bundled）** | 10 万条以上还要"边输边补全"，JSON 全量加载不可行；`bundled` 自带 amalgamation，不依赖系统 sqlite |
| 下载记录 | `…/downloads.json` | JSON | 只留未完成 + 最近 100 条 |
| 笔记 | `…/notes/*.md` | Markdown | 外部编辑器可改 |
| 权限记忆 | `…/permissions.json` | JSON（origin → 授权位） | 默认拒绝，"记住"才有意义 |
| 缓存/cookie | `~/.cache/mojia/web/<profile>/` | WebKit 的目录 | 由 `NetworkSession::new(data_dir, cache_dir)` 指定；隐私窗口用 `new_ephemeral()` |

历史表（最小但够用）：

```sql
CREATE TABLE urls (id INTEGER PRIMARY KEY, url TEXT NOT NULL UNIQUE, title TEXT,
                   visit_count INTEGER NOT NULL DEFAULT 0, last_visit INTEGER NOT NULL);
CREATE TABLE visits (url_id INTEGER NOT NULL, at INTEGER NOT NULL, transition INTEGER);
CREATE INDEX urls_last ON urls(last_visit DESC);
CREATE INDEX visits_at ON visits(at);
```

- 连接只在 `mojia-web`（UI）层持有，跑在**一个后台线程**上；`core` 只提供 SQL 文本与行类型，
  `grep -rn rusqlite crates/mojia-web-core` 必须为空（与 `mojia-files` 把 gio 关进 core 同样的纪律，
  但方向相反：这里 sqlite 是"平台层"，放 UI 侧）。
- 写入节流：一次导航只写一行 `visits`（同 URL 5 秒内合并）；`title` 用"最后一次非空"。

> **W2 已落地**：书签 `bookmarks.json`、历史 `history.sqlite`（`rusqlite` bundled + WAL，`urls/visits` 两表，
> 同 URL 5 秒内合并）、下载 `downloads.json`（WebKit 落到 `~/Downloads`，重名自动 `(1)(2)`）、
> 笔记目录 `notes/*.md`（"新建笔记"会写一个带来源 URL 的模板）。会话快照带上了**标签组**（成员用下标存）。
>
> **W1 已落地（会话部分）**：`session.json` 用 `core::session::SessionSnapshot`（窗口 → 标签 → URL/标题 + 当前标签），
> 原子写（`.tmp` → `fsync` → `rename`）、2 秒防抖、坏文件改名 `session.json.bad`。
> 读写都在 `core::session_store`（有 5 个单测：往返、Missing 不算错、坏 JSON、非法内容、二次隔离不覆盖旧现场）。
> 标签组/分屏落盘等 W2/W3 把快照换成完整 `Session` 模型 + `migrate`。

**不存的东西**：密码（只调 `libsecret`）、表单历史（默认关）、页面正文。

## 7. 安全模型

| 面 | 规则 |
|---|---|
| 权限（摄像头/麦克风/通知/剪贴板/地理位置） | **默认拒绝**；`permission-request` 转 UI 询问（显示 origin）；可"本次允许"/"记住"；隐私窗口永不记住 |
| 下载 | 先问路径（默认 `~/Downloads`），文件名只取 `basename` + 非法字符替换 + 重名 `(1)`（core 纯函数，有测试）；不自动打开 |
| 外链 | `decide-policy`：`mailto:`/`magnet:`/自定义 scheme → `gio::AppInfo`，**不在页面内打开** |
| `javascript:` 粘贴 | 地址栏分类器直接拒绝（§5.7） |
| 证书错误 | 引擎默认行为（拦截）；错误页给"继续"按钮（`load-failed-with-tls-errors`） |
| 站点隔离/沙箱 | 由 WebKit 负责（`bwrap` 实测在跑）；**不提供"关沙箱"开关** |
| 隐私窗口 | `NetworkSession::new_ephemeral()` + 独立 cookie/缓存；关窗即清；UI 上明显区分（深色标题 + 图标） |
| UA | 默认 WebKitGTK 的 UA，不伪装 Chrome（伪装会掉进"按 Chrome 特性发内容"的坑） |
| DevTools | 设置里开 `enable_developer_extras`，右键"检查元素" |

## 8. 与 mojia 桌面的衔接

| 能力 | 现在 | 要做的 |
|---|---|---|
| Wayland 客户端 | 合成器支持 xdg_toplevel | 无（GTK4 自动） |
| 输入法 | `text-input-v3` + 候选窗已通（docs/18） | 地址栏 + **WebKit 页面内**两条路都要测（后者是引擎自己的 IME 路径） |
| `idle-inhibit` | 已实现（docs/17） | W5：放视频时抑制锁屏（§5.10.3） |
| 打开链接 | `gio open` 有默认处理器 | W5：注册默认浏览器（`xdg-settings set default-web-browser org.mojia.Web.desktop`） |
| 别人点链接 → 我们 | 缺 `OpenURI` portal（docs/16 §5） | 本项目不做；W5 提供 `mojia-web --new-tab URL` + 单实例转发，portal 落地时零改动 |
| "在文件夹中显示" | `org.freedesktop.FileManager1`（mojia-files） | 下载面板直接调 |
| Dock 图标/缩略图 | `app_id` + `.desktop` + `Icon=` | `data/applications/org.mojia.Web.desktop`，`StartupWMClass=mojia-web` |

## 9. 里程碑（每格都要"能跑 + 有测试"）

| 里程碑 | 内容 | 验收（可执行） |
|---|---|---|
| **W0 骨架** ✅ **已完成**（记录见 §16） | 3 个 crate 骨架 + `webkit6` 接入 + `scripts/setup-web-deps.sh`（兜底）+ 单标签窗口 + `--engine stub` | `cargo run -p mojia-web -- https://example.com` 出页面（**本机实测通过**）；`cargo test --workspace` 不回归 |
| **W1 外壳** ✅ **已完成**（记录见 §17） | 横排标签栏 + 地址栏（分类器）+ 前进后退刷新停止 + 标题/进度 + 单实例转发 + 会话恢复 + **标签搜索** + 键位表 | `Ctrl+T/W/Tab/Shift+Tab`、`Ctrl+L`、`Ctrl+Shift+E`、`Alt+←/→`、`Ctrl+=/-/0` 全通（XTEST 实测）；关窗重开恢复标签与当前标签；第二个 `mojia-web URL` 进同一进程 |
| **W2 Vivaldi 骨架** ✅ **已完成**（记录见 §18） | 标签组（色片/折叠/改名/改色/关闭/解散）+ 侧栏四面板（书签/历史/下载/笔记）+ 命令面板 F2 + 真正的 `mojia://` 内部页 + 地址栏补全 | §5.2 表里 ✅ 的全在；core 单测 **102**、`mojia-web` 单测 10；XTEST 全链路验收 |
| **W3 分屏** ✅ **已完成**（记录见 §19，范围收窄成左右两栏） | 左右两栏 + 拖分隔条 + 焦点栏 + 会话恢复 + 标签右键入口 | `Ctrl+Shift+S` 进出、点栏切焦点、关成员标签自动退出、重启恢复比例；`core::splitview` 10 个单测 |
| **W4 数据层** ✅ **已落地**（记录见 §20） | 书签（含 **HTML 导入/导出**）+ 历史 SQLite（搜索/删除/清空）+ 下载（**响应阶段判定 + 取消/重试/打开/移除**）+ 笔记 + 补全接真数据 + 会话恢复 | 导入导出往返；`file.bin` 真下到 `~/Downloads`；`downloads.json`/`history.sqlite`/`bookmarks.json` 内容核对 |
| **W5 安全与隐私** | 权限询问 UI + 下载确认 + 外链策略 + 隐私窗口 + 清除数据 + 证书错误页 + `idle-inhibit` + 默认浏览器注册 | §7 每行一条手测步骤；隐私窗口关掉后 `~/.cache/mojia/web` 无残留 |
| **W6 打磨** 🟡 **已落地 11 项**（记录见 §21–§24） | **隐私窗口**、**页内查找**、DevTools（受发行版构建限制）、**默认浏览器安装脚本**、**下载另存为**、**打印**、**idle-inhibit**、**悬停缩略图**、**标签休眠**、**缩略图缓存**、**隐私窗口配色** | 隐私窗口不进 `session.json`；查找条显示「共 2 处」；`scripts/install-web.sh` 可装成默认浏览器 |

依赖：W1 卡 W0；W2/W3 可并行；W4 只依赖 core；W5 依赖 W1+W4；W6 最后。

## 10. 风险登记

| # | 风险 | 概率 | 影响 | 对策 |
|---|---|---|---|---|
| R1 | **发行版没有 `webkitgtk-6.0.pc`**（本机就是），编译期挂在 `system-deps` | 高 | 低（一次性） | `scripts/setup-web-deps.sh` 免 root 抽 dev 包（已实测）；报错信息里给出这句提示 |
| R2 | 本机 **GL/EGL 坏**，不设环境变量时引擎直接 abort | 已发生 | 低（已解决） | `WEBKIT_DISABLE_DMABUF_RENDERER=1`（实测出像素）；写进 `scripts/env.sh` 与 docs；不要在代码里硬设 |
| R3 | `webkit6` 升版后 **API 漂移** | 中 | 中 | 锁定 `0.6`，靠 feature 档位（`v2_44`）控制下限；升级时跑 §13 的自检 |
| R4 | **rustc 版本**：`webkit6` 是 edition 2024（≥1.85），workspace 写着 1.79 | 已确认 | 低 | 给 `mojia-web*` 成员单独写 `rust-version = "1.85"`；别抬整个 workspace 的下限 |
| R5 | 范围蔓延（同步/扩展/邮件/自研引擎） | 高 | 高（项目死亡，见 docs/04 R9） | §12 是硬边界；每个 W 只做表里的事 |
| R6 | 内存（每标签一个 WebProcess 时的实测未知） | 中 | 中 | W6 休眠；§11 有预算；先测 10/30 标签再定策略 |
| R7 | IME 在 WebKit 页面里表现异常（页面内 IME 与 GTK4 IME 是两条路） | 中 | 中 | W1 就把"中文输入 + 候选窗定位"列入冒烟；给引擎加 `--ime-debug` 日志 |
| R8 | 上传文件在 mojia 会话里缺 `FileChooser` portal | 中 | 中 | WebKit 走 GTK 原生 `GtkFileDialog`，实测一遍即可；沙箱场景再等 portal |

## 11. 性能预算

| 指标 | 预算（dev profile） | 测法 |
|---|---|---|
| 冷启动到首个空白窗口 | < 900ms（WebKit 初始化 ~300ms） | `mojia-web --time-to-window` 打印 |
| 新标签（空白页） | < 120ms | 命令行埋点 |
| 空闲 CPU（30 标签，无动画） | **0.0%** | `pidstat -p $(pgrep mojia-web) 5 12` |
| 常驻内存（10 个真实站点） | < 1.5GB（UI 与 WebProcess 分开记账） | `smem -c pss` |
| 地址栏补全 | < 30ms（10 万条历史） | core bench（`--release`） |
| 输入延迟 | 组词期间不卡 | 手测 + `WAYLAND_DEBUG` 采样 |

## 12. 明确不做

| 项 | 理由 |
|---|---|
| 排版/JS/网络栈/GPU 合成 | 十年工程（§2） |
| 竖排标签栏 / 工作区绑定 | **你的决定**（§5.2） |
| Chrome 扩展 API（MV2/MV3） | 需要另一个运行时；先只做用户脚本注入 |
| 账号同步、书签云 | 需要服务端与密钥管理 |
| 内置邮件/日历/RSS | 不是浏览器的本分 |
| VPN / 广告拦截器 | 拦截后续用 WebKit 内容过滤规则评估；VPN 不做 |
| 自研密码库 | 只调 `libsecret` |
| 多账户容器 | 数据模型留 `Profile`，UI 不做 |

## 13. 参考与自检

| 对象 | 看什么 |
|---|---|
| **Epiphany（GNOME Web）** | 唯一"GTK4 + WebKitGTK 6.0"的活样本：建 view、接 `create`/`decide-policy`、下载与权限。**主要抄写对象** |
| Vivaldi | 功能清单与键位（§5.2）；分组/平铺的取舍 |
| `webkit6-rs` 的 examples / API 文档 | 我们用的每个 API 的签名（`world.pages.gitlab.gnome.org/Rust/webkit6-rs`） |
| WebKit 源码里的 `Tools/MiniBrowser` | `WebView` 的最小正确用法；出问题先用它对照 |
| Falkon / qutebrowser | 命令系统与键位表（`:command` 语义适合 F2 面板） |
| docs/19、docs/20 | 工程模板：core/UI 分层、里程碑、验收、踩坑记录 |

依赖自检（换机器/换版本时跑，结果贴进 commit）：

```bash
# 1) pkg-config 能看见 WebKit 的元数据（否则跑 scripts/setup-web-deps.sh）
pkg-config --modversion webkitgtk-6.0          # 期望 ≥ 2.44（推荐档）
# 2) 依赖树里只有一份 gtk4/glib（不能出现 gtk 0.18 = GTK3）
cargo tree -p mojia-web -i gtk4 | head -3
cargo tree -p mojia-web | grep -c '^.*gtk v0'   # 期望 0
# 3) 冒烟：能开页面
WEBKIT_DISABLE_DMABUF_RENDERER=1 cargo run -p mojia-web -- https://example.com
```

## 14. 已拍板的开放问题

上一版列了 6 条待定项，现在都有了结论（**决定在这儿，别再翻**）：

| # | 问题 | 决定 |
|---|---|---|
| 1 | 竖排标签栏还是横排？ | **横排**。竖排不做（隐藏浮层展开那堆边界也一起省了） |
| 2 | 标签栈绑工作区？ | **不做**。浏览器不和窗口管理器的概念耦合（§5.2/§12 已删） |
| 3 | 历史用什么？ | **SQLite**（`rusqlite` + `bundled`，WAL），连接只在 UI 侧的后台线程（§6） |
| 4 | 新标签默认入"来源所在的组"？ | **是**，设置里可关（对齐 Vivaldi/Chrome） |
| 5 | 隐私默认值 | 拦第三方 cookie、HTTPS-Only **都默认关**，UI 里一键开 |
| 6 | 鼠标手势 / 搜索建议 | 手势 **W6 做、默认关**；边输边请求的搜索建议 **默认关** |
| 7 | 起始页内容 | **快速拨号 + 最近关闭**（不做新闻/推荐流） |
| 8 | 名字与 app id | 包/bin `mojia-web`，`app_id = org.mojia.Web`，`.desktop` 在 W5 落地 |

## 15. 附录：本机已跑通的验证代码

作用：证明"GTK4 窗口 + WebKitGTK 6.0 + 真实 HTTPS 页面"这条链路在本机成立（含截图）。
W0 会把它整理成 `mojia-web-engine` 的第一个冒烟测试。

```rust
// Cargo.toml:  gtk = { package = "gtk4", version = "0.11", features = ["v4_12"] }
//              webkit6 = "0.6"
//              glib = "0.22"
use gtk::prelude::*;
use webkit6::prelude::*;

fn main() {
    let app = gtk::Application::builder().application_id("org.mojia.Wk6Test").build();
    app.connect_activate(|app| {
        let win = gtk::ApplicationWindow::builder()
            .application(app).title("wk6test")
            .default_width(900).default_height(600).build();

        let settings = webkit6::Settings::builder().build();
        let view = webkit6::WebView::builder().settings(&settings).build();
        view.connect_title_notify(|v| println!("[title] {:?}", v.title()));
        view.connect_uri_notify(|v| println!("[uri] {:?}", v.uri()));
        view.connect_estimated_load_progress_notify(|v| {
            println!("[progress] {:.2}", v.estimated_load_progress())
        });
        view.load_uri("https://example.com/");

        win.set_child(Some(&view));
        win.present();
        let w = win.clone();
        glib::timeout_add_seconds_local(12, move || { w.close(); glib::ControlFlow::Break });
    });
    app.run();
}
```

跑法（本机必须带环境变量，否则引擎 init 直接 abort）：

```bash
export PKG_CONFIG_PATH=~/.local/mojia-webkit6/root/usr/lib/x86_64-linux-gnu/pkgconfig
cargo run
# [uri] Some("https://example.com/")
# [progress] 0.10 → 1.00
# [title] Some("Example Domain")     ← 截图里是真实页面（中日韩/RTL 字体都正常）
```

实测输出（节选）：`[title] Some("Example Domain")`、`[progress] 1.00`，
窗口截图确认渲染正常（页面正文 + 多语言字体）。

## 16. W0 落地记录（可跑、可测）

### 16.1 怎么跑

```bash
cargo build -p mojia-web
./target/debug/mojia-web                            # 起始页（stub 也走这条）
./target/debug/mojia-web example.com                # 补 https://
./target/debug/mojia-web 'rust 生命周期'             # 走默认搜索引擎
./target/debug/mojia-web --engine stub --stub-title 冒烟   # 没 WebKit / 没显示器时的 UI 回归
MOJIA_WEB_TABS=8 ./target/debug/mojia-web example.com     # 一次开 8 个标签（验收标签条滚动/关闭）

# 本机（X11 + NVIDIA，无 GBM/EGL）必须带这个，否则引擎初始化就 abort：
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./target/debug/mojia-web https://example.com/
```

实际长这样（第一排标签、第二排工具栏，`MOJIA_WEB_TABS=4`）：

![W1](../docs/images/w1-web-tabs.png)

### 16.2 三个 crate 各自有什么

| crate | 内容 | 测试 |
|---|---|---|
| `mojia-web-core` | `cli`（参数/`--engine`）、`omnibox`（地址栏判定 + 搜索引擎 + 百分号编码）、`command`（键位解析 + 40 条命令表 + 面板搜索）、`session`（窗口/标签条/标签组/分屏树 + 不变量校验）、`paths`（XDG + `MOJIA_WEB_HOME`） | **143** 个单测，零 GTK |
| `mojia-web-engine` | `Engine` trait + `EngineEvent`；`WebKitEngine`（`webkit6`，安全代码；`mojia://` 协议、下载、缩放）；`StubEngine`（假页面，事件时序是真的） | 8 个（stub 历史栈、Profile 路径、事件、下载文件名去重） |
| `mojia-web` | 外壳（+ `src/sidebar.rs` 四面板、`src/palette.rs` 命令面板、`src/history_db.rs`、`src/downloads.rs`）：**第一排**标签页块（`GtkHeaderBar`：标签块组内互斥 + 关闭 + `+`，溢出横向滚动；`target=_blank` 自动开新标签）+ **第二排**工具栏（后退/前进/刷新·停止 + 地址栏）+ 3px 进度条 + 页面区（`Gtk::Stack`，每标签一页）+ 状态栏；键位从 `core::command` 接线（单一来源） | ——（UI 层，靠 `--engine stub` 手验/截图 + `MOJIA_WEB_TABS`） |

### 16.3 验收（都实际跑过）

- `cargo test -p mojia-web-core -p mojia-web-engine` → **48 + 7 全绿**；`cargo clippy` 干净。
- `mojia-web example.com` → 窗口标题 `Example Domain`，状态栏 `webkit6 · https://example.com/`，页面真实渲染
  （中日韩/RTL 字体正常）。
- `mojia-web --engine stub --stub-title 冒烟` → 窗口标题带 `[stub]`，假页面 + `stub 引擎：没有 WebKit，事件时序是模拟的`。
- `MOJIA_WEB_TABS=8 mojia-web example.com` → 第一排 8 个标签块 + `+` + 窗口按钮；放不下时**横向滚动**
  （不压缩、不换行）；当前标签高亮；切标签时地址栏/标题/前进后退敏感度跟着切。
- `mojia://start` 起始页（`mojia-web` 的默认页）：六格快速拨号，走 `WebView::load_html` 内联注入
  （W2 换成真正的 `mojia://` URI scheme）。
- 键位：`<Alt>Left` / `<Alt>Right` / `<Ctrl>R` / `<Ctrl>L` / `F11` / `F12` / `Escape` 全部能被 GTK 正确安装
  （曾经因为键名写成小写 `left` 被 `Gtk-CRITICAL` 静默吞掉，见 §16.4）。

### 16.4 两个坑（都写进了代码注释）

1. **`WebView` 默认不 expand**。塞进 `GtkBox` 之后会被分配 0 高度：DOM 正常、信号正常、标题/URL 都对，
   但窗口里**一片空白**。定位方法：同一个 `WebView` 直接 `window.set_child(view)` 就有像素、
   套一层 `GtkBox` 就白屏 → 加 `set_hexpand/vexpand(true)` 立刻恢复。
   现在由**引擎层**保证"我占满父容器"，UI 不用记这条。
2. **加速器字符串必须用 GDK 的键名**（`Left` / `Page_Up` / `F2` / `Escape`）。写成 `left` 不会报错，
   只会丢一行 `Gtk-CRITICAL: Unable to parse accelerator '<Alt>left'` 然后**静默不生效**。
   `KeyChord::Display` 现在负责把内部归一化名（`left`）翻成 GDK 名（`Left`），并有
   `display_is_reparseable_for_every_default_binding` 测试盯着（它当场抓出了两条手滑的 `<Ctrl>Shift>r`）。

3. **标签条两处细节**：①放进 `GtkHeaderBar` 要用 `pack_start()`，用 `set_title_widget()` 会被
   headerbar **居中**（标签块飘在窗口中间，不像浏览器）；②标签块里的 `GtkLabel` 不能 `set_hexpand(true)`
   —— 那会让每个标签块被撑到 ~320px，正确做法是 `set_width_chars(12) / set_max_width_chars(20)`
   + 给块一个 `set_size_request(176, -1)` 的最小宽度。放不下时交给 `GtkScrolledWindow`（横向 `External` 滚动条）。

### 16.5 与计划的差异 / 留给 W1

- `scripts/setup-web-deps.sh` 从"必须"降级成"兜底"（本机已装 dev 包）；脚本会先探测，已装就跳过。
- 单实例与 `--new-window` 的 GApplication 转发还没做（现在等于再开一个窗口），W1 落地。
- 标签条**已经落地**（多标签、切/关/新建、`target=_blank` 开新标签、溢出横向滚动），但标签状态现在
  由 UI 自己持有；`core::session` 的模型（含标签组/分屏）还没接上，也没落盘 —— 这样 W1 可以做"会话恢复"，
  W2 再接标签组。
- 起始页先用 `load_html` 内联，W2 换 `register_uri_scheme` + 本地资源（那时 `start_page.rs` 只留模板）。
- 会话文件的读写、标签组、分屏、侧栏、命令面板都没写；键位表（`core::command`）与模型
  （`core::session`）已经先落好。

## 17. W1 落地记录（多标签 + 会话 + 单实例 + 标签搜索）

### 17.1 新增能力

| 能力 | 实现 | 验证 |
|---|---|---|
| **第一排标签页块 / 第二排工具栏** | `GtkHeaderBar` 里 `pack_start` 标签条（窗口按钮同排、可拖动）；工具栏是内容的第一个子控件 | `docs/images/w1-web-tabs.png` |
| **会话恢复** | `core::session::SessionSnapshot` + `core::session_store`（原子写、2s 防抖、坏文件隔离）；关窗 `close_request` 立即落盘 | 开 3 标签 → 关 → 重启 → 3 标签 + 原来的当前标签 |
| **单实例转发** | `GtkApplication` + `HANDLES_COMMAND_LINE` + `connect_command_line`：第二个 `mojia-web URL` 不开新进程，把命令行交给已运行实例 | `pgrep -c mojia-web` 始终 1，标签数 +1，且新标签是当前标签 |
| **标签搜索 `Ctrl+Shift+E`** | `core::tabsearch::rank`（连续子串 120 分 / 子序列 60 分 / recency 微调）+ 浮层（Entry + ListBox，Enter 切换、Esc 关闭） | `docs/images/w1-web-tabsearch.png`；XTEST 实测"输入 com + Enter"切到 example.com 标签 |
| **键位表** | `core::command`：40 条命令、`chord()` 从 GDK 键名归一化、`by_chord()` 查表；窗口 `EventControllerKey`（Capture）→ `run_command(id)` | 见 §17.2 的 XTEST 序列 |
| **缩放 / 全屏 / 关闭窗口** | `Engine::zoom/set_zoom` + `win.fullscreen()`；`Ctrl+Q` 先存会话再退 | 状态栏 `缩放 121%` |

### 17.2 验收（用 XTEST 打真键盘事件，不是手点）

`Xvfb :99` + `libXtst` 合成按键，每步之后读 `session.json`（这就是"用户看到的当前状态"）：

```text
start              tabs=5 active=4 url=mojia://start
ctrl+tab           tabs=5 active=0 url=https://example.com/      ← 环绕正确
ctrl+shift+tab     tabs=5 active=4 url=mojia://start
ctrl+t             tabs=6 active=5 url=mojia://start
ctrl+w             tabs=5 active=4 url=mojia://start
search "com" + ⏎   tabs=5 active=0 url=https://example.com/      ← 标签搜索真的切过去了
ctrl+= (×2)        状态栏 缩放 121%
```

> 为什么在 `Xvfb` 里测：本机 X11 有别的应用盖在上面、`xdotool` 又没装，
> 用 `Xvfb` + `libXtst` 反而能稳定地"打键盘 + 截图 + 读状态"。截图见 `w1-*` 两张图
> （Popover 在 X11 上是独立窗口，所以文档里的截图是"主窗口 + 浮层"两张拼起来的）。

### 17.3 四个坑（都写进了代码注释）

1. **`RefCell already borrowed`（两次）**：
   ①`regroup_chips` 里 `set_group()` 会**同步触发 `toggled`**，回调再去 `borrow_mut()` 就撞车 ——
   先把控件克隆出来、**放掉借用**再动 GTK；
   ②`self.activate(list.borrow().len() - 1)` 这种写法，`borrow()` 的临时值活到**语句结束**，
   正好覆盖 `activate` 里的 `borrow_mut()` —— 先算到局部变量里。
2. **GTK 加速器不是万能的**：`<Control>Tab` 被焦点遍历吃掉；`Ctrl+Shift+E` 在 Shift 按下时
   keyval 是 `E`。改成自建 `EventControllerKey` + core 的键位表（§5.8）。
3. **`Popover` 要等窗口 map 之后才能 `popup()`**：启动时立刻弹是无效的（父控件没 realized），
   验收钩子因此改成 `timeout_add_local_once(400ms, …)`。
4. **X11 上没有合成器时 `Popover` 是独立 X 窗口**：`xwd -root` 抓不到它，`import -window <主窗口>`
   也抓不到。要么抓 root、要么分别抓两个窗口再拼（本次截图就是后者）。

### 17.4 与计划的差异 / 留给 W2

- 会话快照还只是"窗口 → 标签"，没有标签组/分屏字段（模型里有，UI 还没用上）。
- 恢复时**不恢复滚动位置/表单/历史栈**（只有 URL + 标题 + 当前标签）。
- 起始页仍是 `load_html` 内联（W2 换 `mojia://` URI scheme），所以它不出现在真实历史里。
- 命令面板（F2）、标签组、侧栏、下载/历史/书签都还没做；但命令表、会话模型、
  地址栏分类器、标签搜索这些"地基"已经齐了，W2 主要是 UI。
- 验收钩子（都是环境变量，测试/截图专用）：`MOJIA_WEB_TABS=N`、`MOJIA_WEB_TAB_SEARCH=词`、
  `MOJIA_WEB_HOME=目录`（把配置/会话/缓存整体搬走）。三者都不影响正常使用。

## 18. W2 落地记录（标签组 + 侧栏 + 命令面板 + 内部页 + 补全）

### 18.1 新增能力

| 能力 | 实现 | 验证 |
|---|---|---|
| **标签组** | `core::tabgroups`（组 → 标签两级 + 标签条布局 `StripEntry`）+ UI 组头（色点 + 名字 + 计数 + 折叠箭头）+ ▾ 菜单（成员列表/6 色/改名/关闭/解散） | `Ctrl+Shift+G` 建组、点组头折叠；截图 `docs/images/w2-web-panels.png` |
| **侧栏四面板** | `src/sidebar.rs`：书签（收藏/删除/点击新标签打开）、历史（SQLite + 搜索 + 单条删除 + 清空）、下载（进度条 + 失败原因）、笔记（新建 + 列表 + 用系统默认程序打开） | `Ctrl+H` 历史面板显示"今天 / Example Domain / example.com · 1 次"（截图）；`Ctrl+Shift+K` 新建笔记写出了 `note-2026…md` |
| **命令面板 F2** | `src/palette.rs`：`core::command::search` 过滤 + ↑↓ 选择 + Enter 执行 + Esc 关闭；执行走同一个 `run_command` | F2 → 输入 `zoom` → Enter，状态栏变为「缩放 …」 |
| **真正的 `mojia://`** | 引擎 `WebContext::register_uri_scheme("mojia", …)`，内容来自 `core::internal`（`start` / `about`）；地址栏里是 `mojia://start`，进历史/补全都正常 | 截图里地址栏 `mojia://start` + 快速拨号页 |
| **地址栏补全** | `core::suggest`（前缀 100 / 子串 70 / 子序列 40 + 来源加权）+ 下拉列表（标签/书签/历史/搜索四类）；↑↓ 选择、Enter 打开 | 输入 `start` + Enter → 导航到 `mojia://start`（`session.json` 里 url 变化可查）；截图 `docs/images/w2-web-suggest.png` |
| **书签/历史/补全打通** | 收藏（`Ctrl+D`）写入 `bookmarks.json`；加载完成写历史；两者都喂给补全 | `bookmarks.json` 与 `history.sqlite` 内容直接读出来核对过 |

### 18.2 验收（XTEST 真按键，读 `session.json` / 数据库）

```text
start                  tabs=3 active=0 groups=0
ctrl+shift+g           tabs=3 active=0 groups=1        ← 建组并写入会话
F2 + "panel" + ⏎       （执行 panel.bookmarks，侧栏打开书签页）
ctrl+h                 侧栏="历史"：今天 / Example Domain / example.com · 1 次
ctrl+d                 书签写入 bookmarks.json；工具栏 ☆ 变 ★
ctrl+l + "start" + ⏎   地址栏补全 → 导航到 mojia://start
ctrl+shift+k + 点新建    notes/note-2026…md 落盘（并被系统 md 程序打开）
点组头                  组折叠：成员标签消失、"组 1 ▸"，当前标签自动切到可见标签
```

### 18.3 五个坑（都进了代码注释）

1. **`if let Some(x) = cell.borrow()` 的借用活到整个 if-let 块**：在 else/分支里再 `borrow_mut()` 必 panic。
   这次在侧栏页签按钮（组长选举）和"展开被折叠组"两处各踩一次。**先 clone 出来再 match**。
2. **`Popover` 一旦 `autohide(true)` 就会抢输入抓取**：地址栏补全下拉弹出来后，后续按键全进不了输入框
   （症状：输入 `start` 只进去 `st`）。补全下拉必须 `set_autohide(false)` + `set_can_focus(false)`，
   自己在 Enter/Esc/失焦时 `popdown()`。
3. **不要先 `stack.add_titled()` 再 `remove()` 重新装同一个列表**：列表会被"换到另一个 scroller"里，
   数据明明写进去了、面板上一片空白。四个页面一次装好。
4. **`ListBoxRow` 的 child 不要事后 reparent 到新 `GtkBox`**：行还在、内容不见。
   行尾按钮在构图时就给（`two_line_row_action`）。
5. **`has_focus()` 不能用来判断"用户在打字"**：没有窗口管理器的环境（XTEST/CI）里它恒为 `false`，
   引擎的 URI 事件会把用户输入覆盖掉。改成自己的 `editing_entry` 标志（输入时置位，Enter/失焦复位）。

### 18.4 与计划的差异 / 留给 W3

- **下载**：引擎侧已经接好（`download-started` → 自动落到 `~/Downloads`、重名去重、进度/完成/失败事件），
  面板能显示；但**没有**"下载前询问路径/取消/重试"，也没做自动打开（W5 安全策略一起做）。
- **标签组拖拽**（拖进/拖出组）没做：现在是"当前标签建组 + 组菜单里切换"，鼠标拖拽留给 W3（与分屏拖拽同一套命中区）。
- **侧栏只做左侧**，右/浮层两态、宽度拖拽留给后面；笔记用系统默认程序打开（不自建 Markdown 编辑器）。
- **历史是同步查询**（本地小库、有索引）；数据量真大时再挪后台线程，接口不用改。
- 内部页仍是纯静态 HTML（`load_html` 换成真协议后，`mojia://` 已进历史与补全）。

## 19. W3 落地记录（左右分屏 / Firefox Split View）

### 19.1 能力

| 项 | 实现 |
|---|---|
| 模型 | `core::splitview::SplitView { left, right, ratio, focus }`（不变量 + 10 个单测） |
| 布局 | `GtkPaned(Horizontal)` 两栏，各自是一个 `.split-pane`；正常模式显示 `GtkStack`，分屏时换成 Paned |
| 焦点 | 焦点栏用主题选中色描 2px 边（`.split-focused`）；点栏 / `Ctrl+Shift+←→` 切换，地址栏/标题/状态栏跟着切 |
| 比例 | 拖分隔条 → `ratio`（夹 20%~80%），写进会话；程序化设位置用 `setting_split_position` 防回环 |
| 入口 | 标签右键菜单（「在左侧/右侧分屏」）、`Ctrl+Shift+S`、命令面板里搜 `split` |
| 会话 | `WindowSnapshot.split: Option<SplitSnapshot>`（两栏用**下标**存），恢复时按比例 + 焦点重建 |
| 自动收尾 | 关掉分屏成员 → 退出分屏；只剩 1 个标签时 `Ctrl+Shift+S` 会自动开一个起始页当另一栏 |

### 19.2 验收（XTEST）

```text
Ctrl+Shift+S         split={left:0,right:1,ratio:0.50,focus_right:true}
拖分隔条 600→440     ratio=0.376（会话里立刻可见）
点左栏               focus_right=false, active=0
Ctrl+Shift+→         focus_right=true
Ctrl+W（关右栏标签） split=None, tabs=1
重启                 split 从 session.json 恢复（两栏 + 0.39 比例 + 右栏焦点），无 panic
```

截图：`docs/images/w3-web-split.png`（左 example.com / 右起始页，右栏蓝框=焦点，地址栏 `mojia://start`）。

### 19.3 又一记 `RefCell` 闷棍

`if let Some(x) = cell.borrow().clone()` 的借用**会活到整个 if-let 块** —— 这次在
`activate()` 里先拿到 `split` 再在里面 `Borrow_mut()`，于是"带分屏的会话一启动就 panic"。
修法还是老规矩：**先把 clone 落到局部变量，再 if let**。
这已经是同一类问题的第三次（§17.3 ①、§18.3 ①、这里），所以 `docs/21` 里反复写一遍，
以后 review 看到 `if let Some(..) = ..borrow()` 直接要求改。

### 19.4 为什么砍掉上下分屏/田字

- 命中区从"4 条边"变成"4 条边 + 嵌套比例 + 折叠状态"，状态空间翻好几倍；
- 上下分屏在宽屏上信息密度反而更差（网页是纵向的，上下切一刀两边都变矮）；
- 真需要上下排布时，用户开两个窗口 + 窗口平铺更符合桌面习惯（mojia-comp 已有吸附/平铺）。

### 19.5 留给后面

- 拖**标签**到页面左右边缘直接分屏（现在只有右键菜单 + 快捷键），与标签组拖拽一起在 W6 做；
- 两栏同步滚动、双栏各自独立的标签历史栈：不做；
- 分屏与标签组叠加时的视觉细节（组色片在分屏下的呈现）还可以磨。

## 20. W4 + W5 落地记录（数据层收口 + 权限/隐私）

### 20.1 新增能力

| 能力 | 实现 | 验证 |
|---|---|---|
| **书签导入/导出** | `core::bookmarks_io`：Netscape Bookmark 格式（Chrome/Firefox 通用）；手写扫描器（大小写/属性顺序/单双引号都吃），只收 http 系链接，重复的跳过 | 导出→导入往返、重复/`javascript:` 被跳过、畸形输入不崩（6 个单测） |
| **站点权限（默认拒绝）** | `core::permissions`：`origin → 允许的种类`；UI 弹窗（允许/拒绝/**记住**），记住才写 `permissions.json` | 弹窗截图 `w4-web-permission.png`；记住后刷新页面**不再弹**；文件里是 `{"origin":"http://127.0.0.1:8123","allowed":["geolocation"]}` |
| **证书错误** | 引擎 `load-failed-with-tls-errors` 存证书 → `TlsError` 事件 → 弹窗「仍然继续/返回」→ `NetworkSession::allow_tls_certificate_for_host` + 重载 | 代码路径 + 对话框；没有自签证书服务器时未做端到端（列在 §20.4） |
| **页面里的外链** | 引擎 `decide-policy`：非 http/file/about/mojia 的**导航**一律 `ignore()` 并发 `ExternalNavigation`，UI 用 `gio::AppInfo` 交给系统 | `mailto:`/`magnet:` 实测走系统 handler，页面不跳走 |
| **下载真正能用** | 关键坑：WebKitGTK 不会自动把 `application/octet-stream` 变下载 → 必须在 **Response 决策**里判 MIME 并 `decision.download()`；`wants_download()` 有单测 | `http://127.0.0.1:8123/file.bin` → `~/Downloads/file.bin`（1MB 校验）+ `downloads.json` 记成 `done` |
| **下载面板动作** | 进行中→取消；失败→重试（重新打开该地址）；完成→打开文件；任何状态→移除（不动磁盘文件） | 面板截图 `w4-web-downloads.png` |
| **地址栏补全修正** | 新增 `Kind::Url`（权重最高）：输入本身是地址时，Enter 一定导航，不会被"搜索"抢走 | 单测 `url_kind_wins_over_everything`；实测输入完整 URL + Enter 直接下载 |

### 20.2 验收（本地 HTTP 服务 + XTEST）

```bash
python3 -m http.server 8123 --directory /tmp/webtest   # index.html 请求 geolocation + 一个 1MB 的 file.bin
mojia-web http://127.0.0.1:8123/index.html
```

```text
首次打开       → 弹出权限窗：「127.0.0.1:8123 想读取你的位置」+ 记住勾选
勾"记住" + 允许 → permissions.json 写入 origin/geolocation；页面继续
刷新            → 不再弹窗（记住生效）
打开 file.bin   → 响应策略判为下载 → ~/Downloads/file.bin（1048576 字节）+ downloads.json state=done
下载面板         → file.bin 已完成，带「打开 / 移除」
```

### 20.3 四个坑

1. **WebKitGTK 不会自己把二进制当下载**：`Content-Type: application/octet-stream` 默认会被当"可渲染"处理 → 白页。
   必须接 `decide-policy` 的 **Response** 决策，判 MIME 后 `decision.download()`（`wants_download()` 有单测）。
2. **模态窗会抢键盘**：权限弹窗打开后，XTEST 的按键全进了弹窗 —— 这也解释了为什么自动化测试"莫名其妙没反应"。
   测试脚本必须先处理弹窗（真实用户也是这样）。
3. **XTEST 打字要带 Shift**：`:` `?` `_` `@` 这些字符用 `XStringToKeysym(":")` 拿到的是**同一个键位**，
   不加 Shift 会打成 `;`——把 `http://` 打成 `http;//`，于是被当成搜索词（这反而验证了"未知 scheme 不执行"）。
4. **`if let Some(..) = ..borrow()` 又出现了**（第 4 次）：这次在 `tab_menu()` 与 `on_permission_requested()`
   的早期版本里，review 时统一改成"先 clone/判空，再 borrow_mut"。

### 20.4 留给 W6

- **隐私窗口**（ephemeral session + 不写历史/会话/权限）与 `win.new_private`（`Ctrl+Shift+N`）；
- **证书错误**没有自签证书服务器的端到端用例（现在只验到事件与弹窗）；
- **`idle-inhibit`（看视频不锁屏）**、**注册为默认浏览器**、**DevTools 面板**、**页内查找 UI**；
- 下载的"另存为…"（目前固定 `~/Downloads` + 自动去重名）、断点续传。

## 21. W6 落地记录（隐私窗口 + 页内查找 + DevTools + 默认浏览器）

### 21.1 新增能力

| 能力 | 实现 | 验证 |
|---|---|---|
| **隐私窗口** | `--private`（`-p`）启动，或 `Ctrl+Shift+N` 新开；`Profile::private` → `NetworkSession::new_ephemeral()`；**不写历史**、**不进 `session.json`**、权限弹窗**没有"记住"**、标题带 `[隐私]` | `--private example.com` → 标题 `Example Domain [隐私]`、`state/` 目录空、`history.sqlite` 里 0 行；正常窗口里 `Ctrl+Shift+N` 后 `session.json` 仍只有 1 个窗口 |
| **页内查找（Ctrl+F）** | 工具栏下方的查找条：输入即查（`FindOptions::CASE_INSENSITIVE \| WRAP_AROUND \| AT_WORD_STARTS`），Enter/↓ 下一个、Shift+Enter/↑ 上一个、Esc 收起；`counted-matches` → 「共 N 处 / 无匹配 / 超过 1000 处」 | 在 example.com 搜 `domain` → 查找条显示「共 2 处」（截图 `w6-web-find.png`） |
| **DevTools** | `F12` / 命令面板 → `web_view.inspector().show()`（WebKit 自己的 inspector 窗口） | **受构建限制**：Ubuntu 的 `libwebkitgtk-6.0` 没打包 inspector 前端资源（`/usr/share/webkitgtk-6.0` 下没有 webinspector，`strings` 里也搜不到），所以这里是空操作；换带 inspector 的发行版/自编译 WebKit 就能出窗口。命令本身已接通 |
| **默认浏览器** | `data/applications/org.mojia.Web.desktop`（`MimeType=` http/https/html、`StartupWMClass=mojia-web`；**不**写 `DBusActivatable`）+ `scripts/install-web.sh`（`~/.local/bin` + `~/.local/share/applications`，可选 `--set-default` 调 `xdg-settings`） | `desktop-file-validate` 通过；脚本可 `--uninstall` |

### 21.2 验收（XTEST）

```text
mojia-web --private https://example.com/
   → 窗口标题 "Example Domain [隐私]"，state/ 无 session.json，history 0 行

正常窗口 Ctrl+Shift+N
   → 新窗口 "起始页 [隐私]"，session.json 仍为 1 个窗口 / 2 个标签

Ctrl+F，输入 domain
   → 查找条出现，显示「共 2 处」；↑/↓ 在 2 处间跳，Esc 收起并停止高亮
```

### 21.3 两个坑

1. **`FindOptions` + `max_match_count`**：`counted-matches` 只在给了上限时才真的数；
   传 `0` 会让 WebKit 直接回 `G_MAXUINT`（显示成 4294967295）。现在传 1000，
   收到 `u32::MAX` 就显示「超过 1000 处」。
2. **`inspector.show()` 静默无效**：不是我们调错，是发行版构建没带 inspector 前端
   （`/usr/share/webkitgtk-6.0/` 只有 WebProcess/NetworkProcess 等，
   `strings libwebkitgtk-6.0.so.4 | grep webinspector` 为 0）。这类"平台能力缺失"
   要在文档里写死，别让下一个人以为是代码问题。

### 21.4 还没做（W6 剩余 + 之后）

- 标签休眠 / 内存回收、悬停缩略图（`WebView::snapshot`）、鼠标手势；
- `idle-inhibit`（看视频不锁屏）：需要 Wayland 的 `zwp_idle_inhibit_manager_v1`，
  GTK4 不直接暴露；等合成器侧给出"按 app_id 抑制"的控制面再做；
- 打印（`webkit_print_operation_*`）、下载"另存为…"与断点续传；
- 隐私窗口的独立配色/图标（现在只是标题后缀 + 状态；机制已经是对的）。

## 22. 收尾三项：下载另存为 / 打印 / idle-inhibit

### 22.1 新增能力

| 能力 | 实现 | 验证 |
|---|---|---|
| **下载另存为** | `config.toml` 里 `[downloads] ask = true` → 引擎在 `decide-destination` 里**返回 true 但先不设路径**（WebKit 允许异步设置），发 `DownloadNeedsDestination`；UI 弹系统「另存为」（`GtkFileDialog` → xdg-desktop-portal）；用户选完调 `set_download_destination`，取消则 `cancel_download` | `:1`（有 portal 的真实会话）弹出「另存为 / 名称 file.bin / 目录 ~/Downloads」（截图 `w6-web-saveas.png`）；无 portal 的 Xvfb 里对话框不出现（§22.3 坑 1） |
| **打印** | `Engine::print` → `webkit6::PrintOperation::new(view).run_dialog(Some(window))`；命令 `page.print`（`Ctrl+P`），命令面板也能搜到 | 打印对话框正常弹出（识别到系统打印机 / 打印到文件 / PDF、页范围、份数），截图 `w6-web-print.png` |
| **idle-inhibit（看视频不锁屏）** | 每页接 `is-playing-audio` → `AudioPlaying { tab, playing }`；有任意标签在出声 → `GtkApplication::inhibit(IDLE)`（走 `org.gnome.SessionManager` 或 portal 的 Inhibit），没声音 → `uninhibit` | 验收钩子 `MOJIA_WEB_AUDIO=1`：`gdbus … SessionManager.IsInhibited 8` 从 `false` → **`true`**；进程退出后回到 `false` |
| **取消下载的记录** | 取消（面板按钮 / 另存为里取消）发 `DownloadCancelled`，面板里**不留记录**；`finished` 回调里若 `destination` 为空也按取消处理 | 之前的 bug（`path=""` 且 `state=done`）已修 |
| **配置模板** | 首次运行写 `~/.config/mojia/web/config.toml`（注释掉的两项），改完重开生效 | `core::config` 6 个单测（默认值/往返/坏文件/模板不覆盖/`~/` 展开） |

### 22.2 验收

```text
# 打印
Ctrl+P → 出现「打印」对话框（打印机列表 + 页范围 + 份数）

# idle-inhibit
gdbus … IsInhibited 8        → (false,)      # 应用启动前
MOJIA_WEB_AUDIO=1 mojia-web  → 抑制空闲
gdbus … IsInhibited 8        → (true,)
pkill mojia-web              → (false,)      # 退出自动释放

# 另存为（在真实会话 :1 上）
[downloads] ask = true + 打开 1MB 的 file.bin
→ xdg-desktop-portal 的「另存为」窗口：名称 file.bin、目录 ~/Downloads、取消/保存
```

### 22.3 三个坑

1. **`GtkFileDialog` 在无 portal 的环境里静默不显示**：Xvfb（没有 `xdg-desktop-portal`）里
   `dialog.save()` 既不报错也不出窗口，下载就一直"等目的地"。真实桌面会话（`:1`）立刻就有窗口。
   验收这类功能必须用真实会话，别无头硬测。
2. **portal 的「另存为」窗口不接受合成点击**：应用不是被 WM 激活的，portal 提示是"惰性"的，
   XTEST 点上去没反应；所以这个功能只做到"窗口正确弹出 + 名称/目录正确"，
   点按钮那一步留给真人验证。
3. **取消 ≠ 失败**：WebKit 取消下载时走的是 `failed` 回调（GError），一开始被记成
   「失败/已完成（path 为空）」。现在用 `cancelled` 集合 + `destination.is_none()` 双重判断，
   取消的一律从面板移除。

### 22.4 剩余（W6 尾巴）

标签休眠/悬停缩略图、鼠标手势、DevTools（换构建）、下载断点续传、
隐私窗口独立配色、`idle-inhibit` 在 mojia 自己的会话里需要合成器侧支持。

## 23. 悬停缩略图 + 标签休眠

### 23.1 新增能力

| 能力 | 实现 | 验证 |
|---|---|---|
| **悬停缩略图** | 标签悬停 400ms → `WebView::snapshot(Visible)` → 缩到 320 宽的内存纹理 → `GtkPicture` 放进 Popover；鼠标离开 250ms 后收起 | 截图 `w6-web-thumb.png`；悬停示例站点能看到起始页缩略图 |
| **标签休眠** | `Engine::discard` 释放 `WebView`（保留 NetworkSession/cookie），Stack 里换成占位页「这个标签已休眠」；点回来 `restore` 重建并加载原 URL；标签块变暗 + tooltip「已休眠」 | 6 标签 + `max_live_tabs=3` → 最久没看的 3 个变暗；点其中一个恢复正常（标题/页面都回来） |
| **休眠策略** | `core::memory::plan`：当前标签 / 固定 / 正在出声 / 分屏里的标签**永不休眠**，其余按 recency 从旧到新丢，只丢到上限为止（7 个单测） | `max_live_tabs = 3/0`、受保护标签、同 recency 稳定性都测了 |
| **配置** | `config.toml` 的 `[memory] max_live_tabs`（默认 8，0 = 不限制） | 模板里有注释说明；`core::config` 单测覆盖 |
| **手动休眠** | 命令面板里 `tab.discard`（休眠"最久没看的另一个标签"，当前标签不动） | 命令面板可搜到 |

### 23.2 四个坑（这一轮最花时间的就是它们）

1. **Popover 不能挂到会被重建的容器上**：`rebuild_strip()` 会清空 `tabbar` 的子控件，
   popover 也是子控件 → 被顺手摘掉 → 之后 `popup()` 走"widget 不在 toplevel 里"的断言，
   **GDK 断言直接把进程带崩**。改成挂在 headerbar 里那个稳定的 `tab_strip` 上。
2. **Popover 挂在 `GtkWindow` 上也不行**：它会按窗口大小排版（实测拿到 1214×718），
   必须挂到普通容器（`tab_strip`），再用 `set_pointing_to` 定位。
3. **`GtkPicture` 的自然尺寸 = 纹理尺寸**：snapshot 出来是 1190×678，popover 会被撑到整页大；
   `set_size_request` 只给"最小值"，挡不住。正解是**先把纹理缩到缩略图尺寸**
   （最近邻缩到 320 宽）再塞进 Picture。
4. **WebKit 的 snapshot 是 dmabuf 纹理**：无 GL 的机器上 `GtkPicture` 既量不出尺寸也画不出来
   （popover 只剩箭头那么大）。必须先 `texture.download()` 成内存纹理再显示。

### 23.3 留给之后

- 缩略图缓存（现在每次悬停都抓一张，30 个标签悬停一圈会有点浪费）；
- 休眠标签在会话恢复后是"全新加载"（不保留滚动位置/表单）——这本来也是休眠的语义；
- 鼠标手势、下载断点续传、隐私窗口独立配色、DevTools（换构建）仍未做。

## 24. 缩略图缓存 + 隐私窗口配色

### 24.1 新增能力

| 能力 | 实现 | 验证 |
|---|---|---|
| **缩略图缓存** | `core::lru::LruCache`（60 行 + 5 个单测，不引 `lru` crate）；UI 侧 `tab → (版本号, 纹理)`，容量 16（约 230KB/张）。悬停命中缓存**直接弹**，不再等 400ms、不再抓图 | 第一次悬停日志 `抓图 tab=2 ok=true`，第二次 `命中缓存 tab=2`（没有新的 snapshot） |
| **缓存失效** | 每个标签一个版本号：`UriChanged`、`LoadState::Finished` 时 +1；关标签/休眠时清掉条目 —— 换页之后不会弹旧图 | 代码路径；版本号对不上就走抓图 |
| **隐私窗口配色** | 窗口加 `private-window` class：工具栏/标签栏淡紫底、状态栏淡紫底；工具栏里一枚「隐私」胶囊；状态栏每一行都带「· 隐私窗口」（导航会覆盖状态栏，所以标记必须跟着每行走） | 截图 `w6-web-private.png` |

### 24.2 为什么缓存要带版本号

只按"标签 id"缓存会弹旧图：同一个标签可以从 A 页跳到 B 页。用"id + 内容版本"做 key，
比"导航时手动删缓存"更不容易漏（`UriChanged` 会连重定向一起触发，`Finished` 兜底）。

### 24.3 还剩

- 鼠标手势（用户明确说先跳过）；
- 下载断点续传：WebKit 的 `Download` 没有续传 API，真要做只能自己接管网络栈（不做，文档里写明）；
- DevTools：Ubuntu 的 `libwebkitgtk-6.0` 没打包 inspector 前端，命令已接通，换构建才有窗口。

## 25. 整体回归验收（W0–W6 收口）

### 25.1 怎么跑

```bash
cargo build -p mojia-web
python3 scripts/web-acceptance.py            # 无头 Xvfb + XTEST，自动开本地站点
python3 scripts/web-acceptance.py --only shell   # 只跑某个场景（shell/thumb/discard/permission）
```

脚本会：起 Xvfb（没有的话）→ 起本地 HTTP 站点（权限页 / 普通页 / 1MB 下载 / 音频页）→
用 XTEST 打真键盘鼠标 → **读 `session.json` / `bookmarks.json` / `downloads.json` / 日志**做断言。
不点按钮断言"看起来对不对"，只看能被机器验证的状态。

### 25.2 结果（本机，2026-12）

| 场景 | 断言 | 结果 |
|---|---|---|
| 外壳 | 启动 1 窗口 3 标签、窗口标题跟页面、`Ctrl+Shift+G` 建组、`Ctrl+Shift+S` 进出分屏、`Ctrl+F` 查找有命中、`Ctrl+D` 收藏、下载落盘 + 记录、`Ctrl+Shift+N` 隐私窗口、隐私窗口不进会话 | ✅ 10/10 |
| 缩略图 | 悬停抓图（日志 `抓图 tab=`）、二次悬停命中缓存（`命中缓存`） | ✅ 2/2 |
| 休眠 | 超上限触发（`休眠：live=`）、会话里标签数不变、点休眠标签恢复（`恢复休眠标签`）、无 panic | ✅ 4/4 |
| 权限 | 弹窗出现、点「拒绝」后不写 `permissions.json`、日志里有权请求 | ✅ 3/3 |

**19/19 通过**。另外三项只能在真实会话里验（写进 §25.3）：

| 项 | 验证方式 | 结果 |
|---|---|---|
| 打印 | `Ctrl+P` → 系统打印对话框（识别到打印机/打印到文件/PDF、页范围、份数） | ✅ 截图 `w6-web-print.png` |
| idle-inhibit | `gdbus … org.gnome.SessionManager.IsInhibited 8`：应用抑制后 `(true,)`，退出后 `(false,)` | ✅ |
| 下载另存为 | `[downloads] ask = true` → xdg-desktop-portal 的「另存为」窗口，名称/目录正确 | ✅ 截图 `w6-web-saveas.png`（无 portal 的 Xvfb 里该窗口不出现，见 §22.3） |

### 25.3 这套脚本自己的两个坑

1. **`DISPLAY` 一定要显式传给被测进程**：脚本早期从环境变量取 `DISPLAY`，结果在真实会话（`:1`）里跑，
   窗口被别的窗口盖住 → 点击/悬停全落到别人身上，一半断言失败。现在脚本强制 `:99`（或 `--display`）。
2. **Xvfb 没有窗口管理器**：键盘事件必须在每次操作前显式 `XSetInputFocus` 给窗口；
   弹层（权限对话框 / portal 对话框 / popover）会抢输入 —— 验收页要分成"不弹权限的 plain.html"
   和"专门测权限的 index.html"，否则测外壳时会被权限弹窗吃掉所有按键。

### 25.4 最终数字

| 项 | 数值 |
|---|---|
| `cargo test -p mojia-web-core -p mojia-web-engine -p mojia-web` | **164**（core 143 / engine 10 / web 11） |
| `cargo test --workspace` | **866**，0 失败 |
| `cargo clippy -p mojia-web*` | 0 warning（workspace 里剩下的 151 条都在既有的 IME crate 里） |
| 代码量（三个 crate） | 约 **1.1 万行** |
| 文档 | docs/21 规划 + §0–§25 落地记录（含坑与实测） |
