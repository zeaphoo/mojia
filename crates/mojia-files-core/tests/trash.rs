//! 回收站的真实 IO 测试。
//!
//! **必须**跑在自己的进程里（`tests/*.rs` 就是一个独立测试二进制）。
//!
//! 回收站由 worker 进程执行，所以除了 `XDG_DATA_HOME` 还要给它一个专属的
//! `MOJIA_VFS_SOCKET_DIR`——否则会连上别的测试已经拉起的 vfsd，而那套 worker
//! 用的是真实用户的环境变量。这样回收站会落在临时目录里，绝不写
//! `~/.local/share/Trash`。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use mojia_files_core::ops;
use mojia_files_core::ops::trash::TrashReport;

/// 本进程唯一的沙箱根：`$root/{data,home,work}`。
fn sandbox() -> &'static PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("mojia-trash-sandbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("data")).expect("建 data");
        std::fs::create_dir_all(root.join("home")).expect("建 home");
        std::fs::create_dir_all(root.join("work")).expect("建 work");
        // 这两行必须在任何 gio 调用之前：
        // 由此回收站落在 $root/data/Trash，配置落在 $root/home/.config。
        std::env::set_var("XDG_DATA_HOME", root.join("data"));
        std::env::set_var("HOME", root.join("home"));
        // 回收站现在由 **worker 进程** 执行，所以它必须带着这套环境变量起来：
        // 给这次测试一个专属的 vfsd/worker（而不是复用别的测试拉起的那个）。
        std::fs::create_dir_all(root.join("run")).expect("建 run");
        std::env::set_var("MOJIA_VFS_SOCKET_DIR", root.join("run"));
        root
    })
}

/// 回收站是**共享资源**（同一个 $XDG_DATA_HOME/Trash），所以这些测试必须串行：
/// 并行跑时 `empty_trash` 会把别的用例正在用的条目删掉。
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn work() -> &'static Path {
    static WORK: OnceLock<PathBuf> = OnceLock::new();
    WORK.get_or_init(|| sandbox().join("work"))
}

fn uri_of(path: &Path) -> String {
    glib::filename_to_uri(path, None::<&str>)
        .unwrap()
        .to_string()
}

