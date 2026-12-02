//! 文件操作：新建、重命名、回收站（含还原/清空）、永久删除、撤销日志。
//!
//! 四条纪律（每一条都有测试，见各模块与 `tests/trash.rs`）：
//!
//! 1. **先算目标集，再逐个执行**：守卫（[`guard`]）与命名（[`names`]）都是纯逻辑，
//!    可以在动手之前就把"该拒绝的"拒掉；
//! 2. **回收站永不降级为永久删除**：`trash()` 失败就报错，绝不退化成 `delete()`；
//! 3. **不覆盖**：重名一律取 `name (1).ext`（[`names::next_free_name`]），
//!    重命名时目标已存在则直接拒绝；
//! 4. **可撤销**：[`undo::UndoJournal`] 记录三类可逆操作（回收站/重命名/新建），
//!    撤销失败会原样返回错误，不做无声承诺。
//!
//! 阻塞的 gio 调用都收在 `*_now` 里；UI 用 `*_async`（内部 `gio::spawn_blocking`），
//! 所以主循环不会被大目录的删除卡住。

pub mod batch_rename;
pub mod create;
pub mod delete;
pub mod error;
pub mod guard;
pub mod inspect;
pub mod names;
pub mod rename;
pub mod transfer;
pub mod trash;
pub mod undo;

pub use error::{OpError, OpErrorKind};
