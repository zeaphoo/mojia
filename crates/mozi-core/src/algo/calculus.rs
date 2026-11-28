//! Calculus: spelling algebra calculator.
//!
//! Parses formula strings like "xform/^zh/z/" or "xlit/zyx/abc/"
//! into Calculation objects that transform Spellings.
//!
//! Mirrors librime's rime::Calculus.

use std::collections::HashMap;

use crate::algo::spelling::{Spelling, SpellingProperties, SpellingType};

const ABNORMAL_PENALTY: f64 = -0.6931471805599453; // log(0.5)
const CORRECTION_PENALTY: f64 = -4.605170185988091; // log(0.01)

/// Trait for a single spelling calculation rule.
pub trait Calculation: std::fmt::Debug + Send + Sync {
    /// Apply this calculation to a spelling, potentially modifying it.
    /// Returns true if the spelling was changed.
    fn apply(&self, spelling: &mut Spelling) -> bool;
    /// Whether this rule can produce new spellings (add to the script).
    fn addition(&self) -> bool {
        true
    }
    /// Whether this rule can remove the original spelling.
    fn deletion(&self) -> bool {
        true
    }
}

/// Translate librime-specific regex escapes to Rust regex compatible form.
/// - \l → [a-z] (lowercase letter)
/// - \L → [A-Z] (uppercase letter)
fn translate_pattern(pattern: &str) -> String {
    // Simple replacement: \l → [a-z], \L → [A-Z]
    // We need to be careful not to replace escaped backslashes
    let mut result = String::with_capacity(pattern.len());
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek() {
                match next {
                    'l' => {
                        chars.next();
                        result.push_str("[a-z]");
                    }
                    'L' => {
                        chars.next();
                        result.push_str("[A-Z]");
                    }
                    _ => {
                        result.push(ch);
                    }
                }
            } else {
                result.push(ch);
            }
        } else {
            result.push(ch);
        }
    }
    result
}
/// Convert librime replacement syntax (`$1v`, `$1zh`) to Rust regex syntax
/// (`${1}v`, `${1}zh`). Without this, Rust treats `$1v` as a group named `1v`.
fn translate_replacement(replacement: &str) -> String {
    let mut result = String::with_capacity(replacement.len());
    let mut chars = replacement.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '$' {
            let mut digits = String::new();
            while let Some(&next) = chars.peek() {
                if next.is_ascii_digit() {
                    digits.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            if digits.is_empty() {
                result.push('$');
            } else {
                result.push_str("${");
                result.push_str(&digits);
                result.push('}');
            }
        } else {
            result.push(ch);
        }
    }
    result
}

#[derive(Debug)]
pub struct Calculus {
    factories: HashMap<String, fn(&[String]) -> Box<dyn Calculation>>,
}

impl Calculus {
    pub fn new() -> Self {
        let mut calc = Calculus {
            factories: HashMap::new(),
        };
        calc.register("xlit", |args| Box::new(Transliteration::new(args)));
        calc.register("xform", |args| Box::new(Transformation::new(args)));
        calc.register("erase", |args| Box::new(Erasion::new(args)));
        calc.register("derive", |args| {
            if args.len() >= 4 && args[3] == "correction" {
                Box::new(Correction::new(args))
            } else {
                Box::new(Derivation::new(args))
            }
        });
        calc.register("fuzz", |args| Box::new(Fuzzing::new(args)));
        calc.register("abbrev", |args| Box::new(Abbreviation::new(args)));
        calc
    }

    pub fn register(&mut self, token: &str, factory: fn(&[String]) -> Box<dyn Calculation>) {
        self.factories.insert(token.to_string(), factory);
    }

    /// Parse a definition string like "xform/^zh/z/" into a Calculation.
    /// Returns None if parsing fails.
    pub fn parse(&self, definition: &str) -> Option<Box<dyn Calculation>> {
        // Find the token by scanning for the first non-alpha delimiter
        let token_end = definition.find(|c: char| !c.is_ascii_alphabetic())?;
        let token = &definition[..token_end];

        let factory = self.factories.get(token)?;

        // Split remaining string by the delimiter character
        let delimiter = definition[token_end..].chars().next()?;
        let rest = &definition[token_end + 1..];
        let args: Vec<String> = rest.split(delimiter).map(|s| s.to_string()).collect();

        Some(factory(&args))
    }
}

impl Default for Calculus {
    fn default() -> Self {
        Self::new()
    }
}

// ── Transliteration: xlit/zyx/abc/ ──────────────────────────────────

/// Character-by-character mapping (xlit).
/// Maps each character in the source set to the corresponding character
/// in the target set at the same position.
#[derive(Debug)]
pub struct Transliteration {
    char_map: HashMap<char, char>,
    invalid: bool,
}

impl Transliteration {
    pub fn new(args: &[String]) -> Self {
        if args.len() >= 2 && !args[0].is_empty() && args[0].len() == args[1].len() {
            let mut char_map = HashMap::new();
            for (src, dst) in args[0].chars().zip(args[1].chars()) {
                char_map.insert(src, dst);
            }
            Transliteration {
                char_map,
                invalid: false,
            }
        } else {
            Transliteration {
                char_map: HashMap::new(),
                invalid: true,
            }
        }
    }
}

impl Calculation for Transliteration {
    fn apply(&self, spelling: &mut Spelling) -> bool {
        if self.invalid {
            return false;
        }
        let mut changed = false;
        let mut new_str = String::with_capacity(spelling.str.len());
        for ch in spelling.str.chars() {
            if let Some(&mapped) = self.char_map.get(&ch) {
                new_str.push(mapped);
                changed = true;
            } else {
                new_str.push(ch);
            }
        }
        if changed {
            spelling.str = new_str;
        }
        changed
    }
}

// ── Transformation: xform/pattern/replacement/ ──────────────────────

/// Regex-based string replacement (xform).
/// Replaces occurrences of a regex pattern with a replacement string.
#[derive(Debug)]
pub struct Transformation {
    pattern: Option<regex::Regex>,
    replacement: String,
}

impl Transformation {
    pub fn new(args: &[String]) -> Self {
        if args.len() >= 2 {
            let pattern = regex::Regex::new(&translate_pattern(&args[0])).ok();
            Transformation {
                pattern,
                replacement: if args.len() >= 2 {
                    translate_replacement(&args[1])
                } else {
                    String::new()
                },
            }
        } else {
            Transformation {
                pattern: None,
                replacement: String::new(),
            }
        }
    }
}

impl Calculation for Transformation {
    fn apply(&self, spelling: &mut Spelling) -> bool {
        match &self.pattern {
            Some(re) => {
                let new_str = re.replace_all(&spelling.str, &self.replacement).to_string();
                if new_str != spelling.str {
                    spelling.str = new_str;
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }
}

// ── Erasion: erase/pattern/ ─────────────────────────────────────────

/// Erasion: if the spelling matches the pattern, clear it.
#[derive(Debug)]
pub struct Erasion {
    pattern: Option<regex::Regex>,
}

impl Erasion {
    pub fn new(args: &[String]) -> Self {
        if args.len() >= 1 {
            Erasion {
                pattern: regex::Regex::new(&translate_pattern(&args[0])).ok(),
            }
        } else {
            Erasion { pattern: None }
        }
    }
}

impl Calculation for Erasion {
    fn apply(&self, spelling: &mut Spelling) -> bool {
        match &self.pattern {
            Some(re) => {
                if re.is_match(&spelling.str) {
                    spelling.str.clear();
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }

    fn addition(&self) -> bool {
        false
    }
}

// ── Derivation: derive/pattern/replacement/ ─────────────────────────

/// Derivation: like Transformation but keeps the original.
#[derive(Debug)]
pub struct Derivation {
    pattern: Option<regex::Regex>,
    replacement: String,
}

impl Derivation {
    pub fn new(args: &[String]) -> Self {
        if args.len() >= 2 {
            Derivation {
                pattern: regex::Regex::new(&translate_pattern(&args[0])).ok(),
                replacement: translate_replacement(&args[1]),
            }
        } else {
            Derivation {
                pattern: None,
                replacement: String::new(),
            }
        }
    }
}

impl Calculation for Derivation {
    fn apply(&self, spelling: &mut Spelling) -> bool {
        match &self.pattern {
            Some(re) => {
                let new_str = re.replace_all(&spelling.str, &self.replacement).to_string();
                if new_str != spelling.str {
                    spelling.str = new_str;
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }

    fn deletion(&self) -> bool {
        false
    }
}

// ── Fuzzing: fuzz/pattern/replacement/ ──────────────────────────────

/// Fuzzing: like Derivation but sets type to Fuzzy with penalty.
#[derive(Debug)]
pub struct Fuzzing {
    pattern: Option<regex::Regex>,
    replacement: String,
}

impl Fuzzing {
    pub fn new(args: &[String]) -> Self {
        if args.len() >= 2 {
            Fuzzing {
                pattern: regex::Regex::new(&translate_pattern(&args[0])).ok(),
                replacement: translate_replacement(&args[1]),
            }
        } else {
            Fuzzing {
                pattern: None,
                replacement: String::new(),
            }
        }
    }
}

impl Calculation for Fuzzing {
    fn apply(&self, spelling: &mut Spelling) -> bool {
        match &self.pattern {
            Some(re) => {
                let new_str = re.replace_all(&spelling.str, &self.replacement).to_string();
                if new_str != spelling.str {
                    spelling.str = new_str;
                    spelling.properties.spelling_type = SpellingType::Fuzzy;
                    spelling.properties.credibility += ABNORMAL_PENALTY;
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }

    fn deletion(&self) -> bool {
        false
    }
}

// ── Abbreviation: abbrev/pattern/replacement/ ───────────────────────

/// Abbreviation: like Derivation but sets type to Abbreviation with penalty.
#[derive(Debug)]
pub struct Abbreviation {
    pattern: Option<regex::Regex>,
    replacement: String,
}

impl Abbreviation {
    pub fn new(args: &[String]) -> Self {
        if args.len() >= 2 {
            Abbreviation {
                pattern: regex::Regex::new(&translate_pattern(&args[0])).ok(),
                replacement: translate_replacement(&args[1]),
            }
        } else {
            Abbreviation {
                pattern: None,
                replacement: String::new(),
            }
        }
    }
}

impl Calculation for Abbreviation {
    fn apply(&self, spelling: &mut Spelling) -> bool {
        match &self.pattern {
            Some(re) => {
                let new_str = re.replace_all(&spelling.str, &self.replacement).to_string();
                if new_str != spelling.str {
                    spelling.str = new_str;
                    spelling.properties.spelling_type = SpellingType::Abbreviation;
                    spelling.properties.credibility += ABNORMAL_PENALTY;
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }

    fn deletion(&self) -> bool {
        false
    }
}

// ── Correction: derive/.../correction ───────────────────────────────

/// Correction: like Derivation but sets is_correction with higher penalty.
#[derive(Debug)]
pub struct Correction {
    pattern: Option<regex::Regex>,
    replacement: String,
}

impl Correction {
    pub fn new(args: &[String]) -> Self {
        if args.len() >= 2 {
            Correction {
                pattern: regex::Regex::new(&translate_pattern(&args[0])).ok(),
                replacement: translate_replacement(&args[1]),
            }
        } else {
            Correction {
                pattern: None,
                replacement: String::new(),
            }
        }
    }
}

impl Calculation for Correction {
    fn apply(&self, spelling: &mut Spelling) -> bool {
        match &self.pattern {
            Some(re) => {
                let new_str = re.replace_all(&spelling.str, &self.replacement).to_string();
                if new_str != spelling.str {
                    spelling.str = new_str;
                    spelling.properties.is_correction = true;
                    spelling.properties.credibility += CORRECTION_PENALTY;
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    }

    fn deletion(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod calculus_tests {
    use super::*;

    const TRANSLITERATION: &str = "xlit abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const TRANSFORMATION: &str = "xform/^([zcs])h(.*)$/$1$2/";
    const ERASION: &str = "erase/^[czs]h[aoe]ng?$/";
    const DERIVATION: &str = "derive/^([zcs])h/$1/";
    const ABBREVIATION: &str = "abbrev/^([zcs]h).*$/$1/";

    #[test]
    fn transliteration() {
        let calculus = Calculus::new();
        let c = calculus.parse(TRANSLITERATION).unwrap();
        let mut s = Spelling::new("abracadabra");
        assert!(c.apply(&mut s));
        assert_eq!("ABRACADABRA", s.str);
    }
    #[test]
    fn transformation() {
        let calculus = Calculus::new();
        let c = calculus.parse(TRANSFORMATION).unwrap();
        let mut s = Spelling::new("shang");
        assert!(c.apply(&mut s));
        assert_eq!("sang", s.str);
        s.str = "bang".to_string();
        assert!(!c.apply(&mut s));
    }
    #[test]
    fn erasion() {
        let calculus = Calculus::new();
        let c = calculus.parse(ERASION).unwrap();
        assert!(!c.addition());
        assert!(c.deletion());
        let mut s = Spelling::new("shang");
        assert!(c.apply(&mut s));
        assert_eq!("", s.str);
        s.str = "bang".to_string();
        assert!(!c.apply(&mut s));
    }
    #[test]
    fn derivation() {
        let calculus = Calculus::new();
        let c = calculus.parse(DERIVATION).unwrap();
        assert!(c.addition());
        assert!(!c.deletion());
        let mut s = Spelling::new("shang");
        assert!(c.apply(&mut s));
        assert_eq!("sang", s.str);
        s.str = "bang".to_string();
        assert!(!c.apply(&mut s));
    }
    #[test]
    fn abbreviation() {
        let calculus = Calculus::new();
        let c = calculus.parse(ABBREVIATION).unwrap();
        assert!(c.addition());
        assert!(!c.deletion());
        let mut s = Spelling::new("shang");
        assert!(c.apply(&mut s));
        assert_eq!("sh", s.str);
        assert_eq!(SpellingType::Abbreviation, s.properties.spelling_type);
    }
}
