//! OpenCC: Open Chinese Convert integration.
//!
//! Mirrors librime's `rime/gear/opencc.h`

use std::collections::HashMap;
use std::path::Path;

/// Simple Chinese conversion (simplified ↔ traditional).
///
/// In librime this wraps the OpenCC library. In this Rust version,
/// we provide a simplified character mapping.
#[derive(Debug)]
pub struct Opencc {
    config_path: String,
    initialized: bool,
    // Simplified → Traditional mapping
    s2t: HashMap<char, char>,
    // Traditional → Simplified mapping
    t2s: HashMap<char, char>,
}

impl Opencc {
    pub fn new(config_path: &Path) -> Self {
        let mut opencc = Opencc {
            config_path: config_path.to_string_lossy().to_string(),
            initialized: false,
            s2t: HashMap::new(),
            t2s: HashMap::new(),
        };
        opencc.initialize();
        opencc
    }

    fn initialize(&mut self) {
        if self.initialized {
            return;
        }

        // Build basic character mapping
        let pairs = [
            ('门', '門'), ('关', '關'), ('爱', '愛'), ('车', '車'),
            ('东', '東'), ('长', '長'), ('开', '開'), ('见', '見'),
            ('贝', '貝'), ('页', '頁'), ('马', '馬'), ('鱼', '魚'),
            ('鸟', '鳥'), ('龙', '龍'), ('广', '廣'), ('厂', '廠'),
            ('问', '問'), ('间', '間'), ('简', '簡'),
            ('体', '體'), ('国', '國'), ('来', '來'), ('个', '個'),
            ('书', '書'), ('发', '發'), ('头', '頭'), ('时', '時'),
            ('说', '說'), ('话', '話'), ('语', '語'), ('论', '論'),
            ('认', '認'), ('识', '識'), ('记', '記'),
            ('计', '計'), ('让', '讓'),
            ('试', '試'), ('诗', '詩'), ('诚', '誠'),
        ];

        for (s, t) in &pairs {
            self.s2t.insert(*s, *t);
            self.t2s.insert(*t, *s);
        }

        self.initialized = true;
    }

    /// Convert a single word (character) to its alternate forms.
    pub fn convert_word(&self, text: &str) -> Vec<String> {
        let mut forms = Vec::new();
        for ch in text.chars() {
            if let Some(t) = self.s2t.get(&ch) {
                let converted: String = text.chars()
                    .map(|c| self.s2t.get(&c).copied().unwrap_or(c))
                    .collect();
                forms.push(converted);
                break;
            }
            if let Some(s) = self.t2s.get(&ch) {
                let converted: String = text.chars()
                    .map(|c| self.t2s.get(&c).copied().unwrap_or(c))
                    .collect();
                forms.push(converted);
                break;
            }
        }
        forms
    }

    /// Convert text to simplified Chinese.
    pub fn convert_text(&self, text: &str) -> String {
        text.chars()
            .map(|c| self.t2s.get(&c).copied().unwrap_or(c))
            .collect()
    }

    /// Randomly convert text (used for variant selection).
    pub fn random_convert_text(&self, text: &str) -> String {
        self.convert_text(text)
    }
}
