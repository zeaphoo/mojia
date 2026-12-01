//! mojia-terminal 的纯逻辑层。
//!
//! 刻意**不依赖 GTK / VTE**：颜色、profile、命令行、键位、启动参数这些东西
//! 本来就和窗口系统无关，抽出来才能在没有 display 的环境里跑测试
//! （和 `mojia-geom` / `mojia-wm` 的分层思路一致）。
//!
//! 数值来源：本机已安装的 gnome-terminal 0.76（gschema + 当前 profile），
//! 详见 `docs/19-terminal-plan.md` §3。

pub mod cli;
pub mod config;
pub mod keymap;
pub mod profile;
pub mod quote;
pub mod search;
pub mod spawn;
pub mod theme;
