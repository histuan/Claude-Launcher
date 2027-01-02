// Google Antigravity accounts (#61): the same cards, another app. What was tested is in docs/ideas/antigravity.md.
// Each extra account has one folder, %USERPROFILE%\AntigravityProfiles\<id>: `data` is the app's own folder and `home`
// keeps its sign-in, in a plain file. Nothing here reads, logs or moves that file: the app signs in by itself.
use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use crate::api::Account;
use crate::claude::{self, win32_join, ProcessQueryError};
use crate::store::{self, ConfigStore};

pub const PROFILES_FOLDER: &str = "AntigravityProfiles";

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// Antigravity installs itself for one Windows user, always in this place.
pub fn find() -> Option<String> {
    let exe = win32_join(
        &env("LOCALAPPDATA")?,
        r"Programs\antigravity\Antigravity.exe",
    );
    Path::new(&exe).is_file().then_some(exe)
}

/// What `--user-data-dir` gets. None = the account that opens from the Start menu, with no flags.
fn data_dir(profile_dir: Option<&str>) -> Option<String> {
    profile_dir.map(|dir| win32_join(dir, "data"))
}

fn outside_profiles(dir: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("Refusing to touch a folder outside {PROFILES_FOLDER}: {dir}"),
    )
}

pub fn create_profile_dir(dir: &str, user_profile: &str) -> io::Result<()> {
    if !claude::is_profile_dir_in(dir, user_profile, PROFILES_FOLDER) {
        return Err(outside_profiles(dir));
    }
    fs::create_dir_all(win32_join(dir, "data"))?;
    fs::create_dir_all(win32_join(dir, "home"))
}

pub fn delete_profile_dir(dir: &str, user_profile: &str) -> io::Result<()> {
    if !claude::is_profile_dir_in(dir, user_profile, PROFILES_FOLDER) {
        return Err(outside_profiles(dir));
    }
    claude::delete_tree(dir)
}

/// The command that opens an account. With its own home and SSH_CONNECTION set, Antigravity keeps the sign-in in a file
/// of that home instead of the one place in Windows that every account would share.
fn launch_command(exe: &str, profile_dir: Option<&str>, git_config: Option<&str>) -> Command {
    let mut cmd = Command::new(exe);
    if let (Some(dir), Some(data)) = (profile_dir, data_dir(profile_dir)) {
        let home = win32_join(dir, "home");
        cmd.arg(format!("--user-data-dir={data}"))
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("SSH_CONNECTION", "127.0.0.1 0 127.0.0.1 0");
        // Git looks for the person's name and settings in the home folder, which is now another one.
        if let Some(path) = git_config {
            cmd.env("GIT_CONFIG_GLOBAL", path);
        }
    }
    cmd
}

pub fn launch_and_wait_for_window(exe: &str, profile_dir: Option<&str>) -> io::Result<Option<u32>> {
    let git_config = env("GIT_CONFIG_GLOBAL").or_else(|| {
        env("USERPROFILE")
            .map(|home| win32_join(&home, ".gitconfig"))
            .filter(|path| Path::new(path).is_file())
    });
    claude::launch_and_wait(exe, data_dir(profile_dir).as_deref(), || {
        claude::spawn_detached(launch_command(exe, profile_dir, git_config.as_deref()))
    })
}

pub fn running_ids(exe: &str, accounts: &[Account]) -> Result<Vec<String>, ProcessQueryError> {
    let processes = claude::query_claude_processes(Some(exe))?;
    Ok(claude::running_account_ids(
        &with_data_dirs(accounts),
        &processes,
    ))
}

/// Closing its window only hides it beside the clock.
pub fn hidden_ids(exe: &str, accounts: &[Account]) -> Result<Vec<String>, ProcessQueryError> {
    let processes = claude::query_claude_windows(Some(exe))?;
    Ok(claude::hidden_account_ids(
        &with_data_dirs(accounts),
        &processes,
    ))
}

/// The folder its process names is the one with the data, inside the account's.
fn with_data_dirs(accounts: &[Account]) -> Vec<Account> {
    accounts
        .iter()
        .map(|a| Account {
            profile_dir: data_dir(a.profile_dir.as_deref()),
            ..a.clone()
        })
        .collect()
}

pub fn is_running(exe: &str, profile_dir: Option<&str>) -> Result<bool, ProcessQueryError> {
    claude::is_profile_running_strict(data_dir(profile_dir).as_deref(), Some(exe))
}

/// Closing its window only hides Antigravity beside the clock, so the processes are ended, like Claude's.
pub fn close(exe: &str, profile_dir: Option<&str>) -> Result<bool, ProcessQueryError> {
    claude::close_profile(data_dir(profile_dir).as_deref(), Some(exe))
}

/// Folders with the shape of an account and no card: made by hand before the launcher had this side, or left by a config
/// that was lost. Each one gets a card with the name of its folder.
pub fn adopt_folders(store: &ConfigStore) {
    let Some(root) = env("USERPROFILE").map(|home| win32_join(&home, PROFILES_FOLDER)) else {
        return;
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().join("data").is_dir() && e.path().join("home").is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    if let Err(err) = store.update(|cfg| {
        names.iter().fold(cfg.clone(), |cfg, name| {
            store::adopt_antigravity(&cfg, name, &win32_join(&root, name))
        })
    }) {
        eprintln!("Could not save the Antigravity accounts found: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsStr;

    const HOME: &str = r"C:\Users\johndoe";

    #[test]
    fn an_extra_account_opens_with_its_own_data_and_home() {
        let dir = r"C:\Users\johndoe\AntigravityProfiles\work";
        let cmd = launch_command("Antigravity.exe", Some(dir), Some(r"C:\g"));
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert_eq!(
            args,
            [r"--user-data-dir=C:\Users\johndoe\AntigravityProfiles\work\data"]
        );
        let env: HashMap<_, _> = cmd.get_envs().collect();
        let home = Some(OsStr::new(
            r"C:\Users\johndoe\AntigravityProfiles\work\home",
        ));
        assert_eq!(env[OsStr::new("HOME")], home);
        assert_eq!(env[OsStr::new("USERPROFILE")], home);
        assert!(env[OsStr::new("SSH_CONNECTION")].is_some());
        assert_eq!(
            env[OsStr::new("GIT_CONFIG_GLOBAL")],
            Some(OsStr::new(r"C:\g"))
        );
    }

    #[test]
    fn the_first_account_opens_as_from_the_start_menu() {
        let cmd = launch_command("Antigravity.exe", None, Some(r"C:\g"));
        assert_eq!(cmd.get_args().count(), 0);
        assert_eq!(cmd.get_envs().count(), 0);
    }

    #[test]
    fn only_folders_inside_antigravity_profiles_are_created_or_deleted() {
        for dir in [
            r"C:\Users\johndoe\AntigravityProfiles",
            r"C:\Users\johndoe\AntigravityProfiles\a\b",
            r"C:\Users\johndoe\AntigravityProfiles\..\Documents",
            r"C:\Users\johndoe\ClaudeProfiles\work",
            r"C:\Users\johndoe\AppData\Roaming\Antigravity",
        ] {
            for result in [create_profile_dir(dir, HOME), delete_profile_dir(dir, HOME)] {
                assert_eq!(
                    result.unwrap_err().kind(),
                    io::ErrorKind::PermissionDenied,
                    "{dir}"
                );
            }
        }
    }
}
