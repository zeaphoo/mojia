//! 撤销日志：只记录**语义明确、可逆**的三类操作。
//!
//! | 操作 | 撤销怎么做 |
//! |---|---|
//! | 移到回收站 | 从回收站还原回原路径 |
//! | 重命名 | 再改回原名（原名被占用就报错，不覆盖）|
//! | 新建文件夹 | 仅在仍为空时删除它 |
//!
//! 永久删除、清空回收站**不入日志**：不可逆的事不做无声承诺。
//! 撤销失败会把错误原样交给界面，不"尽力而为"地删掉别的。

use std::collections::VecDeque;

use gio::prelude::*;

use super::delete::delete_items_now;
use super::error::{OpError, OpErrorKind};
use super::rename::rename_back_now;
use super::trash::restore_original_now;

/// 一条可撤销的操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoOp {
    /// 移到了回收站。
    Trashed {
        /// 原始路径（本机回收站按它回查）。
        original_path: String,
    },
    /// 重命名。
    Renamed {
        /// 原 URI。
        from_uri: String,
        /// 现 URI。
        to_uri: String,
    },
    /// 新建了文件夹。
    CreatedFolder {
        /// 新目录的 URI。
        uri: String,
    },
    /// 批量重命名（撤销时按相反顺序改回去）。
    BatchRenamed {
        /// （原 URI, 现 URI）对。
        pairs: Vec<(String, String)>,
    },
    /// 粘贴了一批东西（撤销时把它们删掉）。
    Pasted {
        /// 新建出来的 URI。
        to_uris: Vec<String>,
    },
}

/// 撤销日志（有容量上限，先进先出）。
#[derive(Debug)]
pub struct UndoJournal {
    entries: VecDeque<UndoOp>,
    capacity: usize,
}

impl UndoJournal {
    /// 建一个最多记 `capacity` 步的日志。
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// 记一步。
    pub fn record(&mut self, op: UndoOp) {
        self.entries.push_back(op);
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
        }
    }

    /// 有可撤销的吗。
    pub fn can_undo(&self) -> bool {
        !self.entries.is_empty()
    }

    /// 下一步会撤销什么（状态栏/菜单文案用）。
    pub fn peek_label(&self) -> Option<&'static str> {
        self.entries.back().map(|op| match op {
            UndoOp::Trashed { .. } => "还原删除",
            UndoOp::Renamed { .. } => "撤销重命名",
            UndoOp::CreatedFolder { .. } => "撤销新建文件夹",
            UndoOp::Pasted { .. } => "撤销粘贴",
            UndoOp::BatchRenamed { .. } => "撤销批量重命名",
        })
    }

    /// 撤销最近一步，返回给用户看的描述。
    ///
    /// # Errors
    ///
    /// 没有可撤销的；原名已被占用；新建的文件夹里已经有东西；还原失败。
    pub fn undo_last_now(&mut self) -> Result<String, OpError> {
        let op = self
            .entries
            .pop_back()
            .ok_or_else(|| OpError::new(OpErrorKind::Other, "没有可撤销的操作"))?;
        match op {
            UndoOp::Trashed { original_path } => {
                restore_original_now(&original_path)?;
                Ok("已还原删除".to_string())
            }
            UndoOp::Renamed { from_uri, to_uri } => {
                rename_back_now(&to_uri, &from_uri)?;
                Ok("已撤销重命名".to_string())
            }
            UndoOp::BatchRenamed { pairs } => {
                let mut done = 0;
                for (from_uri, to_uri) in pairs.iter().rev() {
                    rename_back_now(to_uri, from_uri)?;
                    done += 1;
                }
                Ok(format!("已撤销批量重命名（{done} 项）"))
            }
            UndoOp::Pasted { to_uris } => {
                if to_uris.is_empty() {
                    return Err(OpError::new(OpErrorKind::Other, "没有可撤销的粘贴"));
                }
                let report = delete_items_now(&to_uris);
                if let Some((_, error)) = report.failed.into_iter().next() {
                    return Err(error);
                }
                Ok(format!("已撤销粘贴（删除 {} 项）", to_uris.len()))
            }
            UndoOp::CreatedFolder { uri } => {
                let folder = gio::File::for_uri(&uri);
                if !is_empty(&folder)? {
                    return Err(OpError::new(
                        OpErrorKind::Other,
                        "这个文件夹里已经有东西了，不删",
                    ));
                }
                let report = delete_items_now(std::slice::from_ref(&uri));
                if let Some((_, error)) = report.failed.into_iter().next() {
                    return Err(error);
                }
                Ok("已撤销新建文件夹".to_string())
            }
        }
    }
}

