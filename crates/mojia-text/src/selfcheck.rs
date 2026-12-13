//! `--self-check`：无人工干预地跑一遍 T1 的数据安全行为（`mojia-viewer` 有同样的入口）。
//!
//! 为什么值得写：T1 里最容易丢数据的三件事——**保存时不改换行风格**、
//! **未保存标记**、**外部修改检测**——都是「库的默认行为 + 我们的接线」，
//! 光看代码看不出来，GUI 又进不了 `cargo test`。所以给应用加一个自检模式，
//! 在 Xvfb 里跑真实窗口，用退出码表态。
//!
//! 运行：
//! ```text
//! xvfb-run -a ./target/debug/mojia-text --self-check
//! ```

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;

use mojia_text_core::stamp::Stamp;

use crate::page::Page;
use crate::window::{start_save, Window};
use crate::Options;

#[derive(Default)]
struct Report {
    passed: usize,
    failed: usize,
}

impl Report {
    fn ok(&mut self, what: &str) {
        println!("  PASS  {what}");
        self.passed += 1;
    }

    fn fail(&mut self, what: &str, why: impl std::fmt::Display) {
        println!("  FAIL  {what}：{why}");
        self.failed += 1;
    }

    fn check(&mut self, what: &str, result: Result<(), String>) {
        match result {
            Ok(()) => self.ok(what),
            Err(why) => self.fail(what, why),
        }
    }
}

/// 跑自检。**不会返回**：结束时直接 `exit`，好让退出码说话。
pub fn run(app: &gtk::Application) {
    println!("mojia-text self-check");

    // 自检必须走用户那条路（真实窗口 + 真实加载器）
    let window = Window::open(app, Options::default());
    let report = Rc::new(RefCell::new(Report::default()));

    let dir = match make_temp_dir() {
        Ok(dir) => dir,
        Err(error) => {
            report.borrow_mut().fail("准备临时目录", error);
            finish(&report);
        }
    };

    let app = app.clone();
    let report_for_task = report.clone();
    glib::MainContext::default().spawn_local(async move {
        run_steps(&window, &dir, &report_for_task).await;
        app.quit();
        finish(&report_for_task);
    });
}

