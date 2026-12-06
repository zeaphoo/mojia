//! Mojia 设置中心的**纯逻辑层**。
//!
//! 这里只有三样东西，都不碰 GTK、不碰 gio、不做 IO：
//!
//! * [`value`]：取值类型与校验（bool / 整数 / 小数 / 枚举 / 文本 / 字体 / 列表）
//! * [`key`] + [`catalog`]：**键目录**——每个可配置项的 schema、键名、默认值、
//!   谁来应用（`applied_by`）、显示在哪个 pane。合成器/Shell/UI 都引用它，
//!   字符串只写一次。
//! * [`panes`] + [`search`] + [`diagnostics`]：信息架构、搜索索引、诊断信息
//!
//! 设计文档：[docs/22-settings-plan.md](../../docs/22-settings-plan.md)

pub mod accounts;
pub mod catalog;
pub mod diagnostics;
pub mod ime;
pub mod key;
pub mod keymap;
pub mod outputs;
pub mod panes;
pub mod recent;
pub mod region;
pub mod search;
pub mod value;

pub use key::{AppliedBy, ApplyScope, Backend, DefaultValue, KeyDef};
pub use keymap::{parse_accel, Accelerator, KeyAction};
pub use value::{EnumChoice, Value, ValueType};
