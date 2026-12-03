//! 网络：状态、Wi-Fi、设备与 IPv4。
//!
//! 数据与操作在 `mojia-network`（`nmcli -t`）。和「存储」「声音」一样，
//! 这一页没有 dconf 键——网络状态属于 NetworkManager，不归我们存。
//!
//! 容器/虚拟化会造出几十个 veth/docker0/virbr0，`mojia-network` 已经过滤掉；
//! 这里只负责把它们画出来，并在"服务不在"时明确说清楚。

use std::rc::Rc;

use gtk::prelude::*;
use mojia_network::{self as net, Device, WifiNetwork};
use mojia_settings_core::panes;

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "网络",
        "有线、Wi-Fi 与地址。数据来自 NetworkManager（nmcli）；\
         改完对新连接立即生效，已经建立的连接不会被打断。",
    );

    let summary = panes::section("network", "summary").expect("catalog 与 panes 必须一致");
    let summary_card = widget::section(&content, summary.title_zh, summary.description_zh);

    let wifi = panes::section("network", "wifi").expect("catalog 与 panes 必须一致");
    let wifi_card = widget::section(&content, wifi.title_zh, wifi.description_zh);

    let devices = panes::section("network", "devices").expect("catalog 与 panes 必须一致");
    let devices_card = widget::section(&content, devices.title_zh, devices.description_zh);

    let view = Rc::new(NetworkView {
        summary: summary_card,
        wifi: wifi_card,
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

struct NetworkView {
    summary: gtk::Box,
    wifi: gtk::Box,
    devices: gtk::Box,
    toast: Rc<dyn Fn(&str)>,
}

impl NetworkView {
    fn render(self: &Rc<Self>) {
        self.render_summary();
        self.render_wifi();
        self.render_devices();
    }

    fn render_summary(self: &Rc<Self>) {
        clear(&self.summary);

        let Some(general) = net::general() else {
            self.summary.append(&widget::info_row(
                "NetworkManager 未运行",
                "需要 NetworkManager（提供 nmcli）。装好并启动后点「刷新」。",
            ));
            return;
        };

        self.summary.append(&widget::info_row("网络状态", general.state_zh()));

        if general.wifi_hardware {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
            row.add_css_class("prefs-row");
            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.set_hexpand(true);
            let title = gtk::Label::builder().label("Wi-Fi").xalign(0.0).build();
            title.add_css_class("row-title");
            let subtitle = gtk::Label::builder()
                .label("关闭后不再扫描与连接无线网络")
                .xalign(0.0)
                .build();
            subtitle.add_css_class("row-subtitle");
            subtitle.add_css_class("dim-label");
            text.append(&title);
            text.append(&subtitle);
            row.append(&text);

            let switch = gtk::Switch::new();
            switch.set_active(general.wifi_enabled);
            switch.set_valign(gtk::Align::Center);
            {
                let view = self.clone();
                switch.connect_state_set(move |_, active| {
                    match net::set_wifi_enabled(active) {
                        Ok(()) => view.render(),
                        Err(err) => (view.toast)(&format!("切换 Wi-Fi 失败：{err}")),
                    }
                    gtk::glib::Propagation::Proceed
                });
            }
            row.append(&switch);
            self.summary.append(&row);
        } else {
            self.summary
                .append(&widget::info_row("Wi-Fi", "没有检测到无线网卡（或缺少固件）"));
        }
    }

    fn render_wifi(self: &Rc<Self>) {
        clear(&self.wifi);

        let Some(general) = net::general() else {
            self.wifi.append(&empty("NetworkManager 未运行"));
            return;
        };
        if !general.wifi_hardware {
            self.wifi.append(&empty("没有无线网卡"));
            return;
        }
        if !general.wifi_enabled {
            self.wifi.append(&empty("Wi-Fi 已关闭。打开上面的开关后这里会列出周围的网络。"));
            return;
        }

        let networks = net::wifi_networks();
        if networks.is_empty() {
            self.wifi.append(&empty("没有发现网络。点下面的「重新扫描」再试。"));
        }
        for network in networks {
            self.wifi.append(&self.wifi_row(network));
        }

        let rescan = gtk::Button::with_label("重新扫描");
        rescan.add_css_class("flat");
        rescan.set_halign(gtk::Align::Start);
        rescan.set_margin_start(14);
        rescan.set_margin_bottom(10);
        {
            let view = self.clone();
            rescan.connect_clicked(move |_| {
                if let Err(err) = net::rescan_wifi() {
                    (view.toast)(&format!("扫描失败：{err}"));
                }
                // 扫描是异步的：给它一点时间再读列表
                let view = view.clone();
                gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
                    view.render_wifi();
                });
            });
        }
        self.wifi.append(&rescan);
    }

    fn wifi_row(self: &Rc<Self>, network: WifiNetwork) -> gtk::Box {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        row.add_css_class("prefs-row");

        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);

        let title = gtk::Label::builder().label(&network.ssid).xalign(0.0).build();
        title.add_css_class("row-title");
        let detail = if network.secured() {
            format!("{} · 信号 {}%", network.security, network.signal)
        } else {
            format!("开放网络 · 信号 {}%", network.signal)
        };
        let subtitle = gtk::Label::builder().label(detail).xalign(0.0).build();
        subtitle.add_css_class("row-subtitle");
        subtitle.add_css_class("dim-label");
        text.append(&title);
        text.append(&subtitle);
        row.append(&text);

        if network.active {
            let badge = gtk::Label::new(Some("已连接"));
            badge.add_css_class("pane-badge");
            badge.set_valign(gtk::Align::Center);
            row.append(&badge);
            return row;
        }

        let connect = gtk::Button::with_label("连接");
        connect.add_css_class("flat");
        connect.set_valign(gtk::Align::Center);
        {
            let view = self.clone();
            connect.connect_clicked(move |_| view.connect_wifi(&network));
        }
        row.append(&connect);
        row
    }

    fn connect_wifi(self: &Rc<Self>, network: &WifiNetwork) {
        if !network.secured() {
            self.do_connect(network.ssid.clone(), None);
            return;
        }

        let view = self.clone();
        let ssid = network.ssid.clone();
        let title = ssid.clone();
        let parent = self.window_of(self.wifi.clone());
        ask_password(parent.as_ref(), &title, move |password| {
            let Some(password) = password else { return };
            view.do_connect(ssid.clone(), Some(password));
        });
    }

    fn do_connect(self: &Rc<Self>, ssid: String, password: Option<String>) {
        match net::connect_wifi(&ssid, password.as_deref()) {
            Ok(()) => {
                (self.toast)(&format!("已连接：{ssid}"));
                self.render();
            }
            Err(err) => (self.toast)(&format!("连接失败：{err}")),
        }
    }

    fn render_devices(self: &Rc<Self>) {
        clear(&self.devices);

        let devices = net::devices();
        if devices.is_empty() {
            self.devices.append(&empty("没有可用的网络设备"));
            return;
        }

        for device in devices {
            self.devices.append(&self.device_row(device));
        }
    }

    fn device_row(self: &Rc<Self>, device: Device) -> gtk::Box {
        let container = gtk::Box::new(gtk::Orientation::Vertical, 4);
        container.add_css_class("prefs-row");

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);

        let title = gtk::Label::builder()
            .label(if device.connection.is_empty() {
                device.name.clone()
            } else {
                device.connection.clone()
            })
            .xalign(0.0)
            .build();
        title.add_css_class("row-title");
        let subtitle = gtk::Label::builder()
            .label(format!("{} · {} · {}", device.name, device.kind_zh(), device.state_zh()))
            .xalign(0.0)
            .build();
        subtitle.add_css_class("row-subtitle");
        subtitle.add_css_class("dim-label");
        text.append(&title);
        text.append(&subtitle);
        row.append(&text);

        let connected = device.state == "connected";
        if connected {
            let disconnect = gtk::Button::with_label("断开");
            disconnect.add_css_class("flat");
            let view = self.clone();
            let name = device.name.clone();
            disconnect.connect_clicked(move |_| match net::disconnect(&name) {
                Ok(()) => view.render(),
                Err(err) => (view.toast)(&format!("断开失败：{err}")),
            });
            row.append(&disconnect);
        } else if device.state != "unavailable" && device.state != "unmanaged" {
            let connect = gtk::Button::with_label("连接");
            connect.add_css_class("flat");
            let view = self.clone();
            let name = device.name.clone();
            connect.connect_clicked(move |_| match net::connect_device(&name) {
                Ok(()) => view.render(),
                Err(err) => (view.toast)(&format!("连接失败：{err}")),
            });
            row.append(&connect);
        }

        container.append(&row);

        if connected {
            if let Some(ipv4) = net::ipv4(&device.name) {
                let mut parts: Vec<String> = ipv4.addresses.clone();
                if let Some(gateway) = &ipv4.gateway {
                    parts.push(format!("网关 {gateway}"));
                }
                if !ipv4.dns.is_empty() {
                    parts.push(format!("DNS {}", ipv4.dns.join(", ")));
                }
                if !parts.is_empty() {
                    let detail = gtk::Label::builder().label(parts.join(" · ")).xalign(0.0).build();
                    detail.add_css_class("row-subtitle");
                    detail.add_css_class("dim-label");
                    container.append(&detail);
                }
            }
        }

        container
    }

    /// 给密码对话框找父窗口（`wifi` 卡片的祖先里第一个 GtkWindow）。
    fn window_of(&self, widget: gtk::Box) -> Option<gtk::Window> {
        widget.root().and_then(|root| root.downcast::<gtk::Window>().ok())
    }
}

