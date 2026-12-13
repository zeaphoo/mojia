# 20 · 文件管理器（mojia-files）：方案与实施计划

> 状态：**F0–F6 已完成，可独立运行**（`cargo run -p mojia-files ~`）。
> 本文件先定死选型、分层、交互与里程碑，再按 F0 → F5 落地；
> 落地记录见 §15（F0）、§16（F1）、§17（F2，含"怎么安全地测文件操作"）、
> §18（F3）、§19（F4：队列/进度/冲突）、§20（F5：桌面集成）、§21（F6：搜索/属性/批量重命名）。
>
> 相关：`docs/01-analysis.md` §4 与 `docs/16-gap-analysis.md` §"非目标" 都把
> "自己的文件管理器"列为非目标；这里和 `docs/19-terminal-plan.md` 一样是一次
> **有边界的反转** —— 只做「视图 + 导航 + 操作编排」，**不自研文件系统抽象、
> 不自研图标/缩略图体系、不做 gvfs**。
>
> 已完成的第一批实证：本机 `nautilus 46.4` 在跑（可当行为对照组），
> `gtk4 4.14.2` + `gtk4-rs 0.11.5` + `glib/gio/gdk-pixbuf 0.22.11` 全部就位，
> gvfs/udisks2、gdk-pixbuf loaders、8 个 thumbnailer、`~/.cache/thumbnails`（382 MB）
> 都在。**结论：第一版可以独立跑，不需要 mojia 合成器，也不需要任何新的系统依赖。**

## 1. 需求

| 维度 | 要什么 |
|---|---|
| 功能 | 浏览 / 导航（后退前进上级、地址栏、标签页）/ 双视图（图标网格 + 详情列表）/ 排序筛选 / 选择 / 重命名 / 新建 / 删除到回收站 / 复制移动 / 搜索 / 缩略图 / 拖拽 / 在文件间打开 |
| 样式 | **对着 Nautilus 46 抄布局**：headerbar（后退/前进 + 面包屑 + 搜索 + 视图切换 + 汉堡菜单）、左侧 Places 侧栏、内容区两套视图、路径栏副标题带 "N 项" |
| 可移植 | 任意带 **GTK ≥ 4.12** 的发行版能编译能跑；**不依赖** mojia 合成器 / mojia 私有 IPC / Tracker（可选增强）/ libadwaita |
| 可维护 | 纯逻辑（排序、过滤、路径、历史、键位、格式化、open-with 策略）抽到 `mojia-files-core`，**零 GTK**，能 `cargo test` |
| 明确不做（v1） | 自研 VFS / gvfs 后端 / 压缩包当目录浏览 / 批量重命名 / 权限与属主编辑 / 扩展或插件系统 / 星标（要 Tracker metadata）/ "最近使用"写回 |

为什么这次值得做：文件管理器**不是**"控件难"，难点在三处可复用的系统语义上 ——
① **枚举 + 元数据 + 缩略图**的并发与增量（大目录不能卡 UI）；
② **文件操作的编排**（队列、冲突、进度、撤销、跨设备降级）；
③ **桌面集成**（`org.freedesktop.FileManager1`、单实例、剪贴板互相认、拖拽互相认）。
这三件事 Nautilus 各写了十几年，而 GTK4 里我们要利用的东西已经齐了：
`GtkGridView` / `GtkColumnView` 免费给虚拟化与无障碍，`gio` 免费给 XDG 语义，
`gdk-pixbuf` + 缩略图缓存免费给图像预览。所以我们的活是**编排**，不是重建。

## 2. 技术选型（本机实测对齐）

| 决策 | 选择 | 理由 / 实测 |
|---|---|---|
| UI 工具包 | **GTK4 4.12+，手写 CSS** | `gtk4 0.11.5`（`features = ["v4_12"]`）、`glib/gio 0.22.11`。**地板是 4.12**：`CssProvider::load_from_string`、`GtkColumnView::scroll_to` 都是 4.12 API（实测降到 `v4_10` 编不过）。版本策略见 [`docs/02` §12.1](02-architecture.md) |
| libadwaita | **不用**（沿用 `docs/19` §2 的决定） | 本机只有 `libadwaita-1.so.0` 运行库，**没有 `.pc` / 头文件**；用就得再编一个系统依赖。Nautilus 46 本身也重度使用 GTK 原生控件 + 自绘，抄它不需要 Adw |
| 文件系统层 | **`mojia-vfs`（自研），见 [`docs/25-vfs-plan.md`](25-vfs-plan.md)**；`gio` 不再承担文件系统语义（C1 起迁移） | 初版曾定 `gio`（理由见 §2.1/§2.4）；该决定已由 `docs/25` 反转——mojia 有自己的文件管理器与桌面，不需要寄生 GIO/gvfs。分层见 §4.1 与 docs/25 §8.1，纪律见 §4.6 与 docs/25 §8.4 |
| 视图控件 | **`GtkGridView`（图标）+ `GtkColumnView`（列表）**，共用同一个 `gio::ListStore` | 虚拟化、复用、无障碍、键盘导航全部免费；**不**用 `GtkFixed`/自绘（那是 2000 行起） |
| 排序/过滤 | `GtkSortListModel` + `GtkFilterListModel` + 自定义 `GtkSorter`/`GtkFilter` | 排序规则（目录优先、自然序、locale 折叠）在 core 里算 key，GTK 只负责比较 |
| 图标 | `GtkIconTheme`（主题图标）+ `GdkPixbuf`（缩略图） | `gtk::gdk_pixbuf` 已被 gtk4 crate re-export，**无需新增依赖** |
| 缩略图 | **`thumbnail::path` 优先 → pixbuf 解码 → 主题图标** | 本机 `~/.cache/thumbnails` 已有 382 MB，命中率高；`gdk-pixbuf` 有 bmp/gif/ico/avif/heif/webp 等 loader，另有 librsvg / evince / totem thumbnailer |
| 配置 | **TOML**：`~/.config/mojia/files/config.toml` | 与 terminal 一致；**只读** Nautilus 的 `gsettings` 当默认值来源（§3.1），不写回 |
| 语言/工程 | edition 2021、`rust-version 1.79`、workspace 依赖优先 | 与仓库一致 |

**新增依赖只有两个**（且都在 `Cargo.lock` 里现成）：`toml 0.8`（配置），
`serde`（已有 workspace）。其余靠 `gtk4` / `gio` / `glib` —— 这就是"可移植"的全部含义。

### 2.1 为什么 gio 而不是 `std::fs` + `notify`

> 本节是**初版选型记录**，保留以便对照。文件系统层现由 [`docs/25-vfs-plan.md`](25-vfs-plan.md)
> 接手（`mojia-vfs`）；本节列出的"GIO 白送的东西"哪些归 VFS、哪些归其它组件，
> 见 docs/25 §1.2 与 §7。

| 需求 | `std::fs` + `notify` | `gio` |
|---|---|---|
| 目录枚举带元数据 | `readdir` + 每项 `stat`，5 个 syscall/项 | `enumerate_children_async("standard::*,thumbnail::path")`，批量返回 `GFileInfo` |
| MIME 类型 | 自己接 `xdg-mime` 或 `mime_guess`（后者只看后缀，错得多） | `standard::content-type`，走共享 MIME 数据库 |
| 主题图标 | 自己实现 freedesktop 图标查找（继承、符号化、缩放） | `standard::icon` → `GIcon`，`GtkIconTheme` 直接吃 |
| 缩略图 | 自己算 MD5、自己写 `~/.cache/thumbnails`、自己调 thumbnailer | `thumbnail::path` 直接给你路径 |
| 变更监听 | inotify：递归 watch、重命名折叠、溢出、符号链接、网络挂载全部自己处理 | `monitor_directory` 一行，且**挂载点/远程**由 gvfs 支撑 |
| 回收站 | 自己实现 `.trashinfo`（还有人踩过 ftrash 的坑） | `File::trash()` |
| 挂载/卸载 | 没有 | `GVolumeMonitor` + `mount_enclosing_volume` |

结论：`notify` 只解决"事件"，而我们要的是"整个 XDG 文件系统语义"。
代价是 gio 的回调是 `'static` + 主循环驱动，需要一套 `Cancellable` 纪律（见 §4.5、R3）。

### 2.2 视图控件：为什么不自绘

| 方案 | 虚拟化 | 无障碍 | 键盘导航 | 我们要写多少 |
|---|---|---|---|---|
| **`GtkGridView` / `GtkColumnView`** | ✅ 内建 | ✅ 内建 | ✅ 内建 | 只写 item 工厂（缩略图 + 文字） |
| `GtkFixed` + 自己算布局 | ❌ 要自己写窗口化 | ❌ | ❌ | 布局 + 命中测试 + 焦点 + 无障碍 ≈ 2500 行 |
| `GtkFlowBox` | ⚠️ 只对少量项友好（几千项开始抖） | ✅ | ✅ | 少，但**大目录会卡** |
| `GtkTreeView`（GTK3 时代） | ✅ | 一般 | ✅ | 已经是遗留路径，GTK4 里被 ColumnView 取代 |

**选 `GridView` + `ColumnView`，理由是虚拟化**：本项目要浏览的目录里
`/usr/lib/x86_64-linux-gnu` 就有 **4284 项**（实测 readdir+stat 55 ms 热缓存），
`/usr/share/icons` 递归 **77368 个文件**。非虚拟化控件在这个量级会直接跪。

### 2.3 参考实现对照（抄什么、不抄什么）

| 方案 | 形态 | 我们的判断 |
|---|---|---|
| **Nautilus 46.4**（本机在跑） | GTK4 + 大量自绘（路径栏、图标项）+ Tracker 搜索 + gvfs | ✅ **抄交互与布局**，不抄实现（`GtkTreeView` 的祖传代码、Tracker 强耦合） |
| Thunar / Nemo / Caja | GTK3 | ❌ 版本太老，无法参考 GTK4 控件选择 |
| COSMIC Files | Rust + iced + libcosmic | 思路可看（它们把"枚举/缩略图/操作"分层得干净），但控件体系不同 |
| Dolphin / Krusader | Qt | ❌ 塞不进 GTK |
| 直接 fork Nautilus | C | ❌ 引入 C/GPL 大工程维护负担，且我们要在 Rust workspace 里可测试 |
| `gtk4-rs` 官方 examples | Rust | ✅ 只作 API 用法参考 |

### 2.4 为什么不用“纯 Rust 的 VFS 生态”

确实存在“Rust 版 GIO”的**逐项**替代品（下表数据来自 crates.io API，2026-12 查询），
但**没有**一个统一层，也**没有** gvfs 的等价物：

