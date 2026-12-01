//! 首选项窗口。
//!
//! 没有 libadwaita 就自己拼：一列「段落标题 + 表单行」。
//! 点保存才写盘（`~/.config/mojia/terminal/config.toml`），然后立刻作用到所有窗口。

use gtk::prelude::*;
use mojia_terminal_core::{
    config::{Config, Preset, Scheme},
    profile::CursorShape,
    theme::{self, Rgb},
};

use crate::state::SharedState;

pub fn open(app: &gtk::Application, parent: &gtk::Window, state: SharedState) {
    let config = state.config.borrow().clone();
    let profile = state.profile();

    let window = gtk::Window::builder()
        .application(app)
        .title("mojia-terminal 首选项")
        .transient_for(parent)
        .modal(true)
        .default_width(520)
        .build();
    window.add_css_class("prefs-window");

    let header = gtk::HeaderBar::new();
    let title = gtk::Label::new(Some("首选项"));
    title.add_css_class("title");
    header.set_title_widget(Some(&title));
    window.set_titlebar(Some(&header));

    // ---------------------------------------------------------------- 控件

    let font_button = gtk::FontDialogButton::new(Some(gtk::FontDialog::new()));
    font_button.set_font_desc(&gtk::pango::FontDescription::from_string(&profile.font));

    let use_system_font = gtk::CheckButton::with_label("使用系统等宽字体");
    use_system_font.set_active(config.font.use_system);
    font_button.set_sensitive(!config.font.use_system);
    {
        let font_button = font_button.clone();
        use_system_font.connect_toggled(move |check| {
            font_button.set_sensitive(!check.is_active());
        });
    }

    let scheme = gtk::DropDown::from_strings(&["跟随系统", "浅色", "深色"]);
    scheme.set_selected(match config.theme.scheme {
        Scheme::Auto => 0,
        Scheme::Light => 1,
        Scheme::Dark => 2,
    });

    let preset = gtk::DropDown::from_strings(&["GNOME", "Tango"]);
    preset.set_selected(match config.theme.preset {
        Preset::Gnome => 0,
        Preset::Tango => 1,
    });

    let fg_button = color_button(profile.foreground);
    let bg_button = color_button(profile.background);

    let scrollback = gtk::SpinButton::with_range(0.0, 1_000_000.0, 100.0);
    scrollback.set_value(f64::from(config.window.scrollback_lines));
    scrollback.set_tooltip_text(Some("0 表示无限回看"));

    let columns = gtk::SpinButton::with_range(16.0, 511.0, 1.0);
    columns.set_value(f64::from(config.window.columns));
    let rows = gtk::SpinButton::with_range(4.0, 511.0, 1.0);
    rows.set_value(f64::from(config.window.rows));

    let cursor_shape = gtk::DropDown::from_strings(&["方块", "竖线", "下划线"]);
    cursor_shape.set_selected(match profile.cursor_shape {
        CursorShape::Block => 0,
        CursorShape::Ibeam => 1,
        CursorShape::Underline => 2,
    });

    let opacity = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.3, 1.0, 0.05);
    opacity.set_value(f64::from(config.theme.opacity));
    opacity.set_digits(2);
    opacity.set_hexpand(true);

    let body = gtk::Box::new(gtk::Orientation::Vertical, 18);
    body.set_margin_top(18);
    body.set_margin_bottom(18);
    body.set_margin_start(18);
    body.set_margin_end(18);

    body.append(&section(
        "字体",
        &[
            ("字体", font_button.upcast_ref()),
            ("", use_system_font.upcast_ref()),
        ],
    ));
    body.append(&section(
        "配色",
        &[
            ("主题", scheme.upcast_ref()),
            ("调色板", preset.upcast_ref()),
            ("前景色", fg_button.upcast_ref()),
            ("背景色", bg_button.upcast_ref()),
            ("透明度", opacity.upcast_ref()),
        ],
    ));
    body.append(&section(
        "窗口",
        &[
            ("回看行数", scrollback.upcast_ref()),
            ("列数", columns.upcast_ref()),
            ("行数", rows.upcast_ref()),
            ("光标形状", cursor_shape.upcast_ref()),
        ],
    ));

    let path_label = gtk::Label::new(
        state
            .config_path
            .as_ref()
            .map(|p| p.display().to_string())
            .as_deref(),
    );
    path_label.add_css_class("dim-label");
    path_label.set_xalign(0.0);
    path_label.set_selectable(true);
    body.append(&path_label);

    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        // 不打开它的话窗口高度只会拿到 ScrolledWindow 的自然高度（很矮），内容全被裁掉
        .propagate_natural_height(true)
        .vexpand(true)
        .child(&body)
        .build();
    window.set_child(Some(&scrolled));

    // ---------------------------------------------------------------- 保存

    let save = gtk::Button::with_label("保存");
    save.add_css_class("suggested-action");
    header.pack_end(&save);

    let close = gtk::Button::with_label("关闭");
    header.pack_start(&close);
    {
        let window = window.clone();
        close.connect_clicked(move |_| window.close());
    }

    {
        let window = window.clone();
        let state = state.clone();
        save.connect_clicked(move |_| {
            let mut config: Config = state.config.borrow().clone();

            config.font.use_system = use_system_font.is_active();
            if let Some(desc) = font_button.font_desc() {
                config.font.name = desc.to_string();
            }
            config.theme.scheme = match scheme.selected() {
                1 => Scheme::Light,
                2 => Scheme::Dark,
                _ => Scheme::Auto,
            };
            config.theme.preset = if preset.selected() == 1 {
                Preset::Tango
            } else {
                Preset::Gnome
            };
            // 颜色等于「该 scheme 的自动值」时不写进配置，这样以后换 scheme 还能自动跟着变
            let prefer_dark = crate::state::system_prefers_dark();
            let dark = match config.theme.scheme {
                Scheme::Auto => prefer_dark,
                Scheme::Light => false,
                Scheme::Dark => true,
            };
            let (auto_fg, auto_bg) = if dark {
                ([0xd0, 0xcf, 0xcc], [0x17, 0x14, 0x21])
            } else {
                ([0x17, 0x14, 0x21], [0xff, 0xff, 0xff])
            };
            let fg = to_rgb(fg_button.rgba());
            let bg = to_rgb(bg_button.rgba());
            config.theme.foreground = (fg != auto_fg).then(|| theme::format_hex(fg));
            config.theme.background = (bg != auto_bg).then(|| theme::format_hex(bg));
            config.window.scrollback_lines = scrollback.value() as u32;
            config.window.columns = columns.value() as u32;
            config.window.rows = rows.value() as u32;
            config.theme.cursor_shape = match cursor_shape.selected() {
                1 => "ibeam",
                2 => "underline",
                _ => "block",
            }
            .to_string();
            config.theme.opacity = opacity.value() as f32;

            let warnings = state.update_config(config);
            for warning in &warnings {
                tracing::warn!("{warning}");
            }
            if let Err(err) = state.save() {
                tracing::error!(%err, "保存配置失败");
            }
            window.close();
        });
    }

    window.present();
}

