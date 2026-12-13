# 26 · 文本编辑器（mojia-text）：方案与实施计划

> 背景：`docs/16-gap-analysis.md` 之后仓库里有终端 / 文件管理 / 浏览器 / 设置 / 图片查看，
> **没有任何东西认领 `text/plain`**。`mojia-files` 双击文本只是 `xdg-open`
> （`crates/mojia-files-core/src/integration.rs`），干净机器上等于没反应。
>
> 本文定下的是**反直觉的那一半**：编辑器**不**自绘。

## 0. 一句话

一个 GTK4 + **GtkSourceView 5** 的 `mojia-text`，带「十六进制（只读）」模式；
不做自研画布、不做独立 hex 编辑器。

## 1. 关键决策

| # | 决策 | 理由 |
|---|---|---|
| D1 | **用 GTK4 + GtkSourceView 5**，不自绘 | 见 §2。文本编辑器真正难的是 shaping / 换行 / bidi / `zwp_text_input_v3` 客户端 / 无障碍，这四样全是「图形库 + 工具包」的地盘，重造一遍等于再写一个终端级工程 |
| D2 | **不抽 `mojia-canvas`** | 上一轮提议的「shm 表面 + 字形图集 + damage + 视口」就是**图形库本身**。仓库已有 `ab_glyph`/`fontdb` 只是为了画候选窗那 10 个字形（`crates/mojia-ime-wayland/src/popup.rs`），把它抬成通用图层等于在仓库里养一个玩具 toolkit，收益只服务一个应用 |
| D3 | **hex 不做独立应用**，是文本编辑器的只读模式 | 独立 hex 编辑器意味着第二套窗口 / 第二份 .desktop / 第二套「最近文件」。而 99% 的使用场景是「这文件打不开，我想看一眼里面是什么」——那正好是文本编辑器该接住的话 |
| D4 | **hex 模式只读** | 可写 hex 要引入 patch 缓冲、区间写回、撤销栈、外部修改合并、崩溃安全——一整套独立的数据模型。v1 没有需求支撑这个成本 |
| D5 | hex 视图用 **`GtkListView` + 自定义 `gio::ListModel`**（GTK 自己虚拟化） | 见 §6。**不用** GtkTextView 装整个文件（内存），也**不用**「窗口化 GtkTextView」（会和 `GtkAdjustment` 抢位置），更**不用**分页（多一套翻页 UI，且滚动条语义丢失）。`ListModel` 按 index 要一行文本，GTK 只创建可见行的 widget |
| D6 | 逻辑层 `mojia-text-core`（零 GTK） | 与 `mojia-files-core` / `mojia-terminal-core` / `mojia-image-core` 一致：纯函数 + 单测 |
| D7 | 编码探测 / 换行识别**不自己写** | `GtkSourceFileLoader` 已经做了（§5.1）。core 只留「决策」，不重复实现 |
| D8 | GtkSourceView 是**硬依赖**（不做 feature gate） | 与 `vte4` 在 `mojia-terminal` 里的处理一致；optional feature 只会让 CI 分两套编译 |

## 2. 被否掉的两条路（留档，别再提）

1. **自研 shm 画布 + `cosmic-text`**。技术上可行（候选窗已经证明 `wayland-client` + `ab_glyph`
   能跑），但要补：UAX #14 断行、UAX #9 bidi、逐 cluster 字体回退、彩色 emoji、
   选区/光标/软换行、`wl_data_device` 客户端侧剪贴板，**以及 `zwp_text_input_v3` 客户端**
   ——后者在仓库里一行都没有（只有 `mojia-comp` 的 server 侧
   `src/handlers/text_input.rs` 和 `mojia-ime-wayland` 的 `input_method_v2` 侧），
   因为到今天所有应用都是 GTK/Qt，GTK 的 IM module 替我们做了。
   这条路是「为了不用 GTK 而先写半个 GTK」。
2. **独立 `mojia-hex`**。见 D3。真要可写 hex 的那天，正确的做法是给 `mojia-text`
   加一个可写模式（复用同一个撤销栈 / 保存管线），而不是另起一个应用。

## 3. 范围

### v1 要

