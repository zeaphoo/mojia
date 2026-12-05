//! 指针 / 触控板的设备级设置：**读 gsettings，下发给合成器**。
//!
//! 边界（§2.4）：设置面板只写 `org.gnome.desktop.peripherals.*`（复用 GNOME 的键，
//! 语义一致，用户原来的调优不会丢）；Shell 监听这些键并下发；真正动硬件的是合成器
//! 里的 libinput（合成器不读 dconf）。
//!
//! 为什么复用 GNOME 的键而不是自己开一套：这些键语义完全够用（速度 / 加速曲线 /
//! 自然滚动 / 左手 / 轻触点击），而且别的工具（gsd、调优脚本）改动时也会生效。

use gtk::prelude::*;
use gtk::gio;
use tracing::{debug, info, warn};

use crate::client::{Client, PointerSettings, Request};

const SCHEMA_MOUSE: &str = "org.gnome.desktop.peripherals.mouse";
const SCHEMA_TOUCHPAD: &str = "org.gnome.desktop.peripherals.touchpad";

/// 读一个 schema 的指针设置；schema 缺失时返回 None。
fn read(settings: &gio::Settings, with_tap: bool) -> PointerSettings {
    PointerSettings {
        speed: settings.double("speed"),
        accel_profile: settings.string("accel-profile").to_string(),
        natural_scroll: settings.boolean("natural-scroll"),
        left_handed: settings.boolean("left-handed"),
        tap_to_click: with_tap && settings.boolean("tap-to-click"),
        middle_click_emulation: settings.boolean("middle-click-emulation"),
        // 这三个只有触控板有；鼠标那一侧留默认值
        click_method: if with_tap {
            settings.string("click-method").to_string()
        } else {
            String::new()
        },
        disable_while_typing: with_tap && settings.boolean("disable-while-typing"),
    }
}

/// 开始监听，并在变化时下发。返回 false 表示两个 schema 都不可用（什么也没做）。
pub fn watch(client: Client) -> bool {
    let source = match gio::SettingsSchemaSource::default() {
        Some(source) => source,
        None => return false,
    };
    let mouse_schema = source.lookup(SCHEMA_MOUSE, true);
    let touchpad_schema = source.lookup(SCHEMA_TOUCHPAD, true);
    if mouse_schema.is_none() && touchpad_schema.is_none() {
        warn!("找不到 {SCHEMA_MOUSE} / {SCHEMA_TOUCHPAD}，指针设置不会下发");
        return false;
    }

    let mouse = mouse_schema
        .map(|schema| gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None));
    let touchpad = touchpad_schema
        .map(|schema| gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None));

    // 去重：gsettings 的一次改动可能触发多个 signal，没必要连发
    let last = std::rc::Rc::new(std::cell::RefCell::new(None::<(
        PointerSettings,
        PointerSettings,
    )>));

    let push = {
        let client = client.clone();
        let mouse = mouse.clone();
        let touchpad = touchpad.clone();
        let last = last.clone();
        move || {
            let mouse_settings = mouse.as_ref().map(|s| read(s, false)).unwrap_or_default();
            let touchpad_settings =
                touchpad.as_ref().map(|s| read(s, true)).unwrap_or_default();
            if last.borrow().as_ref() == Some(&(mouse_settings.clone(), touchpad_settings.clone())) {
                return;
            }
            *last.borrow_mut() = Some((mouse_settings.clone(), touchpad_settings.clone()));
            debug!(?mouse_settings, ?touchpad_settings, "下发指针设置");
            client.request(&Request::SetPointerSettings {
                mouse: mouse_settings,
                touchpad: touchpad_settings,
            });
        }
    };

    push();
    info!("指针设置已下发给合成器");

    for (name, settings) in [("mouse", mouse.as_ref()), ("touchpad", touchpad.as_ref())] {
        let Some(settings) = settings else { continue };
        let push = push.clone();
        // `None` = 监听所有键（我们关心的就那 5 个，全监听更省心）
        settings.connect_changed(None, move |_, key| {
            debug!(key, "gsettings 里的指针设置变了");
            push();
        });
        debug!(schema = name, "监听指针设置");
    }

    // 让 settings 活到进程结束（gio::Settings 的 signal 需要它活着）
    crate::timers::forever(std::time::Duration::from_secs(3600), move || {
        let _ = (&mouse, &touchpad);
        glib::ControlFlow::Continue
    });

    true
}