| GIO 能力 | Rust 替代品（版本 / 下载量） | 差距 |
|---|---|---|
| 统一 VFS（URI 命名空间） | `opendal` 0.59（2190 万）、`vfs` 0.13（游戏资源向，不是桌面 VFS） | 缺桌面挂载语义、卷、自动挂载；OpenDAL 面向对象存储 |
| 枚举 + 元数据 | `std::fs` 自建 `Entry` | MIME/图标/缩略图不再一次拿齐，要串 3–4 个库 |
| 变更监控 | `notify` 9.0（2.1 亿） | 缺挂载点感知、`GFileMonitor` 的重命名折叠与溢出处理要自己写 |
| MIME | `xdg-mime` / `tree_magic_mini` / `infer` / `mime_guess` | 得自己拼“优先 magic、再退后缀” |
| 图标查找 | `freedesktop-icons` 0.4（500 万） | 够用；缩放/符号化着色仍靠 `GtkIconTheme` |
| 缩略图 | **无成熟 crate**，各文件管理器自写（MD5 + cache + 自己的失效） | 我们路线是“只读缓存 + pixbuf”，反而不需要这个 |
| 回收站 | `trash` 5.4（500 万） | ✅ 这个比手写强，且跨平台（但 gio 已够） |
| 打开/关联 | `open` 5.4（7800 万）→ `xdg-open` | 缺“打开方式”候选（要自己解析 `.desktop`） |
| 卷/挂载 | `udisks2`（D-Bus） | 缺 gvfs-udisks2 那套挂载策略 |
| D-Bus | **`zbus` 6.6（1.2 亿）** | ✅ 纯 Rust，比 GDBus 好用；**本仓库已在用** |

关键事实：**GIO 的价值不是单个 API，而是“一个 URI 命名空间 + 一套后端”** —— 同一个
`GFile` 可以是本地、`sftp://`、`smb://`、MTP 手机，`enumerate`/`monitor`/`trash`/`AppInfo`
行为完全一致，这份一致性是 gvfs 在撑。用 Rust 生态要把这些拼起来，等于自己定义 trait、
自己接每个后端、自己管挂载生命周期 —— **那就是重写 gvfs**。

旁证：Rust 桌面文件管理器（如 COSMIC Files）也选了 `trash` + `notify` +
`freedesktop-icons` + `zbus`，代价是**放弃远程挂载**（只做本地）。我们两条都不想要：
既要远程（gvfs 白送），又不想写一个。

**初版定调**：文件系统语义继续走 `gio`（对我们是零新增依赖——`gtk4 → gdk4 → gio 0.22` 已传入）；
**但 `FileManager1` 的 D-Bus 服务端用 `zbus` 而不是 `gio::DBus`**（仓库已统一 zbus，
见 `mojia-comp` / `mojia-shell`），这样也不用在 GTK 主循环里养一个 `GDBusConnection`。

> **反转记录（2026-12，见 [`docs/25-vfs-plan.md`](25-vfs-plan.md)）**：本节上面两条论证的前提是
> "文件管理器寄生在别人的生态里"——抄 Nautilus、复用 `GTK FileDialog`、远程能力靠 gvfs 白送。
> mojia 演进成"自己的桌面 + 自己的文件管理器 + 自己的发行版"之后，前提不再成立：
> 要替换的是 **mojia 自己用的那层**，不是系统里给 Nautilus 用的 gvfs。于是
> "等于重写 gvfs"实际只剩 **URI 规范 + 后端 + 操作引擎**，而操作引擎（`ops/*`）已经写完且是纯逻辑。
> 结论：文件系统语义迁到 `mojia-vfs`（客户端 crate + 每挂载一个 worker），
> `gio` 只保留 GTK 界面契约（`Settings`/`Action`/`Menu`/`FileDialog`，白名单见 docs/25 §8.4）。

### 2.5 "独立运行"到底依赖什么

```
mojia-files  →  mojia-files-core（纯 Rust）
             →  gtk4 / gdk4 / gio / glib / gdk-pixbuf（系统库）
```

没有 smithay、没有 `libgtk4-layer-shell`、没有 dbus daemon 强依赖（D-Bus 只在
`FileManager1` 注册那一步可降级）。在 GNOME Wayland 会话、X11 会话、
`Xvfb` 里都能起：

```bash
cargo run -p mojia-files            # 可独立运行
ldd target/debug/mojia-files        # 只有 gtk4/gdk4/gio/glib/pixbuf 一系
```

## 3. 参考对象：Nautilus 46.4 实测

### 3.1 从 gschema 里直接读出来的默认值（不是猜的）

| 键 | 实测值 | 我们怎么用 |
|---|---|---|
| `preferences/default-sort-order` | `name` | 默认排序 |
| `preferences/default-sort-in-reverse-order` | `false` | |
| `preferences/default-folder-viewer` | `list-view` | 本机被改过；**我们的默认给 `icon-view`**（GNOME 新装机的观感） |
| `preferences/show-hidden-files` | `false` | 默认隐藏 |
| `preferences/click-policy` | `double` | 双击打开（配置可改 single） |
| `preferences/thumbnail-limit` | `50`（MB） | 超过就不做缩略图 |
| `preferences/show-image-thumbnails` | `local-only` | 远程 URI 不出缩略图 |
| `preferences/recursive-search` | `local-only` | 搜索默认只搜本地 |
| `preferences/date-time-format` | `simple` | "昨天 14:03" 这种相对格式 |
| `list-view/default-visible-columns` | name, size, date_modified, detailed_type | 我们的默认 4 列 |
| `list-view/use-tree-view` | `false` | 树形留 F6 |
| `icon-view/default-zoom-level` / `list-view/default-zoom-level` | `small` | 见 §5.4 的档位表 |

> 读法：`gsettings list-recursively org.gnome.nautilus.preferences`。
> 这份表也解释了为什么"复制 Nautilus 观感"不需要 libadwaita —— 差异全在数值与布局里。

### 3.2 布局拆解（对着 Nautilus 46 的窗口画）

```
┌─ headerbar ──────────────────────────────────────────────┐
│ [←][→]  [🏠] › 文档 › 项目 › src    ▸⌕  [▤/▦]  [≡]        │  ← 面包屑是按钮串，超宽折叠成 "…"
├─ sidebar ─┬─ content ──────────────────────────────────┤
│ 位置       │  （空目录：居中提示；加载中：路径栏副标题转圈）│
│  主目录    │                                            │
│  桌面      │  GridView：96px 图标格子 + 两行文字          │
│  文档      │  或                                        │
│  ……        │  ColumnView：名称/大小/类型/修改时间          │
│ 收藏(书签) │                                            │
│ 设备/挂载  │                                            │
│ 其他位置   │                                            │
└───────────┴────────────────────────────────────────────┘
   侧栏可折叠（F9），路径栏副标题显示 "N 项" / "已选 M 项"
```

### 3.3 Strata File：需要你确认的两点

我在本机和外网都没检索到可直接核对的 "Strata File" 工程（可能名字不精确，
或它不在 crates 索引/GitHub 上，也可能是 Android/移动端产品），所以**不臆测**。
从"GNOME 文件浏览器 + 参考 Strata"这个组合，最可能的两个差异点是：

1. **更"磁贴化"的图标视图**（大缩略图、文字压在图上、圆角卡片）；
2. **更强的侧栏/布局切换**（分栏 / 列视图 / 可折叠预览）。

设计上已经为此留了口子：视图是 `GtkStack` 里的一页 + 一个 `ViewMode` 枚举
（§4.3），加第三种视图只加一页；缩略图卡片样式全在 `style.css` 里。
**请确认你要的是哪一种，我按它调 F1 的视觉与 F3 的卡片布局。**

### 3.4 参考工程：`openxplorer/native`（已读过源码）

`AKolenda/openxplorer` 是一个 Windows 资源管理器风格的 Linux 文件管理器（AGPL-3.0），
**Python 版是行为规范，Rust + GTK4 版是移植**（`native/`，约 46 万行）。它的分层正好是
你要的形状：`ox-core`（无 GTK，**依赖 gio**）+ `ox-app`（GTK4）。下面这些是**实测出来、
我们直接照搬**的做法（不是风格偏好）：

| 借鉴点 | 它怎么写 / 它的实测结论 | 我们对应到哪 |
|---|---|---|
| **`GFileInfo` → `Entry` 在读取线程上做** | `entry/enumerate.rs`：注释写明"10 万文件时，在主循环上构建行吃掉了约 0.5 s 的界面线程时间"，所以整行转换都在 reader 线程完成 | §4.3 |
| **批次节流** | 首批 **64** 行立即投递，之后每批 **512** 行，且合并窗口 **250 ms**（或"上次投递耗时的 3 倍"），批间 `yield_once()` | §4.3 |
| **隐藏项照常列出** | 列表里带 `is_hidden`，由视图过滤 —— 于是 Ctrl+H 不用重读目录 | §5.4 |
| **列表请求里不要 `thumbnail::*`** | `entry.rs` 注释：GIO 会为**每一行**（包括没滚到的）算 URI 哈希并查缩略图缓存，**2 万个本地文件慢约 3 倍**；改成行被绑定时才 `query_info_future(THUMBNAIL_ATTRIBUTES, LOW)`，解绑就 drop future | §7.1（原设计这里是错的，已改） |
| **可选的 `access::can-*` / `trash::orig-path` / `trash::deletion-date`** | 让菜单该灰就灰，并支持"从回收站还原" | §6 |
| **`standard::fast-content-type` 兜底** | gvfs 网络后端时常不给 `content-type`，用 fast 版本 | §4.2 |
| **可选属性用 `has_attribute` 判定** | GLib ≥ 2.76 的强类型 getter 对缺失属性会打 critical 警告，而 gvfs 后端缺失很多 | §4.2 |
| **`gio::spawn_blocking` 跑操作** | 每个文件操作是 `async fn`，阻塞的 gio 调用在 gio 线程池上，`Cancellable` 贯穿 | §4.5 |
| **监控走独立 `MainContext`** | `folder_view/watch.rs`：`MainContext::new()` + 专用线程，不占 UI 主循环 | §4.5 |
| **操作安全规则** | 复制先暂存再"发布"（部分文件永不以最终名出现）；发布不覆盖期间出现的同名；回收站永不降级为永久删除；被保护路径整树拒绝 | §6 的"安全规则" |

**一处我们比它更严**：它的 `ox-app` 也直接依赖 `gio`（`window/picker.rs` 33 处、
`thumbnails/thumbnailers.rs` 33 处、`file_drop/program.rs` 27 处…），因为要在 GTK 层
跑缩略图子进程、读文件对话框结果。你要求"gio 只在 core"，所以我们把这部分压回 core，
app 只留 §4.6 的四个白名单点。

> **许可注意**：`openxplorer` 是 **AGPL-3.0-only**，与本仓库（GPL-3.0-or-later）不兼容。
> 我们只**读它的设计与实测结论**（上面的表格就是全部收获），**不复制任何代码**，
> 也不引入它的依赖。真要参考实现细节，重写成我们自己的模块，并在注释里写清"思路来自哪里"。

## 4. 架构

### 4.1 crate 划分：**gio 只在 core**

> **docs/25 落地后的边界**：`gio` 不再是文件系统层，只剩 GTK 界面契约
> （`Settings`/`Action`/`Menu`/`FileDialog`）；文件系统语义在 `mojia-vfs`。
> 新的 crate 表与检查门见 docs/25 §8.1 / §8.4，本节保留为 C1 之前的状态。

