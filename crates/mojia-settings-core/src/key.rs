//! 键定义：一个可配置项的全部元数据。
//!
//! 每个键都要回答四个问题，缺一个就说明还没设计好：
//!
//! 1. **存哪** —— `backend` + `schema`/`key`（层 1 dconf）或未来的文件路径（层 2）
//! 2. **谁应用** —— `applied_by`（合成器 / Shell / 桌面里的 GTK 应用）。
//!    空的 `applied_by` = 摆设开关，目录测试会直接失败。
//! 3. **什么时候生效** —— `scope`（立即 / 下次登录）
//! 4. **怎么显示/被搜到** —— 中英标题、副标题、关键词

use crate::value::{Value, ValueType};

/// 值的存放位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// 层 1：dconf / gsettings。跨进程读，变更由 dconf 广播。
    Gsettings,
    /// 层 2：应用私有 TOML（S1 起使用，见 docs/22 §4.3）
    Toml,
    /// 层 2：应用私有 YAML（输入法）
    Yaml,
}

/// 改完之后什么时候生效。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyScope {
    /// 写下去就生效（读方订阅了变更）
    Immediate,
    /// 下次登录/重启应用才生效（UI 上要明确标出来）
    NextSession,
}

/// 谁来把这个值真正应用到系统上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppliedBy {
    /// 合成器（经 Shell 翻译成 ctl-socket 请求，comp 自己不读 dconf）
    Comp,
    /// mojia-shell 自己（面板、Dock、时钟、通知）
    Shell,
    /// 桌面里的 GTK 应用（经 `org.freedesktop.portal.Settings`，见 shell/portal.rs）
    GtkApps,
    /// 会话启动器（`mojia-session`）：只在下次启动会话时按清单拉起
    Session,
}

/// 默认值。用 `&'static str` 而不是 `Value` 是因为这个类型要出现在 `static` 表里。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DefaultValue {
    Bool(bool),
    Int(i32),
    Double(f64),
    Str(&'static str),
    StrList(&'static [&'static str]),
}

impl DefaultValue {
    pub fn to_value(self) -> Value {
        match self {
            Self::Bool(v) => Value::Bool(v),
            Self::Int(v) => Value::Int(v),
            Self::Double(v) => Value::Double(v),
            Self::Str(v) => Value::Str(v.to_string()),
            Self::StrList(v) => Value::StrList(v.iter().map(|s| s.to_string()).collect()),
        }
    }
}

/// 一个键的完整定义。
#[derive(Debug, Clone, Copy)]
pub struct KeyDef {
    /// 稳定 ID，`<pane>.<name>`，用于深链接与搜索跳转
    pub id: &'static str,
    pub pane: &'static str,
    pub section: &'static str,
    pub backend: Backend,
    pub schema: &'static str,
    pub key: &'static str,
    /// 系统 schema 缺这个键时的回退（例如 `accent-color` 在 GNOME 46 上不存在）
    pub fallback: Option<(&'static str, &'static str)>,
    pub value: ValueType,
    pub default: DefaultValue,
    pub scope: ApplyScope,
    /// 非空！空数组 = 这个开关改了也没人用（目录测试会拦下来）
    pub applied_by: &'static [AppliedBy],
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub subtitle_zh: &'static str,
    pub subtitle_en: &'static str,
    pub keywords: &'static [&'static str],
}

impl KeyDef {
    pub fn default_value(&self) -> Value {
        self.default.to_value()
    }

    pub fn apply_label_zh(&self) -> &'static str {
        match self.scope {
            ApplyScope::Immediate => "立即生效",
            ApplyScope::NextSession => "下次登录生效",
        }
    }

    /// `gsettings set <schema> <key> <value>` —— 右键菜单里的"复制命令"用。
    pub fn gsettings_command(&self, value: &Value) -> String {
        let literal = match value {
            Value::Bool(v) => v.to_string(),
            Value::Int(v) => v.to_string(),
            Value::Double(v) => v.to_string(),
            Value::Str(v) => format!("'{}'", v.replace('\'', "\\'")),
            Value::StrList(v) => {
                let items: Vec<String> =
                    v.iter().map(|s| format!("'{}'", s.replace('\'', "\\'"))).collect();
                format!("[{}]", items.join(", "))
            }
        };
        format!("gsettings set {} {} {}", self.schema, self.key, literal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::ValueType;

    static DEF: KeyDef = KeyDef {
        id: "demo.key",
        pane: "appearance",
        section: "theme",
        backend: Backend::Gsettings,
        schema: "org.gnome.desktop.interface",
        key: "color-scheme",
        fallback: None,
        value: ValueType::Bool,
        default: DefaultValue::Bool(true),
        scope: ApplyScope::Immediate,
        applied_by: &[AppliedBy::GtkApps],
        title_zh: "演示",
        title_en: "Demo",
        subtitle_zh: "",
        subtitle_en: "",
        keywords: &[],
    };

    #[test]
    fn gsettings_command_quotes_strings() {
        let cmd = DEF.gsettings_command(&Value::Str("it's".into()));
        assert_eq!(cmd, "gsettings set org.gnome.desktop.interface color-scheme 'it\\'s'");
    }

    #[test]
    fn gsettings_command_formats_lists() {
        let cmd = DEF.gsettings_command(&Value::StrList(vec!["a".into(), "b".into()]));
        assert!(cmd.ends_with("['a', 'b']"), "{cmd}");
    }

    #[test]
    fn default_value_matches_declared_type() {
        assert_eq!(DEF.default_value(), Value::Bool(true));
        assert!(DEF.value.validate(&DEF.default_value()).is_ok());
    }
}
