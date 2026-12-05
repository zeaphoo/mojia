//! 每个 pane 一个模块，只做"把 core 的键摆到界面上"。
//!
//! 规矩（docs/22 §10）：
//! * 业务逻辑不许写在这里——取值/校验/默认值都在 `mojia-settings-core`
//! * 每个键都必须经过 `widget::key_row` 登记，否则搜索跳转会漏
//! * 没接上的选项不显示（不做摆设开关）

pub mod about;
pub mod a11y;
pub mod apps;
pub mod bluetooth;
pub mod appearance;
pub mod color;
pub mod datetime;
pub mod desktop;
pub mod display;
pub mod ime;
pub mod keyboard;
pub mod network;
pub mod notifications;
pub mod power;
pub mod mouse;
pub mod multitasking;
pub mod printers;
pub mod privacy;
pub mod region;
pub mod search;
pub mod sound;
pub mod users;
pub mod storage;

use crate::widget::Ctx;

pub fn build(id: &str, ctx: &Ctx) -> Option<gtk::ScrolledWindow> {
    match id {
        "apps" => Some(apps::build(ctx)),
        "a11y" => Some(a11y::build(ctx)),
        "appearance" => Some(appearance::build(ctx)),
        "desktop" => Some(desktop::build(ctx)),
        "bluetooth" => Some(bluetooth::build(ctx)),
        "datetime" => Some(datetime::build(ctx)),
        "display" => Some(display::build(ctx)),
        "color" => Some(color::build(ctx)),
        "ime" => Some(ime::build(ctx)),
        "mouse" => Some(mouse::build(ctx)),
        "keyboard" => Some(keyboard::build(ctx)),
        "network" => Some(network::build(ctx)),
        "notifications" => Some(notifications::build(ctx)),
        "power" => Some(power::build(ctx)),
        "multitasking" => Some(multitasking::build(ctx)),
        "printers" => Some(printers::build(ctx)),
        "privacy" => Some(privacy::build(ctx)),
        "region" => Some(region::build(ctx)),
        "search" => Some(search::build(ctx)),
        "users" => Some(users::build(ctx)),
        "sound" => Some(sound::build(ctx)),
        "storage" => Some(storage::build(ctx)),
        "about" => Some(about::build(ctx)),
        _ => None,
    }
}