| crate | Cargo 依赖 | 许可 | 职责 |
|---|---|---|---|
| `crates/mojia-files-core` | **`gio` + `glib`**、`serde`、`toml` | MIT OR Apache-2.0 | 文件系统语义（枚举 / 监听 / 回收站 / 操作引擎 / 缩略图缓存 / 挂载 / 桌面集成）+ 纯逻辑（排序 / 过滤 / 历史 / 面包屑 / 格式化 / 键位 / 配置）。**零 GTK** |
| `crates/mojia-files` | `gtk4` + `glib` + `mojia-files-core`（**Cargo.toml 里没有 `gio`**） | GPL-3.0-or-later | 全部 GTK：App / Window / Tab / Sidebar / Views / 模型 / 菜单 / 对话框。需要 gio 类型时只走 `gtk::gio::`（gtk4 已 `pub use gio`），且限于 §4.6 的白名单 |

这样分的三个理由都是可验证的：

1. **文件系统语义只有一个入口**：枚举、属性、监控、回收站、挂载、缩略图缓存、`GAppInfo`
   全在 core，app 不复读同一套逻辑（也就不会出现"两个 MIME 判定 / 两套监控语义"）。
2. **core 依然能单测**：gio 的同步 API 不需要 display —— 测试里
   `glib::MainContext::new()` + `block_on` 即可；纯逻辑模块连这个都不需要。
3. **换栈只动 core，换工具包只动 app**：见 §4.6 的检查门。

两个诚实的例外（不是漏洞，是接口本身）：

- `Entry` 会暴露 `gio::Icon`：图标就是 gio 的类型，GTK 直接吃。参考工程同样如此
  （`ox-core::Entry::icon() -> Option<gio::Icon>`）。
- GTK 的签名会"递"给我们 gio 对象：`GtkFileDialog` 返回 `gio::File`、`GdkFileList` 收
  `gio::File`、`GtkApplication` 的 action 是 `gio::SimpleAction`。这类点**必须**在 app 里存在，
  但只允许"拿到就交给 core 转换"，不允许扩散（白名单见 §4.6）。

### 4.2 模块表（F0 已落地）

```
mojia-files-core/src/                       # 只依赖 gio + glib + serde/toml，零 GTK
  lib.rs           模块表 + `warm_up()`（后台预热 MIME 数据库）+ LOG_DOMAIN
  location.rs      解析/校验地址、显示名、父级、面包屑（含主目录裁剪与折叠）、
                   `resolve_argument`（命令行给的若是文件就打开它所在目录）
  history.rs       前进/后退栈（同址不入栈、容量上限）
  entry.rs         `Entry`（纯数据，`Send`）+ `EntryKind` + `ATTRIBUTES` / `THUMBNAIL_ATTRIBUTES`
    entry/enumerate.rs  阻塞枚举 + 读取线程 + 64/512 分批 + `Listing`/`ListingHandle`
    entry/info.rs       `GFileInfo → Entry`（唯一转换点，只读已报属性）
    entry/attributes.rs 可选属性读取（`has_attribute` 判定，时间按有符号解释）
    entry/classify.rs   类型判定与"类型"列文案（走共享 MIME 描述）
  sort.rs          `SortKey`/`SortSpec` + 目录优先 + 稳定兜底（5 个单测）
  format.rs        尺寸（`g_format_size`）/ 相对时间 / 计数
  places.rs        XDG 位置（本机是"桌面/下载/…"，走 `g_get_user_special_dir`）
  integration.rs   默认应用打开、显示所在文件夹

mojia-files/src/                            # 只有 gtk4 + glib + core，**Cargo.toml 里没有 gio**
  main.rs          CLI（`[目录或文件]` / `-h` / `-v`）+ GtkApplication + CSS
  window.rs        窗口：headerbar（后退/前进/上级/刷新/隐藏项）、面包屑、侧栏、
                   四态 `GtkStack`、四列 `GtkColumnView`、状态栏、键位、generation 纪律
  model.rs         `FileItem`（glib 子类，装 core 的 `Entry`）+ `new_store()`
  sorter.rs        `FolderSorter`：把 `core::sort::compare` 包成 `GtkCustomSorter`
  filter.rs        `HiddenFilter`：`GtkCustomFilter` + 一个布尔（Ctrl+H 不重读目录）
  sidebar.rs       Places 列表（数据来自 core）+ 当前项高亮
  style.css        行高/面包屑/状态栏/侧栏圆角（只用 GTK 命名色）
```

F0 合计约 3000 行（core 1300 / app 1700），core 52 个单测，app 2 个（需要 GTK 的胶水不单测）。

### 4.3 数据流：core 的 reader 线程 + 批量投递

```
app: Tab::navigate(uri)
        │  创建 core::Enumerate（并 cancel 上一个）
        ▼
core::entry::enumerate_folder(uri, on_batch)   ← async fn，core 拥有 Cancellable
        │  std::thread::spawn 一条 reader 线程：
        │    gio 的【阻塞】枚举器 enumerate_children(ATTRIBUTES)
        │    每行 GFileInfo → Entry 都在这条线程上转换（实测：10 万文件省约 0.5 s 主线程）
        │    首批 64 行立即投递；之后每批 512 行；合并窗口 250 ms（或上次投递耗时的 3×）
        ▼
app: on_batch(Vec<Entry>)  →  model.append_batch()（主线程）
        │                        hidden 在这里过滤（Ctrl+H 不重读目录）
        ▼
  FilterListModel(搜索词) → SortListModel(sorter) → GridView / ColumnView
        │
        └── FileMonitor 事件（core 的独立 MainContext）→ 增量 patch（created/deleted/changed/moved）
```

为什么不用 `enumerate_children_async`：它是**逐批回调在主循环**上的，于是
`GFileInfo → Entry` 的转换（字符串分配、MIME 兜底、类型文案）全部落在 UI 线程 ——
参考工程实测 10 万文件要吃掉约 0.5 s 界面线程时间。阻塞枚举器 + 专用线程把这部分搬走，
主循环只收"已经做好的 `Vec<Entry>`"。

三条铁律不变：**模型只在主线程改**；**换排序/过滤不重建模型**；**每个 tab 一个
`Cancellable` + generation**（旧回调不得写入新列表）。

### 4.4 状态模型

```rust
// app 侧：Rc<RefCell<…>> + 单点写；跨线程只走 core 的回调
struct Session { tabs: Vec<Rc<TabState>>, active: usize, window: WindowState }

struct TabState {
    location: Location,        // core::location（uri + 显示名 + 类型：dir/search/trash）
    mode: ViewMode,            // Icon | List
    sort: SortSpec,            // core::sort
    zoom: ZoomLevel,           // 5 档
    show_hidden: bool,
    selection: Vec<String>,    // uri 列表（不存 gio::File）
    history: History,          // core::history
    generation: u64,
    listing: Option<core::enumerate::Handle>,   // drop 即取消
}
```

`TabState` 里**不允许**出现 `gio::File` / `GFileInfo` / `gio::Icon`：uri 就是字符串，
需要文件对象时由 core 现场 `File::for_uri`。

### 4.5 线程模型

| 线程 | 数量 | 干什么 | 回主线程 |
|---|---|---|---|
| UI | 1 | 只碰 GTK | — |
| 枚举 reader | 每个 tab 1 条（切目录即 drop） | 阻塞枚举 + `GFileInfo → Entry` + 分批 | `async_channel` → `glib` 回调 |
| 缩略图 | 3（固定池，core 调度） | `query_info_future(THUMBNAIL_ATTRIBUTES)` / pixbuf 解码 | 每行 bind 时投递，unbind 即 drop |
| 操作 | gio 线程池 | `simplify()`：core 的 `async fn` + `gio::spawn_blocking` | 进度/结果消息 |
| 监控 | 1 + 独立 `MainContext` | `FileMonitor`（不进 UI 主循环） | 事件消息 |

规矩：core 所有 `async fn` 都接受/持有 `Cancellable`，返回**纯数据**；app 用
`glib::MainContext::spawn_local` 驱动（app 只依赖 `gtk4` + `glib`，不依赖 `gio`）。

### 4.6 依赖纪律（落地后按实测修正过一次）

先记一个**实测结论**：gtk4-rs **0.11 没有为 `GtkSorter` / `GtkFilter` 提供 `IsImplementable`**，
Rust 里实现不了这两个接口（`type Interfaces = (gtk::Sorter,)` 直接编译不过）。
所以自定义排序/过滤只能走 `gtk::CustomSorter` / `gtk::CustomFilter` 的闭包 ——
参考工程 `ox-app` 的 `folder_view/model/sorters.rs` 用的正是 `CustomSorter`，结论一致。
（顺带解释了为什么 `CustomSorter` 的构造函数不在 `auto/` 里而在手写绑定里。）

实际生效的检查（F0 的三条都已通过）：

| 规则 | 命令 | F0 结果 |
|---|---|---|
| core 里无 `gtk::` | `grep -rn 'gtk::' crates/mojia-files-core/src` | 只命中一条文档注释 |
| app 的 Cargo.toml 无 `gio` | `grep -n '^gio' crates/mojia-files/Cargo.toml` | 空（`gtk4` 传递依赖自带）|
| app 里的 `gio::` 只出现在**模型胶水** | `grep -rn 'gio::' crates/mojia-files/src` | 只有 `model.rs` 的 `gio::ListStore`（`GtkColumnView` 要的就是 `GListModel`）和 `window.rs` 的一处类型标注 |
| app 不调 gio 的**文件系统 API** | `grep -rnE '\.(trash|enumerate_children|query_info|copy_async|delete|move_)\(|AppInfo::|VolumeMonitor::|FileMonitor' crates/mojia-files/src` | 空（`in_trash`、`empty_trash` 这类自己的标识符不算）|

最后一条比"零 `gio::`"更贴近原意：`GtkColumnView` 的模型本来就是 `GListModel`，
把它算作"UI 胶水"是诚实的；真正要守的是**文件系统语义不许在 app 里出现**。

不过度抽象：**v1 不定义 `trait Backend`**（没有第二个后端时那是投机）。要换栈时，
core 里的七个位置（`entry/`、`ops/`、`transfer/`、`integration/`、`volume`、`thumbnail_cache`、`offload`）
就是全部改动面。

## 5. 视图与交互

### 5.1 视图

| 视图 | 控件 | 内容 |
|---|---|---|
| 图标 | `GtkGridView`（`max_columns = -1`，自适应） | 图标/缩略图（方形，居中裁切不拉伸）+ 名称（2 行省略）+ 选中高亮 |
| 列表 | `GtkColumnView` + `GtkColumnViewColumn` | 名称（图标 + 文字）、大小、类型（detailed_type）、修改时间；点表头换排序键 |
| 状态 | `GtkStack`（`loading` / `content` / `empty` / `error`） | 加载中：路径栏副标题 spinner；空目录：居中说明 + "新建文件夹"；错误：原因 + 重试 |

`GtkStack` 的 `loading` 只在**首次枚举完成前**显示；大目录边枚举边显示（首屏 < 300 ms 的
含义是"页面出现并可交互"，不是"4284 项全到齐"）。

