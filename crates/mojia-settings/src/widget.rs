//! 行控件库：GNOME 用 libadwaita 的那些东西，这里用 GTK 4.14 原语 + CSS 拼出来。
//!
//! 每个 `*_row` 都做三件事，顺序固定：
//! 1. 从 store 读当前值（读不到就退回目录里的默认值）
//! 2. 用户改动 → 校验 → 写回 → toast
//! 3. 订阅外部改动 → 把控件同步过去（**带 guard**，否则回写会打成死循环）
//!
//! 为什么每个键都要 `key_row`：搜索结果要能跳到"某一行"并把它高亮出来。

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gtk::prelude::*;
use mojia_settings_core::{catalog, ApplyScope, KeyDef, Value, ValueType};

use crate::store::GioStore;

/// 面板构建时共享的上下文。
pub struct Ctx {
    pub store: Rc<GioStore>,
    pub window: gtk::ApplicationWindow,
    pub toast: Rc<dyn Fn(&str)>,
    /// 本 pane 里"键 ID → 行"的登记表，交给窗口做搜索跳转
    pub rows: Rc<RefCell<Vec<(&'static str, gtk::Widget)>>>,
}

/// 目录里一定有，没有就是代码写错了。
pub fn key(id: &str) -> &'static KeyDef {
    catalog::find(id).unwrap_or_else(|| panic!("键目录里没有 {id}"))
}

/// 写一个值并给出反馈。所有行共用，保证错误信息的措辞一致。
fn write(store: &GioStore, toast: &Rc<dyn Fn(&str)>, key: &'static KeyDef, value: Value) {
    match store.set(key, &value) {
        Ok(()) => toast(&format!("已应用：{}", key.title_zh)),
        Err(err) => toast(&format!("{}：{err}", key.title_zh)),
    }
}

// ---- 页面骨架 --------------------------------------------------------------

pub fn page() -> (gtk::ScrolledWindow, gtk::Box) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    content.set_margin_top(26);
    content.set_margin_bottom(26);
    content.set_margin_start(30);
    content.set_margin_end(30);

    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .hexpand(true)
        .child(&content)
        .build();
    (scrolled, content)
}

pub fn pane_header(content: &gtk::Box, title: &str, description: &str) {
    let title = gtk::Label::builder().label(title).xalign(0.0).build();
    title.add_css_class("pane-title");

    let description = gtk::Label::builder().label(description).xalign(0.0).wrap(true).build();
    description.add_css_class("pane-desc");

    content.append(&title);
    content.append(&description);
}

/// 一个卡片（GNOME 的 AdwPreferencesGroup）：标题 + 说明 + 圆角容器。
/// 返回的 box 是**放行的容器**。
pub fn section(content: &gtk::Box, title: &str, description: &str) -> gtk::Box {
    let wrapper = gtk::Box::new(gtk::Orientation::Vertical, 8);

    let title = gtk::Label::builder().label(title).xalign(0.0).build();
    title.add_css_class("section-title");
    wrapper.append(&title);

    if !description.is_empty() {
        let desc = gtk::Label::builder().label(description).xalign(0.0).wrap(true).build();
        desc.add_css_class("section-desc");
        wrapper.append(&desc);
    }

    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("card");
    wrapper.append(&card);

    content.append(&wrapper);
    card
}

/// 行的外壳：标题 + 副标题 + 右侧控件位。**同时登记进 `ctx.rows`**。
pub fn key_row(ctx: &Ctx, key: &'static KeyDef) -> (gtk::Box, gtk::Box) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    row.add_css_class("prefs-row");
    // 可聚焦：搜索跳转时 grab_focus 才能把这一行滚进视野
    row.set_focusable(true);

    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);

    let title = gtk::Label::builder().label(key.title_zh).xalign(0.0).build();
    title.add_css_class("row-title");

    let mut subtitle = key.subtitle_zh.to_string();
    if key.scope == ApplyScope::NextSession {
        subtitle.push_str("（下次登录生效）");
    }
    let subtitle = gtk::Label::builder().label(subtitle).xalign(0.0).wrap(true).build();
    subtitle.add_css_class("row-subtitle");
    subtitle.add_css_class("dim-label");

    text.append(&title);
    text.append(&subtitle);

    let suffix = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    suffix.set_valign(gtk::Align::Center);

    row.append(&text);
    row.append(&suffix);

    ctx.rows.borrow_mut().push((key.id, row.clone().upcast::<gtk::Widget>()));
    (row, suffix)
}

