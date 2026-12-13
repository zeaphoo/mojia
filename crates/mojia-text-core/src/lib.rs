//! mojia-text-core —— 文本编辑器的纯逻辑层（零 GTK）。
//!
//! 分工（设计见 `docs/26-text-editor-plan.md`）：
//!
//! - [`sniff`]：这段字节到底是文本还是二进制，以及**为什么**（决定进文本页还是 hex 页）；
//! - [`hex`]：hex 视图的全部算术——总行数、偏移 ↔ 行、行文本格式化、按块读文件；
//! - [`open`]：一条路径该用哪种方式打开（纯决策，不看环境）；
//! - [`encoding`]：候选编码清单（真正的探测交给 `GtkSourceFileLoader`，这里只给用户选）；
//! - [`stamp`]：文件身份戳——「打开之后被外部改了吗」（编辑器最容易丢数据的地方）。
//!
//! 纪律：UI 层不做这些判断。判定与格式化全在这里，能进 `cargo test --workspace`。

pub mod encoding;
pub mod hex;
pub mod open;
pub mod sniff;
pub mod stamp;
