//! 音量 OSD：底部居中的一个小提示条。
//!
//! 链路：合成器拦下 `XF86AudioRaiseVolume/LowerVolume/Mute` → 通过 ctl-socket
//! 发 `MediaKey` → Shell 调 `mojia-audio` → 在这里显示 1.4 秒。
//! 合成器不碰音频，Shell 不碰键盘抓取，各管一端。
//!
//! 不抢焦点：OSD 的角色 `osd` 在合成器那边固定为"不 activated、不要键盘"。

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use mojia_audio::Device;

use crate::surface::{role_window, Role};

pub struct Osd {
    window: gtk::Window,
    icon: gtk::Image,
    bar: gtk::LevelBar,
    label: gtk::Label,
    /// 连续按键时只让最后一次的定时器生效
    generation: Rc<Cell<u32>>,
}

impl Osd {
    pub fn new(app: &gtk::Application) -> Rc<Self> {
        let window = role_window(app, Role::Osd, "mojia-osd");

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        row.add_css_class("osd-box");

        let icon = gtk::Image::from_icon_name("audio-volume-high-symbolic");
        icon.set_pixel_size(24);

        let bar = gtk::LevelBar::for_interval(0.0, 100.0);
        bar.set_size_request(150, -1);
        bar.set_value(0.0);
        bar.set_valign(gtk::Align::Center);

        let label = gtk::Label::new(Some(""));
        label.add_css_class("osd-label");
        label.set_width_chars(5);

        row.append(&icon);
        row.append(&bar);
        row.append(&label);
        window.set_child(Some(&row));
        window.set_visible(false);

        Rc::new(Self {
            window,
            icon,
            bar,
            label,
            generation: Rc::new(Cell::new(0)),
        })
    }

    /// 媒体键入口：调音量/静音并显示 OSD。
    pub fn handle_media_key(&self, key: &str) {
        match key {
            "volume-up" | "volume-down" | "mute" => {}
            other => {
                tracing::debug!(other, "未知媒体键");
                return;
            }
        }

        let result = if key == "mute" {
            mojia_audio::toggle_default_mute()
        } else {
            mojia_audio::adjust_default_volume(if key == "volume-up" { 5 } else { -5 })
        };

        match result {
            Ok(Some(device)) => self.show_volume(&device),
            Ok(None) => tracing::warn!("没有默认输出设备，媒体键忽略"),
            Err(err) => tracing::warn!(%err, "调音量失败"),
        }
    }

    fn show_volume(&self, device: &Device) {
        let icon = if device.muted {
            "audio-volume-muted-symbolic"
        } else if device.volume < 34 {
            "audio-volume-low-symbolic"
        } else if device.volume < 67 {
            "audio-volume-medium-symbolic"
        } else {
            "audio-volume-high-symbolic"
        };
        let label = if device.muted {
            "静音".to_string()
        } else {
            format!("{}%", device.volume)
        };

        self.icon.set_icon_name(Some(icon));
        self.bar.set_value(f64::from(if device.muted { 0 } else { device.volume }));
        self.label.set_text(&label);

        self.window.present();
        self.schedule_hide();
    }

    fn schedule_hide(&self) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);

        let window = self.window.clone();
        let counter = self.generation.clone();
        glib::timeout_add_local_once(Duration::from_millis(1400), move || {
            // 期间又按了一下：让新的定时器负责隐藏
            if counter.get() == generation {
                window.set_visible(false);
            }
        });
    }
}
