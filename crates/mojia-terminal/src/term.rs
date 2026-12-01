//! VTE 控件的封装：profile → 控件属性，以及「启动进程 / 进程退出」这条链路。
//!
//! 所有 VTE 相关的坑都收在这个文件里（见 `docs/19-terminal-plan.md` §7.2）：
//! 颜色要一次性 `set_colors`、字体走 Pango、spawn 要显式给环境变量、
//! `watch_child` 必须手动调、`child-exited` 里 `pty()` 已经是 `None`。

use gtk::prelude::*;
use mojia_terminal_core::{
    cli::RunOptions,
    profile::{CursorBlink, CursorShape, Profile},
    spawn,
    theme::Rgb,
};
use vte4::prelude::*;

/// 把 profile 应用到终端控件上
pub fn apply_profile(term: &vte4::Terminal, profile: &Profile) {
    // 16 色 + 前景/背景：一次调用（VTE 只提供 set_colors 这个入口）
    let fg = rgba(profile.foreground);
    let bg = rgba(profile.background);
    let palette: Vec<gtk::gdk::RGBA> = profile.palette.colors.iter().map(|c| rgba(*c)).collect();
    let palette_refs: Vec<&gtk::gdk::RGBA> = palette.iter().collect();
    term.set_colors(Some(&fg), Some(&bg), &palette_refs);

    let system_font = system_monospace();
    let font = profile.effective_font(system_font.as_deref());
    term.set_font(Some(&gtk::pango::FontDescription::from_string(font)));

    // VTE 的长度单位是 libc::c_long（32 位系统上是 i32），必须显式转
    term.set_size(
        profile.columns as libc::c_long,
        profile.rows as libc::c_long,
    );
    term.set_scrollback_lines(profile.vte_scrollback() as libc::c_long);

    // 搜索结果的高亮：不设的话默认高亮几乎看不见（VTE 用的是 selection 色）
    let highlight = gtk::gdk::RGBA::new(0.96, 0.83, 0.18, 0.55);
    term.set_color_highlight(Some(&highlight));
    term.set_color_highlight_foreground(Some(&gtk::gdk::RGBA::new(0.0, 0.0, 0.0, 1.0)));

    term.set_bold_is_bright(profile.bold_is_bright);
    term.set_allow_hyperlink(profile.allow_hyperlink);
    term.set_cursor_blink_mode(match profile.cursor_blink {
        CursorBlink::System => vte4::CursorBlinkMode::System,
        CursorBlink::On => vte4::CursorBlinkMode::On,
        CursorBlink::Off => vte4::CursorBlinkMode::Off,
    });
    term.set_cursor_shape(match profile.cursor_shape {
        CursorShape::Block => vte4::CursorShape::Block,
        CursorShape::Ibeam => vte4::CursorShape::Ibeam,
        CursorShape::Underline => vte4::CursorShape::Underline,
    });

    // 没有选中内容时隐藏鼠标指针（gnome-terminal 的默认手感）
    term.set_mouse_autohide(true);
    term.set_input_enabled(true);
}

/// 在终端里启动 shell 或命令行给的命令
///
/// `on_error` 只在 spawn 失败时调用（例如工作目录不存在）。
pub fn spawn_like_terminal(
    term: &vte4::Terminal,
    profile: &Profile,
    opts: &RunOptions,
    on_error: impl Fn(String) + 'static,
) {
    let plan = spawn::plan(
        profile,
        &opts.command,
        opts.working_directory.as_deref(),
        std::env::vars(),
    );
    tracing::debug!(
        cmd = %plan.command_line(),
        wd = ?plan.working_directory,
        argv_zero = plan.uses_argv_zero,
        "spawn"
    );

    let mut flags = glib::SpawnFlags::DEFAULT;
    if plan.uses_argv_zero {
        // 登录 shell：argv = ["/bin/bash", "-bash"]
        flags |= glib::SpawnFlags::FILE_AND_ARGV_ZERO;
    }

    let argv = plan.argv_refs();
    let env = plan.env_refs();

    term.spawn_async(
        vte4::PtyFlags::DEFAULT,
        plan.working_directory.as_deref(),
        &argv,
        &env,
        flags,
        || {},
        -1,
        None::<&gio::Cancellable>,
        move |res| match res {
            // child watch 由 VTE 自己登记（终端级 spawn_async）；
            // 再调 watch_child 会让 glib 重复 waitid 并打 ECHILD 警告。
            Ok(pid) => tracing::debug!(?pid, "spawn 成功"),
            Err(err) => on_error(err.to_string()),
        },
    );
}

/// 把终端包进 ScrolledWindow：滚动回看 + overlay 滚动条。
///
/// VTE 自己维护滚动位置，所以要把它的 `vadjustment` 交给 ScrolledWindow，
/// 否则滚动条是个摆设（vte4 没给 getter，只能按属性名取）。
pub fn scroll_container(term: &vte4::Terminal) -> gtk::ScrolledWindow {
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .hexpand(true)
        .vexpand(true)
        .build();
    if let Ok(adjustment) = term.property_value("vadjustment").get::<gtk::Adjustment>() {
        scrolled.set_vadjustment(Some(&adjustment));
    }
    scrolled.set_child(Some(term));
    scrolled
}

/// 透明度：VTE 清掉自身背景，容器给一个带 alpha 的底色。
///
/// 合成器不支持 ARGB 时 GTK 不会报错，只会画成不透明 —— 正是我们想要的"静默退化"。
/// （GDK4 没给出查询 visual 是否带 alpha 的接口，所以不做探测。）
///
/// 所有标签共用一个 provider：同一个 profile 下透明色是一样的，
/// 而且 GTK 4.10 起「给单个控件加 provider」的 API 已经废弃了。
pub fn apply_opacity(term: &vte4::Terminal, profile: &Profile) {
    let translucent = profile.opacity < 1.0;
    term.set_clear_background(translucent);

    let provider = page_provider();
    let css = if translucent {
        let [r, g, b] = profile.background;
        format!(
            ".terminal-page {{ background-color: rgba({r}, {g}, {b}, {:.2}); }}",
            profile.opacity
        )
    } else {
        String::new()
    };
    provider.load_from_string(&css);
}

fn page_provider() -> gtk::CssProvider {
    thread_local! {
        static PROVIDER: gtk::CssProvider = {
            let provider = gtk::CssProvider::new();
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            provider
        };
    }
    PROVIDER.with(|p| p.clone())
}

fn rgba(c: Rgb) -> gtk::gdk::RGBA {
    gtk::gdk::RGBA::new(
        f32::from(c[0]) / 255.0,
        f32::from(c[1]) / 255.0,
        f32::from(c[2]) / 255.0,
        1.0,
    )
}

/// 系统等宽字体（没有 GNOME 的机器上读不到，返回 None 让 profile 自己兜底）
fn system_monospace() -> Option<String> {
    let settings = gio::Settings::new("org.gnome.desktop.interface");
    let name = settings.string("monospace-font-name");
    (!name.is_empty()).then(|| name.to_string())
}