/// 自定义行：标题 + 副标题 + 右侧任意控件。
///
/// 给「每块屏的分辨率」这种**键是动态的**页面用：行本身不属于某一个 `KeyDef`
/// （值存在一个合并的字符串键里），所以不走 `key_row` 的登记表，只借用外观。
pub fn labeled_row(card: &gtk::Box, title: &str, subtitle: &str, suffix: &impl IsA<gtk::Widget>) {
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

    let holder = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    holder.set_valign(gtk::Align::Center);
    holder.append(suffix);

    row.append(&text);
    row.append(&holder);
    card.append(&row);
}

// ---- 各类行 --------------------------------------------------------------

pub fn bool_row(ctx: &Ctx, key: &'static KeyDef, card: &gtk::Box) {
    let (row, suffix) = key_row(ctx, key);
    let current = ctx.store.get_or_default(key).as_bool().unwrap_or(false);

    let switch = gtk::Switch::new();
    switch.set_active(current);
    switch.set_valign(gtk::Align::Center);

    let guard = Rc::new(Cell::new(false));

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let guard = guard.clone();
        switch.connect_active_notify(move |switch| {
            if guard.get() {
                return;
            }
            write(&store, &toast, key, Value::Bool(switch.is_active()));
        });
    }

    {
        let switch = switch.clone();
        let guard = guard.clone();
        ctx.store.watch(key, move |value| {
            let Some(active) = value.and_then(|v| v.as_bool()) else { return };
            if switch.is_active() == active {
                return;
            }
            guard.set(true);
            switch.set_active(active);
            guard.set(false);
        });
    }

    suffix.append(&switch);
    card.append(&row);
}

pub fn enum_row(ctx: &Ctx, key: &'static KeyDef, card: &gtk::Box) {
    let ValueType::Enum(choices) = key.value else {
        panic!("{} 不是枚举，别用 enum_row", key.id)
    };
    let (row, suffix) = key_row(ctx, key);
    let labels: Vec<&str> = choices.iter().map(|c| c.label_zh).collect();
    let current = ctx.store.get_or_default(key);
    let selected =
        current.as_str().and_then(|v| choices.iter().position(|c| c.value == v)).unwrap_or(0);

    let dropdown = gtk::DropDown::from_strings(&labels);
    dropdown.set_selected(selected as u32);
    dropdown.set_valign(gtk::Align::Center);

    let guard = Rc::new(Cell::new(false));

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let guard = guard.clone();
        dropdown.connect_selected_notify(move |dropdown| {
            if guard.get() {
                return;
            }
            let Some(choice) = choices.get(dropdown.selected() as usize) else { return };
            write(&store, &toast, key, Value::Str(choice.value.to_string()));
        });
    }

    {
        let dropdown = dropdown.clone();
        let guard = guard.clone();
        ctx.store.watch(key, move |value| {
            let Some(value) = value.and_then(|v| v.as_str().map(str::to_string)) else { return };
            let Some(index) = choices.iter().position(|c| c.value == value) else { return };
            if dropdown.selected() == index as u32 {
                return;
            }
            guard.set(true);
            dropdown.set_selected(index as u32);
            guard.set(false);
        });
    }

    suffix.append(&dropdown);
    card.append(&row);
}

/// 自由文本键（主题名）：给一个下拉，选项来自磁盘扫描。
pub fn str_options_row(ctx: &Ctx, key: &'static KeyDef, card: &gtk::Box, options: Vec<String>) {
    let pairs: Vec<(String, String)> = options.into_iter().map(|o| (o.clone(), o)).collect();
    str_options_labeled_row(ctx, key, card, pairs);
}

