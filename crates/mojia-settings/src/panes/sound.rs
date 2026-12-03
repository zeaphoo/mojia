//! 声音：输出/输入设备、音量、静音、默认设备。
//!
//! 数据与操作在 `mojia-audio`（走 `pactl` 的 JSON 输出；PipeWire 的 pulse 兼容层）。
//! 这一页和「存储」一样没有 dconf 键——音量是**状态**，不是配置。

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use mojia_audio::{self as audio, Device, Kind};
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "声音",
        "输出与输入设备。音量滑块停下来才写入（拖动过程中不会每一像素都发命令）；\
         改了别的程序里的音量点「刷新」即可同步。",
    );

    let output = panes::section("sound", "output").expect("catalog 与 panes 必须一致");
    let out_card = widget::section(&content, output.title_zh, output.description_zh);

    let input = panes::section("sound", "input").expect("catalog 与 panes 必须一致");
    let in_card = widget::section(&content, input.title_zh, input.description_zh);

    render_devices(&out_card, Kind::Sink, ctx.toast.clone());
    render_devices(&in_card, Kind::Source, ctx.toast.clone());

    let refresh = gtk::Button::with_label("刷新");
    refresh.add_css_class("flat");
    refresh.set_halign(gtk::Align::Start);
    {
        let toast = ctx.toast.clone();
        refresh.connect_clicked(move |_| {
            // 别的地方（媒体键/别的程序）改过音量：两块都重读
            render_devices(&out_card, Kind::Sink, toast.clone());
            render_devices(&in_card, Kind::Source, toast.clone());
        });
    }
    content.append(&refresh);

    scrolled
}

fn render_devices(card: &gtk::Box, kind: Kind, toast: Rc<dyn Fn(&str)>) {
    while let Some(child) = card.first_child() {
        card.remove(&child);
    }

    if !audio::available() {
        card.append(&widget::info_row(
            "音频服务未运行",
            "需要 pipewire + pipewire-pulse（或 pulseaudio）。装好后重新打开这一页。",
        ));
        return;
    }

    let devices: Vec<Device> = match kind {
        Kind::Sink => audio::sinks(),
        Kind::Source => audio::sources(),
    }
    .into_iter()
    // 监视器（`.monitor`）是回环源，默认不展示，避免"麦克风列表里出现扬声器"
    .filter(|device| !(kind == Kind::Source && device.is_monitor))
    .collect();

    if devices.is_empty() {
        card.append(&widget::info_row("没有设备", "系统里这个方向没有可用的音频设备。"));
        return;
    }

    let refresh: Rc<dyn Fn()> = {
        let card = card.clone();
        let toast = toast.clone();
        Rc::new(move || render_devices(&card, kind, toast.clone()))
    };

    for device in devices {
        card.append(&device_row(&device, kind, toast.clone(), refresh.clone()));
    }
}

fn device_row(
    device: &Device,
    kind: Kind,
    toast: Rc<dyn Fn(&str)>,
    refresh: Rc<dyn Fn()>,
) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 8);
    row.add_css_class("prefs-row");

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);

    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::builder().label(&device.description).xalign(0.0).build();
    title.add_css_class("row-title");
    let subtitle = gtk::Label::builder().label(device.summary()).xalign(0.0).build();
    subtitle.add_css_class("row-subtitle");
    subtitle.add_css_class("dim-label");
    text.append(&title);
    text.append(&subtitle);
    header.append(&text);

    if device.is_default {
        let badge = gtk::Label::new(Some("默认"));
        badge.add_css_class("pane-badge");
        badge.set_valign(gtk::Align::Center);
        header.append(&badge);
    } else {
        let set_default = gtk::Button::with_label("设为默认");
        set_default.add_css_class("flat");
        set_default.set_valign(gtk::Align::Center);
        {
            let id = device.id.clone();
            let toast = toast.clone();
            let refresh = refresh.clone();
            set_default.connect_clicked(move |_| match audio::set_default(kind, &id) {
                Ok(()) => {
                    toast("已设为默认设备");
                    refresh();
                }
                Err(err) => toast(&err),
            });
        }
        header.append(&set_default);
    }

    let mute = gtk::Button::with_label(if device.muted { "取消静音" } else { "静音" });
    mute.add_css_class("flat");
    mute.set_valign(gtk::Align::Center);
    {
        let id = device.id.clone();
        let toast = toast.clone();
        let refresh = refresh.clone();
        let muted = device.muted;
        mute.connect_clicked(move |_| match audio::set_muted(kind, &id, !muted) {
            Ok(()) => refresh(),
            Err(err) => toast(&err),
        });
    }
    header.append(&mute);

    row.append(&header);

    // ---- 音量 --------------------------------------------------------
    let slider_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
    scale.set_size_request(220, -1);
    scale.set_draw_value(false);
    scale.set_value(f64::from(device.volume));
    scale.set_hexpand(true);
    scale.set_valign(gtk::Align::Center);

    let percent = gtk::Label::new(Some(&format!("{}%", device.volume)));
    percent.add_css_class("row-subtitle");
    percent.set_width_chars(5);
    percent.set_xalign(1.0);

    // 拖动时不发命令：停 180ms 才写一次（pactl 是子进程，别每一像素都 spawn）
    let generation = Rc::new(Cell::new(0u32));
    {
        let id = device.id.clone();
        let toast = toast.clone();
        let generation = generation.clone();
        let percent = percent.clone();
        scale.connect_value_changed(move |scale| {
            let value = scale.value().round().clamp(0.0, 100.0) as u8;
            percent.set_text(&format!("{value}%"));

            let current = generation.get() + 1;
            generation.set(current);

            let id = id.clone();
            let toast = toast.clone();
            let generation = generation.clone();
            gtk::glib::timeout_add_local_once(Duration::from_millis(180), move || {
                if generation.get() != current {
                    return; // 又动了，等最后那一次
                }
                if let Err(err) = audio::set_volume(kind, &id, value) {
                    toast(&err);
                }
            });
        });
    }

    slider_row.append(&scale);
    slider_row.append(&percent);
    row.append(&slider_row);

    row
}
