//! Preferences dialog, spawned by the engine when the `setup` property is
//! activated (the same pattern ibus-pinyin uses with `ibus-setup-pinyin`).

use gtk::prelude::*;
use gtk4 as gtk;

#[cfg(target_os = "linux")]
#[link(name = "gtk-4")]
extern "C" {
    /// GDK X11 backend accessor. The settings dialog is a dialog without a
    /// parent window, so the window manager otherwise places it top-left.
    fn gdk_x11_surface_get_xid(surface: *mut std::ffi::c_void) -> std::os::raw::c_ulong;
}

/// Move the window to the centre of the X11 screen. On Wayland the compositor
/// owns window placement and this is a no-op.
fn center_on_screen(window: &gtk::ApplicationWindow) {
    #[cfg(target_os = "linux")]
    {
        use gtk::glib::translate::ToGlibPtr;

        let window = window.clone();
        gtk::glib::timeout_add_local_once(
            std::time::Duration::from_millis(100),
            move || {
                if std::env::var("WAYLAND_DISPLAY").is_ok() {
                    return;
                }
                let Some(surface) = window.surface() else {
                    return;
                };
                let raw = <gtk::gdk::Surface as ToGlibPtr<
                    '_,
                    *mut gtk::gdk::ffi::GdkSurface,
                >>::to_glib_none(&surface)
                .0 as *mut std::ffi::c_void;
                let xid = unsafe { gdk_x11_surface_get_xid(raw) };

                let Ok(xlib) = x11_dl::xlib::Xlib::open() else {
                    return;
                };
                unsafe {
                    let display = (xlib.XOpenDisplay)(std::ptr::null());
                    if display.is_null() {
                        return;
                    }
                    let screen = (xlib.XDefaultScreen)(display);
                    let mut attrs: x11_dl::xlib::XWindowAttributes = std::mem::zeroed();
                    if (xlib.XGetWindowAttributes)(display, xid, &mut attrs) != 0 {
                        let screen_width = (xlib.XDisplayWidth)(display, screen);
                        let screen_height = (xlib.XDisplayHeight)(display, screen);
                        let x = (screen_width - attrs.width) / 2;
                        let y = (screen_height - attrs.height) / 2;
                        (xlib.XMoveWindow)(display, xid, x, y);
                        (xlib.XFlush)(display);
                    }
                    (xlib.XCloseDisplay)(display);
                }
            },
        );
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window;
    }
}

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
    hint.set_wrap(true);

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

fn spin_row(
    title: &str,
    subtitle: &str,
    value: f64,
    min: f64,
    max: f64,
    container: &gtk::Box,
) -> gtk::SpinButton {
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
    hint.set_wrap(true);

    text.append(&label);
    text.append(&hint);

    let spin = gtk::SpinButton::with_range(min, max, 1.0);
    spin.set_value(value);
    spin.set_valign(gtk::Align::Center);

    row.append(&text);
    row.append(&spin);
    container.append(&row);
    spin
}

fn entry_row(
    title: &str,
    subtitle: &str,
    value: &str,
    container: &gtk::Box,
) -> gtk::Entry {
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
    hint.set_wrap(true);

    text.append(&label);
    text.append(&hint);

    let entry = gtk::Entry::new();
    entry.set_text(value);
    entry.set_width_chars(16);
    entry.set_valign(gtk::Align::Center);

    row.append(&text);
    row.append(&entry);
    container.append(&row);
    entry
}

fn section_title(text: &str, container: &gtk::Box) {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.add_css_class("title-5");
    container.append(&label);
}

fn info_row(title: &str, value: &str, container: &gtk::Box) {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
    row.set_margin_start(4);
    row.set_margin_end(4);

    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.0);
    label.add_css_class("dim-label");
    label.add_css_class("caption");

    let value = gtk::Label::new(Some(value));
    value.set_xalign(0.0);
    value.set_selectable(true);
    value.set_wrap(true);

    row.append(&label);
    row.append(&value);
    container.append(&row);
}

fn scroll_page() -> (gtk::ScrolledWindow, gtk::Box) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
    content.set_margin_top(16);
    content.set_margin_bottom(16);
    content.set_margin_start(16);
    content.set_margin_end(16);

    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .child(&content)
        .build();

    (scrolled, content)
}