### 5.2 导航

- **历史**：`History { back: Vec<Location>, forward: Vec<Location> }`，org：`navigate()`
  会清空 forward；**"刷新/同目录重新打开"不入栈**（否则后退键变成"撤销刷新"）。
- **面包屑**：`core::path::crumbs(uri, home, max = 4)` → 超长时保留 `根 / … / 父 / 当前`，
  中间折叠进一个 popover 列表（规则纯逻辑，单测覆盖）。
- **地址栏**：`Ctrl+L` 切换到 `GtkEntry` 覆盖面包屑；输入时按 core 的
  `complete()` 给候选（子目录优先、前缀匹配、`~` 展开）；`Esc` 回面包屑，`Enter` 导航。
- **标签页**：`GtkNotebook`（`scrollable = true`、标签可拖动重排、关闭按钮）；
  `Ctrl+T` 新标签（复用当前目录）、`Ctrl+W` 关闭、`Ctrl+PageUp/Down` 切换。
  **不用 AdwTabView**（无 libadwaita，见 §2）。
- **typeahead**：在内容区直接输入字符 → 累积 1.2 s → 选中第一个匹配项（不做搜索）。

### 5.3 选择与操作

- `GtkMultiSelection` + `Ctrl`/`Shift` 语义；框选（rubber band）由 `GridView` 自带。
- 单击选中、双击打开（`click-policy` 可配置）；`Enter` 打开、`Alt+Enter` 属性。
- 右键菜单按上下文变化：空白处（新建文件夹 / 粘贴 / 全选 / 显示隐藏 / 属性）、
  选中项（打开 / 打开方式 / 剪切 / 复制 / 重命名 / 移到回收站 / 删除 / 属性）。

### 5.4 排序、过滤、缩放

| 项 | 规则（都在 core，可单测） |
|---|---|
| 排序键 | 名称 / 大小 / 类型 / 修改时间；`folders_first` 默认开 |
| 名称排序 | `glib::utf8_collate_key_for_filename`（locale 感知 + 数字自然序），同 key 再按字节序保证稳定 |
| 大小/时间 | 目录恒为 0/其自身 mtime（**不递归统计**，递归只在属性对话框里做） |
| 过滤 | 隐藏项（`.` 前缀 + `hidden` 属性）；搜索模式下叠加"匹配词" |
| 缩放档 | 图标视图 48 / 64 / 96 / 128 / 160（默认 96）；列表视图 行高 24 / 32 / 40，图标 16 / 24 / 32 |

> 档位是我们的选择（不是从 Nautilus 抄的精确值，避免假精度）；默认值偏"新装机观感"：
> 图标 96、列表 4 列、双击打开、默认图标视图。

### 5.5 键位表（`core::keymap`，UI 只 dispatch）

| 键 | 动作 | 键 | 动作 |
|---|---|---|---|
| `Enter` | 打开 | `F2` | 重命名 |
| `Delete` | 移到回收站 | `Shift+Delete` | 永久删除（确认） |
| `Ctrl+L` | 地址栏 | `Ctrl+F` | 搜索 |
| `Alt+←/→` | 后退/前进 | `Alt+↑` | 上级 |
| `Ctrl+T` / `Ctrl+W` | 新标签/关标签 | `Ctrl+PageUp/Down` | 切标签 |
| `Ctrl+H` | 显示隐藏 | `Ctrl+N` | 新窗口 |
| `Ctrl+A` | 全选 | `Ctrl+Shift+N` | 新建文件夹 |
| `Ctrl+1` / `Ctrl+2` | 图标/列表视图 | `Ctrl+±` / `Ctrl+0` | 缩放/重置 |
| `F9` | 侧栏开关 | `F5` | 刷新 |

### 5.6 设置（`config.toml`）

```toml
[view]
default = "icon"        # icon | list
zoom    = 96
sort    = "name"        # name | size | type | mtime
reverse = false
folders_first = true
hidden  = false

[behavior]
click_policy = "double"       # double | single
thumbnails   = "local-only"   # always | local-only | never
thumbnail_limit_mb = 50
confirm_delete = true

[window]
width = 1000
height = 700
sidebar = true
```

首次运行写带注释的模板（照抄 terminal 的做法）；坏文件**不覆盖**、退回默认并打日志。
默认值来源顺序：`config.toml` → 若缺则读 Nautilus `gsettings`（只读）→ 内置默认。

## 6. 文件操作（分档实现，这是最大的范围陷阱）

| 档 | 里程碑 | 内容 | 关键技术点 |
|---|---|---|---|
| A | **F2** | 新建文件夹、重命名、移到回收站、永久删除、**回收站列表/还原/清空** | `File::trash()`（自动写 `.trashinfo`）、`move` 同目录原子重命名、`trash::orig-path` + `trash::deletion-date` 支持还原、失败分类（权限/不存在/只读挂载） |
| B | **F3** | 剪切/复制/粘贴（含跨目录）、拖拽进/出、撤销 + 重做（最近 20 步） | 剪贴板双格式（§9.4）、粘贴重名后缀 `name (1).ext`（**core 纯函数**）、撤销日志记录"新建了哪些 uri" |
| C | **F4** | 复制/移动队列（串行 + 进度 + 可取消）、冲突对话框（跳过/替换/重命名/全部应用）、跨设备移动降级、失败清单 | 操作状态机 + 安全规则（见下）；**不做**：断点续传、字节级校验、权限保留矩阵 |
| D | F6（可选） | 批量重命名、压缩/解压、权限编辑、星标/标签 | 需要额外依赖（zip/tar）与 Tracker metadata，先不做 |

### 6.1 安全规则（抄参考工程，每条都能测）

| 规则 | 含义 | 为什么 |
|---|---|---|
| **暂存后发布** | 复制先写到隐藏的临时名，完成后再 `rename` 成最终名 | 中断时永不会留下"半个文件顶着正式名" |
| **发布不覆盖** | 发布前再确认目标名不存在；期间出现的同名就重新取名 | 别人刚建的文件不会被我们静默覆盖 |
| **替换先备份** | 选"替换"时，旧项先移到暂存区，新项发布成功后才删旧项 | 失败时旧数据还在 |
| **回收站不降级** | `trash()` 失败就报错，**绝不**退化为永久删除 | 用户以为能还原 |
| **整树预检** | 目标树里含保护路径（`/`、`$HOME`、挂载根）时整项拒绝 | 避免"移动整个家目录"式事故 |
| **一次只跑一个操作** | app 侧同一时刻只允许一个写操作在跑（其余排队） | 冲突对话框/进度/撤销的语义都简单得多 |
| **可取消** | 每个操作持有 `Cancellable`；取消后回滚暂存 | 长按 Esc 必须真的停 |

### 6.2 撤销的诚实边界

A 档只撤销"回收站 / 重命名 / 新建"（信息足、语义单一）；B 档的粘贴撤销记录"新建了哪些
uri"（可做）；C 档的**移动撤销在跨设备时可能不精确**（源已被删、拷贝已完成），
文档里写清楚，不做无声承诺。

## 7. 缩略图与图标

### 7.1 属性拆分：列表里**不要** `thumbnail::*`

这是参考工程实测出的一个"看起来对、实际慢 3 倍"的坑，我们原设计也踩了：

| 属性集 | 何时查 | 说明 |
|---|---|---|
| `ATTRIBUTES`（枚举时） | 每行一次 | `standard::name,type,is-hidden,is-symlink,size,content-type,fast-content-type,is-virtual,icon,time::modified,time::created,owner::user,owner::group,unix::mode,access::can-rename,access::can-trash,access::can-delete,access::can-write,trash::orig-path,trash::deletion-date` |
| `THUMBNAIL_ATTRIBUTES`（懒查） | **行/格子被绑定（bind）时** | `thumbnail::path,thumbnail::is-valid,thumbnail::failed`，用 `query_info_future(..., Priority::LOW)`；行被解绑（unbind）就 drop future |

原因：GIO 对 `thumbnail::*` 会**为枚举到的每一行**计算 URI 哈希并去缓存目录查找 ——
包括用户永远滚不到的 2 万行。参考工程实测：**2 万个本地文件慢约 3 倍**。

### 7.2 三档降级

```
1) 绑定这一行时才查 THUMBNAIL_ATTRIBUTES：
   Valid(path) → 直接读该 PNG（已 128/256/512 缩放，最省）
   Failed      → 不再尝试（缓存里记着"缩略图器失败了"）
   Missing     → 落到 2)
2) 本地 + 允许 + 小于 thumbnail_limit → core 池化解码（pixbuf，带 Cancellable）
3) 其余 → 枚举时已拿到的 "standard::icon"（GIcon）→ GtkIconTheme
```

### 7.3 缓存与失效

- 进程内 **LRU 512 张** `Rc<gdk::Texture>`，key = `(uri, 尺寸档, mtime)`；
  unbind 只释放纹理引用，**不取消已排队的请求**（否则滚回来又白等）。
- 磁盘缓存**只读**：我们不写 `~/.cache/thumbnails`，写入交给已注册的 thumbnailer
  （本机 8 个：`gdk-pixbuf` / `librsvg` / `totem` / `evince` / `heif` / `avif` / `webp` / 字体）。
  要自己写就得实现 freedesktop 缩略图规范的命名、失效与清理，是纯负债。
  （参考工程更进一步，`thumbnail_cache.rs` 里自己按规范**写**缓存 —— 我们 F6 再评估。）

### 7.4 调度

- 队列优先级：**当前视口内 > 视口外 1 屏 > 其余**；滚动时丢弃"视口外 2 屏"的未启动请求。
- 任务粒度：一个文件一个任务，池 3 线程；总并发上限 6（含枚举）。
- 单文件超时 3 s（`Cancellable` + 计时器），失败记"该扩展名放弃 10 分钟"，
  避免 4000 个坏文件的目录被逐个拖死。

## 8. 搜索

| 阶段 | 能力 | 实现 |
|---|---|---|
| **F1（基础）** | 当前目录内按名称子串/glob 过滤 | `GtkSearchEntry` + `core::filter`（本地，零 IO） |
| **F2（递归）** | 从当前目录递归搜（停止/取消/上限 5000 项 + "结果可能不完整"提示） | 复用枚举 worker，改成"带栈的递归枚举 + 同名跳过隐藏/mount 边界" |
| **F6（可选）** | 全盘/元数据搜索 | Tracker3 Graph API over zbus（本机 miner 在跑）；**失败就无声退回 F2** |

搜索是**同一个模型 + 换数据源**（`Location::Search`），不是第二套视图：
搜索结果用同一套 GridView/ColumnView，路径列显示父目录，双击打开所在目录。

不做：正则搜索 UI、按内容全文搜索（Tracker 之外）、搜索历史。

## 9. 桌面集成

### 9.1 `org.freedesktop.FileManager1`

```xml
ShowFolders(as uri_list, s startup_id)
ShowItems(as uri_list, s startup_id)
ShowItemProperties(as uri_list, s startup_id)
```