/// 和 [`str_options_row`] 一样，但**显示的文字和存下去的值可以不同**。
///
/// 需要这个是因为有些键的值是 ID（`zh_CN.UTF-8`、`Asia/Shanghai`），
/// 而 UI 要显示"中文（中国）— zh_CN.UTF-8"。存标签进去会让读的一方拿到垃圾。
pub fn str_options_labeled_row(
    ctx: &Ctx,
    key: &'static KeyDef,
    card: &gtk::Box,
    mut options: Vec<(String, String)>,
) {
    let current = ctx.store.get_or_default(key)
        .as_str()
        .map(str::to_string)
        .unwrap_or_default();

    // 当前值可能来自别的工具、磁盘上已经删了：也要能显示出来，否则下拉会"跳"到第一项
    if !current.is_empty() && !options.iter().any(|(value, _)| value == &current) {
        options.insert(0, (current.clone(), current.clone()));
    }
    if options.is_empty() {
        options.push((current.clone(), current.clone()));
    }

    let (row, suffix) = key_row(ctx, key);
    let labels: Vec<&str> = options.iter().map(|(_, label)| label.as_str()).collect();
    let selected = options.iter().position(|(value, _)| value == &current).unwrap_or(0);

    let dropdown = gtk::DropDown::from_strings(&labels);
    dropdown.set_selected(selected as u32);
    dropdown.set_valign(gtk::Align::Center);

    let guard = Rc::new(Cell::new(false));

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let options = options.clone();
        let guard = guard.clone();
        dropdown.connect_selected_notify(move |dropdown| {
            if guard.get() {
                return;
            }
            let Some((value, _)) = options.get(dropdown.selected() as usize) else { return };
            write(&store, &toast, key, Value::Str(value.clone()));
        });
    }

    {
        let dropdown = dropdown.clone();
        let options = options.clone();
        let guard = guard.clone();
        ctx.store.watch(key, move |value| {
            let Some(value) = value.and_then(|v| v.as_str().map(str::to_string)) else { return };
            let Some(index) = options.iter().position(|(option, _)| option == &value) else {
                return;
            };
            if dropdown.selected() == index as u32 {
                return;
            }
            guard.set(true);
            dropdown.set_selected(index as u32);
            guard.set(false);
        });
    }

    suffix.append(&dropdown);
    card.append(&row);
}

/// 字体：按钮显示当前字体名，点开 GTK 4.10+ 的 `GtkFontDialog`。
pub fn font_row(ctx: &Ctx, key: &'static KeyDef, card: &gtk::Box) {
    let (row, suffix) = key_row(ctx, key);
    let current = ctx.store.get_or_default(key);
    let button = gtk::Button::with_label(current.as_str().unwrap_or(""));
    button.add_css_class("flat");
    button.set_valign(gtk::Align::Center);
    button.set_tooltip_text(Some("点击选择字体"));

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let window = ctx.window.clone();
        let button = button.clone();
        button.connect_clicked(move |button| {
            let current = store.get_or_default(key);
            let current = current.as_str().unwrap_or("Sans 11");
            let initial = gtk::pango::FontDescription::from_string(current);

            let dialog = gtk::FontDialog::new();
            dialog.set_title("选择字体");

            let store = store.clone();
            let toast = toast.clone();
            let button = button.clone();
            dialog.choose_font(
                Some(&window),
                Some(&initial),
                None::<&gtk::gio::Cancellable>,
                move |result| {
                    let Ok(font) = result else { return };
                    let name = font.to_string();
                    write(&store, &toast, key, Value::Str(name.clone()));
                    button.set_label(&name);
                },
            );
        });
    }

    {
        let button = button.clone();
        ctx.store.watch(key, move |value| {
            if let Some(name) = value.and_then(|v| v.as_str().map(str::to_string)) {
                if button.label().as_deref() != Some(name.as_str()) {
                    button.set_label(&name);
                }
            }
        });
    }

    suffix.append(&button);
    card.append(&row);
}

