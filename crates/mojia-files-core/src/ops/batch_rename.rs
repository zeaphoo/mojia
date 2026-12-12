//! 批量重命名（F6）：一个模板，一次预览，先校验再动手。
//!
//! 模板占位符：
//!
//! | 占位符 | 含义 |
//! |---|---|
//! | `#` | 序号（从 1 开始，按总数补零：10 个文件就是 `01`…`10`）|
//! | `{name}` | 原名的"主干"（去扩展名）|
//! | `{ext}` | 原扩展名（含点，可能为空）|
//!
//! 安全规则：
//!
//! 1. **先出计划**（[`plan`]），预览就是真正要执行的东西；
//! 2. 计划阶段就拒掉：非法名字、目标重名、目标已存在（不是自己）；
//! 3. 执行时再次确认目标不存在，失败**如实报已改了几个**，不假装原子。

use gio::prelude::*;

use super::error::{OpError, OpErrorKind};
use super::guard::removable_path;
use super::names::{split_extension, validate_name};
use super::transfer::TransferToken;

/// 一步重命名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameStep {
    /// 原 URI。
    pub from_uri: String,
    /// 原名。
    pub from_name: String,
    /// 新 URI。
    pub to_uri: String,
    /// 新名。
    pub to_name: String,
}

/// 一份重命名计划（预览 = 计划）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenamePlan {
    /// 按顺序执行。
    pub steps: Vec<RenameStep>,
}

impl RenamePlan {
    /// 计划里的新名字（预览用）。
    pub fn preview(&self) -> Vec<(String, String)> {
        self.steps
            .iter()
            .map(|step| (step.from_name.clone(), step.to_name.clone()))
            .collect()
    }
}

