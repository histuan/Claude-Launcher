// Stand-in grandchild process (like an MCP server) spawned by fake Claude's --type=renderer child.
// Uses a distinct executable name and holds an exclusive lock on a file inside the profile folder
// until terminated (or after a 60 s safety watchdog). Never shipped in release builds.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

#[cfg(target_os = "windows")]
use std::os::windows::fs::OpenOptionsExt;

const MAX_LIFETIME: Duration = Duration::from_secs(60);

fn main() {
    let lock_file = env::args()
        .skip(1)
        .find_map(|a| a.strip_prefix("--lock-file=").map(PathBuf::from));

    let _held_lock = lock_file.and_then(|path| {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut opts = OpenOptions::new();
        opts.create(true).read(true).write(true);
        #[cfg(target_os = "windows")]
        {
            opts.share_mode(0);
        }
        let mut file = opts.open(path).ok()?;
        let _ = writeln!(file, "pid={}", std::process::id());
        let _ = file.flush();
        Some(file)
    });

    // Deliberately stays alive until terminated by the closer (up to MAX_LIFETIME watchdog).
    thread::sleep(MAX_LIFETIME);
}