fn is_empty(folder: &gio::File) -> Result<bool, OpError> {
    let enumerator = folder
        .enumerate_children(
            "standard::name",
            gio::FileQueryInfoFlags::NONE,
            gio::Cancellable::NONE,
        )
        .map_err(|error| OpError::from_glib(&error))?;
    match enumerator.next_file(gio::Cancellable::NONE) {
        Ok(None) => Ok(true),
        Ok(Some(_)) => Ok(false),
        Err(error) => Err(OpError::from_glib(&error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mojia-undo-{}-{}-{tag}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default()
            ));
            std::fs::create_dir_all(&path).expect("建临时目录");
            Self(path)
        }

        fn uri_of(&self, name: &str) -> String {
            glib::filename_to_uri(self.0.join(name), None::<&str>)
                .unwrap()
                .to_string()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn journal_is_bounded_and_reports_labels() {
        let mut journal = UndoJournal::new(2);
        assert!(!journal.can_undo());
        journal.record(UndoOp::CreatedFolder {
            uri: "file:///tmp/a".into(),
        });
        journal.record(UndoOp::CreatedFolder {
            uri: "file:///tmp/b".into(),
        });
        journal.record(UndoOp::CreatedFolder {
            uri: "file:///tmp/c".into(),
        });
        assert_eq!(journal.peek_label(), Some("撤销新建文件夹"));
        let mut count = 0;
        while journal.can_undo() {
            let _ = journal.undo_last_now();
            count += 1;
        }
        assert_eq!(count, 2, "容量是 2");
    }

    #[test]
    fn undoing_a_rename_restores_the_old_name() {
        let dir = TempDir::new("rename");
        std::fs::write(dir.0.join("old.txt"), b"x").expect("写");
        let renamed =
            super::super::rename::rename_now(&dir.uri_of("old.txt"), "new.txt").expect("改名");
        let mut journal = UndoJournal::new(4);
        journal.record(UndoOp::Renamed {
            from_uri: renamed.from_uri.clone(),
            to_uri: renamed.to_uri.clone(),
        });
        journal.undo_last_now().expect("撤销");
        assert!(dir.0.join("old.txt").exists());
        assert!(!dir.0.join("new.txt").exists());
    }

    #[test]
    fn undoing_a_batch_rename_restores_every_name() {
        let dir = TempDir::new("batch");
        std::fs::write(dir.0.join("a.txt"), b"x").expect("写");
        std::fs::write(dir.0.join("b.txt"), b"x").expect("写");
        let plan =
            super::super::batch_rename::plan(&[dir.uri_of("a.txt"), dir.uri_of("b.txt")], "note-#")
                .expect("排计划");
        super::super::batch_rename::apply_now(&plan, &crate::ops::transfer::TransferToken::new())
            .expect("执行");
        let mut journal = UndoJournal::new(4);
        journal.record(UndoOp::BatchRenamed {
            pairs: plan
                .steps
                .iter()
                .map(|step| (step.from_uri.clone(), step.to_uri.clone()))
                .collect(),
        });
        journal.undo_last_now().expect("撤销");
        assert!(dir.0.join("a.txt").exists());
        assert!(dir.0.join("b.txt").exists());
        assert!(!dir.0.join("note-1").exists());
    }

    #[test]
    fn undoing_a_paste_deletes_what_it_created() {
        let dir = TempDir::new("paste");
        std::fs::write(dir.0.join("pasted.txt"), b"x").expect("写");
        let mut journal = UndoJournal::new(4);
        journal.record(UndoOp::Pasted {
            to_uris: vec![dir.uri_of("pasted.txt")],
        });
        journal.undo_last_now().expect("撤销");
        assert!(!dir.0.join("pasted.txt").exists());
    }

    #[test]
    fn undoing_a_new_folder_only_works_when_empty() {
        let dir = TempDir::new("new");
        let created =
            super::super::create::create_folder_now(&dir.uri_of(""), "fresh").expect("建");
        let mut journal = UndoJournal::new(4);
        journal.record(UndoOp::CreatedFolder {
            uri: created.clone(),
        });
        journal.undo_last_now().expect("撤销");
        let path = glib::filename_from_uri(&created).expect("解析").0;
        assert!(!path.exists());

        let created =
            super::super::create::create_folder_now(&dir.uri_of(""), "filled").expect("建");
        let path = glib::filename_from_uri(&created).expect("解析").0;
        std::fs::write(path.join("keep.txt"), b"x").expect("写");
        let mut journal = UndoJournal::new(4);
        journal.record(UndoOp::CreatedFolder { uri: created });
        assert!(journal.undo_last_now().is_err(), "非空目录不能撤销删除");
        assert!(path.exists(), "文件还在");
    }
}
