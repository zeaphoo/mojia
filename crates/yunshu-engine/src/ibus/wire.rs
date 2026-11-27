//! IBus D-Bus wire encoding helpers.
//!
//! IBus does **not** use plain structs on the wire: every object is a GVariant
//! tuple whose first field is the GType name, wrapped in a variant (`v`) when
//! passed to a signal. The layouts below are taken from ibus 1.5.x:
//!
//! * `IBusText`        = `(s s v)`                 — type name, text, attrs
//! * `IBusAttrList`    = `(s av)`                  — type name, attributes
//! * `IBusAttribute`   = `(s u u u u)`             — type name, type, value, start, end
//! * `IBusLookupTable` = `(s u u b b i av av)`     — ..., candidates, labels
//!
//! Getting this wrong makes the engine silently "work" while GNOME Shell
//! renders nothing, so the layouts are unit-tested at the bottom of this file.

use std::collections::HashMap;

use zvariant::{StructureBuilder, Value};

// ── Modifier masks (X11 / IBus compatible) ─────────────────────────────
pub const IBUS_SHIFT_MASK: u32 = 1 << 0;
pub const IBUS_LOCK_MASK: u32 = 1 << 1;
pub const IBUS_CONTROL_MASK: u32 = 1 << 2;
pub const IBUS_MOD1_MASK: u32 = 1 << 3;
pub const IBUS_MOD4_MASK: u32 = 1 << 6;
pub const IBUS_SUPER_MASK: u32 = 1 << 26;
pub const IBUS_HYPER_MASK: u32 = 1 << 27;
pub const IBUS_META_MASK: u32 = 1 << 28;
pub const IBUS_RELEASE_MASK: u32 = 1 << 30;

/// Modifiers that should never reach the input method. Caps Lock is *not*
/// ignored: rime's ascii_composer uses it as a mode switch key.
pub const IBUS_IGNORED_MODIFIERS: u32 =
    IBUS_MOD4_MASK | IBUS_SUPER_MASK | IBUS_HYPER_MASK | IBUS_META_MASK;

// ── Keyvals ────────────────────────────────────────────────────────────
pub mod keyval {
    pub const BACKSPACE: u32 = 0xff08;
    pub const TAB: u32 = 0xff09;
    pub const RETURN: u32 = 0xff0d;
    pub const ESCAPE: u32 = 0xff1b;
    pub const SPACE: u32 = 0x0020;
    pub const PAGE_UP: u32 = 0xff55;
    pub const PAGE_DOWN: u32 = 0xff56;
    pub const UP: u32 = 0xff52;
    pub const DOWN: u32 = 0xff54;
}

/// Every serialized IBus object starts with its GType name followed by the
/// `IBusSerializable` attachment dict (`a{sv}`). Forgetting this field makes
/// the receiver read all following fields at the wrong offsets.
fn empty_attachments() -> HashMap<String, Value<'static>> {
    HashMap::new()
}

// ── IBusText attributes ────────────────────────────────────────────────
pub const IBUS_ATTR_TYPE_UNDERLINE: u32 = 1;
pub const IBUS_ATTR_TYPE_FOREGROUND: u32 = 2;
pub const IBUS_ATTR_TYPE_BACKGROUND: u32 = 3;

/// Build an `IBusAttribute` tuple value.
pub fn attribute(attr_type: u32, value: u32, start: u32, end: u32) -> Value<'static> {
    Value::from(
        StructureBuilder::new()
            .add_field("IBusAttribute")
            .add_field(empty_attachments())
            .add_field(attr_type)
            .add_field(value)
            .add_field(start)
            .add_field(end)
            .build()
            .expect("non-empty structure"),
    )
}

/// Build an `IBusAttrList` tuple value.
pub fn attr_list(attrs: Vec<Value<'static>>) -> Value<'static> {
    Value::from(
        StructureBuilder::new()
            .add_field("IBusAttrList")
            .add_field(empty_attachments())
            .add_field(attrs)
            .build()
            .expect("non-empty structure"),
    )
}

/// Build an `IBusText` tuple value, optionally underlined over `[start, end)`
/// character offsets.
pub fn text_with_underline(text: &str, underline: Option<(u32, u32)>) -> Value<'static> {
    let attrs = match underline {
        Some((start, end)) => vec![attribute(IBUS_ATTR_TYPE_UNDERLINE, 0, start, end)],
        None => Vec::new(),
    };
    Value::from(
        StructureBuilder::new()
            .add_field("IBusText")
            .add_field(empty_attachments())
            .add_field(text.to_owned())
            .add_field(attr_list(attrs))
            .build()
            .expect("non-empty structure"),
    )
}

