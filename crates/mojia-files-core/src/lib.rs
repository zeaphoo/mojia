//! mojia-files 的核心：**文件系统语义 + 纯逻辑**，零 GTK。
//!
//! 分层（见 `docs/20-file-manager-plan.md` §4.1）：
//!
//! - **文件系统语义只在这个 crate 里**，而且走自研 VFS（`mojia-vfs`，见 `docs/25`）；
//!   UI 层（`mojia-files`）既不认识 VFS 也不认识 gio；
//! - 与显示无关的部分（排序、面包屑、历史、格式化、键位、配置）放在这里，
//!   没有 display 也能 `cargo test`；
//! - 异步都做成"工作线程 + 通道"（`entry::Listing`、`ops::run_blocking`），
//!   需要主循环的地方由调用方自己转（`docs/20` §4.3：线程转换不在主循环）。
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

/// 预热格式化器与 MIME 猜测表。
///
/// 换成 `mime_guess` 之后不再需要解析 shared-mime-info，但第一次查表仍会建索引；
/// 在启动时用一个后台线程碰一下，第一批行就不用等它。
pub fn warm_up() {
    std::thread::spawn(|| {
        let _ = crate::entry::classify::guess_content_type("warm-up.txt");
        let _ = glib::format_size(1024);
    });
}

/// GLib 日志域：和仓库其它部分一样，一条 `GLIB_DOMAIN=mojia-files` 过滤全部日志。
pub const LOG_DOMAIN: &str = "mojia-files";