fn build_ui(app: &gtk::Application) {
    let config = yunshu_config::Config::load();

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("云书输入法 首选项")
        .default_width(520)
        .default_height(760)
        .resizable(true)
        // A modal dialog is placed in the centre of the screen by GNOME/GTK
        // instead of the top-left corner used for ordinary application windows.
        .modal(true)
        .build();

    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.set_margin_top(14);
    root.set_margin_bottom(14);
    root.set_margin_start(14);
    root.set_margin_end(14);

    let notebook = gtk::Notebook::new();
    notebook.set_vexpand(true);

    // ── 输入 ─────────────────────────────────────────────────────────
    let (input_scroll, input_page) = scroll_page();
    section_title("候选与输入", &input_page);
    let full_width = option_row(
        "全角字母与数字",
        "提交英文时使用全角字符（ＡＢＣ １２３）",
        config.full_width(),
        &input_page,
    );
    let full_punct = option_row(
        "全角标点",
        "中文模式下把 , . ? ! 等转换为 ，。？！",
        config.full_punct(),
        &input_page,
    );
    let page_size = spin_row(
        "候选词数量",
        "每页显示的候选数量（1–20）",
        config.menu.page_size as f64,
        1.0,
        20.0,
        &input_page,
    );
    section_title("翻译器", &input_page);
    let completion = option_row(
        "拼音补全",
        "输入部分拼音时提示完整词语（nih → 你好）",
        config.script_translator.enable_completion,
        &input_page,
    );
    let sentence = option_row(
        "自动造句",
        "长输入时生成整句候选",
        config.script_translator.enable_sentence,
        &input_page,
    );
    let user_dict = option_row(
        "用户词典",
        "记住选词并调整候选顺序",
        config.user_dict.enabled,
        &input_page,
    );
    notebook.append_page(&input_scroll, Some(&gtk::Label::new(Some("输入"))));

    // ── 高级 ─────────────────────────────────────────────────────────
    let (advanced_scroll, advanced_page) = scroll_page();
    section_title("输出", &advanced_page);
    let traditional = option_row(
        "繁体输出",
        "候选和上屏使用繁体中文",
        config.switches.traditionalization,
        &advanced_page,
    );
    let emoji = option_row(
        "Emoji 候选",
        "在候选后追加 emoji（需要 OpenCC 数据）",
        config.switches.emoji,
        &advanced_page,
    );
    section_title("触发词", &advanced_page);
    let date_trigger = entry_row(
        "日期触发词",
        "输入该编码生成当前日期候选",
        &config.date_translator.date,
        &advanced_page,
    );
    let lunar_trigger = entry_row(
        "农历触发词",
        "输入该编码生成当前农历候选",
        &config.lunar.trigger,
        &advanced_page,
    );
    let lunar_template = entry_row(
        "农历模板",
        "可用字段：{干支年} {生肖} {俗称农历月} {农历日}",
        &config.lunar.template,
        &advanced_page,
    );
    notebook.append_page(&advanced_scroll, Some(&gtk::Label::new(Some("高级"))));

    // ── 关于 ─────────────────────────────────────────────────────────
    let (about_scroll, about_page) = scroll_page();
    let about_title = gtk::Label::new(Some("云书输入法 / Yunshu IME"));
    about_title.set_xalign(0.0);
    about_title.add_css_class("title-4");
    about_page.append(&about_title);

    let about_subtitle = gtk::Label::new(Some("跨平台中文输入法，Linux 使用 IBus 前端。"));
    about_subtitle.set_xalign(0.0);
    about_subtitle.add_css_class("dim-label");
    about_page.append(&about_subtitle);

    info_row("版本", env!("CARGO_PKG_VERSION"), &about_page);
    info_row("许可证", "MIT OR Apache-2.0", &about_page);
    info_row(
        "配置文件",
        &yunshu_config::paths::config_path().display().to_string(),
        &about_page,
    );
    info_row(
        "数据目录",
        &yunshu_config::paths::data_dir().display().to_string(),
        &about_page,
    );
    info_row(
        "词典",
        "从 rime-ice 或其他 rime .dict.yaml 导入，引擎只读云书自己的数据目录。",
        &about_page,
    );
    notebook.append_page(&about_scroll, Some(&gtk::Label::new(Some("关于"))));

    root.append(&notebook);

    let note = gtk::Label::new(Some("修改在重新聚焦输入框后生效。"));
    note.set_xalign(0.0);
    note.add_css_class("dim-label");
    note.add_css_class("caption");
    root.append(&note);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    actions.set_halign(gtk::Align::End);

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
    let page_size_spin = page_size.clone();
    let completion_switch = completion.clone();
    let sentence_switch = sentence.clone();
    let user_dict_switch = user_dict.clone();
    let traditional_switch = traditional.clone();
    let emoji_switch = emoji.clone();
    let date_trigger_entry = date_trigger.clone();
    let lunar_trigger_entry = lunar_trigger.clone();
    let lunar_template_entry = lunar_template.clone();
    save.connect_clicked(move |_| {
        let mut config = yunshu_config::Config::load();
        config.set_full_width(full_width_switch.is_active());
        config.set_full_punct(full_punct_switch.is_active());
        config.menu.page_size = page_size_spin.value() as usize;
        config.script_translator.enable_completion = completion_switch.is_active();
        config.script_translator.enable_sentence = sentence_switch.is_active();
        config.user_dict.enabled = user_dict_switch.is_active();
        config.switches.traditionalization = traditional_switch.is_active();
        config.switches.emoji = emoji_switch.is_active();
        config.date_translator.date = date_trigger_entry.text().to_string();
        config.lunar.trigger = lunar_trigger_entry.text().to_string();
        config.lunar.template = lunar_template_entry.text().to_string();
        if let Err(err) = config.save() {
            eprintln!("yunshu-settings: failed to save config: {err}");
        }
        window_for_save.close();
    });

    window.set_child(Some(&root));
    window.present();
    center_on_screen(&window);
}
