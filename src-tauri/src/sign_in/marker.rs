// The sign-in marker: what a sign-in is doing with the folders, saved before each of its steps so that an
// interrupted one can be finished or undone at the next start. Paths and the card only, never cookies or tokens.
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::api::MarkerAccount;
use crate::claude::profile::{default_slot, validate_main_path, STASH_SUFFIX};
use crate::claude::{same_path, win32_join};
use crate::store;

/// The launcher's folder in %LOCALAPPDATA%, the same one 1.0.x uses, so an update finishes a sign-in it left. A debug build
/// has its own and must never read or write there, or it could "recover" a sign-in the installed launcher is still doing.
const LOCAL_DIR_NAME: &str = if cfg!(debug_assertions) {
    "claude-launcher-tauri-dev"
} else {
    "ClaudeLauncher"
};

/// 1: 1.0.x (`<slot>.launcher-stash`, or `<launcher>\main-profile\<name>` since 1.0.6). 2: `Paths::stash_for`.
pub const VERSION: u32 = 2;

/// Every folder a sign-in works with comes from here.
#[derive(Debug, Clone)]
pub struct Paths {
    pub local_appdata: String,
    pub user_profile: String,
}

impl Paths {
    pub fn from_env() -> Option<Self> {
        let var = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        Some(Self {
            local_appdata: var("LOCALAPPDATA")?,
            user_profile: var("USERPROFILE")?,
        })
    }

    fn launcher_dir(&self) -> String {
        win32_join(&self.local_appdata, LOCAL_DIR_NAME)
    }

    pub fn marker_file(&self) -> PathBuf {
        PathBuf::from(win32_join(&self.launcher_dir(), "login-pending.json"))
    }

    pub fn stash_root(&self) -> String {
        win32_join(&self.launcher_dir(), "main-profile")
    }

    /// Where the original of a session copied to another drive goes, until it is deleted.
    pub fn discard(&self) -> String {
        win32_join(&self.launcher_dir(), "discard")
    }

    /// Where the Main profile waits during a sign-in. Outside `Claude-Data`, because Claude notices a renamed folder
    /// next to its own (#91), and on the same drive, so that setting it aside is only a rename.
    pub fn stash_for(&self, slot: &str) -> String {
        let name = slot.rsplit(['\\', '/']).next().unwrap_or(slot);
        win32_join(&self.stash_root(), name)
    }