/// 数值但只在几个预设里选（字号缩放）：预设 + "当前值不在预设里"的兜底项。
pub fn double_presets_row(ctx: &Ctx, key: &'static KeyDef, card: &gtk::Box, presets: &[f64]) {
    let current = ctx.store.get_or_default(key).as_double().unwrap_or(1.0);

    let mut values = presets.to_vec();
    if !values.iter().any(|v| (v - current).abs() < 0.001) {
        values.push(current);
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    }

    let (row, suffix) = key_row(ctx, key);
    let labels: Vec<String> = values.iter().map(|v| format!("{v:.2} ×")).collect();
    let labels_ref: Vec<&str> = labels.iter().map(String::as_str).collect();
    let selected = values
        .iter()
        .position(|v| (v - current).abs() < 0.001)
        .unwrap_or(0);

    let dropdown = gtk::DropDown::from_strings(&labels_ref);
    dropdown.set_selected(selected as u32);
    dropdown.set_valign(gtk::Align::Center);

    let guard = Rc::new(Cell::new(false));

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let values = values.clone();
        let guard = guard.clone();
        dropdown.connect_selected_notify(move |dropdown| {
            if guard.get() {
                return;
            }
            let Some(value) = values.get(dropdown.selected() as usize) else { return };
            write(&store, &toast, key, Value::Double(*value));
        });
    }

    {
        let dropdown = dropdown.clone();
        let values = values.clone();
        let guard = guard.clone();
        ctx.store.watch(key, move |value| {
            let Some(value) = value.and_then(|v| v.as_double()) else { return };
            let Some(index) = values.iter().position(|v| (v - value).abs() < 0.001) else {
                return;
            };
            if dropdown.selected() == index as u32 {
                return;
            }
            guard.set(true);
            dropdown.set_selected(index as u32);
            guard.set(false);
        });
    }

    suffix.append(&dropdown);
    card.append(&row);
}

// ---- 「关于」页用的小件 ----------------------------------------------------

/// 标签在上、值在下的只读信息行。
pub fn info_row(title: &str, value: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
    row.add_css_class("prefs-row");
    row.set_focusable(false);

    let title = gtk::Label::builder().label(title).xalign(0.0).build();
    title.add_css_class("row-subtitle");
    title.add_css_class("dim-label");

    let value = gtk::Label::builder().label(value).xalign(0.0).wrap(true).selectable(true).build();
    value.add_css_class("row-title");

    row.append(&title);
    row.append(&value);
    row
}

/// 等宽文本块（诊断信息）。
pub fn mono_block(text: &str) -> gtk::Label {
    let label = gtk::Label::builder().label(text).xalign(0.0).selectable(true).wrap(true).build();
    label.add_css_class("mono");
    label
}

/// 字符串列表（Dock 固定应用）：行内直接编辑，改动立刻写回，外部改动也会重画。
///
/// `candidates` 是"能添加什么"：`(存进 dconf 的 ID, 显示名)`。
pub fn str_list_row(
    ctx: &Ctx,
    key: &'static KeyDef,
    card: &gtk::Box,
    candidates: Vec<(String, String)>,
) {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 8);
    row.add_css_class("prefs-row");
    row.set_focusable(true);
    ctx.rows.borrow_mut().push((key.id, row.clone().upcast::<gtk::Widget>()));

    let title = gtk::Label::builder().label(key.title_zh).xalign(0.0).build();
    title.add_css_class("row-title");
    let subtitle = gtk::Label::builder().label(key.subtitle_zh).xalign(0.0).wrap(true).build();
    subtitle.add_css_class("row-subtitle");
    subtitle.add_css_class("dim-label");
    row.append(&title);
    row.append(&subtitle);

    let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    row.append(&list);

    let candidates = Rc::new(candidates);
    render_string_list(&ctx.store, &ctx.toast, key, &list, &candidates);

    // 外部改动（Dock 上右键固定/拖拽、gsettings）→ 重画
    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let list = list.clone();
        let candidates = candidates.clone();
        ctx.store.watch(key, move |_| {
            render_string_list(&store, &toast, key, &list, &candidates);
        });
    }

    if !candidates.is_empty() {
        let labels: Vec<&str> = candidates.iter().map(|(_, label)| label.as_str()).collect();
        let dropdown = gtk::DropDown::from_strings(&labels);
        dropdown.set_valign(gtk::Align::Center);

        let add_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        add_row.append(&dropdown);

        let add = gtk::Button::with_label("添加");
        add.add_css_class("flat");
        {
            let store = ctx.store.clone();
            let toast = ctx.toast.clone();
            let list = list.clone();
            let candidates = candidates.clone();
            add.connect_clicked(move |_| {
                let Some((id, _)) = candidates.get(dropdown.selected() as usize) else { return };
                let id = id.clone();
                mutate_string_list(&store, &toast, key, &list, &candidates, move |items| {
                    // dconf 里的列表不该有重复项：拖拽/右键也不会产生
                    if !items.iter().any(|existing| existing == &id) {
                        items.push(id.clone());
                    }
                });
            });
        }
        add_row.append(&add);
        row.append(&add_row);
    }

    card.append(&row);
}