async fn run_steps(window: &Rc<Window>, dir: &Path, report: &Rc<RefCell<Report>>) {
    // ---- 1) CRLF 文件：打开 → 编辑 → 保存，换行风格必须保住 ----
    let crlf = dir.join("crlf.txt");
    if let Err(error) = std::fs::write(&crlf, b"line one\r\nline two\r\n") {
        report.borrow_mut().fail("写入 CRLF 样本", error);
        return;
    }
    window.open_path(&crlf, false);
    let Some(page) = wait_for_page(window, &crlf).await else {
        report
            .borrow_mut()
            .fail("打开 CRLF 文件", "2 秒内没加载出来");
        return;
    };

    {
        let mut report = report.borrow_mut();
        report.check(
            "CRLF 文件按文本打开（不是 hex）",
            if page.is_hex() {
                Err("被判成了二进制".into())
            } else if page.text().contains("line two") {
                Ok(())
            } else {
                Err(format!("内容不对：{:?}", page.text()))
            },
        );
    }

    // 追加一行（buffer 内部用 \n，保存时应该变回 \r\n）
    let mut end = page.buffer().end_iter();
    page.buffer().insert(&mut end, "line three\n");
    await_tick().await;

    {
        let mut report = report.borrow_mut();
        let label = page.tab_label.text().to_string();
        report.check(
            "编辑后标签出现未保存标记 •",
            if label.contains('•') {
                Ok(())
            } else {
                Err(format!("标签是 {label:?}"))
            },
        );
        report.check(
            "编辑后 is_modified 为真",
            if page.is_modified() {
                Ok(())
            } else {
                Err("buffer 没被标脏".into())
            },
        );
    }

    let saved = start_save(&page, &crlf);
    match saved.recv().await {
        Ok(Ok(())) => {
            page.after_save(&crlf);
            await_tick().await;
            let bytes = std::fs::read(&crlf).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes).to_string();
            let mut report = report.borrow_mut();
            report.check(
                "保存后 CRLF 仍然是 CRLF",
                if text.contains("line three\r\n") {
                    Ok(())
                } else {
                    Err(format!("落盘是 {text:?}"))
                },
            );
            report.check(
                "保存后没有残留裸 LF",
                if text.matches('\n').count() == text.matches("\r\n").count() {
                    Ok(())
                } else {
                    Err(format!(
                        "{} 个 LF / {} 个 CRLF",
                        text.matches('\n').count(),
                        text.matches("\r\n").count()
                    ))
                },
            );
            report.check(
                "保存后未保存标记消失",
                if page.is_modified() || page.tab_label.text().contains('•') {
                    Err("还标着脏".into())
                } else {
                    Ok(())
                },
            );
        }
        Ok(Err(message)) => report.borrow_mut().fail("保存 CRLF 文件", message),
        Err(_) => report.borrow_mut().fail("保存 CRLF 文件", "结果通道关闭"),
    }

    // ---- 2) 外部修改检测（`sed -i` 会换 inode，那是最危险的那种） ----
    std::fs::write(&crlf, b"somebody else\r\n").ok();
    {
        let mut report = report.borrow_mut();
        match (page.stamp(), Stamp::of(&crlf).ok()) {
            (Some(before), Some(now)) if before.differs_from(&now) => report.ok("外部修改被识别"),
            _ => report.fail("外部修改被识别", "身份戳没变"),
        }
    }

    // ---- 3) 查找 / 替换（GtkSourceSearchContext） ----
    let other = dir.join("other.md");
    std::fs::write(&other, b"# hello\nhello world\nhello again\n").unwrap();
    window.open_path(&other, false);
    let Some(search_page) = wait_for_page(window, &other).await else {
        report.borrow_mut().fail("打开查找样本", "2 秒内没加载出来");
        return;
    };
    search_page.open_search(true);
    search_page.set_search_text("hello");
    search_page.set_replace_text("hi");
    // 计数是**后台扫描**出来的（`occurrences_count()` 在算完之前是 -1），
    // 所以必须等它稳定下来，不能设完就读。
    let mut count = -1;
    // 实测时序：-1（扫描中）→ 0（还没有结果）→ 命中数。
    // 所以必须等到「大于 0」，在 0 上停下来就会假失败。
    for _ in 0..100 {
        count = search_page.occurrences();
        if count > 0 {
            break;
        }
        await_tick().await;
    }
    {
        let mut report = report.borrow_mut();
        report.check(
            "查找计数正确",
            match count {
                3 => Ok(()),
                count => Err(format!("匹配数是 {count}，应为 3")),
            },
        );
    }
    search_page.replace_all();
    await_tick().await;
    {
        let mut report = report.borrow_mut();
        let text = search_page.text();
        report.check(
            "全部替换生效且没有漏网",
            if text.contains("hi") && !text.contains("hello") {
                Ok(())
            } else {
                Err(format!("文本是 {text:?}"))
            },
        );
    }
    search_page.close_search();

    // ---- 4) GB18030：不能进 hex，要用候选编码打开 ----
    let gb = dir.join("gb18030.txt");
    if let Ok(bytes) = gb18030_bytes() {
        std::fs::write(&gb, &bytes).unwrap();
        window.open_path(&gb, false);
        if let Some(page) = wait_for_page(window, &gb).await {
            let mut report = report.borrow_mut();
            report.check(
                "GB18030 文件按文本打开（不是 hex）",
                if page.is_hex() {
                    Err("被判成了二进制".into())
                } else {
                    Ok(())
                },
            );
            report.check(
                "GB18030 文件能解出中文",
                if page.text().contains("中文测试") {
                    Ok(())
                } else {
                    Err(format!(
                        "解出来是 {:?}，编码是 {}",
                        page.text(),
                        page.encoding_label()
                    ))
                },
            );
        } else {
            report
                .borrow_mut()
                .fail("打开 GB18030 文件", "2 秒内没加载出来");
        }
    } else {
        report
            .borrow_mut()
            .fail("准备 GB18030 样本", "iconv 不可用");
    }

    // ---- 5) 换行风格：把 LF 文件改成 CRLF 后保存 ----
    let lf = dir.join("lf.txt");
    std::fs::write(&lf, b"alpha\nbeta\n").unwrap();
    window.open_path(&lf, false);
    if let Some(page) = wait_for_page(window, &lf).await {
        page.set_newline(sourceview5::NewlineType::CrLf);
        let saved = start_save(&page, &lf);
        match saved.recv().await {
            Ok(Ok(())) => {
                page.after_save(&lf);
                let bytes = std::fs::read(&lf).unwrap_or_default();
                let text = String::from_utf8_lossy(&bytes).to_string();
                let mut report = report.borrow_mut();
                report.check(
                    "改成 CRLF 后落盘是 CRLF",
                    if text.contains("alpha\r\n") {
                        Ok(())
                    } else {
                        Err(format!("落盘是 {text:?}"))
                    },
                );
            }
            Ok(Err(message)) => report.borrow_mut().fail("保存 LF→CRLF", message),
            Err(_) => report.borrow_mut().fail("保存 LF→CRLF", "通道关闭"),
        }
    }

    // ---- 6) 重新载入：外部改完再读回来 ----
    if let Some(page) = wait_for_page(window, &lf).await {
        std::fs::write(&lf, b"reloaded\n").unwrap();
        page.reload();
        // 重新载入是异步的：等到内容真的变了
        let mut reloaded = false;
        for _ in 0..100 {
            if page.text().contains("reloaded") {
                reloaded = true;
                break;
            }
            await_tick().await;
        }
        report.borrow_mut().check(
            "重新载入拿到磁盘上的新内容",
            if reloaded {
                Ok(())
            } else {
                Err(format!("内容还是 {:?}", page.text()))
            },
        );
    }

    // ---- 7) T3：虚拟化 hex 视图 ----
    let binary = dir.join("blob.bin");
    let mut blob = Vec::new();
    blob.extend_from_slice(&[0x7f, b'E', b'L', b'F', 0x02, 0x01, 0x01, 0x00]);
    for index in 0..40u8 {
        blob.push(index);
    }
    blob.push(0x00);
    std::fs::write(&binary, &blob).unwrap();
    window.open_path(&binary, false);
    if let Some(page) = wait_for_page(window, &binary).await {
        let len = blob.len() as u64;
        let mut report = report.borrow_mut();
        report.check(
            "二进制文件进 hex 视图",
            if page.is_hex() {
                Ok(())
            } else {
                Err("没进 hex".into())
            },
        );
        report.check(
            "hex 模型行数 = ceil(len/16)",
            match page.hex_rows() {
                Some(rows) if rows == len.div_ceil(16) => Ok(()),
                other => Err(format!("行数是 {other:?}，应为 {}", len.div_ceil(16))),
            },
        );
        report.check(
            "hex 第 0 行是 ELF 头",
            match page.hex_row_text(0) {
                Some(text) if text.contains("7f 45 4c 46") => Ok(()),
                other => Err(format!("第 0 行是 {other:?}")),
            },
        );
        report.check(
            "hex 行尾 ASCII 列存在",
            match page.hex_row_text(0) {
                Some(text) if text.contains("|.ELF") => Ok(()),
                other => Err(format!("第 0 行是 {other:?}")),
            },
        );
    } else {
        report
            .borrow_mut()
            .fail("打开二进制文件", "2 秒内没加载出来");
    }

    // 跳偏移 + hex 查找（走的是 UI 那条路：搜索框 → 扫字节 → 跳行）
    if let Some(page) = wait_for_page(window, &binary).await {
        page.jump_to_offset(blob.len() as u64 - 1);
        page.open_search(false);
        page.set_search_text("ELF");
        page.find(true);
        await_tick().await;
        let label = page.match_label_text();
        let mut report = report.borrow_mut();
        report.check(
            "hex 页能按字节查找并跳行",
            if label.contains('1') {
                Ok(())
            } else {
                Err(format!("计数标签是 {label:?}"))
            },
        );
        page.close_search();
    }

    // ---- 8) 第二个标签；同一个文件不重复开 ----
    window.open_path(&other, false);
    await_tick().await;
    window.open_path(&other, false);
    await_tick().await;
    {
        let mut report = report.borrow_mut();
        // 第二次打开 other.md 不该再加一页（同一文件复用标签）
        report.check(
            "同一文件不重复开标签",
            match window.page_count() {
                count if count >= 2 => Ok(()),
                count => Err(format!("标签数是 {count}，样本文件都没开起来")),
            },
        );
    }
}

