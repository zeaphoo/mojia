//! 取值与校验。
//!
//! 设置项的值只有这几种（多了说明设计错了）：
//!
//! | 类型 | 例子 | 控件 |
//! |---|---|---|
//! | `Bool` | 深色模式、显示秒 | Switch |
//! | `Int { min, max, step }` | 光标大小 | SpinButton |
//! | `Double { min, max, step }` | 字号缩放 | SpinButton / Combo |
//! | `Enum(&[EnumChoice])` | 配色方案、时钟格式 | Combo |
//! | `Str` | 主题名 | Combo（从磁盘扫描）或 Entry |
//! | `Font` | 系统字体 | 字体选择器 |
//! | `StrList` | Dock 固定应用（S1） | 列表 |
//!
//! 校验**只在 core 里写一份**：UI 不重复判断，写盘/写 dconf 前必须过 [`ValueType::validate`]。

/// 一条枚举取值。`value` 是真正写进 dconf/文件的字符串，`label_*` 只用于显示。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnumChoice {
    pub value: &'static str,
    pub label_zh: &'static str,
    pub label_en: &'static str,
}

impl EnumChoice {
    pub const fn new(value: &'static str, label_zh: &'static str, label_en: &'static str) -> Self {
        Self { value, label_zh, label_en }
    }
}

/// 一个设置项的值（拥有所有权，方便跨线程/跨回调搬运）。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Double(f64),
    Str(String),
    StrList(Vec<String>),
}

impl Value {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i32> {
        match self {
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }

    /// 整数也接受（dconf 里 `uint32` 和小数混用的场景）。
    pub fn as_double(&self) -> Option<f64> {
        match self {
            Self::Double(v) => Some(*v),
            Self::Int(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_str_list(&self) -> Option<&[String]> {
        match self {
            Self::StrList(v) => Some(v),
            _ => None,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Double(_) => "double",
            Self::Str(_) => "string",
            Self::StrList(_) => "string[]",
        }
    }
}

/// 一个设置项的取值类型 + 约束。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ValueType {
    Bool,
    Int { min: i32, max: i32, step: i32 },
    Double { min: f64, max: f64, step: f64 },
    Enum(&'static [EnumChoice]),
    /// 自由文本（主题名之类，UI 通常仍给下拉）
    Str,
    /// Pango 字体描述（`Noto Sans 10`）
    Font,
    StrList,
}

impl ValueType {
    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::Bool => "开关",
            Self::Int { .. } => "整数",
            Self::Double { .. } => "小数",
            Self::Enum(_) => "单选",
            Self::Str => "文本",
            Self::Font => "字体",
            Self::StrList => "列表",
        }
    }

    /// 值的类型是否匹配（不看范围）。
    pub fn accepts(&self, value: &Value) -> bool {
        matches!(
            (self, value),
            (Self::Bool, Value::Bool(_))
                | (Self::Int { .. }, Value::Int(_))
                | (Self::Double { .. }, Value::Double(_))
                | (Self::Double { .. }, Value::Int(_))
                | (Self::Enum(_), Value::Str(_))
                | (Self::Str, Value::Str(_))
                | (Self::Font, Value::Str(_))
                | (Self::StrList, Value::StrList(_))
        )
    }

    /// 类型 + 范围 + 枚举成员校验。错误信息直接给用户看，所以写中文。
    pub fn validate(&self, value: &Value) -> Result<(), String> {
        if !self.accepts(value) {
            return Err(format!("类型不匹配：这里要{}，拿到 {}", self.label_zh(), value.type_name()));
        }
        match (self, value) {
            (Self::Int { min, max, .. }, Value::Int(v)) => {
                if v < min || v > max {
                    return Err(format!("超出范围：{min}–{max}，拿到 {v}"));
                }
            }
            // 注意：**不校验"是否是 step 的整数倍"**。系统里已有的值可能是 1.1 这种
            // 非步进值（用户在别的工具里设的），读出来再写回去必须仍然合法。
            (Self::Double { min, max, .. }, v) => {
                let d = v.as_double().unwrap_or(f64::NAN);
                if !(d >= *min && d <= *max) {
                    return Err(format!("超出范围：{min}–{max}，拿到 {d}"));
                }
            }
            (Self::Enum(choices), Value::Str(s)) => {
                if !choices.iter().any(|c| c.value == s) {
                    let allowed: Vec<&str> = choices.iter().map(|c| c.value).collect();
                    return Err(format!("不是合法取值：{s}（可选 {}）", allowed.join("/")));
                }
            }
            (Self::Font | Self::Str, Value::Str(s)) if s.trim().is_empty() => {
                return Err("不能为空".into());
            }
            _ => {}
        }
        Ok(())
    }

    /// 枚举的默认值（给"恢复默认"和目录测试用）。
    pub fn enum_values(&self) -> Option<Vec<&'static str>> {
        match self {
            Self::Enum(choices) => Some(choices.iter().map(|c| c.value).collect()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMES: &[EnumChoice] = &[
        EnumChoice::new("default", "跟随系统", "Default"),
        EnumChoice::new("prefer-dark", "深色", "Dark"),
    ];

    #[test]
    fn rejects_wrong_type() {
        let err = ValueType::Bool.validate(&Value::Int(1)).unwrap_err();
        assert!(err.contains("类型不匹配"), "{err}");
    }

    #[test]
    fn int_range_is_inclusive() {
        let ty = ValueType::Int { min: 16, max: 128, step: 8 };
        assert!(ty.validate(&Value::Int(16)).is_ok());
        assert!(ty.validate(&Value::Int(128)).is_ok());
        assert!(ty.validate(&Value::Int(15)).is_err());
        assert!(ty.validate(&Value::Int(129)).is_err());
    }

    #[test]
    fn double_accepts_int_and_non_step_values() {
        let ty = ValueType::Double { min: 0.5, max: 3.0, step: 0.25 };
        // 系统里已有的 1.1 必须能读出来再写回去
        assert!(ty.validate(&Value::Double(1.1)).is_ok());
        assert!(ty.validate(&Value::Int(2)).is_ok());
        assert!(ty.validate(&Value::Double(0.4)).is_err());
    }

    #[test]
    fn enum_membership() {
        let ty = ValueType::Enum(SCHEMES);
        assert!(ty.validate(&Value::Str("prefer-dark".into())).is_ok());
        let err = ty.validate(&Value::Str("dark".into())).unwrap_err();
        assert!(err.contains("可选"), "{err}");
        assert_eq!(ty.enum_values().unwrap(), vec!["default", "prefer-dark"]);
    }

    #[test]
    fn empty_string_is_invalid() {
        assert!(ValueType::Str.validate(&Value::Str("  ".into())).is_err());
        assert!(ValueType::Font.validate(&Value::Str("Noto Sans 11".into())).is_ok());
    }

    #[test]
    fn uint_like_double_reads_back() {
        assert_eq!(Value::Int(2).as_double(), Some(2.0));
        assert_eq!(Value::Double(1.5).as_double(), Some(1.5));
    }
}
