//! 输入法**框架**：启用哪些、系统里还装了哪些、每个引擎的首选项委托。
//!
//! 和「引擎自己的首选项」的分工见 docs/22 §2.4：
//! 这里不出现候选数/模糊音/词库——那些由引擎的首选项程序负责（`setup`）。

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use mojia_settings_core::ime::{self as registry, NativeEngine, NATIVE_ENGINES};
use mojia_settings_core::panes;
use mojia_settings_core::{KeyDef, Value};

use crate::widget::{self, Ctx};

pub fn build(ctx: &Ctx) -> gtk::ScrolledWindow {
    let (scrolled, content) = widget::page();

    widget::pane_header(
        &content,
        "输入法",
        "启用哪些输入法、系统里还装了哪些。候选数、模糊音、词库这些属于\
         每个引擎自己的首选项（右边的「首选项…」），不在这里。",
    );

    // ---- 原生引擎 ----------------------------------------------------
    let native = panes::section("ime", "native").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, native.title_zh, native.description_zh);
    enabled_row(ctx, widget::key("ime.enabled"), &card);
    for engine in NATIVE_ENGINES {
        engine_row(ctx, engine, &card);
    }

    // ---- 其他已安装（IBus 组件）---------------------------------------
    let others = panes::section("ime", "others").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, others.title_zh, others.description_zh);
    let external = scan_external_engines();
    if external.is_empty() {
        card.append(&widget::info_row(
            "没有找到其他输入法",
            "IBus 组件目录（/usr/share/ibus/component 等）里没有可列出的引擎。",
        ));
    }
    for engine in external {
        card.append(&widget::info_row(&engine.title, &engine.detail));
    }

    // ---- 切换方式 ----------------------------------------------------
    let switching = panes::section("ime", "switch").expect("catalog 与 panes 必须一致");
    let card = widget::section(&content, switching.title_zh, switching.description_zh);
    card.append(&widget::info_row("中英切换", "Shift —— 在引擎自己的首选项里改"));
    card.append(&widget::info_row("引擎间切换", "等有第二个原生引擎时再加"));

    scrolled
}

/// 「启用输入法」：dconf 里是引擎清单，UI 上是一个开关（只有一个原生引擎）。
fn enabled_row(ctx: &Ctx, key: &'static KeyDef, card: &gtk::Box) {
    let (row, suffix) = widget::key_row(ctx, key);
    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);
    switch.set_active(enabled_from(&ctx.store.get_or_default(key)));

    let guard = Rc::new(Cell::new(false));

    {
        let store = ctx.store.clone();
        let toast = ctx.toast.clone();
        let guard = guard.clone();
        switch.connect_active_notify(move |switch| {
            if guard.get() {
                return;
            }
            let current = store.get_or_default(key);
            let list = list_from(&current);
            let next = registry::toggle(&list, "mojia", switch.is_active());
            match store.set(key, &Value::StrList(next)) {
                Ok(()) => toast("已保存；重启会话后生效"),
                Err(err) => toast(&format!("{}：{err}", key.title_zh)),
            }
        });
    }

    {
        let switch = switch.clone();
        let guard = guard.clone();
        ctx.store.watch(key, move |value| {
            let Some(value) = value else { return };
            let enabled = enabled_from(&value);
            if switch.is_active() == enabled {
                return;
            }
            guard.set(true);
            switch.set_active(enabled);
            guard.set(false);
        });
    }

    suffix.append(&switch);
    card.append(&row);
}

/// 一个原生引擎：名字/说明 + 当前状态 + 「首选项…」。
fn engine_row(ctx: &Ctx, engine: &'static NativeEngine, card: &gtk::Box) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    row.add_css_class("prefs-row");

    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::builder().label(engine.title_zh).xalign(0.0).build();
    title.add_css_class("row-title");
    let subtitle = gtk::Label::builder().label(engine.subtitle_zh).xalign(0.0).wrap(true).build();
    subtitle.add_css_class("row-subtitle");
    subtitle.add_css_class("dim-label");
    text.append(&title);
    text.append(&subtitle);
    row.append(&text);

    let status = gtk::Label::new(Some(status_text(ctx, "mojia")));
    status.add_css_class("pane-badge");
    status.set_valign(gtk::Align::Center);
    row.append(&status);

    let setup = gtk::Button::with_label("首选项…");
    setup.add_css_class("flat");
    setup.set_valign(gtk::Align::Center);
    match engine.setup {
        Some(program) => {
            let toast = ctx.toast.clone();
            setup.connect_clicked(move |_| {
                if let Err(err) = std::process::Command::new(program).spawn() {
                    toast(&format!("打不开 {program}：{err}"));
                }
            });
        }
        None => setup.set_sensitive(false),
    }
    row.append(&setup);

    // 启用清单变了，状态标签跟着变
    {
        let status = status.clone();
        ctx.store.watch(widget::key("ime.enabled"), move |value| {
            let Some(value) = value else { return };
            status.set_text(if enabled_from(&value) { "已启用" } else { "已停用" });
        });
    }

    card.append(&row);
}

fn status_text(ctx: &Ctx, id: &str) -> &'static str {
    let value = ctx.store.get_or_default(widget::key("ime.enabled"));
    let list = list_from(&value);
    if registry::is_enabled(&list, id) {
        "已启用"
    } else {
        "已停用"
    }
}

fn list_from(value: &Value) -> Vec<String> {
    value.as_str_list().map(<[String]>::to_vec).unwrap_or_default()
}

fn enabled_from(value: &Value) -> bool {
    registry::is_enabled(&list_from(value), "mojia")
}

// ---- 系统里装了哪些 IBus 输入法 -------------------------------------------