- 多标签（对齐 `mojia-files` / `mojia-web` / `mojia-terminal` 的既有交互）。
- 打开：命令行路径、`text/plain` 关联、`mojia-files` 的「打开方式」。
- 语法高亮（`GtkSourceLanguageManager` 按文件名/MIME 猜，可手动改）。
- 查找/替换：`GtkSourceSearchContext` 的增量高亮 + 正则。
- 行号、当前行高亮、括号匹配、自动缩进（GtkSourceView 自带，开开关即可）。
- 编码与换行风格可见 + 可改（`GtkSourceFile`）。
- 未保存标记、外部修改检测、`Ctrl+S` / `Ctrl+Shift+S`（保存副本）。
- **hex 模式（只读）**：见 §6。触发方式：自动嗅探成二进制 / 手动「以十六进制查看」。
- 跟随深色模式切换样式方案（`GtkSourceStyleSchemeManager`）。

### v1 不要

- 可编辑 hex。
- 分屏、列编辑（多光标）、代码折叠之外的花活。
- LSP / 补全 / snippet（GtkSourceView 有 API，但那是 v2 的事）。
- 打印。
- 会话恢复（上次开了哪些 tab）。

## 4. 依赖与构建

**先讲版本策略：见 [`docs/02` §12.1](02-architecture.md)。** 一句话：声明取“代码真正用到的
最高 API”，不取本机装得上的最新；本机只要能把 `libgtksourceview-5-dev` 装上就行。

依赖声明：

```toml
# feature 级别 = 我们在代码里用到的最高 API 引入版本（由编译验证，不是本机版本）
gtk = { package = "gtk4", version = "0.11", features = ["v4_12"] }
sourceview5 = { version = "0.11", features = ["v5_2", "gtk_v4_12"] }
```

- `gtk_v4_12`：因为仓库的 `gtk4` 已经是 `v4_12`（`docs/02` §12.1 有实测依据）。
  两处 feature 必须同代，否则 glib/pango 的 feature 集合会被合成到更高一级。
- `v5_2`：我们只用 5.0 级别的 API（`GtkSourceFileLoader/Saver`、`SearchContext`、
  `StyleSchemeManager`、`LanguageManager`）。若 T0 编译时发现某个 API 需要 5.4/5.6，**只提到
  刚好够用的那一级**，并在 commit 里写清是哪个符号。
- **不要写本机版本**：本机是 5.12，把它写进 Cargo.toml 就等于“只支持新发行版”，
  和“通用 Linux 桌面”的目标相反。

### 4.1 本机实测（只是开发便利，不构成版本要求）

| 项 | 状态 |
|---|---|
| 运行时 `libgtksourceview-5.so.0` | **已装** `/usr/lib/x86_64-linux-gnu/libgtksourceview-5.so.0`（`libgtksourceview-5-0` 5.12.0） |
| 开发文件 `libgtksourceview-5-dev` | **缺**：无 `gtksourceview-5.pc`、无 `/usr/include/gtksourceview-5`；apt 候选 `5.12.0-1build1` |
| Rust 绑定 | `sourceview5` 0.11.3，与本仓 `gtk4` 0.11.5 同一代 ✅ |

runtime 5.12 只是“本机能跑”，**不影响**上面声明的 `v5_2` 地板（本机 5.12 ≥ 5.2，向下兼容）。

**和 VTE 的差别（好消息）**：VTE 那次要同时解 `-dev` 和 `-0` 两个 .deb，还得跟系统已装的
`libvte-2.91-common` 版本死磕（`scripts/setup-deps.sh` 里 `_fetch_tmp` 那段就是为它写的）。
GtkSourceView 这次**系统已有运行时、apt 候选与运行时同版本**，所以：

- 只需 `apt-get download libgtksourceview-5-dev` 一个包；
- **不需要**临时索引那套逻辑（`_fetch_tmp` / `_deb_ver` 对版本比较）；
- **不需要**改 `scripts/env.sh` 的 `LD_LIBRARY_PATH`——运行时库在系统里，`PKG_CONFIG_PATH`
  那段循环本来就包含 `$MOJIA_DEPS/usr/lib/*/pkgconfig`，加完自动生效。