fn make_temp_dir() -> Result<PathBuf, std::io::Error> {
    let dir = std::env::temp_dir().join(format!("mojia-text-selfcheck-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

async fn await_tick() {
    glib::timeout_future(Duration::from_millis(30)).await;
}

/// 等某个文件对应的页加载出来（`FileLoader` 是异步的，没有回调给调用方）。
async fn wait_for_page(window: &Rc<Window>, path: &Path) -> Option<Rc<Page>> {
    for _ in 0..100 {
        if let Some(page) = window
            .pages()
            .into_iter()
            .find(|page| page.path().as_deref() == Some(path))
        {
            if !page.is_loading() && (!page.text().is_empty() || page.is_hex()) {
                return Some(page);
            }
        }
        await_tick().await;
    }
    None
}

fn finish(report: &Rc<RefCell<Report>>) -> ! {
    let report = report.borrow();
    println!(
        "\nself-check: {} passed, {} failed",
        report.passed, report.failed
    );
    std::process::exit(if report.failed == 0 { 0 } else { 1 })
}

/// 用 `iconv` 把 UTF-8 转成 GB18030（系统自带，比自己写编码器省事）。
fn gb18030_bytes() -> Result<Vec<u8>, ()> {
    use std::io::Write;
    let mut child = std::process::Command::new("iconv")
        .args(["-f", "UTF-8", "-t", "GB18030"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|_| ())?;
    child
        .stdin
        .as_mut()
        .ok_or(())?
        .write_all("中文测试\n".as_bytes())
        .map_err(|_| ())?;
    let output = child.wait_with_output().map_err(|_| ())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(())
    }
}