fn current_string_list(store: &GioStore, key: &'static KeyDef) -> Vec<String> {
    store.get_or_default(key).as_str_list().map(<[String]>::to_vec).unwrap_or_default()
}

fn render_string_list(
    store: &Rc<GioStore>,
    toast: &Rc<dyn Fn(&str)>,
    key: &'static KeyDef,
    list: &gtk::Box,
    candidates: &Rc<Vec<(String, String)>>,
) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    let items = current_string_list(store, key);
    if items.is_empty() {
        let empty = gtk::Label::builder().label("（空）").xalign(0.0).build();
        empty.add_css_class("dim-label");
        list.append(&empty);
        return;
    }

    for (index, id) in items.iter().enumerate() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("list-row");

        // 应用名优先；找不到（没装/已卸载）就显示原始 ID，别隐瞒
        let label = candidates
            .iter()
            .find(|(candidate, _)| candidate == id)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| id.clone());

        let name = gtk::Label::builder().label(label).xalign(0.0).build();
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        row.append(&name);

        for (text, delta, tooltip) in [("↑", -1i32, "上移"), ("↓", 1i32, "下移")] {
            let button = gtk::Button::with_label(text);
            button.add_css_class("flat");
            button.set_tooltip_text(Some(tooltip));
            let store = store.clone();
            let toast = toast.clone();
            let list = list.clone();
            let candidates = candidates.clone();
            button.connect_clicked(move |_| {
                mutate_string_list(&store, &toast, key, &list, &candidates, |items| {
                    let target = index as i32 + delta;
                    if target >= 0 && (target as usize) < items.len() {
                        items.swap(index, target as usize);
                    }
                });
            });
            row.append(&button);
        }

        let remove = gtk::Button::with_label("移除");
        remove.add_css_class("flat");
        {
            let store = store.clone();
            let toast = toast.clone();
            let list = list.clone();
            let candidates = candidates.clone();
            remove.connect_clicked(move |_| {
                mutate_string_list(&store, &toast, key, &list, &candidates, |items| {
                    if index < items.len() {
                        items.remove(index);
                    }
                });
            });
        }
        row.append(&remove);

        list.append(&row);
    }
}

fn mutate_string_list(
    store: &Rc<GioStore>,
    toast: &Rc<dyn Fn(&str)>,
    key: &'static KeyDef,
    list: &gtk::Box,
    candidates: &Rc<Vec<(String, String)>>,
    mutate: impl Fn(&mut Vec<String>),
) {
    let mut items = current_string_list(store, key);
    mutate(&mut items);
    if let Err(err) = store.set(key, &Value::StrList(items)) {
        toast(&format!("{}：{err}", key.title_zh));
    }
    render_string_list(store, toast, key, list, candidates);
}

// ---- 快捷键 --------------------------------------------------------------

/// 快捷键行：当前组合 + 「录制」+「恢复默认」。
///
/// 录制时把按键转成 GNOME 风格的字符串（`<Super>q`）再写回 dconf；
/// 写之前先用 `mojia-settings-core::keymap::parse_accel` 校验——
/// 合成器解析不了的键不写进去（写了也不生效，比不写更糟）。
pub fn shortcut_row(ctx: &Ctx, key: &'static KeyDef, card: &gtk::Box) {
    let (row, suffix) = key_row(ctx, key);

    let accel = gtk::Label::builder().xalign(1.0).build();
    accel.add_css_class("accel");
    accel.set_valign(gtk::Align::Center);
    set_accel_text(&accel, &ctx.store.get_or_default(key));
    suffix.append(&accel);

    let record = gtk::Button::with_label("录制");
    record.add_css_class("flat");
    record.set_valign(gtk::Align::Center);
    suffix.append(&record);

    let reset = gtk::Button::from_icon_name("edit-undo-symbolic");
    reset.add_css_class("flat");
    reset.set_valign(gtk::Align::Center);
    reset.set_tooltip_text(Some("恢复默认"));
    suffix.append(&reset);

    {
        let window = ctx.window.clone();
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        record.connect_clicked(move |_| {
            open_recorder(&window, key, store.clone(), toast.clone());
        });
    }

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        reset.connect_clicked(move |_| match store.reset(key) {
            Ok(()) => toast(&format!("已恢复默认：{}", key.title_zh)),
            Err(err) => toast(&format!("{}：{err}", key.title_zh)),
        });
    }

    {
        let accel = accel.clone();
        ctx.store.watch(key, move |value| {
            let value = value.unwrap_or_else(|| key.default_value());
            set_accel_text(&accel, &value);
        });
    }

    card.append(&row);
}