`scripts/setup-deps.sh` 追加第 3 步，直接照 `install_vte4` 抄：

```sh
install_sourceview5() {
    if pkg-config --exists gtksourceview-5; then
        echo "GtkSourceView 5: 系统里已有 $(pkg-config --modversion gtksourceview-5)，跳过"
        return 0
    fi
    # apt-get download libgtksourceview-5-dev → dpkg -x 到 $MOJIA_DEPS
    # 与 VTE 一样：.deb 里的 .pc 写死 prefix=/usr，解包后 sed 改成 $MOJIA_DEPS/usr
}
```

> 落地时先验证一件事：`dpkg -x` 之后 `gtksourceview-5.pc` 里的 `Requires` 是否只依赖
> `gtk4`/`libxml-2.0`（都已在系统里）。若它还要求什么没装的东西，dev 包就换成
> `apt-get download libgtksourceview-5-dev libgtksourceview-5-0` 双解。
> 这条在第一个 commit 里就要跑通，不要等写到 UI 才发现。

## 5. 架构

```
crates/mojia-text-core/    零 GTK，可单测
    sniff.rs      二进制/文本判定（前 8 KiB + BOM）
    hex.rs        行文本格式化（16 字节/行 + ASCII 列）、总行数、偏移 ↔ 行映射、
                  按块读文件（1 MiB/块，LRU 保留 4 块）
    open.rs       "这条路径该怎么开"的纯决策（Text / Hex / TooBig / Refuse）
    encoding.rs   候选编码清单（UTF-8 / GB18030 / Big5 / ISO-8859-1 …）与展示名

crates/mojia-text/         GTK4 + GtkSourceView 5
    main.rs       命令行（路径 / --hex / --line）
    window.rs     标签页、快捷键、外部修改检测、状态栏
    text_page.rs  GtkSourceView 页（高亮 / 搜索 / 编码 / 保存）
    hex_page.rs   GtkListView + 自定义 ListModel（虚拟化只读 hex）
```

### 5.1 `GtkSourceFileLoader` 替我们做的（所以 core 不做）

- 编码探测（可给候选清单做 hint，最终由 loader 决定）；
- BOM 识别；
- 换行风格（LF / CRLF / CR）识别与保存时还原；
- 压缩？（否）。

core 里只留**决策**：这条路径到底该走 text 还是 hex、超多大算超。

## 6. hex 模式（只读，虚拟化列表）

### 6.1 三条路的对比（为什么是 `GtkListView`）

| 做法 | 滚动条语义 | 内存 | 代价 |
|---|---|---|---|
| A. GtkTextView 装**整个**文件 | 正确 | 行数 × 行文本。32 MiB → 200 万行 ≈ 150 MB 文本，GTK 直接卡死 | 简单，但只对小文件成立 |
| B. GtkTextView **窗口化**（只留可视 ± N 行，滚动时重建 buffer） | **坏** | 小 | 见下。这是 GTK 里最脏的一类活 |
| C. **`GtkListView` + 自定义 `ListModel`** | 正确 | 只算可见行 + 4 块字节 | 需要一个 `ListModel` 子类（~60 行） |

B 的问题不是「难写」，是**语义上不可能做对**：

1. `GtkTextView` **没有 model**。它的滚动条表达的是「buffer 里这段文本的高度」，不是
   「文件里的第几行」。窗口化之后 buffer 永远只有 4096 行，所以滚动条**永远只有 4096 行那么长**
   ——拖到底也不是文件末尾，用户没法「边拖边看」地扫过整个文件。
2. 每次重建 buffer（删全部 + 插 4096 行）都会**重置 `vadjustment`**，位置被拉回，
   连续拖动时表现为抖动/回弹。
3. 用户拖滚动条时你无法得知「他想到文件的哪个偏移」，因为滚动条只表达窗口内位置。
   要补就得**自己隐藏 `vadjustment` + 自管一个滚动条 + 自己做位置换算**——那就是自己写控件，
   和 D1/D2 「不自绘、不自造控件」直接冲突。

