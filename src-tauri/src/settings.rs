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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Language {
    #[default]
    System,
    En,
    Pt,
}

impl Language {
    pub fn is_portuguese(self) -> bool {
        match self {
            Self::En => false,
            Self::Pt => true,
            // Debug builds start in English on every PC: the compiled-app tests read the screen.
            Self::System => !cfg!(debug_assertions) && windows_is_in_portuguese(),
        }
    }
}

fn windows_is_in_portuguese() -> bool {
    const LANG_PORTUGUESE: u16 = 0x16;
    // The low ten bits are the language, the others the country.
    unsafe {
        windows_sys::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == LANG_PORTUGUESE
    }
}

/// Whose accounts are on screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    #[default]
    Claude,
    Antigravity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub theme: Theme,
    pub language: Language,
    pub privacy: bool,
    pub greeting: Greeting,
    pub after_open: AfterOpen,
    /// Signing in from a card puts its e-mail on the clipboard.
    pub copy_email: bool,
    pub provider: Provider,
    /// The first-run tour was taken or refused, so it is not offered again.
    pub tour_offered: bool,
}

/// What the launcher did before there were settings, plus the copied e-mail.
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            language: Language::default(),
            privacy: false,
            greeting: Greeting::default(),
            after_open: AfterOpen::default(),
            copy_email: true,
            provider: Provider::default(),
            tour_offered: false,
        }
    }
}

/// What the page sends: only the settings that changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsChange {
    theme: Option<Theme>,
    language: Option<Language>,
    privacy: Option<bool>,
    greeting: Option<Greeting>,
    after_open: Option<AfterOpen>,
    copy_email: Option<bool>,
    provider: Option<Provider>,
    tour_offered: Option<bool>,
}

impl SettingsChange {
    /// Reads each setting by itself: a bad value is left out and the others stay.
    pub fn read(value: Option<&Value>) -> Self {
        fn read<T: for<'de> Deserialize<'de>>(value: Option<&Value>, key: &str) -> Option<T> {
            T::deserialize(value?.get(key)?).ok()
        }
        Self {
            theme: read(value, "theme"),
            language: read(value, "language"),
            privacy: read(value, "privacy"),
            greeting: read(value, "greeting"),
            after_open: read(value, "afterOpen"),
            copy_email: read(value, "copyEmail"),
            provider: read(value, "provider"),
            tour_offered: read(value, "tourOffered"),
        }
    }
}

impl Settings {
    /// One bad value gives that default and keeps the others.
    pub fn parse(value: Option<&Value>) -> Self {
        Self::default().with(&SettingsChange::read(value))
    }

    pub fn with(&self, change: &SettingsChange) -> Self {
        Self {
            theme: change.theme.unwrap_or(self.theme),
            language: change.language.unwrap_or(self.language),
            privacy: change.privacy.unwrap_or(self.privacy),
            greeting: change.greeting.unwrap_or(self.greeting),
            after_open: change.after_open.unwrap_or(self.after_open),
            copy_email: change.copy_email.unwrap_or(self.copy_email),
            provider: change.provider.unwrap_or(self.provider),
            tour_offered: change.tour_offered.unwrap_or(self.tour_offered),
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
            json!({ "theme": "warm", "language": "system", "privacy": false, "greeting": "varied", "afterOpen": "close",
                "copyEmail": true, "provider": "claude", "tourOffered": false })
        );
    }

    #[test]
    fn one_bad_value_does_not_reset_the_others() {
        let raw = json!({ "theme": "neon", "privacy": true, "greeting": 3, "afterOpen": "stay",
            "copyEmail": 0 });
        let parsed = Settings::parse(Some(&raw));
        assert_eq!(parsed.theme, Theme::Warm);
        assert!(parsed.privacy);
        assert_eq!(parsed.greeting, Greeting::Varied);
        assert_eq!(parsed.after_open, AfterOpen::Stay);
        assert!(parsed.copy_email);
        for not_settings in [json!(null), json!([1]), json!("x")] {
            assert!(Settings::parse(Some(&not_settings)).is_default());
        }
    }

    #[test]
    fn the_language_is_the_one_picked_and_a_bad_one_follows_windows() {
        let language = |v| Settings::parse(Some(&json!({ "language": v }))).language;
        assert!(language("pt").is_portuguese());
        assert!(!language("en").is_portuguese());
        assert_eq!(language("es"), Language::System);
        // Test builds do not depend on the language of the PC.
        assert!(!Language::System.is_portuguese());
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