fn set_accel_text(label: &gtk::Label, value: &Value) {
    let first = value.as_str_list().and_then(|accels| accels.first());
    match first {
        Some(accel) => {
            // 能规范化就显示规范形式（<Shift><Super>1），否则原样显示
            let text = mojia_settings_core::keymap::normalize_accel(accel)
                .unwrap_or_else(|| accel.clone());
            label.set_text(&text);
            label.remove_css_class("dim-label");
        }
        None => {
            label.set_text("未绑定");
            label.add_css_class("dim-label");
        }
    }
}

/// 模态小窗：按下新组合键。Esc 取消，Backspace/Delete 解绑。
fn open_recorder(
    parent: &gtk::ApplicationWindow,
    key: &'static KeyDef,
    store: Rc<GioStore>,
    toast: Rc<dyn Fn(&str)>,
) {
    let dialog = gtk::Window::builder()
        .title(format!("录制：{}", key.title_zh))
        .transient_for(parent)
        .modal(true)
        .resizable(false)
        .default_width(420)
        .build();
    dialog.add_css_class("recorder");

    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.set_margin_top(24);
    content.set_margin_bottom(24);
    content.set_margin_start(24);
    content.set_margin_end(24);

    let hint = gtk::Label::builder()
        .label("请按下新的组合键\n（需要带 Ctrl / Alt / Super 之一；Esc 取消，Backspace 解绑）")
        .justify(gtk::Justification::Center)
        .wrap(true)
        .build();
    hint.add_css_class("row-title");

    let error = gtk::Label::builder().label("").justify(gtk::Justification::Center).wrap(true).build();
    error.add_css_class("row-subtitle");
    error.add_css_class("error-text");

    content.append(&hint);
    content.append(&error);
    dialog.set_child(Some(&content));

    let controller = gtk::EventControllerKey::new();
    {
        let dialog = dialog.clone();
        let error = error.clone();
        let store = store.clone();
        let toast = toast.clone();
        controller.connect_key_pressed(move |_, keyval, _, state| {
            use gtk::glib::translate::IntoGlib;

            let raw = keyval.into_glib();
            // 只按住修饰键：继续等真正的键
            if (0xffe1..=0xffee).contains(&raw) {
                return gtk::glib::Propagation::Proceed;
            }
            if keyval == gtk::gdk::Key::Escape {
                dialog.close();
                return gtk::glib::Propagation::Stop;
            }
            if keyval == gtk::gdk::Key::BackSpace || keyval == gtk::gdk::Key::Delete {
                match store.set(key, &Value::StrList(Vec::new())) {
                    Ok(()) => toast(&format!("已解绑：{}", key.title_zh)),
                    Err(err) => toast(&format!("{}：{err}", key.title_zh)),
                }
                dialog.close();
                return gtk::glib::Propagation::Stop;
            }

            let mods = state
                & (gtk::gdk::ModifierType::SHIFT_MASK
                    | gtk::gdk::ModifierType::CONTROL_MASK
                    | gtk::gdk::ModifierType::ALT_MASK
                    | gtk::gdk::ModifierType::SUPER_MASK);
            let has_strong =
                mods.intersects(
                    gtk::gdk::ModifierType::CONTROL_MASK
                        | gtk::gdk::ModifierType::ALT_MASK
                        | gtk::gdk::ModifierType::SUPER_MASK,
                );
            if !has_strong {
                error.set_text("至少要带 Ctrl / Alt / Super 之一");
                return gtk::glib::Propagation::Stop;
            }

            let name = gtk::accelerator_name(keyval, mods).to_string();
            if mojia_settings_core::keymap::parse_accel(&name).is_none() {
                error.set_text(&format!("这个键暂时不支持：{name}"));
                return gtk::glib::Propagation::Stop;
            }

            match store.set(key, &Value::StrList(vec![name.clone()])) {
                Ok(()) => {
                    if let Some(other) = conflicting_action(&store, key, &name) {
                        toast(&format!("已设置为 {name}（与「{}」冲突，后者会被覆盖）", other));
                    } else {
                        toast(&format!("已设置为 {name}"));
                    }
                    dialog.close();
                }
                Err(err) => error.set_text(&err),
            }
            gtk::glib::Propagation::Stop
        });
    }
    dialog.add_controller(controller);
    dialog.present();
}