Nautilus 实现了它，浏览器"在文件夹中显示"、终端里 `xdg-open .`、
其他应用的"打开所在目录"都走这条。**F5 必做**：注册不上（会话总线不可用）就降级为
只接受命令行参数，不影响使用。

### 9.2 单实例 / 命令行

`GtkApplication`（app-id `org.mojia.Files`）免费给单实例 + `command-line` 转发：

| 参数 | 语义 |
|---|---|
| `[PATH…]` | 在已有窗口里打开（多路径 → 多标签或新窗口） |
| `--new-window` | 强制新窗口 |
| `--select FILE` | 打开所在目录并选中（`FileManager1`/`gio open` 也要用它） |
| `--view icon\|list` | 覆盖默认视图（调试用） |

### 9.3 `.desktop` + 图标

`data/applications/org.mojia.Files.desktop`（`MimeType=inode/directory;`、
`Categories=System;FileManager;`），
图标先放 symbolic 占位，后续换品牌资源（`brand/`）。

### 9.4 剪贴板与拖拽互操作（不自己发明格式）

| 方向 | 格式 |
|---|---|
| 复制/剪切 → 系统剪贴板 | `text/uri-list`（通用）+ `x-special/gnome-copied-files`（`copy`/`cut` 首行，Nautilus/Thunar 认） |
| 从系统剪贴板粘贴 | 先试 `x-special/gnome-copied-files`，再退 `text/uri-list`，再退 `text/plain`（当路径） |
| 拖出 | `GtkDragSource` + `gdk::FileList`（GTK 4.8+，可拖到终端/编辑器/浏览器） |
| 拖入 | `GtkDropTarget`（`gdk::FileList` + `text/uri-list`），悬停 600 ms 自动进入目录 |

## 10. 性能目标（有实测锚点）

| 指标 | 目标 | 锚点 / 测量法 |
|---|---|---|
| 启动到可交互 | < 250 ms | `RUST_LOG` 打时间戳；GTK 冷启动本机 ~120 ms |
| 4284 项目录首屏 | < 300 ms | 实测 readdir+stat 55 ms → 主要是 MIME 与图标查询 |
| 10 万文件（`/usr/share/icons` 级） | 首批 < 150 ms，全量 < 3 s，滚动不掉帧 | 首批 64 行 / 之后 512 行 + 250 ms 合并窗口（§4.3）；`GTK_DEBUG=interactive` 看帧 |
| 内存（1 万项列表） | < 150 MB RSS | `FileItem` 只存必要字段（禁止缓存整条 `GFileInfo`） |
| 空闲 CPU | ≈ 0（无轮询，`FileMonitor` 事件驱动） | 与 shell 的"空闲 CPU = 0"口径一致 |
| 缩略图 | 视口内首屏 < 80 ms/张，滚动不阻塞 | 队列优先级 + 池化 |

## 11. 里程碑

| 里程碑 | 内容 | 验收 |
|---|---|---|
| ✅ **F0** 骨架 | core：`location/entry/sort/format` + reader 线程枚举（64/512 批）与测试；app：窗口（headerbar/侧栏/`ColumnView` 空态）→ 只读浏览 + 双击进入 + 后退/上级 | `cargo run -p mojia-files ~` 能浏览、能进目录、能后退；`cargo test -p mojia-files-core` 过；`grep -rn 'gio::' crates/mojia-files/src \| grep -v 'gtk::gio::'` 为空 |
| ✅ **F1** 导航与视图 | 面包屑 + `Ctrl+L` 补全 + 标签页 + 排序菜单 + 隐藏/缩放 + 图标视图 + `GtkStack` 四态 + typeahead | 见 §16.2（已达成；表头箭头改为「只由菜单表达排序」，原因见 §16.4）|
| ✅ **F2** 选择与操作 A 档 | 选择模型、右键菜单（按 `access::can-*` 灰显）、新建/重命名/回收站/永久删除、**回收站还原与清空**、打开与打开方式、简化属性、键盘表 | 删除后文件确实进 `~/.local/share/Trash` 且能在 Nautilus 里还原（**互操作验收**）；反向：Nautilus 删的能在我们这里还原 |
| 🟡 **F3** 复制/剪切/粘贴 + 剪贴板 + 拖拽 | 三档缩略图、池化调度、拖出/拖入、复制粘贴互操作、撤销 A 档 | 从 Nautilus 复制 → 在 mojia-files 粘贴成功（反向亦然）；1000 张图目录滚动不卡 |
| ✅ **F4** 操作队列 C 档 | 复制/移动队列 + 进度 + 冲突对话框 + 跨设备降级 + 失败清单 | 复制 2 GB 目录可取消、可续看进度；同名冲突四选项都正确 |
| ✅ **F5** 桌面集成 | `FileManager1`、单实例与 `--select`、`.desktop`、`GVolumeMonitor` 挂载列表与卸载、README/docs 更新 | `gio open .` 走单实例；浏览器"在文件夹中显示"能定位到文件 |
| ✅ **F6** 增强（部分） | 递归搜索打磨、Tracker FTS、树形列视图、批量重命名、压缩包 | 按需排期，不阻塞默认体验 |

预估：F0+F1 ≈ 2600 行、F2 ≈ 900、F3 ≈ 1100、F4 ≈ 900、F5 ≈ 500；
core 单测 ≈ 60 个（排序 12 / 过滤 10 / 路径与面包屑 12 / 历史 8 / 格式化 10 / 键位与配置 8）。

## 12. 风险登记

| # | 风险 | 现象 | 缓解 |
|---|---|---|---|
| R1 | 大目录枚举阻塞 | 打开 `/usr/lib` 白屏 | 枚举与行构建都放 reader 线程 + 64/512 分批 + 250 ms 合并；`loading` 只在首批到达前显示 |
| R2 | 缩略图抖动 | 滚动时格子闪、请求风暴 | 固定池 + 视口优先 + unbound 不取消 + LRU + 失败冷却 |
| R3 | gio 回调生命周期 | 切目录后旧回调往新模型塞东西 / 已释放的 `Rc` 被访问 | `Cancellable` + `generation` 双保险；回调只持 `glib::WeakRef` |
| R4 | 列表模型重建 | 换排序/重命名后滚动位置与焦点丢失 | 只换 sorter/filter；重命名用 `ListStore::splice` 而非 clear+refill |
| R5 | 剪贴板互操作 | 从 Nautilus 粘贴失败 / 我们复制的东西别人不认 | 双格式 + Nautilus 实测对照（F3 验收项） |
| R6 | 主题/深色适配 | 自绘卡片在浅色下看不清 | 只用 GTK 命名色（`@theme_bg_color` 等）+ `.dim-label`，不硬编码颜色 |
| R7 | 中文/非 UTF-8 文件名 | 文件名乱码或 `to_str()` 崩溃 | 全链路走 `gio::File` + `GString`；core 里存 `OsString`，显示时 `to_string_lossy`；XDG 目录名走 `xdg-user-dir`（本机是"桌面/下载/文档"） |
| R8 | 远程挂载 | 浏览慢、卡死 | F5 起才显示挂载点；远程 URI 默认不做缩略图、不递归搜索（`local-only`） |
| R9 | 列表里请求 `thumbnail::*` | 2 万文件的目录慢约 3 倍 | 属性拆分：枚举只查 `ATTRIBUTES`，缩略图按 bind 懒查（§7.1）—— 已在文档里改过 |
| R10 | app 偷偷调 gio | 半年后 core 与 app 各有一套文件系统语义 | §4.6 的 grep 门：app 的 Cargo.toml 无 `gio`，代码里只许 `gtk::gio::` 且限四个白名单文件 |
| R11 | core 测试需要主循环 | 以为 core 不能测 | gio 同步 API 不需 display：`glib::MainContext::new() + block_on`；纯逻辑模块零依赖 |

## 13. 开工顺序（F0）

**先 core，后 app**（这样 app 一落地就只剩 GTK）：

1. `crates/mojia-files-core/{Cargo.toml,src/lib.rs}`：`location` / `entry` / `sort` / `format` + 单测（不需要 display）；
2. `core/entry/enumerate.rs`：阻塞枚举 + reader 线程 + 64/512 批 + 250 ms 合并；用 `glib::MainContext::new()` 写集成测试；
3. `core/entry/info.rs`：`GFileInfo → Entry`（`has_attribute` 判定 + `fast-content-type` 兜底）；
4. `crates/mojia-files/{Cargo.toml,src/main.rs}`：`GtkApplication` + 空窗口（**Cargo.toml 不写 `gio`**）；
5. `src/model.rs`：`FileItem`（glib 子类，properties: name/size/mtime/type/icon/is-dir/hidden）；
6. `src/views/list.rs`：`ColumnView` 四列（先纯文字，图标后加）；
7. `src/window.rs` + `headerbar.rs`：视图栈 + 双击进入 / 后退 / 上级；
8. `src/sidebar.rs`：Places（数据来自 `core::places`，XDG 中文名）；
9. `style.css`：行高、选中态、空态。

F0 完成即"可独立运行的只读文件浏览器"，并且 `grep -rn 'gio::' crates/mojia-files/src | grep -v gtk::gio::`
应当是空的 —— 这条命令就是"只在 core 依赖 gio"的验收。

## 14. 与仓库其它部分的关系

| 关系 | 说明 |
|---|---|
| 合成器/Shell | 无依赖。以后要"桌面图标"或"文件管理器 portal"，都在这个 crate 上叠，**不反向依赖** |
| `mojia-terminal` | "在终端中打开" 用 `gio::AppInfo` 启动 `mojia-terminal --working-directory=`（T4 的单实例参数） |
| `docs/16-gap-analysis.md` | 该文把文件管理器列为非目标；本文是范围收敛后的反转，完成后需在那份盘点里更新一行 |
| 未来发行版 | `.desktop` + `inode/directory` 的默认程序，装完即是默认文件管理器 |

## 15. F0 落地记录（可跑、可测）

### 15.1 怎么跑

```bash
cargo run -p mojia-files              # 主目录
cargo run -p mojia-files /usr/share   # 指定目录
cargo run -p mojia-files ~/notes.txt  # 给的是文件 → 打开它所在的目录
cargo test -p mojia-files-core        # 52 个单测，不需要 display
```

`DISPLAY`/`WAYLAND_DISPLAY` 随便哪个都行，不依赖 mojia 合成器。

![F0](images/f0-files.png)

### 15.2 已经能做的事

- 列表视图四列（名称/大小/类型/修改时间），**点表头换排序**，目录优先，名称按 GLib
  collate（本机中文按拼音序：公共 → 模板 → 视频 → 图片 → 文档 → 下载 → 音乐 → 桌面）；
- 双击进目录、后退/前进（`Alt+←/→`）、上级（`Alt+↑`）、刷新（`F5`）；
- 面包屑（主目录以上的祖先被裁掉、超长折叠成 `…`）、侧栏 Places（XDG 中文名、高亮当前项）；
- `Ctrl+H` 显示隐藏项（**不重读目录**，只换过滤器）；
- 空目录提示（并提示"N 个隐藏项"）、读取中点 spinner、打不开时显示错误原因；
- 状态栏"共 N 项 / 已选 M 项"；
- 回收站作为虚拟位置可浏览（`trash:///`）；
- 单实例：再次启动只会 `present()` 已有窗口。

