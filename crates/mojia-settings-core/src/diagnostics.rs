//! 诊断信息：一块能直接贴进 issue 的纯文本。
//!
//! "鼠标点不了"这种问题，第一件事是确认环境。所以「关于」页有一个按钮，
//! 复制出来就是 `key: value` 的纯文本——不需要用户会看 dconf、也不需要截屏。

/// 一段事实。字段顺序就是输出顺序。
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub app_version: String,
    pub session: String,
    pub desktop: String,
    pub kernel: String,
    pub gpu: String,
    pub gtk: String,
    pub renderer: String,
    pub compositor: String,
    /// `(schema, 是否可用)`
    pub schemas: Vec<(String, bool)>,
    /// 其它需要报告的（缺什么、降级到哪）
    pub notes: Vec<String>,
}

impl Facts {
    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("mojia-settings {}\n", self.app_version));

        let rows: [(&str, &str); 7] = [
            ("session", &self.session),
            ("desktop", &self.desktop),
            ("kernel", &self.kernel),
            ("gtk", &self.gtk),
            ("renderer", &self.renderer),
            ("compositor", &self.compositor),
            ("gpu", &self.gpu),
        ];
        // 中英文都有人贴，键名用英文（grep 友好），值原样
        for (label, value) in rows {
            out.push_str(&format!("{label}: {}\n", non_empty(value)));
        }

        if !self.schemas.is_empty() {
            out.push_str("schemas:\n");
            for (schema, ok) in &self.schemas {
                out.push_str(&format!("  {schema}: {}\n", if *ok { "ok" } else { "MISSING" }));
            }
        }

        for note in &self.notes {
            out.push_str(&format!("note: {note}\n"));
        }

        out
    }
}

fn non_empty(value: &str) -> &str {
    if value.trim().is_empty() {
        "（未知）"
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Facts {
        Facts {
            app_version: "0.1.0".into(),
            session: "wayland (mojia-0)".into(),
            desktop: "mojia:GNOME".into(),
            kernel: "6.8.0-51-generic".into(),
            gpu: "PCI 1002:1638（amdgpu）".into(),
            gtk: "4.14.2".into(),
            renderer: "GdkX11Display / ngl".into(),
            compositor: "未连接".into(),
            schemas: vec![("org.gnome.desktop.interface".into(), true)],
            notes: vec![],
        }
    }

    #[test]
    fn renders_all_fields() {
        let text = sample().render();
        assert!(text.starts_with("mojia-settings 0.1.0\n"), "{text}");
        for needle in ["session: wayland", "kernel: 6.8", "gtk: 4.14.2", "compositor: 未连接"] {
            assert!(text.contains(needle), "缺 {needle}:\n{text}");
        }
        assert!(text.contains("  org.gnome.desktop.interface: ok"), "{text}");
    }

    #[test]
    fn missing_schema_is_loud() {
        let mut facts = sample();
        facts.schemas = vec![("org.gnome.desktop.interface".into(), false)];
        assert!(facts.render().contains("MISSING"));
    }

    #[test]
    fn empty_value_is_replaced() {
        let mut facts = sample();
        facts.gpu.clear();
        assert!(facts.render().contains("gpu: （未知）"));
    }

    #[test]
    fn notes_are_appended() {
        let mut facts = sample();
        facts.notes.push("org.mojia.dock 未安装".into());
        assert!(facts.render().ends_with("note: org.mojia.dock 未安装\n"));
    }
}