C 正好是 GTK 里**为这件事准备好的抽象**：`GtkListView` 持有一个 `gio::ListModel`，
只对便宜的行调 `item()` 建 widget；滚动条天然覆盖 `n_items` 行——也就是整个文件。
所以分页那套（页号/翻页按钮/页内偏移换算/末页补白）**整块删掉**，代码更少、行为和
普通列表一致（平滑滚动、拖动、Home/End、`scroll_to`）。

### 6.2 模型与字节

- 行数：`total_rows = ceil(len / 16)`（一次除法，`hex.rs` 里可单测）。
- 行文本：`00000000  48 65 6c 6c 6f 20 57 6f  72 6c 64 0a 00 00 00  |Hello Wo........|`
  —— 8 位十六进制偏移（现在可以显示**绝对**偏移，因为行号本身就是全局的）、两个 8 字节组、
  ASCII 列（非可打印显示 `.`）。
- 字节：`hex.rs` 的 `Chunks` 按 1 MiB 块读取，LRU 保留最近 4 块（≈4 MiB 常驻）。
  `ListModel::item()` 只读它要的那块，**不做** mmap：mmap 省事但文件被外部截断时是
  SIGBUS（进程直接死），而这里的缓存逻辑只有几十行、还能单测。
- 模型是只读的（`item_type = gtk::StringObject::static_type()`），选中行可 `Ctrl+C`
  复制该行文本。

### 6.3 交互

- 打开即停在 `row 0`；状态栏 `行 12,288 / 524,288 · 偏移 0x00030000 · 共 8.0 MiB`，随滚动更新。
- 滚动 = 原生滚动（平滑、可拖、Home/End 到文件首尾）。
- `Ctrl+G` 跳偏移：`0x1f40` / `8000` → `list_view.scroll_to(row, gtk::ListScrollFlags::NONE, None)`。
  **这个 API 是 GTK 4.12**，而仓库的 `gtk4` 地板已经是 `v4_12`（`docs/02` §12.1；`mojia-files/src/tab.rs:380`
  已经在用同款 API），所以跳偏移**不额外抬地板**。
- 顶部横幅：`以十六进制查看（只读）` + 「用文本方式重试」、「用其它应用打开」。
- **v1 不做 hex 内查找**（`GtkSourceSearchContext` 只服务文本页；列表没有文本 buffer）。
  想做的时候是「扫一遍 `Chunks` 得到命中行号列表」——属于 core 里的纯函数，不是控件工作。

### 6.4 判定规则（`sniff.rs`，单测覆盖）

| 输入 | 结果 |
|---|---|
| 空文件 | Text |
| `UTF-16/32` BOM | **Hex**（v1 不转码，见风险 R2） |
| 前 8 KiB 含 `\0` | Hex |
| 前 8 KiB 非法 UTF-8 序列占比 > 30% | Hex |
| 其余 | Text |
| 文本但 > 32 MiB | Text，只读 + 横幅「大文件，以只读方式打开」 |

> 判定只在打不开的时候才被用户看见，所以规则要**保守**：宁可把一个古怪的文本当 hex 显示
> （用户点一下「用文本方式重试」就回去了），也不要把二进制塞进 GtkSourceView 里演乱码。

## 7. 白拿的东西（写清楚，免得有人重复实现）

`GtkSourceView` 直接给：撤销/重做（`GtkSourceUndoManager`）、增量搜索 + 高亮
（`GtkSourceSearchContext`）、语言识别 + 样式方案、行号/当前行/括号匹配/自动缩进、
`GtkSourceFile` + `GtkSourceFileSaver`（编码与换行的保留式保存、原子替换）。

**不要**在 core 里再写一套 undo 或搜索。core 只写算术和判定。

## 8. 保存与数据安全

- 保存走 `GtkSourceFileSaver` + `g_file_replace`（内部就是临时文件 + rename，原子）。
- **外部修改检测**：打开时记 `(mtime, size, inode)`；`Ctrl+S` 前重查，变了就问
  「覆盖 / 另存 / 重新载入」。这是编辑器最容易丢数据的地方，第一版就要有。
- 文件被删 / 权限没了：状态栏红字 + 禁用保存，不静默失败。
- 只读文件：横幅提示 + `Ctrl+S` 转「保存副本」。

## 9. 桌面集成