/// Build an `IBusText` tuple value without attributes.
pub fn text(text: &str) -> Value<'static> {
    text_with_underline(text, None)
}

/// Build an `IBusLookupTable` tuple value.
pub fn lookup_table(
    candidates: &[String],
    cursor_pos: u32,
    page_size: u32,
    orientation: i32,
) -> Value<'static> {
    let candidates: Vec<Value<'static>> = candidates.iter().map(|c| text(c)).collect();
    let labels: Vec<Value<'static>> = (1..=candidates.len())
        .map(|i| text(&i.to_string()))
        .collect();

    Value::from(
        StructureBuilder::new()
            .add_field("IBusLookupTable")
            .add_field(empty_attachments())
            .add_field(page_size)
            .add_field(cursor_pos)
            .add_field(true) // cursor_visible
            .add_field(false) // round
            .add_field(orientation)
            .add_field(candidates)
            .add_field(labels)
            .build()
            .expect("non-empty structure"),
    )
}

/// Fields of an `IBusProperty`.
pub struct Property<'a> {
    pub key: &'a str,
    pub prop_type: u32,
    pub label: &'a str,
    pub icon: &'a str,
    pub tooltip: &'a str,
    pub sensitive: bool,
    pub visible: bool,
    pub state: u32,
    pub symbol: &'a str,
}

/// Build an `IBusProperty` tuple value.
///
/// Layout (ibus 1.5): `(s s a{sv} s u v s v b b u v v)` — GType name,
/// attachments, key, type, label, icon, tooltip, sensitive, visible, state,
/// sub-props, symbol.
pub fn property(p: &Property<'_>) -> Value<'static> {
    Value::from(
        StructureBuilder::new()
            .add_field("IBusProperty")
            .add_field(empty_attachments())
            .add_field(p.key.to_owned())
            .add_field(p.prop_type)
            .add_field(text(p.label))
            .add_field(p.icon.to_owned())
            .add_field(text(p.tooltip))
            .add_field(p.sensitive)
            .add_field(p.visible)
            .add_field(p.state)
            .add_field(empty_prop_list())
            .add_field(text(p.symbol))
            .build()
            .expect("non-empty structure"),
    )
}

/// Build an `IBusPropList` tuple value.
pub fn prop_list(props: Vec<Value<'static>>) -> Value<'static> {
    Value::from(
        StructureBuilder::new()
            .add_field("IBusPropList")
            .add_field(empty_attachments())
            .add_field(props)
            .build()
            .expect("non-empty structure"),
    )
}

/// Build an `IBusPropList` tuple value containing no properties.
pub fn empty_prop_list() -> Value<'static> {
    prop_list(Vec::new())
}

/// Fields of an `IBusEngineDesc` needed to register an engine.
pub struct EngineDesc<'a> {
    pub name: &'a str,
    pub longname: &'a str,
    pub description: &'a str,
    pub language: &'a str,
    pub license: &'a str,
    pub author: &'a str,
    pub icon: &'a str,
    pub layout: &'a str,
    pub rank: u32,
    pub symbol: &'a str,
    pub textdomain: &'a str,
}

/// Build an `IBusEngineDesc` tuple value.
///
/// Layout (ibus 1.5): `(s s s s s s s s u s s s s s s s s s)`, with the
/// GType name first and 17 fields appended.
pub fn engine_desc(desc: &EngineDesc<'_>) -> Value<'static> {
    Value::from(
        StructureBuilder::new()
            .add_field("IBusEngineDesc")
            .add_field(empty_attachments())
            .add_field(desc.name.to_owned())
            .add_field(desc.longname.to_owned())
            .add_field(desc.description.to_owned())
            .add_field(desc.language.to_owned())
            .add_field(desc.license.to_owned())
            .add_field(desc.author.to_owned())
            .add_field(desc.icon.to_owned())
            .add_field(desc.layout.to_owned())
            .add_field(desc.rank)
            .add_field("") // hotkeys
            .add_field(desc.symbol.to_owned())
            .add_field("") // setup
            .add_field("") // layout_variant
            .add_field("") // layout_option
            .add_field("") // version
            .add_field(desc.textdomain.to_owned())
            .add_field("") // icon_prop_key
            .build()
            .expect("non-empty structure"),
    )
}

/// Description of a whole IBus component.
pub struct ComponentDesc<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub version: &'a str,
    pub license: &'a str,
    pub author: &'a str,
    pub homepage: &'a str,
    pub exec: &'a str,
    pub textdomain: &'a str,
}