/// 按模板排出重命名计划（**不动文件**）。
///
/// # Errors
///
/// 模板展开出非法名字、目标重名、目标已存在（且不是源自己）。
pub fn plan(sources: &[String], template: &str) -> Result<RenamePlan, OpError> {
    if sources.is_empty() {
        return Err(OpError::new(OpErrorKind::Refused, "没有选中项"));
    }
    if template.trim().is_empty() {
        return Err(OpError::new(OpErrorKind::InvalidName, "模板不能为空"));
    }
    // 稳定编号：按原名排序，和界面里的顺序一致。
    let mut ordered: Vec<(String, String)> = sources
        .iter()
        .map(|uri| removable_path(uri).map(|_| uri.clone()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|uri| {
            let file = gio::File::for_uri(&uri);
            let name = file
                .basename()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            (name, uri)
        })
        .collect();
    ordered.sort_by(|(a, _), (b, _)| a.cmp(b));

    let width = ordered.len().to_string().len();
    let mut steps = Vec::with_capacity(ordered.len());
    for (index, (name, uri)) in ordered.iter().enumerate() {
        let (stem, extension) = split_extension(name);
        let rendered = template
            .replace("{name}", stem)
            .replace("{ext}", extension)
            .replace('#', &format!("{:0width$}", index + 1, width = width));
        let to_name = validate_name(&rendered)?.to_string();
        let parent = gio::File::for_uri(uri)
            .parent()
            .ok_or_else(|| OpError::new(OpErrorKind::Refused, "没有上级目录"))?;
        let to_uri = parent.child(&to_name).uri().to_string();
        steps.push(RenameStep {
            from_uri: uri.clone(),
            from_name: name.clone(),
            to_uri,
            to_name,
        });
    }

    // 目标重名？
    for (index, step) in steps.iter().enumerate() {
        for other in &steps[index + 1..] {
            if step.to_name == other.to_name {
                return Err(OpError::new(
                    OpErrorKind::AlreadyExists,
                    format!("会有两个文件都叫 {}，换一个带 # 的模板", step.to_name),
                ));
            }
        }
    }
    // 目标已存在？
    for step in &steps {
        let target = gio::File::for_uri(&step.to_uri);
        if target.query_exists(gio::Cancellable::NONE) && step.to_uri != step.from_uri {
            return Err(OpError::new(
                OpErrorKind::AlreadyExists,
                format!("{} 已经存在", step.to_name),
            ));
        }
    }
    Ok(RenamePlan { steps })
}

/// 执行计划（阻塞版），返回成功改了几个。
///
/// # Errors
///
/// 中途失败时返回错误，**前面已经改好的不会回滚**（`done` 个数只能从报告里看，
/// 所以这里把已完成数塞进错误消息）。
pub fn apply_now(plan: &RenamePlan, token: &TransferToken) -> Result<usize, OpError> {
    let mut done = 0;
    for step in &plan.steps {
        if token.is_cancelled() {
            return Err(OpError::new(
                OpErrorKind::Other,
                format!("已取消（已改名 {done} 个）"),
            ));
        }
        if step.from_uri == step.to_uri {
            done += 1;
            continue;
        }
        let from = gio::File::for_uri(&step.from_uri);
        let to = gio::File::for_uri(&step.to_uri);
        from.move_(&to, gio::FileCopyFlags::NONE, gio::Cancellable::NONE, None)
            .map_err(|error| {
                let error = OpError::from_glib(&error);
                OpError::new(error.kind, format!("{}（已改名 {done} 个）", error.message))
            })?;
        done += 1;
    }
    Ok(done)
}

/// [`apply_now`] 的异步版。
pub async fn apply(plan: RenamePlan) -> Result<usize, OpError> {
    let token = TransferToken::new();
    gio::spawn_blocking(move || apply_now(&plan, &token))
        .await
        .unwrap_or_else(|payload| Err(super::error::panic_error(payload)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mojia-batch-{}-{}-{tag}",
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
    fn plan_expands_the_template_with_padded_numbers() {
        let dir = TempDir::new("plan");
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.0.join(name), b"x").expect("写");
        }
        let sources: Vec<String> = ["c.txt", "a.txt", "b.txt"]
            .iter()
            .map(|name| dir.uri_of(name))
            .collect();
        let plan = plan(&sources, "photo-#").expect("排计划");
        let preview = plan.preview();
        assert_eq!(preview[0], ("a.txt".to_string(), "photo-1".to_string()));
        assert_eq!(preview[1], ("b.txt".to_string(), "photo-2".to_string()));
        assert_eq!(preview[2], ("c.txt".to_string(), "photo-3".to_string()));
    }

    #[test]
    fn plan_supports_name_and_extension_placeholders() {
        let dir = TempDir::new("placeholders");
        std::fs::write(dir.0.join("report.md"), b"x").expect("写");
        let plan = plan(&[dir.uri_of("report.md")], "2026-{name}{ext}").expect("排计划");
        assert_eq!(plan.preview()[0].1, "2026-report.md");
    }

    #[test]
    fn duplicate_targets_are_refused() {
        let dir = TempDir::new("dupes");
        for name in ["a.txt", "b.txt"] {
            std::fs::write(dir.0.join(name), b"x").expect("写");
        }
        let sources = vec![dir.uri_of("a.txt"), dir.uri_of("b.txt")];
        let error = plan(&sources, "same.txt").expect_err("应当拒绝");
        assert_eq!(error.kind, OpErrorKind::AlreadyExists);
        assert!(
            error.message.contains("换一个带 # 的模板"),
            "{}",
            error.message
        );
    }

    #[test]
    fn existing_targets_are_refused() {
        let dir = TempDir::new("exists");
        std::fs::write(dir.0.join("a.txt"), b"x").expect("写");
        std::fs::write(dir.0.join("taken.txt"), b"x").expect("写");
        let error = plan(&[dir.uri_of("a.txt")], "taken.txt").expect_err("应当拒绝");
        assert_eq!(error.kind, OpErrorKind::AlreadyExists);
    }

    #[test]
    fn applies_the_plan_and_leaves_sources_gone() {
        let dir = TempDir::new("apply");
        for name in ["a.txt", "b.txt"] {
            std::fs::write(dir.0.join(name), b"x").expect("写");
        }
        let sources = vec![dir.uri_of("a.txt"), dir.uri_of("b.txt")];
        let plan = plan(&sources, "note-#").expect("排计划");
        let done = apply_now(&plan, &TransferToken::new()).expect("执行");
        assert_eq!(done, 2);
        assert!(dir.0.join("note-1").exists());
        assert!(dir.0.join("note-2").exists());
        assert!(!dir.0.join("a.txt").exists());
        assert!(!dir.0.join("b.txt").exists());
    }

    #[test]
    fn cancelling_reports_how_many_were_done() {
        let dir = TempDir::new("cancel");
        for name in ["a.txt", "b.txt"] {
            std::fs::write(dir.0.join(name), b"x").expect("写");
        }
        let sources = vec![dir.uri_of("a.txt"), dir.uri_of("b.txt")];
        let plan = plan(&sources, "x-#").expect("排计划");
        let token = TransferToken::new();
        token.cancel();
        let error = apply_now(&plan, &token).expect_err("应当取消");
        assert!(error.message.contains("已改名 0 个"), "{}", error.message);
    }

    #[test]
    fn empty_selection_or_template_is_refused() {
        assert_eq!(plan(&[], "x").unwrap_err().kind, OpErrorKind::Refused);
        let dir = TempDir::new("empty");
        std::fs::write(dir.0.join("a.txt"), b"x").expect("写");
        assert_eq!(
            plan(&[dir.uri_of("a.txt")], "  ").unwrap_err().kind,
            OpErrorKind::InvalidName
        );
    }
}