/// 这个组合键是不是已经被别的动作用了（返回那个动作的中文名）。
fn conflicting_action(store: &GioStore, key: &'static KeyDef, accel: &str) -> Option<&'static str> {
    let normalized = mojia_settings_core::keymap::normalize_accel(accel)?;
    for other in mojia_settings_core::catalog::by_pane("keyboard") {
        if other.id == key.id {
            continue;
        }
        let value = store.get_or_default(other);
        let Some(current) = value.as_str_list().and_then(|accels| accels.first()) else {
            continue;
        };
        if mojia_settings_core::keymap::normalize_accel(current).as_deref() == Some(&normalized) {
            return Some(other.title_zh);
        }
    }
    None
}

// ---- 整数 ----------------------------------------------------------------

/// 预设整数（例如自动锁屏的"1/2/5/10 分钟"）。
pub fn int_presets_row(
    ctx: &Ctx,
    key: &'static KeyDef,
    card: &gtk::Box,
    presets: &[(i32, &'static str)],
) {
    let current = ctx.store.get_or_default(key).as_int().unwrap_or(0);

    let mut values: Vec<i32> = presets.iter().map(|(value, _)| *value).collect();
    if !values.contains(&current) {
        values.push(current);
        values.sort_unstable();
    }
    let label_of = |value: i32| {
        presets
            .iter()
            .find(|(preset, _)| *preset == value)
            .map(|(_, label)| (*label).to_string())
            .unwrap_or_else(|| value.to_string())
    };
    let labels: Vec<String> = values.iter().map(|value| label_of(*value)).collect();
    let labels_ref: Vec<&str> = labels.iter().map(String::as_str).collect();

    let (row, suffix) = key_row(ctx, key);
    let selected = values.iter().position(|value| *value == current).unwrap_or(0);
    let dropdown = gtk::DropDown::from_strings(&labels_ref);
    dropdown.set_selected(selected as u32);
    dropdown.set_valign(gtk::Align::Center);

    let guard = Rc::new(Cell::new(false));

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let values = values.clone();
        let guard = guard.clone();
        dropdown.connect_selected_notify(move |dropdown| {
            if guard.get() {
                return;
            }
            let Some(value) = values.get(dropdown.selected() as usize) else { return };
            write(&store, &toast, key, Value::Int(*value));
        });
    }

    {
        let dropdown = dropdown.clone();
        let values = values.clone();
        let guard = guard.clone();
        ctx.store.watch(key, move |value| {
            let Some(value) = value.and_then(|value| value.as_int()) else { return };
            let Some(index) = values.iter().position(|preset| *preset == value) else { return };
            if dropdown.selected() == index as u32 {
                return;
            }
            guard.set(true);
            dropdown.set_selected(index as u32);
            guard.set(false);
        });
    }

    suffix.append(&dropdown);
    card.append(&row);
}

/// 整数微调（`SpinButton`）：范围/步长由调用方给（目录里也有，但 UI 更清楚）。
pub fn int_spin_row(
    ctx: &Ctx,
    key: &'static KeyDef,
    card: &gtk::Box,
    min: i32,
    max: i32,
    step: i32,
) {
    let current = ctx.store.get_or_default(key).as_int().unwrap_or(min);
    let (row, suffix) = key_row(ctx, key);

    let spin = gtk::SpinButton::with_range(f64::from(min), f64::from(max), f64::from(step));
    spin.set_digits(0);
    spin.set_value(f64::from(current));
    spin.set_valign(gtk::Align::Center);

    let guard = Rc::new(Cell::new(false));

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let guard = guard.clone();
        spin.connect_value_changed(move |spin| {
            if guard.get() {
                return;
            }
            write(&store, &toast, key, Value::Int(spin.value() as i32));
        });
    }

    {
        let spin = spin.clone();
        let guard = guard.clone();
        ctx.store.watch(key, move |value| {
            let Some(value) = value.and_then(|value| value.as_int()) else { return };
            if (spin.value() as i32) == value {
                return;
            }
            guard.set(true);
            spin.set_value(f64::from(value));
            guard.set(false);
        });
    }

    suffix.append(&spin);
    card.append(&row);
}

/// 小数滑块（`Scale`）：速度这类"-1..1 连续值"用滑块比微调顺手。
///
/// 右边跟一个等宽的数字标签（`+0.15` 这种），否则拖动时看不出具体值。
pub fn double_slider_row(
    ctx: &Ctx,
    key: &'static KeyDef,
    card: &gtk::Box,
    min: f64,
    max: f64,
    step: f64,
) {
    let current = ctx.store.get_or_default(key).as_double().unwrap_or(0.0);
    let (row, suffix) = key_row(ctx, key);

    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, step);
    scale.set_value(current.clamp(min, max));
    scale.set_draw_value(false);
    scale.set_hexpand(true);
    scale.set_size_request(180, -1);
    scale.set_valign(gtk::Align::Center);

    let readout = gtk::Label::new(Some(&format_signed(current)));
    readout.add_css_class("dim-label");
    readout.set_width_chars(6);
    readout.set_xalign(1.0);

    let guard = Rc::new(Cell::new(false));

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let readout = readout.clone();
        let guard = guard.clone();
        scale.connect_value_changed(move |scale| {
            let value = scale.value();
            readout.set_text(&format_signed(value));
            if guard.get() {
                return;
            }
            write(&store, &toast, key, Value::Double(value));
        });
    }

    {
        let scale = scale.clone();
        let readout = readout.clone();
        let guard = guard.clone();
        ctx.store.watch(key, move |value| {
            let Some(value) = value.and_then(|value| value.as_double()) else { return };
            if (scale.value() - value).abs() < f64::EPSILON {
                return;
            }
            guard.set(true);
            scale.set_value(value);
            readout.set_text(&format_signed(value));
            guard.set(false);
        });
    }

    suffix.append(&scale);
    suffix.append(&readout);
    card.append(&row);
}