    pub fn card_dir(&self, id: &str) -> String {
        win32_join(&self.user_profile, &format!(r"ClaudeProfiles\{id}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// The Main profile is set aside, or about to be. The card's folder was not touched, or only set aside.
    SigningIn,
    /// The new session is on its way to the card's folder, which exists only once the session is whole in it.
    Moving,
    /// The new session is in the card's folder. The Main profile goes back and the card is saved.
    Adopted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub version: u32,
    pub state: State,
    /// Folder of the Main profile, and where it waits.
    pub slot: String,
    pub stash: String,
    /// Whether there was a Main profile to set aside.
    pub stashed: bool,
    pub main_was_running: bool,
    pub account: MarkerAccount,
    pub started_at: u64,
}

impl Marker {
    pub fn new(
        paths: &Paths,
        slot: &str,
        stashed: bool,
        account: MarkerAccount,
        main_was_running: bool,
        started_at: u64,
    ) -> Result<Self, String> {
        Self {
            version: VERSION,
            state: State::SigningIn,
            slot: slot.to_string(),
            stash: paths.stash_for(slot),
            stashed,
            main_was_running,
            account,
            started_at,
        }
        .checked(paths)
    }

    /// Refuses every folder this launcher would not have written itself, and keeps the computed paths.
    fn checked(mut self, paths: &Paths) -> Result<Self, String> {
        let local = Some(paths.local_appdata.as_str());
        if default_slot(&self.slot).as_deref() != Some(self.slot.as_str()) {
            return Err("the Main folder is not a Claude profile folder".to_string());
        }
        let slot = validate_main_path(&self.slot, local).map_err(|e| e.to_string())?;
        let stash = match self.version {
            1 if self.state == State::Moving => return Err("unknown state".to_string()),
            1 => {
                // 1.0.5 and earlier kept the stash beside the slot; 1.0.6 moved it into
                // `<launcher>\main-profile\<name>` (falling back beside the slot on another drive).
                let old_place = format!("{slot}{STASH_SUFFIX}");
                let new_place = paths.stash_for(&slot);
                let given = same_path(&self.stash);
                if given == same_path(&old_place) {
                    old_place
                } else if given == same_path(&new_place) {
                    new_place
                } else {
                    return Err(
                        "the set-aside folder is not where the launcher puts it".to_string()
                    );
                }
            }
            2 => {
                let expected = paths.stash_for(&slot);
                if same_path(&self.stash) != same_path(&expected) {
                    return Err(
                        "the set-aside folder is not where the launcher puts it".to_string()
                    );
                }
                expected
            }
            other => return Err(format!("unknown version {other}")),
        };
        self.stash = validate_main_path(&stash, local).map_err(|e| e.to_string())?;
        self.slot = slot;

        if !store::is_extra_account_id(&self.account.id) {
            return Err("the card id is not valid".to_string());
        }
        let card = paths.card_dir(&self.account.id);
        if same_path(&self.account.profile_dir) != same_path(&card) {
            return Err("the card's folder is outside ClaudeProfiles".to_string());
        }
        self.account.profile_dir = card;
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkerRead {
    Missing,
    Valid(Marker),
    /// There is a marker, but it cannot be trusted. Never the same as `Missing`: the Main profile may be set aside.
    Unreadable(String),
}

pub fn read(paths: &Paths) -> MarkerRead {
    let bytes = match fs::read(paths.marker_file()) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return MarkerRead::Missing,
        Err(err) => return MarkerRead::Unreadable(err.to_string()),
    };
    match serde_json::from_slice::<Marker>(&bytes)
        .map_err(|err| err.to_string())
        .and_then(|marker| marker.checked(paths))
    {
        Ok(marker) => MarkerRead::Valid(marker),
        Err(reason) => MarkerRead::Unreadable(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_world::World;
    use super::*;
    use serde_json::{json, Value};

    fn write(world: &World, value: &Value) {
        let file = world.paths.marker_file();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, value.to_string()).unwrap();
    }

    fn valid(world: &World) -> Value {
        serde_json::to_value(world.marker(true, true)).unwrap()
    }

    #[test]
    fn a_debug_build_never_reads_or_writes_the_installed_marker() {
        let world = World::new("installed-marker");
        let installed = PathBuf::from(&world.paths.local_appdata).join("ClaudeLauncher");
        let marker = serde_json::to_string(&world.marker_v1(true, true)).unwrap();
        fs::create_dir_all(&installed).unwrap();
        fs::write(installed.join("login-pending.json"), &marker).unwrap();
        fs::rename(&world.slot, world.stash_v1()).unwrap();

        assert_eq!(read(&world.paths), MarkerRead::Missing);
        assert!(!world.paths.marker_file().starts_with(&installed));
        assert!(!PathBuf::from(world.paths.stash_root()).starts_with(&installed));

        world.startup();
        assert!(world.stash_v1().is_dir(), "its set-aside folder stays");
        assert!(!world.slot.exists());
        assert_eq!(
            fs::read_to_string(installed.join("login-pending.json")).unwrap(),
            marker
        );
        assert_eq!(fs::read_dir(&installed).unwrap().count(), 1);
    }

    #[test]
    fn round_trip_and_the_1_0_x_format() {
        let world = World::new("marker-round-trip");
        write(&world, &valid(&world));
        assert_eq!(
            read(&world.paths),
            MarkerRead::Valid(world.marker(true, true))
        );

        // Exactly what 1.0.x writes, with its folder next to the original.
        let slot = world.slot.to_string_lossy().into_owned();
        write(
            &world,
            &json!({
                "version": 1, "state": "adopted", "slot": slot, "stash": format!("{slot}.launcher-stash"),
                "stashed": true, "mainWasRunning": true, "startedAt": 1_766_000_000_000u64,
                "account": { "id": "work", "label": "Work", "profileDir": world.card, "isNew": true,
                    "email": "johndoe@email.com", "realName": null },
            }),
        );
        let MarkerRead::Valid(marker) = read(&world.paths) else {
            panic!("a 1.0.x marker must be accepted");
        };
        assert_eq!(marker.version, 1);
        assert_eq!(PathBuf::from(&marker.stash), world.stash_v1());
        assert_eq!(marker.account.email.as_deref(), Some("johndoe@email.com"));

        // 1.0.6 writes version 1 with the stash in `<launcher>\main-profile\<name>`, case-insensitive.
        let stash_106 = world.stash().to_string_lossy().to_uppercase();
        write(
            &world,
            &json!({
                "version": 1, "state": "signing-in", "slot": slot.to_uppercase(), "stash": stash_106,
                "stashed": true, "mainWasRunning": false, "startedAt": 1_766_000_000_000u64,
                "account": { "id": "work", "label": "Work", "profileDir": world.card, "isNew": true,
                    "email": "johndoe@email.com", "realName": null },
            }),
        );
        let MarkerRead::Valid(marker_106) = read(&world.paths) else {
            panic!("a 1.0.6 version-1 marker in main-profile must be accepted");
        };
        assert_eq!(marker_106.version, 1);
        assert_eq!(
            same_path(&marker_106.stash),
            same_path(&world.stash().to_string_lossy())
        );
        assert_eq!(same_path(&marker_106.slot), same_path(&slot));
    }

    // T14: empty, cut in half or from another version is "unreadable", never "no sign-in pending".
    #[test]
    fn a_damaged_marker_is_not_a_missing_one() {
        let world = World::new("marker-damaged");
        assert_eq!(read(&world.paths), MarkerRead::Missing);
        let good = valid(&world).to_string();
        let file = world.paths.marker_file();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        for bad in ["", "null", "{}", &good[..good.len() / 2]] {
            fs::write(&file, bad).unwrap();
            assert!(
                matches!(read(&world.paths), MarkerRead::Unreadable(_)),
                "{bad:?}"
            );
        }
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(matches!(read(&world.paths), MarkerRead::Unreadable(_)));
    }

    // T16: only the exact folders the launcher computes.
    #[test]
    fn folders_the_launcher_would_not_write_are_refused() {
        let world = World::new("marker-paths");
        let slot = world.slot.to_string_lossy().into_owned();
        let user = &world.paths.user_profile;
        let local = &world.paths.local_appdata;
        let cases: Vec<(&str, Value)> = vec![
            ("/version", json!(3)),
            ("/state", json!("done")),
            ("/slot", json!(format!(r"{local}\Claude-Data"))),
            ("/slot", json!(format!(r"{user}\Claude-Data\claude_x"))),
            ("/slot", json!(format!(r"{slot}.launcher-stash"))),
            (
                "/slot",
                json!(format!(r"{local}\..\..\Claude-Data\claude_x")),
            ),
            ("/stash", json!(format!(r"{slot}.launcher-stash"))),
            (
                "/stash",
                json!(format!(
                    r"{local}\claude-launcher-tauri-dev\main-profile\claude_y"
                )),
            ),
            ("/stash", json!(slot)),
            (
                "/account/profileDir",
                json!(format!(r"{user}\Documents\work")),
            ),
            (
                "/account/profileDir",
                json!(format!(r"{user}\ClaudeProfiles\home")),
            ),
            (
                "/account/profileDir",
                json!(format!(r"{user}\ClaudeProfiles")),
            ),
            ("/account/id", json!(r"..\work")),
            ("/account/id", json!("work.launcher-old")),
            ("/account/id", json!("")),
            (
                "/account",
                json!({
                    "id": "main", "label": "Main", "isNew": true, "email": null, "realName": null,
                    "profileDir": format!(r"{user}\ClaudeProfiles\main")
                }),
            ),
        ];
        for (field, value) in cases {
            let mut marker = valid(&world);
            *marker.pointer_mut(field).unwrap() = value.clone();
            write(&world, &marker);
            assert!(
                matches!(read(&world.paths), MarkerRead::Unreadable(_)),
                "{field} = {value} must be refused"
            );
        }

        // 1.0.x never writes "moving".
        let mut v1 = serde_json::to_value(world.marker_v1(true, true)).unwrap();
        v1["state"] = json!("moving");
        write(&world, &v1);
        assert!(matches!(read(&world.paths), MarkerRead::Unreadable(_)));
    }

    #[test]
    fn a_folder_that_leaves_local_appdata_through_a_link_is_refused() {
        let world = World::new("marker-link");
        write(&world, &valid(&world));
        let outside = world.root.join("Outside");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(world.paths.stash_root()).unwrap();
        World::junction(&PathBuf::from(world.paths.stash_for("claude_x")), &outside);
        assert!(matches!(read(&world.paths), MarkerRead::Unreadable(_)));
    }

    // #91: the folder set aside is never taken for the Main profile, in its new place or in the 1.0.x one.
    #[test]
    fn the_set_aside_folder_never_looks_like_the_main_profile() {
        let world = World::new("marker-lookup");
        let slot = world.slot.to_string_lossy().into_owned();
        assert_eq!(default_slot(&world.paths.stash_for(&slot)), None);
        assert_eq!(default_slot(&format!("{slot}{STASH_SUFFIX}")), None);
    }
}
