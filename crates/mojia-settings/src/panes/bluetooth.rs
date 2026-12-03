//! 蓝牙：适配器开关、已知设备、连接/配对/移除/扫描。
//!
//! 数据与操作在 `mojia-bluetooth`（`bluetoothctl`）。
//! 扫描与配对都会阻塞几秒，所以放**后台线程** + 主线程轮询，别冻界面。

use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use mojia_bluetooth as bt;
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "蓝牙",
        "适配器与已配对设备。扫描和配对发生在后台线程（要等设备响应），\
         界面不会卡住；配对不成功时会显示 bluetoothctl 的原始错误。",
    );

    let adapter_section = panes::section("bluetooth", "adapter").expect("catalog 与 panes 必须一致");
    let adapter_card =
        widget::section(&content, adapter_section.title_zh, adapter_section.description_zh);

    let devices_section = panes::section("bluetooth", "devices").expect("catalog 与 panes 必须一致");
    let devices_card =
        widget::section(&content, devices_section.title_zh, devices_section.description_zh);

    let view = Rc::new(BluetoothView {
        adapter: adapter_card,
        devices: devices_card,
        toast: ctx.toast.clone(),
    });
    view.render();

    let refresh = gtk::Button::with_label("刷新");
    refresh.add_css_class("flat");
    refresh.set_halign(gtk::Align::Start);
    {
        let view = view.clone();
        refresh.connect_clicked(move |_| view.render());
    }
    content.append(&refresh);

    scrolled
}

struct BluetoothView {
    adapter: gtk::Box,
    devices: gtk::Box,
    toast: Rc<dyn Fn(&str)>,
}

impl BluetoothView {
    fn render(self: &Rc<Self>) {
        self.render_adapter();
        self.render_devices();
    }

    fn render_adapter(self: &Rc<Self>) {
        clear(&self.adapter);

        let Some(adapter) = bt::adapter() else {
            self.adapter.append(&widget::info_row(
                "没有蓝牙适配器",
                "bluetoothctl 找不到控制器：确认硬件存在、bluetooth 服务在运行。",
            ));
            return;
        };

        self.adapter.append(&widget::info_row(
            "适配器",
            &format!("{}（{}）", adapter.name, adapter.address),
        ));

        self.adapter.append(&self.switch_row(
            "蓝牙",
            if adapter.powered { "已开启" } else { "已关闭：开启后才能扫描与连接" },
            adapter.powered,
            bt::set_powered,
        ));

        if adapter.powered {
            self.adapter.append(&self.switch_row(
                "可被发现",
                "让别的设备能搜到这台机器",
                adapter.discoverable,
                bt::set_discoverable,
            ));

            let scan = gtk::Button::with_label("扫描附近设备（10 秒）");
            scan.add_css_class("flat");
            scan.set_halign(gtk::Align::Start);
            scan.set_margin_start(14);
            scan.set_margin_bottom(12);
            {
                let view = self.clone();
                scan.connect_clicked(move |_| {
                    (view.toast)("正在扫描…（10 秒）");
                    run_background(view.clone(), "扫描完成", || bt::scan_for(10));
                });
            }
            self.adapter.append(&scan);
        }
    }

    /// 一行"标题 + 说明 + 开关"。改动后重画整页（状态可能不止这一处变）。
    fn switch_row(
        self: &Rc<Self>,
        title: &str,
        subtitle: &str,
        active: bool,
        apply: impl Fn(bool) -> Result<(), String> + 'static,
    ) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        row.add_css_class("prefs-row");

        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        let title_label = gtk::Label::builder().label(title).xalign(0.0).build();
        title_label.add_css_class("row-title");
        let subtitle_label = gtk::Label::builder().label(subtitle).xalign(0.0).wrap(true).build();
        subtitle_label.add_css_class("row-subtitle");
        subtitle_label.add_css_class("dim-label");
        text.append(&title_label);
        text.append(&subtitle_label);
        row.append(&text);

