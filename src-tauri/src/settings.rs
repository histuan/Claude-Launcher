// The person's settings (1.2.0): saved inside the launcher config, drawn by the page. Same shape and defaults as
// src/core/settings.ts.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    System,
    Light,
    #[default]
    Warm,
    Graphite,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Greeting {
    #[default]
    Varied,
    Classic,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AfterOpen {
    #[default]
    Close,
    Stay,
}

/// The defaults are what the launcher did before there were settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub theme: Theme,
    pub privacy: bool,
    pub greeting: Greeting,
    pub after_open: AfterOpen,
}

/// What the page sends: only the settings that changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsChange {
    theme: Option<Theme>,
    privacy: Option<bool>,
    greeting: Option<Greeting>,
    after_open: Option<AfterOpen>,
}

impl Settings {
    /// Reads each setting by itself: one bad value gives that default and keeps the others.
    pub fn parse(value: Option<&Value>) -> Self {
        fn read<T: Default + for<'de> Deserialize<'de>>(value: Option<&Value>, key: &str) -> T {
            value
                .and_then(|v| v.get(key))
                .and_then(|v| T::deserialize(v).ok())
                .unwrap_or_default()
        }
        Self {
            theme: read(value, "theme"),
            privacy: read(value, "privacy"),
            greeting: read(value, "greeting"),
            after_open: read(value, "afterOpen"),
        }
    }

    pub fn with(&self, change: &SettingsChange) -> Self {
        Self {
            theme: change.theme.unwrap_or(self.theme),
            privacy: change.privacy.unwrap_or(self.privacy),
            greeting: change.greeting.unwrap_or(self.greeting),
            after_open: change.after_open.unwrap_or(self.after_open),
        }
    }

    /// Untouched settings stay out of config.json.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_defaults_are_what_the_launcher_did_before() {
        let defaults = Settings::parse(None);
        assert!(defaults.is_default());
        assert_eq!(
            serde_json::to_value(&defaults).unwrap(),
            json!({ "theme": "warm", "privacy": false, "greeting": "varied", "afterOpen": "close" })
        );
    }

    #[test]
    fn one_bad_value_does_not_reset_the_others() {
        let raw = json!({ "theme": "neon", "privacy": true, "greeting": 3, "afterOpen": "stay" });
        let parsed = Settings::parse(Some(&raw));
        assert_eq!(parsed.theme, Theme::Warm);
        assert!(parsed.privacy);
        assert_eq!(parsed.greeting, Greeting::Varied);
        assert_eq!(parsed.after_open, AfterOpen::Stay);
        for not_settings in [json!(null), json!([1]), json!("x")] {
            assert!(Settings::parse(Some(&not_settings)).is_default());
        }
    }

    #[test]
    fn a_change_keeps_the_settings_it_does_not_name() {
        let before = Settings {
            theme: Theme::Light,
            privacy: true,
            ..Settings::default()
        };
        let change: SettingsChange = serde_json::from_value(json!({ "theme": "system" })).unwrap();
        let after = before.with(&change);
        assert_eq!(after.theme, Theme::System);
        assert!(after.privacy);
        assert!(serde_json::from_value::<SettingsChange>(json!({ "nope": 1 })).is_err());
        assert!(serde_json::from_value::<SettingsChange>(json!({ "theme": "neon" })).is_err());
    }
}