/// 一个外部（IBus）引擎，只用于展示。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ExternalEngine {
    name: String,
    title: String,
    detail: String,
}

fn scan_external_engines() -> Vec<ExternalEngine> {
    let mut out: Vec<ExternalEngine> = Vec::new();
    for dir in component_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("xml") {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else { continue };
            // 键盘布局（ibus-engine-simple，本机 974 条）不是输入法，别倒进列表
            if is_keyboard_layout_component(&content) {
                continue;
            }
            for engine in parse_engines(&content) {
                // 我们自己的组件也会出现在这里（装了 IBus 组件时）：跳过，原生引擎已经在上面
                if registry::engine(&engine.name).is_some() {
                    continue;
                }
                if out.iter().any(|existing| existing.name == engine.name) {
                    continue;
                }
                out.push(engine);
            }
        }
    }
    out.sort_by_key(|engine| engine.title.to_lowercase());
    out
}

fn component_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/usr/share/ibus/component"),
        PathBuf::from("/usr/local/share/ibus/component"),
    ];
    if let Ok(data_dirs) = std::env::var("XDG_DATA_DIRS") {
        for dir in data_dirs.split(':').filter(|dir| !dir.is_empty()) {
            dirs.push(PathBuf::from(dir).join("ibus/component"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/ibus/component"));
    }
    dirs
}

/// XKB 键盘布局组件（`ibus-engine-simple`）冒充成上千个"引擎"。
fn is_keyboard_layout_component(xml: &str) -> bool {
    let Some(exec) = tag(xml, "exec") else { return false };
    exec.split_whitespace()
        .next()
        .and_then(|path| path.rsplit('/').next())
        .map(|program| program == "ibus-engine-simple")
        .unwrap_or(false)
}

/// 解析 IBus component XML 里的 `<engine>`。
///
/// 故意不引 XML 库：只读四五个标签，而且 IBus 的格式十年没变。
/// 解析失败的条目直接跳过（不要猜）。
fn parse_engines(xml: &str) -> Vec<ExternalEngine> {
    let mut out = Vec::new();
    for chunk in xml.split("<engine>").skip(1) {
        let block = chunk.split("</engine>").next().unwrap_or(chunk);
        let Some(name) = tag(block, "name") else { continue };
        let longname = tag(block, "longname");
        let description = tag(block, "description");

        let title = longname.clone().unwrap_or_else(|| name.clone());
        let detail = match description {
            Some(description) => format!("{description}（IBus 引擎，需要 ibus-daemon）"),
            None => "IBus 引擎，需要 ibus-daemon".to_string(),
        };
        out.push(ExternalEngine { name, title, detail });
    }
    out
}

fn tag(block: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = block.find(&open)? + open.len();
    let end = block[start..].find(&close)? + start;
    let text = decode_entities(block[start..end].trim());
    (!text.is_empty()).then_some(text)
}

/// 只处理 IBus XML 里实际会出现的实体（`&#x9177;` 这种在 symbol 里很常见）。
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let after = &rest[index..];
        let Some(semi) = after.find(';') else {
            out.push_str(after);
            return out;
        };
        let entity = &after[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(ch) => out.push(ch),
            // 不认识的实体原样保留，至少不丢内容
            None => out.push_str(&after[..=semi]),
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBS: &str = r#"
<component>
  <name>org.freedesktop.IBus.Libpinyin</name>
  <engines>
    <engine>
      <name>libpinyin</name>
      <longname>Intelligent Pinyin</longname>
      <description>Intelligent Pinyin input method</description>
      <symbol>&#x62FC;</symbol>
      <setup>/usr/libexec/ibus-setup-libpinyin libpinyin</setup>
    </engine>
    <engine>
      <name>libbopomofo</name>
      <longname>Bopomofo</longname>
      <description>Bopomofo input method</description>
    </engine>
  </engines>
</component>
"#;

    #[test]
    fn parses_ibus_engines() {
        let engines = parse_engines(LIBS);
        assert_eq!(engines.len(), 2);
        assert_eq!(engines[0].name, "libpinyin");
        assert_eq!(engines[0].title, "Intelligent Pinyin");
        assert!(engines[0].detail.contains("ibus-daemon"));
        assert_eq!(engines[1].title, "Bopomofo");
    }

    #[test]
    fn decodes_entities() {
        assert_eq!(decode_entities("a &amp; b"), "a & b");
        assert_eq!(decode_entities("&#x62FC;"), "拼");
        assert_eq!(decode_entities("&#25340;"), "拼");
        assert_eq!(decode_entities("unknown &bogus; stays"), "unknown &bogus; stays");
        assert_eq!(decode_entities("no entities"), "no entities");
    }

    #[test]
    fn our_own_component_is_parsed_but_filtered_out_by_registry() {
        // 仓库里的 mojia.xml 是真实的 IBus 组件，只用来确认解析器吃得下
        let content = include_str!("../../../../data/ime/mojia.xml");
        let engines = parse_engines(content);
        assert_eq!(engines.len(), 1);
        assert_eq!(engines[0].name, "mojia");
        assert!(registry::engine(&engines[0].name).is_some(), "应被当作原生引擎过滤");
    }

    #[test]
    fn keyboard_layout_components_are_ignored() {
        let xkb = r#"<component>
  <exec>/usr/libexec/ibus-engine-simple</exec>
  <engines><engine><name>xkb:us::eng</name><longname>English (US)</longname></engine></engines>
</component>"#;
        assert!(is_keyboard_layout_component(xkb));
        assert!(!is_keyboard_layout_component(LIBS));
    }

    #[test]
    fn tag_requires_a_value() {
        assert_eq!(tag("<name></name>", "name"), None);
        assert_eq!(tag("<name> x </name>", "name").as_deref(), Some("x"));
    }
}