        let switch = gtk::Switch::new();
        switch.set_active(active);
        switch.set_valign(gtk::Align::Center);
        {
            let view = self.clone();
            switch.connect_state_set(move |_, on| {
                match apply(on) {
                    Ok(()) => view.render(),
                    Err(err) => (view.toast)(&err),
                }
                gtk::glib::Propagation::Proceed
            });
        }
        row.append(&switch);
        row
    }

    fn render_devices(self: &Rc<Self>) {
        clear(&self.devices);

        let devices = bt::devices();
        if devices.is_empty() {
            self.devices.append(&empty("没有已知设备。开启蓝牙后点「扫描附近设备」。"));
            return;
        }

        for device in devices {
            self.devices.append(&self.device_row(device));
        }
    }

    fn device_row(self: &Rc<Self>, device: bt::Device) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.add_css_class("prefs-row");

        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);
        let title = gtk::Label::builder().label(device.display_name()).xalign(0.0).build();
        title.add_css_class("row-title");

        let state = if device.connected {
            "已连接"
        } else if device.paired {
            "已配对"
        } else {
            "未配对"
        };
        let subtitle = gtk::Label::builder()
            .label(format!("{} · {} · {state}", device.address, device.kind_zh()))
            .xalign(0.0)
            .build();
        subtitle.add_css_class("row-subtitle");
        subtitle.add_css_class("dim-label");
        text.append(&title);
        text.append(&subtitle);
        row.append(&text);

        if device.connected {
            let disconnect = gtk::Button::with_label("断开");
            disconnect.add_css_class("flat");
            let view = self.clone();
            let address = device.address.clone();
            disconnect.connect_clicked(move |_| match bt::disconnect(&address) {
                Ok(()) => view.render(),
                Err(err) => (view.toast)(&err),
            });
            row.append(&disconnect);
        } else if device.paired {
            let connect = gtk::Button::with_label("连接");
            connect.add_css_class("flat");
            let view = self.clone();
            let address = device.address.clone();
            connect.connect_clicked(move |_| {
                (view.toast)("正在连接…");
                let address = address.clone();
                run_background(view.clone(), "已连接", move || bt::connect(&address));
            });
            row.append(&connect);
        } else {
            let pair = gtk::Button::with_label("配对");
            pair.add_css_class("flat");
            let view = self.clone();
            let address = device.address.clone();
            pair.connect_clicked(move |_| {
                (view.toast)("正在配对…（最多 20 秒）");
                let address = address.clone();
                run_background(view.clone(), "已配对", move || {
                    bt::pair(&address, Duration::from_secs(20))
                });
            });
            row.append(&pair);
        }

        if device.paired {
            let remove = gtk::Button::with_label("移除");
            remove.add_css_class("flat");
            let view = self.clone();
            let address = device.address.clone();
            let name = device.display_name().to_string();
            remove.connect_clicked(move |_| {
                let view = view.clone();
                let address = address.clone();
                let parent = window_of(&view.devices);
                widget::confirm(
                    parent.as_ref(),
                    "移除设备",
                    &format!("不再信任「{name}」？下次使用需要重新配对。"),
                    "移除",
                    move || match bt::remove(&address) {
                        Ok(()) => view.render(),
                        Err(err) => (view.toast)(&err),
                    },
                );
            });
            row.append(&remove);
        }

        row
    }
}

/// 阻塞操作（扫描/配对/连接）放后台线程，主线程 250ms 轮询一次结果。
fn run_background(
    view: Rc<BluetoothView>,
    done_message: &'static str,
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
) {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });

    gtk::glib::timeout_add_local(Duration::from_millis(250), move || {
        match receiver.try_recv() {
            Ok(Ok(())) => {
                (view.toast)(done_message);
                view.render();
                gtk::glib::ControlFlow::Break
            }
            Ok(Err(err)) => {
                (view.toast)(&err);
                view.render();
                gtk::glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                (view.toast)("操作意外中断");
                gtk::glib::ControlFlow::Break
            }
        }
    });
}

fn window_of(widget: &gtk::Box) -> Option<gtk::Window> {
    widget.root().and_then(|root| root.downcast::<gtk::Window>().ok())
}

fn clear(card: &gtk::Box) {
    while let Some(child) = card.first_child() {
        card.remove(&child);
    }
}

fn empty(text: &str) -> gtk::Widget {
    let label = gtk::Label::builder().label(text).xalign(0.0).wrap(true).build();
    label.add_css_class("dim-label");
    label.set_margin_top(12);
    label.set_margin_bottom(12);
    label.set_margin_start(14);
    label.set_margin_end(14);
    label.upcast()
}
