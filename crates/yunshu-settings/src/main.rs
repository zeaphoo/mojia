//! Preferences dialog, spawned by the engine when the `setup` property is
//! activated (the same pattern ibus-pinyin uses with `ibus-setup-pinyin`).

use gtk::prelude::*;
use gtk4 as gtk;

fn main() -> gtk::glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("im.yunshu.Settings")
        .build();
    app.connect_activate(build_ui);
    app.run()
}

fn option_row(
    title: &str,
    subtitle: &str,
    active: bool,
    container: &gtk::Box,
) -> gtk::Switch {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_start(4);
    row.set_margin_end(4);

    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);

    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.0);

    let hint = gtk::Label::new(Some(subtitle));
    hint.set_xalign(0.0);
    hint.add_css_class("dim-label");
    hint.add_css_class("caption");

    text.append(&label);
    text.append(&hint);

    let toggle = gtk::Switch::new();
    toggle.set_active(active);
    toggle.set_valign(gtk::Align::Center);

    row.append(&text);
    row.append(&toggle);
    container.append(&row);
    toggle
}

fn build_ui(app: &gtk::Application) {
    let config = yunshu_config::Config::load();

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("云书输入法 首选项")
        .default_width(400)
        .resizable(false)
        .build();

    let root = gtk::Box::new(gtk::Orientation::Vertical, 18);
    root.set_margin_top(20);
    root.set_margin_bottom(20);
    root.set_margin_start(20);
    root.set_margin_end(20);

    let heading = gtk::Label::new(Some("输入选项"));
    heading.set_xalign(0.0);
    heading.add_css_class("title-4");
    root.append(&heading);

    let full_width = option_row(
        "全角字母与数字",
        "提交英文时使用全角字符（ＡＢＣ １２３）",
        config.full_width,
        &root,
    );
    let full_punct = option_row(
        "全角标点",
        "中文模式下把 , . ? ! 等转换为 ，。？！",
        config.full_punct,
        &root,
    );

    let note = gtk::Label::new(Some("修改在重新聚焦输入框后生效。"));
    note.set_xalign(0.0);
    note.add_css_class("dim-label");
    note.add_css_class("caption");
    root.append(&note);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_halign(gtk::Align::End);
    actions.set_margin_top(8);

    let cancel = gtk::Button::with_label("取消");
    let save = gtk::Button::with_label("保存");
    save.add_css_class("suggested-action");
    actions.append(&cancel);
    actions.append(&save);
    root.append(&actions);

    let window_for_cancel = window.clone();
    cancel.connect_clicked(move |_| window_for_cancel.close());

    let window_for_save = window.clone();
    let full_width_switch = full_width.clone();
    let full_punct_switch = full_punct.clone();
    save.connect_clicked(move |_| {
        let mut config = yunshu_config::Config::load();
        config.full_width = full_width_switch.is_active();
        config.full_punct = full_punct_switch.is_active();
        if let Err(err) = config.save() {
            eprintln!("yunshu-settings: failed to save config: {err}");
        }
        window_for_save.close();
    });

    window.set_child(Some(&root));
    window.present();
}