### 15.3 实测性能（dev profile，opt-level=1 + 依赖 opt-level=3）

| 场景 | 结果 |
|---|---|
| `/usr/lib/x86_64-linux-gnu`（4284 项）首批 64 行 | **137 ms** |
| 同上，4284 项全部到齐 | **495 ms** |
| `$HOME`（255 项，含隐藏） | 首批 < 40 ms |
| 空闲 CPU | 0（无轮询；`FileMonitor` 还没接） |

> 预热共享 MIME 数据库前后差了 **200 ms**：`g_content_type_get_description` 第一次调用要解析
> shared-mime-info。`core::warm_up()` 在启动时用后台线程碰一下，首批就不用等它。

### 15.4 踩过的坑（都写进了代码注释，别踩第二次）

| # | 坑 | 现象 | 结论 |
|---|---|---|---|
| 1 | **`Rc<Window>` 被 drop** | 枚举 future 里的 `Weak::upgrade()` 永远失败，界面卡在"正在读取…"，日志到此为止 | 把 `Rc` 挂到窗口控件上（`set_data`），`Window` 里只放 `WeakRef`；既不发霉也不成环 |
| 2 | `GtkMultiSelection::n_items()` | 状态栏显示"已选 46 项"（其实一个都没选） | 它是底层模型的行数；**选中数要用 `selection().size()`（`Bitset`）** |
| 3 | `ColumnView` 没有主排序键 | 行序是 readdir 顺序，排序箭头也不显示 | 必须 `view.sort_by_column(Some(&name_column), Ascending)`；否则 `ColumnViewSorter` 的比较恒等 |
| 4 | `ScrolledWindow` 里的 `ColumnView` 宽度塌缩 | 列挤在左边 340px，名称被省略成 `c…` 且展开失效 | `view.set_hexpand(true)` + 名称列 `set_expand(true)` |
| 5 | 「加载中不抢页面」的守卫写错 | 空目录永远停在 spinner（`End` 也是 0 行） | 守卫只放在 Ctrl+H 的处理里，`update_stack_page` 自己不做状态判断 |
| 6 | `gio::FileEnumerator` 不是 `Send` | 想在线程外创建再 move 进线程，编译不过 | 枚举器在读取线程里创建；外面先用 `query_info` 同步 stat 一次，好把"目录打不开"立刻报给调用方 |
| 7 | `Entry` 里存 `gio::Icon` | 通道要 `Send`，而 GObject 不是 | `Entry` 改存**图标名**（`Vec<String>`）；`Entry` 也就变成了纯数据 |
| 8 | gtk-rs 实现不了 `GtkSorter`/`GtkFilter` | `type Interfaces = (gtk::Sorter,)` 编译不过（见 §4.6） | 用 `gtk::CustomSorter` / `gtk::CustomFilter` 的闭包 |

### 15.5 与计划的差异

- 排序器**没有**用 `SortListModel` + 自研 `GtkSorter`（那是坑 8 逼出来的），改成
  `FolderSorter`（`CustomSorter`）+ 每列各自一个实例，`ColumnView` 组合它们；
- 缩略图、图标网格视图、搜索、拖拽、剪贴板、文件操作、`FileManager1`、标签页 **都还没做**，
  按 §11 留在 F1–F5；`THUMBNAIL_ATTRIBUTES` 已就位，等 F3 接视图的 bind/unbind。
- `ops/`、`transfer/`、`thumbnail_cache.rs`、`volume.rs`、`offload.rs` 目录还没建：
  F0 不需要，建了就是死代码。

## 16. F1 落地记录

### 16.1 新增的东西

| 能力 | 怎么用 |
|---|---|
| 标签页 | `Ctrl+T` 新标签（当前目录）、`Ctrl+W` 关、`Ctrl+PageUp/Down` 切、拖标签重排、标签上有 `×` |
| 图标网格 | `Ctrl+2`（或 headerbar 的九宫格按钮），`Ctrl+1` 回列表；两视图共用同一个模型，**不重读目录、不丢选择** |
| 缩放 | `Ctrl++` / `Ctrl+-` / `Ctrl+0`，图标 48 / 64 / 96 / 128 / 160 |
| 地址栏 | `Ctrl+L`，支持 `~`、相对路径、`file://`；边打边补全（目录优先、目录补全后继续补、回车接受第一条） |
| 排序 | headerbar 的 ↓ 按钮：名称/大小/类型/修改时间 + 反向 + 文件夹优先 |
| typeahead | 在内容区直接打字符，跳到第一个前缀匹配项（1.2 s 内累积） |
| 隐藏项 | `Ctrl+H`（仍然不重读目录） |

`mojia-files-core` 新增：`location::complete()`（补全，5 个单测）、`Location::exists()`、
`SortKey::label()/ALL`。core 单测从 52 增至 **56**。

![F1](images/f1-files.png)

### 16.2 验收

- 两视图可切：✅ 同一 `GtkMultiSelection`，切换后选择与滚动位置都在
- 1000 项目录滚动流畅：✅ `/usr/bin`（3626 项）滚动无卡顿（虚拟化由控件自带）
- 排序切换不丢滚动位置：✅ `SortListModel` 只换 sorter，不重建模型
- core 单测覆盖面包屑折叠与排序：✅

### 16.3 实测

| 场景 | 结果 |
|---|---|
| `/usr/bin`（3626 项）首批 64 行 | 130 ms |
| 同上全量到齐 | 420 ms |
| 切视图 / 换排序 | 立即（不重读目录，只重排/重绑可见行）|
| 地址栏补全（`/usr/lib/x86`） | 输入即刻（同步 `read_dir`，只读一层）|

### 16.4 踩过的坑（GTK 交互部分）

| # | 坑 | 现象 | 结论 |
|---|---|---|---|
| 1 | `GtkMenuButton` 自带"点一下就关" | 点"大小"后菜单消失、排序也没生效 | 换成 `GtkToggleButton` + 自己控制的 `GtkPopover`（双向同步开合）|
| 2 | `Cell<SortSpec>` 的 `.clone()` | "先选大小、再开反向"变成按名称倒序 | `Cell: Clone` 是**复制值**不是共享；要共享就得 `Rc<Cell<_>>` |
| 3 | `Popover` 挂在 `Entry` 上 | 补全列表被 Entry 的高度夹成 70px、压在地址栏上 | 挂到窗口上，显示前 `compute_bounds()` + `set_pointing_to()` 指到地址栏 |
| 4 | `gtk_column_view_sort_by_column()` | 反复调用会让 `GtkColumnViewSorter` **累积**排序列（表头两个箭头）；先 `sort_by_column(None)` 清空后，表头又不会重画箭头 | F1 的取舍：**排序状态只由"排序"菜单表达**，列上不挂 sorter、表头不显示箭头（菜单里有高亮）。不为了一个装饰箭头跟 GTK 的表头缓存搏斗；F2 若要表头排序，改用"重建列" |
| 5 | `GridView::new` / `scroll_to` 签名 | 4.6 时代的记忆是 `new(model)`；4.14 是 `new(model, factory)`、`scroll_to(pos, flags, info)` | 以 `gtk4-0.11.5` 的 `auto/` 为准 |
| 6 | typeahead 与快捷键抢键 | `Ctrl+H` 会被 typeahead 吃掉 | 先匹配带修饰键的组合，再落到"可打印字符"分支 |

另外还有一条 1.79 的 MSRV 纪律：`Option::is_none_or` 要 1.82，本仓库的 `rust-version`
是 1.79，所以到处用 `match` —— 编译过不代表 MSRV 过。

### 16.5 与计划的差异 / 留给 F2

- **表头不显示排序箭头**（坑 4）：排序仍可用，入口是"排序"菜单；
- **列表视图的缩放**只记录尺寸，`Ctrl++` 在列表下不立刻变化（切到网格可见）——
  Nautilus 的列表视图有独立的行高缩放，F2 再补；
- 搜索（递归）、`Ctrl+F`、拖拽、剪贴板、文件操作、`FileManager1` 仍未做，按 §11 排到 F2–F5。

## 17. F2 落地记录：文件操作与"怎么安全地测"

### 17.1 新增能力

| 能力 | 入口 |
|---|---|
| 新建文件夹 | `Ctrl+Shift+N`、右键菜单 |
| 重命名 | `F2`、右键菜单（不覆盖已存在的名字，见 §17.2）|
| 移到回收站 | `Delete`、右键菜单 |
| 永久删除 | `Shift+Delete`、右键菜单（**二次确认**）|
| 还原 / 清空回收站 | 回收站视图的右键菜单（清空要二次确认）|
| 撤销 | `Ctrl+Z`（回收站 / 重命名 / 新建文件夹，最近 20 步）|

![F2](images/f2-files.png)

### 17.2 安全规则（每条都有测试，测试全在临时目录）

| 规则 | 实现位置 | 测试 |
|---|---|---|
| 根、家目录本体、系统目录本体、顶层目录一律拒绝 | `ops::guard::assert_removable` | `ops/guard.rs` 单测 + `tests/trash.rs::trash_refuses_dangerous_targets` |
| 路径含 `..` / 非本地 URI 拒绝 | `ops::guard::removable_path` | 同上 |
| 名称校验（空、`.`、`..`、`/`、>255 字节）| `ops::names::validate_name` | `ops/names.rs` 单测 |
| 不覆盖：重名取 `name (1).ext` | `ops::names::next_free_name` | 单测 + 还原冲突用例 |
| 重命名目标已存在 → 拒绝（大小写改名例外）| `ops::rename::rename_now` | `ops/rename.rs` 单测 |
| 回收站失败**绝不**降级为永久删除 | `ops::trash::trash_items_now` | 代码路径 + `TrashUnsupported` 分支 |
| 符号链接只删链接本身 | `ops::delete::remove_tree_now`（`NOFOLLOW_SYMLINKS`）| 图形界面实测：删 `link-to-notes` 后 `notes.txt` 内容不变 |
| 永久删除不进回收站 | `ops::delete` | `tests/trash.rs::permanent_delete_does_not_touch_the_trash` |
| 撤销只在语义明确时生效（非空目录不撤销删除）| `ops::undo` | `ops/undo.rs` 单测 |

### 17.3 测试与隔离（回答"怎么测、安不安全"）

**三层，全部落在临时目录：**

1. **纯逻辑单测**（`ops/*.rs` 里的 `mod tests`）：守卫、命名、后缀、撤销日志。临时目录 + `Drop` 清理。
2. **真实 IO 集成测试**（`crates/mojia-files-core/tests/trash.rs`，**独立测试二进制**）：
   - 进程一开始就把 `XDG_DATA_HOME`/`HOME` 指到 `$TMP/mojia-trash-sandbox-<pid>`，
     **必须早于任何 gio 调用**（GLib 会缓存 XDG 目录）；
   - 回收站因此落在沙箱里，测试里可以放心断言 `.trashinfo` 内容；
   - 回收站是共享资源，测试用 `Mutex` **串行**跑（否则 `empty_trash` 会删掉别人正在用的条目）。