| 位置 | 动作 |
|---|---|
| `data/applications/org.mojia.Text.desktop` | `MimeType=text/plain;text/x-*;application/json;application/xml;…`；`Exec=mojia-text %U` |
| `mojia-files` 右键 | 「以十六进制查看」→ `mojia-text --hex <path>`。**只在 Files 里加一个菜单项**，hex 仍然住在编辑器里 |
| `scripts/install-text.sh` | 照 `install-files.sh`：装二进制 + `.desktop` + `xdg-mime default` |
| **`.desktop` 本地化** | `Name[zh_CN]` 已真的生效：`mojia-shell/src/desktop_entry.rs` 现在按
`LC_ALL → LC_MESSAGES → LANG` 的顺序查 `Name[lang_COUNTRY@mod]` → `Name[lang_COUNTRY]` →
`Name[lang@mod]` → `Name[lang]` → `Name`（规范顺序，空值跳过）；所以 Overview / Dock 里
会显示「终端」「图片查看器」「文件」，而不只是英文 |
| **不写 `DBusActivatable`** | 所有 `org.mojia.*.desktop` 都不写这个键。理由：它需要同时有
`data/dbus-1/services/*.service`（绝对路径）+ 应用接住 `GApplication::open`，我们现在
两样都没有（`mojia-files` 自己解析 `std::env::args()`，`mojia-web` 是 `HANDLES_COMMAND_LINE`）。
写了只会让 `xdg-open` 走 D-Bus 然后把文件扔掉。启用条件写在 `docs/19` T4 第 3 条 |
| 顺带 | `mojia-terminal` 与 `mojia-viewer` 已补 `.desktop`（`org.mojia.Terminal` / `org.mojia.Viewer`）+ 各自的 `scripts/install-*.sh`；否则应用网格里能点出来的自带应用只有 3 个 |

## 10. 测试

**core 单测**（不需要显示器，进 `cargo test --workspace`）：

- `sniff`：空 / 纯 ASCII / UTF-8 中文 / 带 NUL / UTF-16 BOM / 半截 UTF-8 / 前 8 KiB 之后才有 NUL；
- `hex`：`total_rows` 整除与不整除、末行不足 16 字节的补白、`row → offset` 与反向映射的往返性质（property test）、非可打印字节显示 `.`、`Chunks` 跨块边界读（块大小故意设成 16 的倍数与大文件末块短读）；
- `open`：阈值边界（32 MiB ± 1）。

**手工验收**（GUI 不进单测，照 `docs/24` 的做法列清单）：

1. `mojia-text README.md` → 有高亮，`Ctrl+F` 增量高亮；
2. 双击 `.txt` → 默认编辑器是 `org.mojia.Text`；
3. `mojia-text /bin/ls` → 自动进 hex，**滚动条能拖到文件末尾**，平滑滚动不抖动，状态栏偏移随滚动变；
4. `mojia-files` 右键「以十六进制查看」→ 起在 hex 页；
5. 中文输入：在编辑器里用 `mojia-ime-wayland` 打「你好」→ 候选窗位置正确、
   预编辑内联高亮正常（**这条是 v1 的必测项**——它验证了「用 GTK 就等于白拿 IME」这个前提）；
6. GB18030 文件（`iconv -f UTF-8 -t GB18030`）→ 「重新用编码打开」→ 中文正常，保存后仍是 GB18030；
7. CRLF 文件保存后仍是 CRLF；
8. 外部 `sed -i` 改文件 → `Ctrl+S` 时弹「覆盖 / 另存 / 重新载入」。

## 11. 性能目标（有实测锚点）

| 指标 | 目标 | 锚点 |
|---|---|---|
| 冷启动到可交互 | < 300 ms | `docs/20-file-manager-plan.md:591` 实测本机 GTK 冷启动 ~120 ms |
| 打开 4 KiB 文本 | < 50 ms（不含启动） | — |
| 打开 32 MiB 文本 | < 1 s | 超过就降为只读 |
| hex 滚动 | 不掉帧（600 行/秒以上） | 行文本懒格式化，只算可见行；字节命中只读块缓存，未命中才 1 MiB 读盘 |

## 12. 里程碑