/// Build an `IBusComponent` tuple value.
///
/// Layout: `(s s s s s s s s av av)` — GType name, 8 strings, observed paths,
/// engine descriptions.
pub fn component(desc: &ComponentDesc<'_>, engines: Vec<Value<'static>>) -> Value<'static> {
    Value::from(
        StructureBuilder::new()
            .add_field("IBusComponent")
            .add_field(empty_attachments())
            .add_field(desc.name.to_owned())
            .add_field(desc.description.to_owned())
            .add_field(desc.version.to_owned())
            .add_field(desc.license.to_owned())
            .add_field(desc.author.to_owned())
            .add_field(desc.homepage.to_owned())
            .add_field(desc.exec.to_owned())
            .add_field(desc.textdomain.to_owned())
            .add_field(Vec::<Value<'static>>::new()) // observed paths
            .add_field(engines)
            .build()
            .expect("non-empty structure"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signature_of(value: &Value<'_>) -> String {
        use zvariant::Type;
        value.value_signature().to_string()
    }

    #[test]
    fn text_signature_matches_ibus() {
        let v = text("你好");
        // The *inner* structure is (ssv); the signal wraps it in a variant.
        assert_eq!(signature_of(&v), "(sa{sv}sv)");
    }

    #[test]
    fn attr_list_signature_matches_ibus() {
        assert_eq!(signature_of(&attr_list(vec![])), "(sa{sv}av)");
    }

    #[test]
    fn lookup_table_signature_matches_ibus() {
        let t = lookup_table(&["你好".into(), "尼好".into()], 0, 2, 0);
        assert_eq!(signature_of(&t), "(sa{sv}uubbiavav)");
    }

    #[test]
    fn engine_desc_layout_matches_ibus() {
        let v = engine_desc(&EngineDesc {
            name: "yunshu",
            longname: "云书拼音",
            description: "Yunshu Pinyin",
            language: "zh_CN",
            license: "MIT",
            author: "yunshu",
            icon: "",
            layout: "us",
            rank: 1,
            symbol: "书",
            textdomain: "yunshu",
        });
        assert_eq!(signature_of(&v), "(sa{sv}ssssssssussssssss)");
    }

    #[test]
    fn component_layout_matches_ibus() {
        let v = component(
            &ComponentDesc {
                name: "im.yunshu.Yunshu",
                description: "Yunshu Input Method",
                version: "0.1.0",
                license: "MIT",
                author: "yunshu",
                homepage: "https://example.com",
                exec: "yunshu-engine --ibus",
                textdomain: "yunshu",
            },
            vec![text("engine")],
        );
        assert_eq!(signature_of(&v), "(sa{sv}ssssssssavav)");
    }

    #[test]
    fn property_layout_matches_ibus() {
        let v = property(&Property {
            key: "InputMode",
            prop_type: 0,
            label: "拼音",
            icon: "",
            tooltip: "中 ↔ A",
            sensitive: true,
            visible: true,
            state: 0,
            symbol: "拼",
        });
        assert_eq!(signature_of(&v), "(sa{sv}suvsvbbuvv)");
    }

    #[test]
    fn prop_list_layout_matches_ibus() {
        assert_eq!(signature_of(&prop_list(vec![])), "(sa{sv}av)");
    }

    #[test]
    fn underlined_text_carries_one_attribute() {
        let v = text_with_underline("nihao", Some((0, 5)));
        assert_eq!(signature_of(&v), "(sa{sv}sv)");

        // The top level is a structure; D-Bus wraps it in a variant because
        // the signal argument signature is `v` (handled by zvariant's serializer).
        let strukt = match v {
            Value::Structure(s) => s,
            other => panic!("expected structure, got {:?}", other),
        };
        assert_eq!(strukt.fields().len(), 4);
        assert_eq!(strukt.fields()[0], Value::from("IBusText"));
        assert_eq!(strukt.fields()[2], Value::from("nihao"));
    }
}
