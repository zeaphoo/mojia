//! `gtk_source_file_loader_set_candidate_encodings` 的安全包装（`docs/26` 验收 6）。
//!
//! 为什么需要手写 FFI：`sourceview5` 0.11 的 safe 绑定**没有**导出这个函数，
//! 但 C 头（`gtksourcefileloader.h:69`）和 `sourceview5-sys` 里都有它。
//!
//! 语义：给 loader 一组"候选编码"。只放一个就等价于**强制**用这个编码——
//! 这就是「用 GB18030 重新打开」。`GtkSourceFile` 的 `encoding` 是只读属性
//! （`gtksourcefile.h` 里只有 getter），所以没有别的入口。
//!
//! 所有权：GSList 的**节点**由我们建、由我们释放；loader 会自己 ref 里面的
//! `GtkSourceEncoding`（GLib 集合类型的常规约定），所以不需要 we 保存它们。

use glib::translate::ToGlibPtr;
use sourceview5::Encoding;

/// 让 `loader` 只用 `encoding` 解码。
pub fn force_encoding(loader: &sourceview5::FileLoader, encoding: &Encoding) {
    unsafe {
        let list = glib::ffi::g_slist_prepend(
            std::ptr::null_mut(),
            encoding.as_ptr() as glib::ffi::gpointer,
        );
        sourceview5::ffi::gtk_source_file_loader_set_candidate_encodings(
            loader.to_glib_none().0,
            list,
        );
        glib::ffi::g_slist_free(list);
    }
}