| 里程碑 | 内容 | 验收 |
|---|---|---|
| **T0 · 依赖打通** | `setup-deps.sh` 加 `install_sourceview5`；`mojia-text-core` 骨架 + `sourceview5` 空窗口 | `cargo build` 绿；`mojia-text /etc/hostname` 能显示 |
| **T1 · 能编辑** | 标签页、打开/保存、高亮、行号、未保存标记、`Ctrl+S` | 验收 1、2、7 |
| **T2 · 能查能换** | 搜索/替换、编码与换行菜单、外部修改检测、保存副本 | 验收 6、8 |
| **T3 · hex 模式** | `sniff` + `hex` core（行格式化/块缓存）、`ListModel` + `GtkListView`、跳偏移、Files 右键 | 验收 3、4 |
| **T4 · 收尾** | `install-text.sh`、`.desktop`、终端/viewer 的 `.desktop`、深色样式方案跟随 | 应用网格里 6 个自带应用都能点出来 |

## 13. 风险

| # | 风险 | 应对 |
|---|---|---|
| R1 | `libgtksourceview-5-dev` 的 `.pc` 还有别的 `Requires` 没装 | T0 第一个 commit 就验证；必要时连 `-0` 包一起解 |
| R1b | 声明的 `v5_2` 在真码里不够用（某个 API 需要 5.4/5.6） | 只提到「刚好够」那一级，commit 里写清符号；**不要**为了省事直接写本机版本 |
| R2 | UTF-16 文件 v1 只给 hex，用户会觉得「这本该是文本」 | 横幅明说「UTF-16 暂以十六进制显示」；v2 做 UTF-16 → UTF-8 内存转换 + 保存时转回（**转换保存是数据风险，必须单测往返**） |
| R3 | 大文件（32 MiB+）把 GTK 主循环拖死 | 阈值 + 只读；真要读大文件是另一个工程（流式 + 分页文本），v1 明确不做 |
| R4 | hex 只读视图被当成「能写」 | 窗口标题、状态栏、横幅三处都写「只读」；模型本身不提供写接口，不是靠 `editable=false` 撑 |
| R6 | `ListModel::item()` 在主线程同步读盘，慢盘（NFS/USB）上快速滚动会卡顿 | 块缓存 + 未命中时先返回占位行并排队重读；阈值：单次未命中 > 5 ms 就改成后台线程读块 |
| R7 | `ListModel` 子类需要 `gio::subclass` 样板（容易写错 `items_changed`） | 模型只有 1 个不做增删的动态段，`n_items` 在打开时固定；单测里直接用 `ListModel::n_items/item` 跑 |
| R5 | 与 `mojia-web`/`mojia-files` 的快捷键不一致 | 快捷键表集中在一处，对齐 `Ctrl+T/W/F/S` 的既有含义 |

## 14. 明确不做（v1）

可写 hex、hex 内查找、UTF-16 转码保存、LSP/补全、分屏、列选择、打印、会话恢复、
markdown 预览、minimap。

## 15. 与仓库其它部分的关系

- **`mojia-files`**：只加一个右键菜单项 + `xdg-mime` 关联，不动它的 VFS 层
  （`docs/25-vfs-plan.md` 那条线继续独立演进；本编辑器 v1 用 `GtkSourceFile` 直接走
  GIO，不走 VFS，远程文件等 VFS 成熟后再接）。
- **`mojia-terminal` / `mojia-viewer`**：本轮已补 `.desktop` + `scripts/install-{terminal,viewer}.sh`
  （两边都过了 `desktop-file-validate`）；viewer 的 `MimeType` 只列 `mojia-image-core`
  当前真能解码的格式（`Format::is_decodable()`）——AVIF/HEIF/JXL/SVG 解码排在 V5，
  现在声称支持只会让用户选中我们然后看到错误。
- **`mojia-ime-wayland`**：零改动，但验收第 5 条是它和 GTK 这条链的回归测试。

## 16. 一句话总结

**用工具包换掉一整个工程**：GtkSourceView 替我们买了 shaping、换行、IME、无障碍和撤销栈，
我们只写一个 `sniff` + 一个只读 `ListModel`；hex 是编辑器的一个只读模式，不是第二个应用。