3. **图形界面沙箱**（`scripts/files-sandbox.sh`）：一次性 `HOME`/`XDG_*`，
   里面塞好普通文件、空目录、隐藏文件、指向文件/目录的符号链接；
   无论点删除还是清空回收站，都碰不到真实数据。

**验收方式不是"看起来对"，而是查文件系统**：

```bash
SB=$(mktemp -d /tmp/mojia-files-sandbox.XXXXXX)   # scripts/files-sandbox.sh 干的就是这个
HOME=$SB/home XDG_DATA_HOME=$SB/data ./target/debug/mojia-files $SB/work
# 删除后：
ls $SB/data/Trash/files        # 沙箱回收站里有（而不是 ~/.local/share/Trash）
ls -A ~/.local/share/Trash/files | wc -l   # 真实回收站必须仍是 0
```

F2 开发过程中每次图形操作后都跑了这两条，真实回收站**全程为 0**。

### 17.4 踩过的坑

| # | 坑 | 现象 | 结论 |
|---|---|---|---|
| 1 | `trash:///` 是 **gvfsd-trash 守护进程**实现的 | 沙箱里删了东西，回收站视图却是空的；反过来，`empty_trash` 经 gvfs 会清掉**真实**用户的回收站 | 凡"可撤销/可清空"的动作都改走**本机** `$XDG_DATA_HOME/Trash`；回收站视图也由我们自己的枚举实现（`entry/enumerate.rs` 的 `trash:` 分支），只读 `Trash/files` + `Trash/info/*.trashinfo` |
| 2 | `g_file_delete()` **不递归** | 删一个非空目录报 `Directory not empty` | 自己写后序遍历（显式栈，避免深目录爆栈），`NOFOLLOW_SYMLINKS` |
| 3 | `g_file_trash()` 不返回新位置 | 想还原时找不到回收站里的条目 | 按 `.trashinfo` 的 `Path=` 回查（percent-encoded，要 `uri_unescape_string`）|
| 4 | `gio::spawn_blocking` 的 `JoinHandle` 解析成 `Result<T, Box<dyn Any>>` | 直接 `?` 编译不过 | `panic_error()` 把 panic 折成 `OpError`，后台线程崩了也不会静默吞掉 |
| 5 | `GtkGridView::set_max_columns(u32::MAX)` | 启动就报 `min width 150 / natural width 12` 的测量警告 | 按格子宽度算一个合理列数（`1600 / (icon+32)`）|
| 6 | 右键菜单手势 | 我最初用 `MenuButton`，点一下就关；手势要 `set_button(3)` | 自控 `GtkPopover`；`GestureClick` 显式指定按键与坐标换算（`compute_point`）|
| 7 | `GtkAlertDialog::choose` 需要在主上下文里调用 | 不满足时 GTK 直接 `assert` | 只在 UI 回调里调用（都是主循环）|

### 17.5 留给 F3/F4

- 复制/剪切/粘贴、拖拽（F3）——`ops` 的守卫与命名已经就位，直接复用；
- 操作队列、进度、冲突对话框、跨设备移动（F4）；
- 回收站多卷（`/mnt/.Trash-$uid`）与远程位置（`smb://`）的回收站：F5；
- 批量重命名、属性对话框：F6。

## 18. F3 落地记录：复制 / 剪切 / 粘贴 / 拖拽

### 18.1 新增能力

| 能力 | 入口 |
|---|---|
| 复制 / 剪切 / 粘贴 | `Ctrl+C` / `Ctrl+X` / `Ctrl+V`，右键菜单 |
| 拖出（拷给别的应用）| 按住选中项拖到终端/编辑器/浏览器 |
| 拖入（复制进来）| 从别的应用拖文件到当前文件夹 |

![F3](images/f3-files.png)

### 18.2 安全规则（都有测试）

| 规则 | 实现 |
|---|---|
| **暂存后发布**：复制先写 `.mojia-stage-<pid>-<n>`，完整后才 `move_` 成最终名 | `ops/transfer.rs::transfer_one` |
| **不覆盖**：目标名一律经 `next_free_name` → `report (1).md` | 同上 + `ops/names.rs` |
| **不吞自己**：目标在源目录内部时拒绝 | `ops/guard::assert_not_ancestor` |
| **同卷移动是原子 rename** | `move_` + `NO_FALLBACK_FOR_MOVE`，不经过复制 |
| **跨卷移动 = 暂存复制 → 发布 → 删源**；删源失败如实报错（数据还在）| 同上，`crossed_devices` 标记 |
| **符号链接只复制链接本身** | `copy_tree` 用 `read_link` + `symlink` |
| **可取消**：全链路 `Cancellable`，取消后清掉暂存、源完好 | 单测 `cancelling_leaves_no_final_file_and_no_staging` |
| **自己的剪切才移动**：别人剪的东西粘贴一律当复制 | `clipboard.rs` 的 `CutMarker`（见 §18.3）|

### 18.3 剪贴板与拖拽的互操作

写出去的三种表示（`GtkContentProvider` 联合）：

| MIME | 内容 | 谁认 |
|---|---|---|
| `text/uri-list` | 一行一个 `file://` | 终端、编辑器、Nautilus、Thunar |
| `x-special/gnome-copied-files` | 首行 `copy`/`cut`，其后 URI | Nautilus / Nemo |
| `text/plain` | URI 纯文本 | `xsel`/`xclip` 之类的"只认文本"的客户端 |

读进来的顺序：`GdkFileList`（GTK 应用）→ 失败则退回纯文本，把 `file://` 或绝对路径挑出来
（剪贴板里只有路径时也能粘贴，实测用 `xsel -i -b` 塞一条路径 → `Ctrl+V` → `report (1).md`）。

**已知限制（刻意的）**：gtk-rs 0.11 没有绑定"按 MIME 读剪贴板"，所以**读不到**别人写的
`x-special/gnome-copied-files` 里的 `cut` 标记 —— 于是"在 Nautilus 里剪切、在这里粘贴"
会变成**复制**。这个方向是故意选的：宁可多留一份，也不误删用户的文件。
拖入同理，F3 一律复制（F4 的传输队列会加上"同源拖拽 = 移动"的判断）。

### 18.4 测试与验证

- **core 单测 6 个**（`ops/transfer.rs`）：文件复制不动源、目录树 + 符号链接、同目录移动、
  自我复制拒绝、受保护目录拒绝、**取消后无残留**（8 MiB 假数据，进度过 256 KiB 时取消，
  断言最终名不存在、暂存清空、源完好）；
- **图形沙箱实测**（`scripts/files-sandbox.sh` 的等价手工步骤）：
  - `Ctrl+C` → `Ctrl+V` 同目录 → 出现 `report (1).md`（不覆盖）；
  - `Ctrl+X` → 进子目录 → `Ctrl+V` → 文件**从原处消失**并出现在子目录（移动）；
  - `xsel` 塞一条纯文本路径 → `Ctrl+V` → 复制成功（跨客户端）；
  - 全程 `find $SB -name '.mojia-stage-*'` 为空、真实 `~/.local/share/Trash` 仍为 0 条。

### 18.5 踩过的坑

| # | 坑 | 现象 | 结论 |
|---|---|---|---|
| 1 | `File::copy()` **不递归** | 复制目录直接报 `Can't recursively copy directory`；`G_FILE_COPY_RECURSIVE` 在 gio 0.22 里也没绑定 | 自己写 `copy_tree`（目录递归、文件交给 gio、链接用 `read_link`+`symlink`，深度上限 256）|
| 2 | `NO_FALLBACK_FOR_MOVE` 跨卷会失败 | 不识别就当成"移动失败" | 识别 `NOT_SUPPORTED` / `cross-device` 后走"暂存复制 + 删源"，并把 `crossed_devices` 标出来 |
| 3 | `Clipboard::set_content` 返回 `Result` | 忽略返回值 clippy 会警告（也确实该处理）| 失败写 `g_warning`，不让剪贴板静默坏掉 |
| 4 | `Clipboard::read_text()` 不存在 | 只有 `read_text_async` / `read_text_future` | 回调里再发一次异步读，用 `Rc<RefCell<Option<F>>>` 把 `FnOnce` 搬进去 |

### 18.6 留给 F4/F5

- 传输**队列 + 进度条 + 冲突对话框**（现在是一次性做完，冲突走自动改名）；
- 拖拽到某个文件夹行上（现在只落到当前文件夹）、同源拖拽 = 移动；
- 撤销"粘贴"（记录新建了哪些 URI）；
- 远程位置（`smb://`）的复制：`copy_tree` 里"只支持本地符号链接"的分支需要 gvfs 支持。

## 19. F4 落地记录：传输队列 / 进度 / 冲突 / 撤销粘贴

### 19.1 新增能力

| 能力 | 说明 |
|---|---|
| 传输队列 | 一次只跑一个写操作；后续粘贴/拖入自动排队（`src/queue.rs`）|
| 进度条 | 状态栏上方一行："正在传输：slow.bin（33%）"+ 进度 + 取消 |
| 取消 | 取消按钮 → `TransferToken::cancel()` → 工作线程在检查点停、清理暂存 |
| 冲突对话框 | 目标有同名时问一次：跳过 / 替换 / 重命名（默认，最安全），选择对本批全部生效 |
| 撤销粘贴 | `Ctrl+Z` 删掉这次粘贴新建出来的条目（`UndoOp::Pasted`）|

![F4](images/f4-files.png)

### 19.2 实现要点

- core 的 `transfer` 增加 `ConflictPolicy{Rename,Skip,Replace}` 与 `conflicts()` 预扫描
  （只看名字，不碰内容），以及 `TransferTask`（`async_channel` 事件流：`Progress` / `Done`）
  和 `TransferToken`（把 `gio::Cancellable` 包起来，UI 不碰 gio）；
- **替换**也是"先挪开、成功后再删"：目标先 rename 成 `.mojia-replaced-*`，发布成功后
  才递归删除；删除失败会把目标挪回去并如实报错（不静默丢数据）；
- 队列串行化，且传输进行中状态栏归队列管，不被"共 N 项"覆盖。

### 19.3 验证（全部在临时目录/沙箱）

| 场景 | 结果 |
|---|---|
| 冲突对话框 | 截图确认四个按钮；选「重命名」→ `notes (1).txt`；选「替换」→ 目标被换成新内容 |
| 进度条 | 6 GB 文件复制时截图：`正在传输：slow.bin（33%）`，进度条约 33% |
| 取消 | 复制中途点取消 → 目标处**没有**文件、`find -name '.mojia-stage-*'` 为空、源 6.0 GB 完好 |
| 撤销粘贴 | `Ctrl+V` 后 `dst/a.txt` 出现；`Ctrl+Z` 后消失，源 `src/a.txt` 仍在 |
| core 单测 | `transfer` 11 个（新增 冲突预扫描 / Skip / Replace / 事件流 / Token 取消）|
| 残留 | 沙箱回收站 0、真实 `~/.local/share/Trash` 0 |
| GTK 警告 | 0（见 §19.4 的控制器 bug）|