/// 每次测试用唯一名字，避免共享同一个回收站时互相干扰。
fn unique(tag: &str) -> PathBuf {
    work().join(format!(
        "{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ))
}

fn trash_dir() -> PathBuf {
    sandbox().join("data").join("Trash")
}

#[test]
fn trash_then_restore_is_a_round_trip() {
    let _serial = serial();
    let path = unique("roundtrip.txt");
    std::fs::write(&path, b"hello trash").expect("写文件");

    let report: TrashReport = ops::trash::trash_items_now(&[uri_of(&path)]);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert_eq!(report.trashed.len(), 1);
    assert!(!path.exists(), "工作目录里应当没了");

    // 回收站在沙箱里，而不是 ~/.local/share/Trash
    let files = trash_dir().join("files");
    let info = trash_dir().join("info");
    assert!(files.is_dir(), "回收站落在 {:?}", files);
    assert!(info.is_dir(), "回收站 info 落在 {:?}", info);

    // info 文件里记着原始路径（percent-encoded）
    let recorded = report.trashed[0].original_path.clone();
    assert_eq!(recorded, path.display().to_string());
    // 回收站是共享的，按 Path= 找到属于我们这条的 .trashinfo
    let info_text = std::fs::read_dir(&info)
        .expect("读 info")
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .find(|text| {
            text.lines().any(|line| {
                line.strip_prefix("Path=").is_some_and(|recorded_path| {
                    let decoded = glib::uri_unescape_string(recorded_path, None::<&str>)
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| recorded_path.to_string());
                    decoded == recorded
                })
            })
        })
        .expect("有一条属于我们的 .trashinfo");
    assert!(
        info_text.contains("DeletionDate="),
        "要有删除时间：{info_text}"
    );

    // 还原回原路径（走本机 Trash 目录，不经过 gvfs）
    let restored =
        ops::trash::restore_original_now(&report.trashed[0].original_path).expect("应当能还原");
    assert!(path.exists(), "还原后应当回到原处");
    assert_eq!(std::fs::read(&path).expect("读"), b"hello trash");
    assert_eq!(restored.to_uri, uri_of(&path));
}

#[test]
fn restore_uses_a_free_name_when_the_original_is_taken() {
    let _serial = serial();
    let path = unique("taken.txt");
    std::fs::write(&path, b"first").expect("写文件");
    let report = ops::trash::trash_items_now(&[uri_of(&path)]);
    let item = report.trashed[0].clone();

    // 原位置又出现了一个同名文件
    std::fs::write(&path, b"second").expect("写文件");
    let restored = ops::trash::restore_original_now(&item.original_path).expect("还原");
    let restored_path = glib::filename_from_uri(&restored.to_uri).expect("解析").0;
    assert_ne!(restored_path, path, "不能覆盖占位的同名文件");
    assert_eq!(std::fs::read(&path).expect("读"), b"second");
    assert_eq!(std::fs::read(&restored_path).expect("读"), b"first");
}

#[test]
fn trash_refuses_dangerous_targets() {
    let _serial = serial();
    let report = ops::trash::trash_items_now(&["file:///".to_string(), "file:///etc".to_string()]);
    assert!(report.trashed.is_empty());
    assert_eq!(report.failed.len(), 2);
    assert!(Path::new("/etc").exists());
}

#[test]
fn a_folder_goes_to_trash_whole() {
    let _serial = serial();
    let dir = unique("folder");
    std::fs::create_dir_all(dir.join("inner")).expect("建目录");
    std::fs::write(dir.join("inner/a.txt"), b"x").expect("写");
    let report = ops::trash::trash_items_now(&[uri_of(&dir)]);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(!dir.exists());

    let item = &report.trashed[0];
    let restored = ops::trash::restore_original_now(&item.original_path).expect("还原");
    let restored_path = glib::filename_from_uri(&restored.to_uri).expect("解析").0;
    assert!(restored_path.join("inner/a.txt").exists(), "整棵树回来了");
}

#[test]
fn empty_trash_removes_what_we_put_there() {
    let _serial = serial();
    let path = unique("empty-me.txt");
    std::fs::write(&path, b"x").expect("写");
    let report = ops::trash::trash_items_now(&[uri_of(&path)]);
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    let emptied = ops::trash::empty_trash_now();
    assert!(emptied.failed.is_empty(), "{:?}", emptied.failed);

    // 本机回收站（临时目录里的那个）应当空了
    let files = trash_dir().join("files");
    let left = std::fs::read_dir(&files)
        .map(|dir| dir.count())
        .unwrap_or(0);
    assert_eq!(left, 0, "清空后回收站 files 里不该还有东西");
    assert!(!path.exists());
}

#[test]
fn new_folder_and_rename_in_a_temp_dir() {
    let _serial = serial();
    let parent = unique("dir");
    std::fs::create_dir_all(&parent).expect("建目录");
    let parent_uri = uri_of(&parent);

    let created = ops::create::create_folder_now(&parent_uri, "项目").expect("新建");
    let created_path = glib::filename_from_uri(&created).expect("解析").0;
    assert!(created_path.is_dir());

    let renamed = ops::rename::rename_now(&created, "项目 (v2)").expect("重命名");
    assert!(parent.join("项目 (v2)").is_dir());
    assert!(!parent.join("项目").exists());

    // 撤销：改回原名
    ops::rename::rename_back_now(&renamed.to_uri, &renamed.from_uri).expect("改回");
    assert!(parent.join("项目").is_dir());
}

#[test]
fn permanent_delete_does_not_touch_the_trash() {
    let _serial = serial();
    let path = unique("delete-me.txt");
    std::fs::write(&path, b"x").expect("写");
    let count = |dir: &Path| std::fs::read_dir(dir).map(|dir| dir.count()).unwrap_or(0);
    let before = count(&trash_dir().join("files"));

    let report = ops::delete::delete_items_now(&[uri_of(&path)]);
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(!path.exists());

    assert_eq!(
        before,
        count(&trash_dir().join("files")),
        "永久删除不该往回收站里放东西"
    );
}

#[test]
fn the_trash_view_lists_local_trash_entries() {
    let _serial = serial();
    let path = unique("view-me.txt");
    std::fs::write(&path, b"in the trash").expect("写文件");
    let report = ops::trash::trash_items_now(&[uri_of(&path)]);
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    // 回收站视图也是我们自己的实现（本机 Trash 目录），所以沙箱里也看得见。
    let rows = mojia_files_core::entry::read_all("trash:///").expect("列回收站");
    let row = rows
        .iter()
        .find(|row| row.name == path.file_name().unwrap().to_string_lossy())
        .expect("刚删的条目应当在回收站视图里");
    assert_eq!(
        row.trash_orig_path.as_deref(),
        Some(path.display().to_string().as_str()),
        "回收站视图要带原始路径，否则没法还原"
    );
    assert!(row.trash_deletion_date.is_some(), "要有删除时间");
    assert!(!row.uri.is_empty());
}

#[test]
fn stats_count_items_and_bytes_then_drop_to_zero() {
    let _serial = serial();
    // 目录里套文件：统计要递归，但条目数只算顶层一条
    let dir = unique("stats-dir");
    std::fs::create_dir_all(&dir).expect("建目录");
    std::fs::write(dir.join("a.txt"), vec![b'x'; 1000]).expect("写文件");
    std::fs::write(dir.join("b.txt"), vec![b'y'; 24]).expect("写文件");

    let before = ops::trash::trash_stats_now();
    let report = ops::trash::trash_items_now(&[uri_of(&dir)]);
    assert!(report.failed.is_empty(), "{:?}", report.failed);

    let after = ops::trash::trash_stats_now();
    assert_eq!(after.items, before.items + 1, "一个目录算一条");
    assert!(
        after.bytes >= before.bytes + 1024,
        "大小要把目录里的文件算进去"
    );

    let emptied = ops::trash::empty_trash_now();
    assert!(!emptied.all_failed());
    assert_eq!(
        ops::trash::trash_stats_now(),
        ops::trash::TrashStats::default()
    );
}
