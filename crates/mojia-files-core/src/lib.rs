//! mojia-files 的核心：**文件系统语义 + 纯逻辑**，零 GTK。
//!
//! 分层（见 `docs/20-file-manager-plan.md` §4.1）：
//!
//! - **gio 只在这个 crate 里**：枚举、属性、回收站、挂载、打开方式、桌面集成；
//!   UI 层（`mojia-files`）的 Cargo.toml 里没有 `gio`；
//! - 与显示无关的部分（排序、面包屑、历史、格式化、键位、配置）放在这里，
//!   没有 display 也能 `cargo test`；
//! - 需要主循环的地方（异步枚举、监控）用 [`glib::MainContext::new`] 自建上下文，
//!   不依赖 GTK 的默认主循环。
//!
//! 设计取舍来自两类实证：本机 `nautilus 46.4` 的行为（§3）与
//! `AKolenda/openxplorer` 的 `ox-core`（§3.4，只读设计、不抄代码）。

pub mod entry;
pub mod format;
pub mod fs;
pub mod history;
pub mod integration;
pub mod location;
pub mod ops;
pub mod places;
pub mod search;
pub mod sort;
pub mod volume;

/// 预热共享 MIME 数据库与格式化器。
///
/// 首次调用 `g_content_type_get_description` 会解析 shared-mime-info（实测能让首批
/// 行晚到约 300 ms）。在启动时用一个后台线程碰一下，第一批行就不用等它。
pub fn warm_up() {
    std::thread::spawn(|| {
        let _ = gio::content_type_get_description("text/plain");
        let _ = gio::content_type_get_generic_icon_name("text/plain");
        let _ = glib::format_size(1024);
    });
}

/// GLib 日志域：和仓库其它部分一样，一条 `GLIB_DOMAIN=mojia-files` 过滤全部日志。
pub const LOG_DOMAIN: &str = "mojia-files";
