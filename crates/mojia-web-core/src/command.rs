//! 键位与命令表。
//!
//! 一个命令表同时喂：键盘快捷键、命令面板（F2）、工具栏按钮、鼠标手势（W6）。
//! 所以「哪个键做什么」必须是数据，不能散落在 UI 的 `match` 里 —— 也不能只能在有窗口时才能测。
//!
//! 写法两种都认：`<Ctrl>Shift+t`（GNOME 风格）与 `Ctrl+Shift+T`（大众风格）。

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub sup: bool,
    /// 归一化后的键名：单字符小写（`t`）或小写键名（`f2` / `pageup` / `left` / `plus`）
    pub key: String,
}

impl KeyChord {
    pub fn new(key: &str) -> Self {
        Self {
            ctrl: false,
            shift: false,
            alt: false,
            sup: false,
            key: normalize_key(key),
        }
    }

    pub fn ctrl(key: &str) -> Self {
        Self {
            ctrl: true,
            ..Self::new(key)
        }
    }

    pub fn ctrl_shift(key: &str) -> Self {
        Self {
            ctrl: true,
            shift: true,
            ..Self::new(key)
        }
    }

    pub fn alt(key: &str) -> Self {
        Self {
            alt: true,
            ..Self::new(key)
        }
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        if self.ctrl {
            out.push_str("<Control>");
        }
        if self.alt {
            out.push_str("<Alt>");
        }
        if self.shift {
            out.push_str("<Shift>");
        }
        if self.sup {
            out.push_str("<Super>");
        }
        out.push_str(&gdk_key_name(&self.key));
        f.write_str(&out)
    }
}

/// GTK/GDK 的 keyval 名字（`Left`、`Page_Up`、`F2`…），加速器字符串必须用这一套，
/// 否则 `set_accels_for_action` 只会丢一行 `Gtk-CRITICAL` 然后静默不生效。
fn gdk_key_name(key: &str) -> String {
    let name = match key {
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        "escape" => "Escape",
        "tab" => "Tab",
        "enter" => "Return",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "space" => "space",
        "backspace" => "BackSpace",
        "plus" => "plus",
        "minus" => "minus",
        other => {
            if let Some(num) = other.strip_prefix('f') {
                if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
                    return format!("F{num}");
                }
            }
            return other.to_string();
        }
    };
    name.to_string()
}

/// 解析 `<Ctrl>Shift+t` / `Ctrl+Shift+T` / `F2` / `Ctrl++`
pub fn parse(spec: &str) -> Result<KeyChord, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("空键位".into());
    }

    let mut ctrl = false;
    let mut shift = false;
    let mut alt = false;
    let mut sup = false;
    let mut rest = spec;

    // ① GNOME 风格：连续吃掉开头的 `<Mod>`
    while let Some(stripped) = rest.strip_prefix('<') {
        let end = stripped
            .find('>')
            .ok_or_else(|| format!("修饰键没有闭合：{spec}"))?;
        match stripped[..end].to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "primary" => ctrl = true,
            "shift" => shift = true,
            "alt" | "mod1" => alt = true,
            "super" | "meta" | "win" => sup = true,
            other => return Err(format!("未知修饰键 <{other}>（{spec}）")),
        }
        rest = &stripped[end + 1..];
    }

    // ② 大众风格：`Ctrl+Shift+` 前缀（head 不认识就说明已经到键本身了）
    while let Some((head, tail)) = rest.split_once('+') {
        match head.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "primary" => ctrl = true,
            "shift" => shift = true,
            "alt" | "mod1" => alt = true,
            "super" | "meta" | "win" => sup = true,
            _ => break,
        }
        rest = tail;
    }

    // ③ `+` 自己作键（`<Ctrl>+` / `Ctrl++`）
    let key = if rest == "+" {
        "plus".to_string()
    } else {
        normalize_key(rest)
    };
    if key.is_empty() {
        return Err(format!("没有键：{spec}"));
    }

    Ok(KeyChord {
        ctrl,
        shift,
        alt,
        sup,
        key,
    })
}

/// 从 GDK 的 keyval 名字构造组合键（UI 层只负责把事件里的布尔量搬过来）。
///
/// 为什么不用 GTK 的 `set_accels_for_action`：`<Control>Tab` 这类会被焦点遍历吃掉，
/// `Ctrl+Shift+E` 在某些键位映射下也匹配不上。自己映射一遍，行为才和浏览器一致。
pub fn chord(ctrl: bool, shift: bool, alt: bool, sup: bool, keyval_name: &str) -> KeyChord {
    KeyChord {
        ctrl,
        shift,
        alt,
        sup,
        key: normalize_key(keyval_name),
    }
}

