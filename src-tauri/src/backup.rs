// Export / Import (Settings): the cards and the settings in one file, to have the same ones on another PC. Never folders,
// sign-ins or anything of a Claude profile: an imported account has to be signed in there.
use std::cell::RefCell;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_opener::OpenerExt;

use crate::accounts::{self, AccountsState};
use crate::api::{Account, CardColor, LauncherState};
use crate::settings::{Settings, SettingsChange};
use crate::sign_in::{self, SignInManager};
use crate::store::{self, ConfigStore, LauncherConfig};
use crate::{log, text};

const FORMAT: u32 = 1;
/// More than anyone has: a file that is not ours must not fill the screen with cards.
const MAX_CARDS: usize = 100;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Backup {
    /// Says what the file is, and its format.
    launcher_backup: u32,
    #[serde(default)]
    greeting_name: Option<String>,
    /// Read like config.json: one bad value does not lose the others.
    #[serde(default)]
    settings: Value,
    #[serde(default)]
    accounts: Vec<Card>,
    #[serde(default)]
    antigravity: Vec<Card>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Card {
    /// The first card of its app, which every PC already has.
    main: bool,
    label: Option<String>,
    email: Option<String>,
    real_name: Option<String>,
    #[serde(deserialize_with = "known_color")]
    color: Option<CardColor>,
    /// The picture itself, as a data URL.
    photo: Option<String>,
}

/// A color of a newer launcher is no reason to refuse the file.
fn known_color<'de, D: serde::Deserializer<'de>>(raw: D) -> Result<Option<CardColor>, D::Error> {
    Ok(CardColor::deserialize(Value::deserialize(raw)?).ok())
}

fn backup_of(cfg: &LauncherConfig, photo: impl Fn(&Account) -> Option<String>) -> Backup {
    let cards = |accounts: &[Account]| {
        accounts
            .iter()
            .map(|a| Card {
                main: store::is_main(a),
                label: a.label.clone(),
                email: a.email.clone(),
                real_name: a.real_name.clone(),
                color: a.color,
                photo: photo(a),
            })
            .collect()
    };
    Backup {
        launcher_backup: FORMAT,
        greeting_name: cfg.greeting_name.clone(),
        settings: serde_json::to_value(&cfg.settings).unwrap_or_default(),
        accounts: cards(&cfg.accounts),
        antigravity: cards(&cfg.antigravity),
    }
}

fn read(text: &str) -> Option<Backup> {
    let mut backup: Backup = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let cards = backup.accounts.len() + backup.antigravity.len();
    if backup.launcher_backup != FORMAT || cards > MAX_CARDS {
        return None;
    }
    backup.greeting_name = backup.greeting_name.as_deref().map(visible);
    for card in backup.accounts.iter_mut().chain(&mut backup.antigravity) {
        card.tidy();
    }
    Some(backup)
}

/// Without line breaks, other control characters and the ones that turn the text around: nobody types those, and a name goes
/// to the taskbar list and to the diagnostics too.
fn visible(text: &str) -> String {
    let turns = |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.chars()
        .filter(|&c| !c.is_control() && !turns(c))
        .collect()
}

impl Card {
    /// As the launcher would have saved it, so the same card is recognised.
    fn tidy(&mut self) {
        let clean = |value: &Option<String>| visible(value.as_deref().unwrap_or(""));
        self.label = store::clean_name(Some(&clean(&self.label)));
        let details = store::check_details(&clean(&self.email), &clean(&self.real_name)).ok();
        self.real_name = details.as_ref().and_then(|d| d.real_name.clone());
        self.email = details.map(|d| d.email);
    }
}

fn same_card(here: &Account, card: &Card) -> bool {
    let email = |e: &Option<String>| e.as_deref().map(str::to_lowercase);
    match (email(&here.email), email(&card.email)) {
        (Some(a), Some(b)) => a == b,
        (None, None) => here.label.is_some() && here.label == card.label,
        _ => false,
    }
}

/// What the file changes: the cards that are not here yet come in, the ones that are stay as they are, and the settings are
/// the ones of the file. Also the photos to save, by card id.
struct Imported {
    cfg: LauncherConfig,
    photos: Vec<(String, String)>,
    added: usize,
}

fn import(
    cfg: &LauncherConfig,
    backup: &Backup,
    user_profile: &str,
    folder_taken: &dyn Fn(&str) -> bool,
) -> Imported {
    let mut next = cfg.clone();
    let mut photos = Vec::new();
    let mut added = 0;
    for (antigravity, cards) in [(false, &backup.accounts), (true, &backup.antigravity)] {
        let here = if antigravity {
            &cfg.antigravity
        } else {
            &cfg.accounts
        };
        // Two cards may share an e-mail: each one here stands for one of the file.
        let mut matched: Vec<&str> = Vec::new();
        for card in cards {
            let twin = here
                .iter()
                .find(|a| !matched.contains(&a.id.as_str()) && same_card(a, card));
            if let Some(twin) = twin {
                matched.push(&twin.id);
                continue;
            }
            let id = if card.main {
                // Somebody already said whose this one is, or gave it a name: it can be another account.
                let Some(first) = here.iter().find(|a| store::is_main(a)) else {
                    continue;
                };
                let touched = [&first.label, &first.email, &first.photo];
                if first.color.is_some()
                    || touched.into_iter().any(Option::is_some)
                    || matched.contains(&first.id.as_str())
                {
                    continue;
                }
                matched.push(&first.id);
                first.id.clone()
            } else {
                let name = card.label.as_deref().unwrap_or("");
                match store::add_card(&next, antigravity, name, user_profile, folder_taken) {
                    Some((with_card, id)) => {
                        next = with_card;
                        added += 1;
                        id
                    }
                    None => continue,
                }
            };
            next = store::rename_account(&next, &id, card.label.as_deref().unwrap_or(""));
            next = store::set_color(&next, &id, card.color);
            next = store::set_details(
                &next,
                &id,
                card.email.as_deref().unwrap_or(""),
                card.real_name.as_deref().unwrap_or(""),
            );
            if let Some(photo) = &card.photo {
                photos.push((id, photo.clone()));
            }
        }
    }
    if next.greeting_name.is_none() {
        next = store::set_greeting_name(&next, backup.greeting_name.as_deref());
    }
    next.settings = Settings {
        // Of this PC, not of the person: the side on screen and whether the tour was offered.
        provider: cfg.settings.provider,
        tour_offered: cfg.settings.tour_offered,
        ..cfg
            .settings
            .with(&SettingsChange::read(Some(&backup.settings)))
    };
    Imported {
        cfg: next,
        photos,
        added,
    }
}

/// Nothing at all when a folder cannot be checked, as on a drive that is off: every name would look taken, or free.
fn import_checked(
    cfg: &LauncherConfig,
    backup: &Backup,
    user_profile: &str,
    exists: impl Fn(&str) -> io::Result<bool>,
) -> io::Result<Imported> {
    let failed = RefCell::new(None);
    let imported = import(cfg, backup, user_profile, &|dir| {
        if failed.borrow().is_some() {
            return false; // a network drive can take seconds to say no, once per card
        }
        exists(dir).unwrap_or_else(|err| {
            *failed.borrow_mut() = Some(err);
            false
        })
    });
    failed.into_inner().map_or(Ok(imported), Err)
}

/// Never over a file that is there: `name.json`, then `name (2).json`.
fn write_new(folder: &Path, name: &str, text: &str) -> io::Result<PathBuf> {
    for n in 1..100 {
        let file = folder.join(match n {
            1 => format!("{name}.json"),
            n => format!("{name} ({n}).json"),
        });
        match OpenOptions::new().write(true).create_new(true).open(&file) {
            Ok(mut out) => {
                out.write_all(text.as_bytes())?;
                return Ok(file);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Saves the file in Downloads and shows it there. The name of the file.
#[tauri::command(async)]
pub fn export_cards(app: AppHandle, store: State<'_, ConfigStore>) -> Result<String, String> {
    let backup = backup_of(&store.current(), |a| {
        store::read_photo(store.photos_dir(), a.photo.as_deref()?)
    });
    let text = serde_json::to_string_pretty(&backup).map_err(|e| e.to_string())?;
    let folder = app.path().download_dir().map_err(|e| e.to_string())?;
    let day = &log::format_utc_iso(SystemTime::now())[..10];
    let file = write_new(&folder, &format!("launcher-accounts-{day}"), &text)
        .map_err(|e| e.to_string())?;
    let _ = app.opener().reveal_item_in_dir(&file);
    Ok(file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    state: LauncherState,
    added: usize,
}

/// None = not a file of Export.
#[tauri::command(async)]
pub fn import_cards(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    sign_in: State<'_, SignInManager>,
    text: String,
) -> Result<Option<ImportResult>, String> {
    let Some(backup) = read(&text) else {
        return Ok(None);
    };
    // A sign-in has already picked the id and the folder of its new card, also one that stopped halfway.
    let _still = accounts.hold_actions().ok_or("An account is busy")?;
    let unfinished = sign_in::marker::Paths::from_env()
        .is_none_or(|paths| sign_in::blocks_update(&paths, sign_in.is_active()));
    if unfinished {
        return Err("A sign-in is not finished".to_string());
    }
    let home = std::env::var("USERPROFILE").map_err(|e| e.to_string())?;
    let mut photos = Vec::new();
    let mut added = 0;
    let mut failed = None;
    let mut cfg = store
        .update(
            |c| match import_checked(c, &backup, &home, sign_in::exists) {
                Ok(imported) => {
                    (photos, added) = (imported.photos, imported.added);
                    imported.cfg
                }
                Err(err) => {
                    failed = Some(err.to_string());
                    c.clone()
                }
            },
        )
        .map_err(|e| e.to_string())?;
    if let Some(failed) = failed {
        return Err(failed);
    }
    for (id, photo) in photos {
        // The card is there either way, with its initial.
        if let Ok(next) = accounts::apply_set_photo(&store, &accounts, &id, Some(photo)) {
            cfg = next;
        }
    }
    accounts.show_saved_states(&cfg.accounts);
    text::speak_portuguese(cfg.settings.language.is_portuguese());
    Ok(Some(ImportResult {
        state: accounts::build_state(&app, &store, &accounts, &cfg),
        added,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = r"C:\Users\johndoe";

    fn from(raw: Value) -> Backup {
        read(&raw.to_string()).expect("a backup")
    }

    fn bring(cfg: &LauncherConfig, raw: Value) -> Imported {
        import(cfg, &from(raw), HOME, &|_| false)
    }

    fn labels(accounts: &[Account]) -> Vec<&str> {
        accounts
            .iter()
            .map(|a| a.label.as_deref().unwrap_or("-"))
            .collect()
    }

    fn sample() -> LauncherConfig {
        let file = json(
            r#"{"accounts":[
            {"main":true,"label":"Home","email":"johndoe@email.com"},
            {"label":"Work","email":"john@company.example","realName":"John Doe","color":"blue","photo":"data:x"},
            {"label":"Team","email":"john@company.example"}],
            "antigravity":[{"main":true},{"label":"Lab","email":"lab@email.com"}],
            "greetingName":"John","settings":{"theme":"light","privacy":true}}"#,
        );
        bring(&store::default_config(), file).cfg
    }

    /// The marker is added here so each case shows only what matters to it.
    fn json(raw: &str) -> Value {
        let mut value: Value = serde_json::from_str(raw).unwrap();
        value["launcherBackup"] = FORMAT.into();
        value
    }

    #[test]
    fn what_is_exported_comes_back_the_same_on_another_pc_without_sign_ins_or_folders() {
        let mut cfg = sample();
        cfg.accounts[1].signed_in = Some(true);
        cfg.accounts[1].last_opened = Some(5);
        let text = serde_json::to_string(&backup_of(&cfg, |a| {
            (a.id == "work").then(|| "data:x".to_string())
        }))
        .unwrap();
        for private in [
            "profileDir",
            "ClaudeProfiles",
            "signedIn",
            "lastOpened",
            "windowsName",
        ] {
            assert!(!text.contains(private), "{private}");
        }
        let there = import(
            &store::default_config(),
            &read(&text).unwrap(),
            r"D:\Users\jane",
            &|_| false,
        );
        assert_eq!(labels(&there.cfg.accounts), ["Home", "Work", "Team"]);
        assert_eq!(labels(&there.cfg.antigravity), ["-", "Lab"]);
        assert_eq!(there.added, 3);
        assert_eq!(there.photos, [("work".to_string(), "data:x".to_string())]);
        let work = &there.cfg.accounts[1];
        assert_eq!(
            work.profile_dir.as_deref(),
            Some(r"D:\Users\jane\ClaudeProfiles\work")
        );
        assert_eq!((work.signed_in, work.last_opened), (Some(false), None));
        assert_eq!(
            (work.color, work.real_name.as_deref()),
            (Some(CardColor::Blue), Some("John Doe"))
        );
        assert_eq!(there.cfg.settings, cfg.settings);
        assert_eq!(there.cfg.greeting_name.as_deref(), Some("John"));
    }

    #[test]
    fn importing_again_adds_nothing_and_changes_no_card() {
        let mut cfg = sample();
        let text = serde_json::to_string(&backup_of(&cfg, |a| {
            (a.id == "work").then(|| "data:x".to_string())
        }))
        .unwrap();
        cfg = store::rename_account(&cfg, "work", "Job");
        let again = import(&cfg, &read(&text).unwrap(), HOME, &|_| false);
        assert_eq!((again.added, again.photos.len()), (0, 0));
        assert_eq!(again.cfg, cfg);
    }

    #[test]
    fn the_first_card_is_filled_only_while_nobody_wrote_on_it() {
        let file =
            || json(r#"{"accounts":[{"main":true,"label":"Home","email":"johndoe@email.com"}]}"#);
        let cfg = store::default_config();
        assert_eq!(labels(&bring(&cfg, file()).cfg.accounts), ["Home"]);
        let named = store::rename_account(&cfg, "main", "Mine");
        let after = bring(&named, file()).cfg;
        assert_eq!(after.accounts, named.accounts);
    }

    #[test]
    fn a_folder_that_cannot_be_checked_stops_the_import_instead_of_looking_for_a_name_forever() {
        let backup = from(json(r#"{"accounts":[{"label":"Work"}]}"#));
        let cfg = store::default_config();
        let off = |_: &str| Err(io::Error::other("cannot be reached"));
        assert!(import_checked(&cfg, &backup, HOME, off).is_err());
        let there = import_checked(&cfg, &backup, HOME, |_| Ok(false)).unwrap();
        assert_eq!(there.added, 1);
    }

    #[test]
    fn a_second_first_card_changes_nothing() {
        let file = json(
            r#"{"accounts":[{"main":true,"label":"Home","color":"blue"},{"main":true,"label":"Other","photo":"data:x"}]}"#,
        );
        let got = bring(&store::default_config(), file);
        assert_eq!(labels(&got.cfg.accounts), ["Home"]);
        assert_eq!(got.cfg.accounts[0].color, Some(CardColor::Blue));
        assert!(got.photos.is_empty());
    }

    #[test]
    fn a_card_written_another_way_is_recognised_and_hidden_characters_are_dropped() {
        let first = json(
            r#"{"accounts":[{"label":"Work"},{"label":"Team","email":"john@company.example"}]}"#,
        );
        let cfg = bring(&store::default_config(), first).cfg;
        let file = json(
            r#"{"accounts":[{"label":"  Work ","email":"nope"},{"label":"T","email":" John@Company.example "},
                {"label":"La\u202eb\n2\u0000","email":"a\u0000@b.co"}],"greetingName":"Jo\u0007hn"}"#,
        );
        let got = bring(&cfg, file);
        assert_eq!(labels(&got.cfg.accounts), ["-", "Work", "Team", "Lab2"]);
        assert_eq!(got.cfg.accounts[3].email.as_deref(), Some("a@b.co"));
        assert_eq!(got.cfg.greeting_name.as_deref(), Some("John"));
    }

    #[test]
    fn a_folder_that_exists_is_never_taken_and_a_path_in_the_file_means_nothing() {
        let file = json(
            r#"{"accounts":[{"label":"..\\..\\Work","email":"a@b.co","id":"main","profileDir":"C:\\Windows"}]}"#,
        );
        let taken = |dir: &str| dir == r"C:\Users\johndoe\ClaudeProfiles\work";
        let cfg = import(&store::default_config(), &from(file), HOME, &taken).cfg;
        assert_eq!(cfg.accounts[1].id, "work-2");
        assert_eq!(
            cfg.accounts[1].profile_dir.as_deref(),
            Some(r"C:\Users\johndoe\ClaudeProfiles\work-2")
        );
    }

    #[test]
    fn a_bad_value_does_not_lose_the_rest_and_another_file_is_refused() {
        let file = json(
            r#"{"settings":{"theme":"neon","privacy":true},
                "accounts":[{"label":"Work","email":"nope","color":"gold"},{"label":"  "},{"label":"Second"}]}"#,
        );
        let cfg = bring(&store::default_config(), file).cfg;
        assert_eq!(labels(&cfg.accounts), ["-", "Work", "Second"]);
        assert_eq!(
            (cfg.accounts[1].email.as_deref(), cfg.accounts[1].color),
            (None, None)
        );
        assert!(cfg.settings.privacy);
        // What the file does not say stays as it was.
        let quiet = bring(&cfg, json(r#"{"settings":{"theme":"light"}}"#))
            .cfg
            .settings;
        assert!(quiet.privacy && quiet.theme == crate::settings::Theme::Light);
        assert!(bring(&cfg, json("{}")).cfg.settings.privacy);
        for other in [
            "",
            "[]",
            "{}",
            r#"{"accounts":[]}"#,
            r#"{"launcherBackup":2}"#,
        ] {
            assert!(read(other).is_none(), "{other}");
        }
        let many = vec![Card::default(); MAX_CARDS + 1];
        let raw = serde_json::json!({ "launcherBackup": FORMAT, "accounts": many });
        assert!(read(&raw.to_string()).is_none());
    }

    #[test]
    fn a_file_that_is_there_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("launcher-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = write_new(&dir, "a", "1").unwrap();
        let second = write_new(&dir, "a", "2").unwrap();
        assert!(second.ends_with("a (2).json"));
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "1");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "2");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