/// 密码输入：模态小窗。`on_done(None)` 表示取消。
fn ask_password(
    parent: Option<&gtk::Window>,
    ssid: &str,
    on_done: impl FnOnce(Option<String>) + 'static,
) {
    let window = gtk::Window::builder()
        .title(format!("连接到 {ssid}"))
        .modal(true)
        .resizable(false)
        .default_width(380)
        .build();
    window.add_css_class("recorder");
    if let Some(parent) = parent {
        window.set_transient_for(Some(parent));
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(20);
    content.set_margin_bottom(20);
    content.set_margin_start(20);
    content.set_margin_end(20);

    let label = gtk::Label::builder().label(format!("「{ssid}」的密码")).xalign(0.0).build();
    label.add_css_class("row-title");

    let entry = gtk::Entry::new();
    entry.set_visibility(false);
    entry.set_placeholder_text(Some("密码"));
    entry.set_input_purpose(gtk::InputPurpose::Password);

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("取消");
    cancel.add_css_class("flat");
    let connect = gtk::Button::with_label("连接");
    connect.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&connect);

    content.append(&label);
    content.append(&entry);
    content.append(&buttons);
    window.set_child(Some(&content));

    // FnOnce 被两个控件共用 → 包在 Option 里，谁先触发谁消费
    let on_done = std::rc::Rc::new(std::cell::RefCell::new(Some(on_done)));
    let submit = {
        let window = window.clone();
        let entry = entry.clone();
        let on_done = on_done.clone();
        move || {
            let text = entry.text().to_string();
            if let Some(callback) = on_done.borrow_mut().take() {
                callback(Some(text));
            }
            window.close();
        }
    };
    {
        let submit = submit.clone();
        connect.connect_clicked(move |_| submit());
    }
    {
        let submit = submit.clone();
        entry.connect_activate(move |_| submit());
    }
    {
        let window = window.clone();
        let on_done = on_done.clone();
        cancel.connect_clicked(move |_| {
            if let Some(callback) = on_done.borrow_mut().take() {
                callback(None);
            }
            window.close();
        });
    }

    window.present();
    entry.grab_focus();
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