fn normalize_key(key: &str) -> String {
    let lowered = key.trim().to_ascii_lowercase();
    match lowered.as_str() {
        "esc" => "escape".into(),
        "del" => "delete".into(),
        "return" => "enter".into(),
        "ins" => "insert".into(),
        "pgup" | "page_up" | "prior" => "pageup".into(),
        "pgdn" | "pagedown" | "page_down" | "next" => "pagedown".into(),
        "iso_left_tab" => "tab".into(),
        "arrowleft" => "left".into(),
        "arrowright" => "right".into(),
        "arrowup" => "up".into(),
        "arrowdown" => "down".into(),
        // `Ctrl+=` 是 Chrome/GTK 的"放大"惯例（`+` 需要 Shift，键名会变成 equal）
        "=" | "equal" | "+" | "plus" | "kp_add" => "plus".into(),
        "-" | "minus" | "kp_subtract" => "minus".into(),
        _ => lowered,
    }
}

/// 一条命令：id 稳定（配置/日志/手势都用它），title 给面板显示，key 是默认键位
#[derive(Clone, Copy, Debug)]
pub struct Command {
    pub id: &'static str,
    pub title: &'static str,
    pub key: Option<&'static str>,
}

/// 默认命令表。`key` 为 `None` 的只能从命令面板/菜单/手势触发。
pub static COMMANDS: &[Command] = &[
    Command { id: "tab.new", title: "新建标签", key: Some("<Ctrl>t") },
    Command { id: "tab.close", title: "关闭标签", key: Some("<Ctrl>w") },
    Command { id: "tab.next", title: "下一个标签", key: Some("<Ctrl>Tab") },
    Command { id: "tab.prev", title: "上一个标签", key: Some("<Ctrl><Shift>Tab") },
    Command { id: "win.new", title: "新建窗口", key: Some("<Ctrl>n") },
    Command { id: "win.new_private", title: "新建隐私窗口", key: Some("<Ctrl><Shift>n") },
    Command { id: "find.show", title: "页内查找", key: Some("<Ctrl>f") },
    Command { id: "find.next", title: "查找下一个", key: Some("F3") },
    Command { id: "find.prev", title: "查找上一个", key: Some("<Shift>F3") },
    Command { id: "focus.url", title: "聚焦地址栏", key: Some("<Ctrl>l") },
    Command { id: "nav.back", title: "后退", key: Some("<Alt>Left") },
    Command { id: "nav.forward", title: "前进", key: Some("<Alt>Right") },
    Command { id: "nav.reload", title: "重新加载", key: Some("<Ctrl>r") },
    Command { id: "nav.hard_reload", title: "强制重新加载", key: Some("<Ctrl><Shift>r") },
    Command { id: "nav.stop", title: "停止加载", key: Some("Escape") },
    Command { id: "page.print", title: "打印…", key: Some("<Ctrl>p") },
    Command { id: "zoom.in", title: "放大", key: Some("<Ctrl>plus") },
    Command { id: "zoom.out", title: "缩小", key: Some("<Ctrl>minus") },
    Command { id: "zoom.reset", title: "恢复缩放", key: Some("<Ctrl>0") },
    Command { id: "fullscreen.toggle", title: "全屏", key: Some("F11") },
    Command { id: "devtools.toggle", title: "开发者工具", key: Some("F12") },
    Command { id: "group.new", title: "把当前标签成组", key: Some("<Ctrl><Shift>g") },
    Command { id: "group.collapse", title: "折叠/展开标签组", key: None },
    Command { id: "group.close", title: "关闭标签组", key: None },
    Command { id: "bookmark.toggle", title: "收藏当前页", key: Some("<Ctrl>d") },
    Command { id: "split.toggle", title: "左右分屏 / 退出分屏", key: Some("<Ctrl><Shift>s") },
    Command { id: "split.focus_left", title: "焦点移到左栏", key: Some("<Ctrl><Shift>Left") },
    Command { id: "split.focus_right", title: "焦点移到右栏", key: Some("<Ctrl><Shift>Right") },
    Command { id: "sidebar.toggle", title: "显示/隐藏侧栏", key: Some("F9") },
    Command { id: "bookmarks.export", title: "导出书签（HTML）", key: None },
    Command { id: "bookmarks.import", title: "导入书签（HTML）", key: None },
    Command { id: "history.clear", title: "清空浏览历史", key: None },
    Command { id: "panel.bookmarks", title: "书签面板", key: Some("<Ctrl><Shift>o") },
    Command { id: "panel.history", title: "历史面板", key: Some("<Ctrl>h") },
    Command { id: "panel.downloads", title: "下载面板", key: Some("<Ctrl><Shift>j") },
    Command { id: "panel.notes", title: "笔记面板", key: Some("<Ctrl><Shift>k") },
    Command { id: "tab.search", title: "搜索标签页", key: Some("<Ctrl><Shift>e") },
    Command { id: "tab.discard", title: "休眠当前标签（省内存）", key: None },
    Command { id: "palette.show", title: "命令面板", key: Some("F2") },
    Command { id: "quit", title: "退出", key: Some("<Ctrl>q") },
];

pub fn by_id(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

/// 按快捷键查命令（键位表很小，线性扫 + 每次解析足够快，也省掉一张缓存的失效逻辑）
pub fn by_chord(chord: &KeyChord) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| match c.key {
        Some(spec) => parse(spec).map(|c| &c == chord).unwrap_or(false),
        None => false,
    })
}