fn color_button(color: Rgb) -> gtk::ColorDialogButton {
    let button = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
    button.set_rgba(&to_gdk(color));
    button
}

fn to_gdk(color: Rgb) -> gtk::gdk::RGBA {
    gtk::gdk::RGBA::new(
        f32::from(color[0]) / 255.0,
        f32::from(color[1]) / 255.0,
        f32::from(color[2]) / 255.0,
        1.0,
    )
}

fn to_rgb(color: gtk::gdk::RGBA) -> Rgb {
    [
        (color.red() * 255.0).round() as u8,
        (color.green() * 255.0).round() as u8,
        (color.blue() * 255.0).round() as u8,
    ]
}

/// 一段「标题 + 若干 名值行」
fn section(title: &str, rows: &[(&str, &gtk::Widget)]) -> gtk::Box {
    let section = gtk::Box::new(gtk::Orientation::Vertical, 8);
    section.add_css_class("prefs-section");

    let heading = gtk::Label::new(Some(title));
    heading.add_css_class("prefs-heading");
    heading.set_xalign(0.0);
    section.append(&heading);

    let grid = gtk::Grid::builder()
        .column_spacing(18)
        .row_spacing(8)
        .build();
    for (index, (label, widget)) in rows.iter().enumerate() {
        let name = gtk::Label::new(Some(label));
        name.set_xalign(0.0);
        if !label.is_empty() {
            name.add_css_class("prefs-label");
            grid.attach(&name, 0, index as i32, 1, 1);
        }
        widget.set_hexpand(true);
        grid.attach(*widget, 1, index as i32, 1, 1);
    }
    section.append(&grid);
    section
}
