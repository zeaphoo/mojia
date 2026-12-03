//! mojia-web 的纯逻辑层。
//!
//! 刻意**不依赖 GTK / WebKit**：地址栏判定、键位、标签组、会话序列化这些
//! 本来就和窗口系统无关，抽出来才能在没有 display（也没有 WebKit）的环境里跑测试
//! （和 `mojia-terminal-core` / `mojia-files-core` 同一套分层，见 docs/21 §4.1）。
//!
//! | 模块 | 内容 |
//! |---|---|
//! | [`cli`] | 命令行参数（`--engine stub`、`--new-window`、目标 URL） |
//! | [`omnibox`] | 地址栏输入分类（URL / 搜索 / 本地路径 / 外链）与搜索引擎 |
//! | [`command`] | 键位解析（`<Ctrl>Shift+t`）与命令表 |
//! | [`session`] | 会话模型：窗口 / 横排标签条 / 标签组 / 分屏树 + 不变量校验；以及外壳用的最小快照 |
//! | [`session_store`] | 会话文件读写：原子写、坏文件隔离（`session.json.bad`） |
//! | [`tabsearch`] | 标签搜索（`Ctrl+Shift+E`）的排序打分 |
//! | [`tabgroups`] | 标签组：组 → 标签两级模型 + 标签条布局（组头/折叠） |
//! | [`bookmarks`] | 书签：扁平列表 + JSON 原子读写 |
//! | [`history`] | 历史：行类型 + SQL 文本（连接在 UI 侧） + 日期分组 |
//! | [`bookmarks_io`] | 书签导入/导出（Netscape Bookmark 格式） |
//! | [`permissions`] | 站点权限：默认拒绝 + origin 维度记忆 |
//! | [`internal`] | 内部页 `mojia://start` / `mojia://about` 的 HTML |
//! | [`suggest`] | 地址栏补全：标签/书签/历史/搜索四档打分 |
//! | [`splitview`] | 左右分屏（Firefox Split View 那种两栏，不分上下） |
//! | [`config`] | 配置（`config.toml`）：下载询问/下载目录、标签休眠上限 |
//! | [`memory`] | 标签休眠策略：该丢哪个标签（纯函数） |
//! | [`lru`] | 极简 LRU 缓存（缩略图用） |
//! | [`atomic`] | 原子写文件（会话/书签共用） |
//! | [`paths`] | XDG 路径（`MOJIA_WEB_HOME` 可整体重定向，测试用） |

pub mod atomic;
pub mod bookmarks;
pub mod bookmarks_io;
pub mod cli;
pub mod command;
pub mod config;
pub mod history;
pub mod internal;
pub mod lru;
pub mod memory;
pub mod permissions;
pub mod omnibox;
pub mod paths;
pub mod session;
pub mod session_store;
pub mod splitview;
pub mod suggest;
pub mod tabgroups;
pub mod tabsearch;
