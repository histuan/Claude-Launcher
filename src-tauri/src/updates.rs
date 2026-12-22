// What's new / changelog context and lastSeenVersion persistence.
use tauri::{AppHandle, State};

use crate::api::ChangelogContext;
use crate::store::{self, ConfigStore};

const CHANGELOG_MD: &str = include_str!("../../CHANGELOG.md");

pub struct UpdatesState {
    pub updated: bool,
}

impl UpdatesState {
    pub fn from_args() -> Self {
        Self {
            updated: std::env::args().any(|arg| arg == "--updated"),
        }
    }
}

/// On a fresh install (no lastSeenVersion and not started with --updated), records the current
/// version so What's new does not open on the very first run (matches src/main/main.ts start()).
pub fn record_fresh_install_version(store: &ConfigStore, version: &str, updated: bool) {
    if store.current().last_seen_version.is_none() && !updated {
        if let Err(err) = store.update(|c| store::set_last_seen_version(c, Some(version))) {
            eprintln!("Could not save the last seen version: {err}");
        }
    }
}

#[tauri::command(async)]
pub fn get_changelog_context(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    updates: State<'_, UpdatesState>,
) -> ChangelogContext {
    ChangelogContext {
        text: CHANGELOG_MD,
        version: app.package_info().version.to_string(),
        last_seen_version: store.current().last_seen_version,
        updated: updates.updated,
        simulated: false,
    }
}

#[tauri::command(async)]
pub fn whats_new_seen(app: AppHandle, store: State<'_, ConfigStore>) -> Result<(), String> {
    let version = app.package_info().version.to_string();
    store
        .update(|c| store::set_last_seen_version(c, Some(&version)))
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(prefix: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "launcher-upd-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn embedded_changelog_contains_current_releases() {
        assert!(CHANGELOG_MD.contains("## [1.0.5]"));
        assert!(CHANGELOG_MD.contains("## [0.1.0]"));
    }

    #[test]
    fn fresh_install_records_current_version_unless_updated_flag_is_set() {
        let dir1 = temp_dir("fresh");
        let store1 = ConfigStore::load(dir1.clone()).expect("load");
        assert_eq!(store1.current().last_seen_version, None);
        record_fresh_install_version(&store1, "1.0.5", false);
        assert_eq!(store1.current().last_seen_version.as_deref(), Some("1.0.5"));
        let _ = fs::remove_dir_all(&dir1);

        let dir2 = temp_dir("updated");
        let store2 = ConfigStore::load(dir2.clone()).expect("load");
        record_fresh_install_version(&store2, "1.0.5", true);
        assert_eq!(store2.current().last_seen_version, None);
        let _ = fs::remove_dir_all(&dir2);
    }
}