/// `0.15` → `+0.15`，`0` → `0`（滑块旁边读数字时符号很重要）
fn format_signed(value: f64) -> String {
    if value.abs() < 0.005 {
        "0".to_string()
    } else {
        format!("{value:+.2}")
    }
}

// ---- 确认对话框 ----------------------------------------------------------

/// 模态确认框。`on_confirm` 只在点"确认"时调用一次。
pub fn confirm(
    parent: Option<&gtk::Window>,
    title: &str,
    body: &str,
    action: &str,
    on_confirm: impl FnOnce() + 'static,
) {
    let window = gtk::Window::builder()
        .title(title)
        .modal(true)
        .resizable(false)
        .default_width(400)
        .build();
    window.add_css_class("recorder");
    if let Some(parent) = parent {
        window.set_transient_for(Some(parent));
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(20);
    content.set_margin_bottom(20);
    content.set_margin_start(20);
    content.set_margin_end(20);

    let body = gtk::Label::builder().label(body).xalign(0.0).wrap(true).build();
    body.add_css_class("row-title");

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("取消");
    cancel.add_css_class("flat");
    let confirm = gtk::Button::with_label(action);
    confirm.add_css_class("destructive-action");
    buttons.append(&cancel);
    buttons.append(&confirm);

    content.append(&body);
    content.append(&buttons);
    window.set_child(Some(&content));

    let on_confirm = Rc::new(RefCell::new(Some(on_confirm)));
    {
        let window = window.clone();
        cancel.connect_clicked(move |_| window.close());
    }
    {
        let window = window.clone();
        confirm.connect_clicked(move |_| {
            if let Some(callback) = on_confirm.borrow_mut().take() {
                callback();
            }
            window.close();
        });
    }

    window.present();
}
