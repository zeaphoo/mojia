//! 顶栏时钟的显示格式：真源是 `org.gnome.desktop.interface` 的 `clock-*` 键。
//!
//! 设置中心（`mojia-settings` › 日期与时间）写的就是这几个键。走 gsettings 的好处是
//! 不需要新协议、不需要重启 Shell：dconf 的变更会通过 D-Bus 送到这里。
//! 和 `idle.rs` 是同一个套路（那边的键是 `org.gnome.desktop.session.idle-delay`）。

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

/// 时钟格式的键所在 schema（与 GNOME 共用，见 docs/01 DR-4）。
const SCHEMA: &str = "org.gnome.desktop.interface";

/// 面板时钟的显示选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockPrefs {
    pub hour24: bool,
    pub seconds: bool,
    pub date: bool,
    pub weekday: bool,
}

impl Default for ClockPrefs {
    fn default() -> Self {
        // 和 GNOME 的默认一致：24 小时制、显示日期和星期、不显示秒
        Self { hour24: true, seconds: false, date: true, weekday: true }
    }
}

impl ClockPrefs {
    pub fn from_settings(settings: &gio::Settings) -> Self {
        let default = Self::default();
        let has = |key: &str| {
            settings.settings_schema().map(|schema| schema.has_key(key)).unwrap_or(false)
        };

        Self {
            hour24: if has("clock-format") {
                settings.string("clock-format") != "12h"
            } else {
                default.hour24
            },
            seconds: if has("clock-show-seconds") {
                settings.boolean("clock-show-seconds")
            } else {
                default.seconds
            },
            date: if has("clock-show-date") {
                settings.boolean("clock-show-date")
            } else {
                default.date
            },
            weekday: if has("clock-show-weekday") {
                settings.boolean("clock-show-weekday")
            } else {
                default.weekday
            },
        }
    }

    /// 时间部分的 strftime 模板。
    pub fn time_format(&self) -> &'static str {
        match (self.hour24, self.seconds) {
            (true, true) => "%H:%M:%S",
            (true, false) => "%H:%M",
            (false, true) => "%l:%M:%S %p",
            (false, false) => "%l:%M %p",
        }
    }

    /// 日期部分的模板；不显示日期时是 `None`。
    pub fn date_format(&self) -> Option<&'static str> {
        match (self.date, self.weekday) {
            (true, true) => Some("%a %b %e"),
            (true, false) => Some("%b %e"),
            (false, true) => Some("%a"),
            (false, false) => None,
        }
    }

    /// 面板上的那一行文字。
    pub fn render(&self, now: &glib::DateTime) -> String {
        let time = now
            .format(self.time_format())
            .map(|text| text.to_string())
            .unwrap_or_else(|_| "--:--".to_string());

        let date = self
            .date_format()
            .and_then(|format| now.format(format).ok())
            .map(|text| text.to_string())
            .unwrap_or_default();

        if date.is_empty() {
            time
        } else {
            format!("{date}  {time}")
        }
    }
}

/// 拿到 settings 对象失败（裸系统没装 gsettings-desktop-schemas）时退回默认格式。
pub fn settings() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    Some(gio::Settings::new_full(&schema, None::<&gio::SettingsBackend>, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> glib::DateTime {
        glib::DateTime::from_local(2025, 3, 5, 13, 4, 5.0).expect("构造时间失败")
    }

    #[test]
    fn default_is_24h_with_date_and_weekday() {
        let prefs = ClockPrefs::default();
        let text = prefs.render(&sample());
        assert!(text.ends_with("13:04"), "{text}");
        assert!(text.contains("  "), "日期与时间之间有两个空格：{text}");
        assert_eq!(prefs.date_format(), Some("%a %b %e"));
    }

    #[test]
    fn seconds_are_opt_in() {
        let prefs = ClockPrefs { seconds: true, ..Default::default() };
        let text = prefs.render(&sample());
        assert!(text.ends_with("13:04:05"), "{text}");
    }

    #[test]
    fn twelve_hour_format_has_am_pm() {
        let prefs = ClockPrefs { hour24: false, date: false, weekday: false, ..Default::default() };
        let text = prefs.render(&sample());
        assert!(!text.contains("13:04"), "{text}");
        assert!(text.contains("1:04"), "{text}");
        assert_eq!(prefs.time_format(), "%l:%M %p");
    }

    #[test]
    fn date_off_shows_only_time() {
        let prefs = ClockPrefs { date: false, weekday: false, ..Default::default() };
        assert_eq!(prefs.render(&sample()), "13:04");
        assert_eq!(prefs.date_format(), None);
    }

    #[test]
    fn weekday_off_keeps_month_and_day() {
        let prefs = ClockPrefs { weekday: false, ..Default::default() };
        assert_eq!(prefs.date_format(), Some("%b %e"));
        assert!(prefs.render(&sample()).contains("13:04"));
    }

    #[test]
    fn seconds_do_not_leak_into_date_format() {
        let prefs = ClockPrefs { seconds: true, date: false, weekday: true, ..Default::default() };
        assert_eq!(prefs.date_format(), Some("%a"));
    }
}
