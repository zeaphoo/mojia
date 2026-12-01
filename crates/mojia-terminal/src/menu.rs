//! 右键菜单与 `Ctrl+点击` 打开链接。
//!
//! 菜单项全部走 GAction（`win.copy` / `win.paste` / …），和快捷键、汉堡菜单同一条路径。
//! 链接是**每次右键现建一个 Popover**：`mojia-shell` 里踩过"popover 复用后再 popup()
//! 静默失败"的坑（见 `docs/15-capture-plan.md`），这里不重复试验。

use gtk::prelude::*;
use vte4::prelude::*;

/// 在终端上装好：右键菜单 + `Ctrl+点击` 打开链接 + 悬停变手型
pub fn attach(term: &vte4::Terminal) {
    // 右键：弹出菜单（用 pressed 而不是 released：selector 手势会抢先认领 released）
    let right_click = gtk::GestureClick::builder().button(3).build();
    right_click.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let term = term.clone();
        right_click.connect_pressed(move |gesture, _n_press, x, y| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let link = term.check_hyperlink_at(x, y).map(|s| s.to_string());
            show(term.upcast_ref(), &term, x, y, link);
        });
    }
    term.add_controller(right_click);

    // Ctrl+点击：打开链接（普通点击留给选区）
    //
    // 两个要点（都是实测踩出来的）：
    // 1. 手势要在 **Capture** 阶段，否则 VTE 的选区手势先认领，我们收不到事件；
    // 2. 用 `pressed` 而不是 `released` —— 认领之后 released 不会再发给我们。
    let ctrl_click = gtk::GestureClick::builder().button(1).build();
    ctrl_click.set_propagation_phase(gtk::PropagationPhase::Capture);
    {
        let term = term.clone();
        ctrl_click.connect_pressed(move |gesture, _n_press, x, y| {
            let ctrl = gesture
                .current_event_state()
                .contains(gtk::gdk::ModifierType::CONTROL_MASK);
            if !ctrl {
                return;
            }
            match term.check_hyperlink_at(x, y) {
                Some(uri) => {
                    open_uri(&uri);
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
                None => tracing::debug!(x, y, "Ctrl+点击，但这里没有链接"),
            }
        });
    }
    term.add_controller(ctrl_click);

    // 悬停在链接上时把手型光标打开（否则用户不知道能点）
    {
        let term = term.clone();
        // 绑定里没有 connect_hyperlink_hover_uri_changed（信号参数是未支持的数组类型），
        // 用 notify 信号代替
        term.connect_hyperlink_hover_uri_notify(move |term| {
            let has_link = term.hyperlink_hover_uri().is_some();
            term.set_cursor_from_name(has_link.then_some("pointer"));
        });
    }
}

pub fn open_uri(uri: &str) {
    tracing::info!(uri, "打开链接");
    if let Err(err) = gio::AppInfo::launch_default_for_uri(uri, None::<&gio::AppLaunchContext>) {
        tracing::warn!(%err, uri, "打开链接失败");
    }
}

/// 弹出右键菜单
pub fn show(parent: &gtk::Widget, term: &vte4::Terminal, x: f64, y: f64, link: Option<String>) {
    // 没有选区时「复制」点下去就是 no-op（VTE 自己会忽略），不做变灰处理
    let _ = term.has_selection();

    let menu = gio::Menu::new();

    let clipboard = gio::Menu::new();
    clipboard.append(Some("复制"), Some("win.copy"));
    clipboard.append(Some("粘贴"), Some("win.paste"));
    menu.append_section(None, &clipboard);

    let select = gio::Menu::new();
    select.append(Some("全选"), Some("win.select-all"));
    menu.append_section(None, &select);

    if let Some(uri) = &link {
        let open = gio::Menu::new();
        let item = gio::MenuItem::new(Some("打开链接"), None);
        // 把 URI 当 action 参数传过去，避免再做一遍命中测试
        item.set_action_and_target_value(Some("win.open-link"), Some(&uri.to_variant()));
        open.append_item(&item);
        menu.append_section(None, &open);
    }

    let tools = gio::Menu::new();
    tools.append(Some("查找…"), Some("win.find"));
    tools.append(Some("清屏并重置"), Some("win.clear"));
    menu.append_section(None, &tools);

    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(true);
    popover.set_parent(parent);
    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    // 每次都是新建的 popover，关掉后立刻解绑，避免下次 popup() 静默失败
    popover.connect_closed(|popover| popover.unparent());
    popover.popup();
}

/// 标签上的右键菜单：关闭 / 分离到新窗口
pub fn show_tab_menu(parent: &gtk::Widget, x: f64, y: f64) {
    let menu = gio::Menu::new();
    menu.append(Some("分离到新窗口"), Some("win.detach-tab"));
    menu.append(Some("关闭标签页"), Some("win.close-tab"));

    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.set_has_arrow(true);
    popover.set_parent(parent);
    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.connect_closed(|popover| popover.unparent());
    popover.popup();
}