/// 命令面板搜索：按 id/title 做大小写无关的子串匹配（W2 会换成 fuzzy 打分）
pub fn search(query: &str) -> Vec<&'static Command> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return COMMANDS.iter().collect();
    }
    COMMANDS
        .iter()
        .filter(|c| {
            c.id.to_ascii_lowercase().contains(&q) || c.title.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gnome_style() {
        let chord = parse("<Ctrl>Shift+t").unwrap();
        assert!(chord.ctrl && chord.shift && !chord.alt);
        assert_eq!(chord.key, "t");
    }

    #[test]
    fn parses_plus_style() {
        assert_eq!(parse("Ctrl+Shift+T").unwrap(), parse("<Ctrl><Shift>t").unwrap());
        assert_eq!(parse("Alt+Left").unwrap(), parse("<Alt>left").unwrap());
    }

    #[test]
    fn parses_named_keys() {
        assert_eq!(parse("F2").unwrap().key, "f2");
        assert_eq!(parse("PageUp").unwrap().key, "pageup");
        assert_eq!(parse("Esc").unwrap().key, "escape");
    }

    #[test]
    fn plus_key_itself() {
        assert_eq!(parse("<Ctrl>+").unwrap().key, "plus");
        assert_eq!(parse("<Ctrl>plus").unwrap().key, "plus");
        // GDK 的 `=` 键位（Ctrl+= 是普遍的"放大"）
        assert_eq!(chord(true, false, false, false, "equal").key, "plus");
        assert_eq!(chord(true, false, false, false, "kp_add").key, "plus");
        assert_eq!(chord(true, false, false, false, "minus").key, "minus");
    }

    #[test]
    fn rejects_junk() {
        assert!(parse("").is_err());
        assert!(parse("<Ctrl").is_err());
        assert!(parse("<Hyper>t").is_err());
    }

    #[test]
    fn display_roundtrip() {
        let chord = parse("Ctrl+Shift+t").unwrap();
        assert_eq!(parse(&chord.to_string()).unwrap(), chord);
    }

    #[test]
    fn every_default_binding_parses_and_is_unique() {
        let mut seen = Vec::new();
        for cmd in COMMANDS {
            let Some(spec) = cmd.key else { continue };
            let chord =
                parse(spec).unwrap_or_else(|e| panic!("命令 {} 的键位 {spec:?} 解析失败：{e}", cmd.id));
            assert!(
                !seen.contains(&chord),
                "键位撞车：{} 与 {:?}",
                cmd.id,
                chord
            );
            seen.push(chord);
        }
    }

    #[test]
    fn display_is_reparseable_for_every_default_binding() {
        for cmd in COMMANDS {
            let Some(spec) = cmd.key else { continue };
            let chord = parse(spec).unwrap();
            let shown = chord.to_string();
            assert_eq!(
                parse(&shown).unwrap(),
                chord,
                "命令 {} 的键位 {spec:?} 显示成 {shown:?} 后解析不回来",
                cmd.id
            );
        }
    }

    #[test]
    fn named_keys_use_gdk_spelling() {
        assert_eq!(parse("Alt+Left").unwrap().to_string(), "<Alt>Left");
        assert_eq!(parse("Ctrl+PageUp").unwrap().to_string(), "<Control>Page_Up");
        assert_eq!(parse("F12").unwrap().to_string(), "F12");
        assert_eq!(parse("Escape").unwrap().to_string(), "Escape");
    }

    #[test]
    fn chord_from_gdk_names() {
        assert_eq!(chord(true, false, false, false, "t"), parse("<Ctrl>t").unwrap());
        // GDK 在按住 Shift 时给的是大写键名
        assert_eq!(
            chord(true, true, false, false, "E"),
            parse("<Ctrl><Shift>e").unwrap()
        );
        assert_eq!(chord(true, false, false, false, "Tab"), parse("<Ctrl>Tab").unwrap());
        assert_eq!(
            chord(false, false, true, false, "Page_Up"),
            parse("<Alt>PageUp").unwrap()
        );
        assert_eq!(chord(false, false, false, false, "Escape").key, "escape");
    }

    #[test]
    fn ctrl_tab_and_tab_search_resolve() {
        assert_eq!(
            by_chord(&chord(true, false, false, false, "Tab")).unwrap().id,
            "tab.next"
        );
        assert_eq!(
            by_chord(&chord(true, true, false, false, "E")).unwrap().id,
            "tab.search"
        );
    }

    #[test]
    fn lookup_by_chord_and_id() {
        assert_eq!(by_chord(&parse("<Ctrl>t").unwrap()).unwrap().id, "tab.new");
        assert_eq!(by_id("nav.back").unwrap().title, "后退");
        assert!(by_id("nope").is_none());
    }

    #[test]
    fn palette_search() {
        let hits = search("zoom");
        assert_eq!(hits.len(), 3);
        assert!(search("放大")[0].id.starts_with("zoom"));
        assert_eq!(search("").len(), COMMANDS.len());
    }
}