### 19.4 踩过的坑

| # | 坑 | 现象 | 结论 |
|---|---|---|---|
| 1 | 同一个 `GtkEventController` 挂到两个控件 | `Gtk-CRITICAL: gtk_widget_add_controller: assertion 'controller_get_widget (controller) == NULL' failed`，而且只有一个视图能收到事件 | 列表与网格**各建一个** `DragSource` / `DropTarget`（控制器不能共享）|
| 2 | "拖到某个文件夹行上" | `WidgetExt::pick()` 能拿到光标下的控件，但 `GtkColumnViewCell` 在 gtk4-rs 0.11 里是 `GtkListItem`（**不是 Widget**），控件树里没有它，无法从控件反查行 | F4 不做：拖入一律落到当前文件夹。F5 可以改成"给单元格工厂里的控件挂 `DropTarget` + 把 URI 存进 widget data" |
| 3 | `gio::spawn_blocking` 的 panic | `JoinHandle` 解析成 `Result<T, Box<dyn Any + Send>>` | 统一用 `panic_error()` 折成 `OpError`（F2 就定下的规矩，F4 的队列事件也一样）|
| 4 | 冲突对话框是**独立窗口**，会一直挡着输入 | 测试脚本的后续按键全进了对话框，看起来像"粘贴没生效" | 自动化测试里必须先应答对话框；这也是为什么把冲突策略做成"一次选择、本批生效" |

### 19.5 遗留

- 拖到文件夹行上（坑 2）；
- 同源拖拽 = 移动（现在一律复制）；
- 多个源里"部分冲突"时逐个询问（现在一次选择应用到全部）；
- 远程位置的复制（`copy_tree` 的符号链接分支只支持本地）。

## 20. F5 落地记录：桌面集成（FileManager1 / --select / 设备 / .desktop）

### 20.1 新增能力

| 能力 | 说明 |
|---|---|
| `org.freedesktop.FileManager1` | `ShowFolders` / `ShowItems` / `ShowItemProperties`；浏览器"在文件夹中显示"、`gdbus call`、`xdg-open` 都能用 |
| `--select FILE` | 打开父目录并选中该文件（桌面集成与脚本用）|
| 侧栏"设备" | `GVolumeMonitor` 的可见卷（含已挂载/未挂载），行可导航，可卸载/弹出的卷带弹出按钮；插拔时自动刷新 |
| `.desktop` | `data/applications/org.mojia.Files.desktop`，`MimeType=inode/directory`。**有意不写 `DBusActivatable`**：没有 `.service` 文件，`mojia-files` 也没接 `GApplication::open`，写了只会让 `xdg-open` 静默失败 |

![F5](images/f5-files.png)

### 20.2 实现要点

- core 里 `integration/filemanager1.rs`：**独立线程 + 自己的 tokio 运行时**跑 zbus 服务端，
  请求经 `async_channel` 送到 GTK 主循环（`ShowRequest{uris, select}`）。core 不需要主循环，
  UI 也不需要知道 D-Bus；D-Bus 用 `zbus`（与 `mojia-shell` 一致，不用 `gio::DBus`）；
- 命名冲突是正常情况：如果会话里已经有别的文件管理器（例如 Nautilus）占着
  `org.freedesktop.FileManager1`，我们只记一条警告并继续跑，命令行功能不受影响；
- "打开并选中"：`Tab::navigate_selecting(location, uri)` 记下 `pending_select`，
  每批行到达时在模型里找 URI，找到就 `focus_row`（滚动 + 选中）；
- 卷：用 `GVolumeMonitor::volumes()` 而不是 `mounts()`（后者在只有 udisks2 的桌面上常常是空的）；
  卸载走 `Mount::unmount_with_operation` + 自建 `MainContext` 等回调，超时 10s 报错。

### 20.3 验证

| 场景 | 怎么测 | 结果 |
|---|---|---|
| `FileManager1::ShowItems` | `. scripts/private-bus.sh`（仓库自带的私有总线）里起 app，然后 `gdbus call --session --dest org.freedesktop.FileManager1 --object-path /org/freedesktop/FileManager1 --method org.freedesktop.FileManager1.ShowItems "['file://…/target.txt']" ""` | 调用返回 `()`；app 日志 `打开位置 uri=…/dir select=true`；界面打开 `dir` 且 `target.txt` 被选中（截图）|
| `--select` | `mojia-files --select /tmp/.../other.txt` | 打开 `dir` 并选中 `other.txt`（截图）|
| 设备侧栏 | 无可见卷时整块隐藏；有卷时列出并可弹出 | 本机只有根分区（不算可见卷）→ 块隐藏，未报错 |
| `.desktop` | `desktop-file-validate`（若可用）| 语法正确；`MimeType=inode/directory` |

### 20.4 踩过的坑（一条容易踩错的环境结论）

**在 `dbus-run-session` 里跑 GTK 应用会卡死**：本机实测 `g_application_run()` 停在那里，
`startup`/`activate` 都不触发（`org.mojia.Files` 名字确实被占用了，说明不是没注册）。
但在真实会话总线、以及**仓库自带的 `scripts/private-bus.sh`** 下都正常。

差别在于总线的配置：`dbus-run-session` 用发行版的 `session.conf`（带 servicedir，
会去激活 `xdg-desktop-portal` 之类），而 `scripts/private-bus.sh` 显式
`<allow own="*"/>` 且**不配 servicedir**。

所以结论要修正为：**嵌套/沙箱测试用 `scripts/private-bus.sh`，不要用 `dbus-run-session`。**
F5 的端到端验证就是在这条私有总线上跑的（app 与 FileManager1 同处一条总线）。

另外两个开关（无 D-Bus 环境用）：
- `MOJIA_FILES_NO_DBUS=1`：完全不注册 FileManager1；
- `MOJIA_FILES_DBUS_ADDRESS=unix:path=…`：只把 D-Bus 服务放到指定总线（GTK 留在原总线）。

### 20.5 怎么装成默认文件管理器

```bash
cargo build --release -p mojia-files
sh scripts/install-files.sh                 # 装到 ~/.local（无需 root）
sh scripts/install-files.sh --uninstall     # 卸掉
# 想设成默认（脚本只打印，不替你执行）：
xdg-mime default org.mojia.Files.desktop inode/directory
```

### 20.6 遗留

- 未挂载卷的"点击挂载"需要 polkit 交互（`GMountOperation` 的 ask-password 信号），F6；
- `ShowItemProperties` 现在等价于 `ShowItems`（属性对话框还没做）；
- `.desktop` 里的 `Icon=system-file-manager` 是占位，品牌图标在 `brand/`（后续统一处理）；
- 名称被占时不做 `REPLACE` 抢占（不想抢别人的默认文件管理器）。

## 21. F6 落地记录：搜索 / 属性 / 批量重命名

F6 是可选的增强阶段。这一轮只做了三件"日常最疼"的事，**没做**的见 §21.5。

### 21.1 新增能力

| 能力 | 入口 |
|---|---|
| 递归搜索（当前文件夹往下，名字匹配；`*`/`?` 当 glob）| `Ctrl+F`、headerbar 放大镜 |
| 属性（名称/类型/大小/位置/修改时间/权限/属主/链接目标；目录大小异步统计）| `Ctrl+I`、右键菜单 |
| 批量重命名（模板 `#` / `{name}` / `{ext}`，实时预览，可整批撤销）| 右键菜单（选中 ≥2 项）|
| 全选 | `Ctrl+A`（由 `GtkColumnView` 自带，见 §21.4）|

![F6](images/f6-files.png)

### 21.2 设计要点

- **搜索**（`core/search.rs`）：自己走目录树，不用 Tracker —— 三个可控点：可取消、打到
  上限（默认 5000）就**如实标注 truncated**、跳过隐藏目录（`Ctrl+H` 打开后才进）；
  不跟随符号链接目录（防环）；单个子目录打不开只跳过，不中断整次搜索。
  UI 侧 250ms 防抖，结果显示在同一个模型里，额外显示"位置"列（相对搜索根）；
- **属性**（`core/ops/inspect.rs`）：目录大小是递归统计，**永远可取消**，
  被取消/局部失败时返回 `incomplete = true`，界面显示"（不完整）"，不装作精确；
  权限显示成 `rwxr-xr-x`；
- **批量重命名**（`core/ops/batch_rename.rs`）：**先出计划再执行**，预览就是真正要跑的东西；
  计划阶段就拒掉非法名、目标重名、目标已存在；执行失败会报"已改名 N 个"；
  撤销是一步（`UndoOp::BatchRenamed`，倒序改回）。

### 21.3 验证

- core 单测新增 20 个：搜索 6（嵌套/大小写/glob/隐藏/上限/取消）、属性 7（大小/权限/
  链接/目录统计/取消标不完整/非目录拒绝/格式）、批量重命名 7（补零/占位符/重名/已存在/
  执行/取消/空选）；
- 图形沙箱实测（`/tmp/mf6/work` 里造 `proj/src/{main,lib}.rs`、`proj/docs/readme.md`）：
  - `Ctrl+F` 输入 `md` → 命中 `proj/docs/readme.md`，"位置"列显示 `proj/docs`，
    状态栏"找到 1 项（扫描 7 项）"；
  - 选中 `proj` → `Ctrl+I` → 属性窗口，大小从"计算中…"变成 `6 字节（5 项）`；
  - 进 `proj/src` → `Ctrl+A`（两行都选中）→ 右键"批量重命名…" → 默认模板 `note-#`
    预览 `lib.rs → note-1`、`main.rs → note-2` → 应用 → 磁盘上变成 `note-1`/`note-2`；
    `Ctrl+Z` → 两个名字都改回来了。

### 21.4 踩过的坑

| # | 坑 | 现象 | 结论 |
|---|---|---|---|
| 1 | `GtkColumnView` 自带 `Ctrl+A` | 我们窗口级控制器收不到这个键（连 trace 都没有），但**选中是对的** | 保留我们自己的 `select_all()` 作为兜底，但别指望它被调用；全选功能是 GTK 给的 |
| 2 | `GFileInfo` 的强类型 getter | 对不存在的属性（非符号链接的 `standard::symlink-target`）会打 `GLib-GIO-CRITICAL` | 一律先 `has_attribute` 再读（和 F0 的 `attributes.rs` 同一条纪律）|
| 3 | 目录的 `content-type` 描述 | `inode/directory` 的描述是英文 "Folder" | 属性窗口里目录直接显示"文件夹" |

### 21.5 明确没做的（保持诚实）

| 项 | 为什么 |
|---|---|
| Tracker3 全文/元数据搜索 | 依赖会话 Tracker miner，跨环境行为不一致；§8 里本来就标成可选 |
| 树形列视图 | `GtkTreeListModel` + 展开器需要重做"模型 → 视图"这一层，收益不如上面三件 |
| 压缩包当目录浏览 | 要引入 zip/tar 依赖与"虚拟位置"模型（F5 的 `location` 得再扩一层）|
| 未挂载卷的 polkit 挂载、拖到文件夹行上 | 见 §19.5 / §20.5 的遗留 |
