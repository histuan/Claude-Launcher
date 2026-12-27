// Finding Claude.exe: cached path while it exists, else Get-AppxPackage + package manifest via
// %SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe (~15 s, one retry) and old install fallback.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

use serde_json::Value;

use crate::api::ActionError;
use crate::claude::win32_join;
use crate::store::CachedClaude;

pub const LOOKUP_TIMEOUT_MS: u64 = 15_000;
pub const LOOKUP_TRIES: usize = 2;

/// Same PowerShell script as src/main/system/claudeApp.ts (Get-AppxPackage + manifest, UTF-8 JSON).
/// Keeps reading package info through Windows' Appx API instead of browsing WindowsApps directly.
pub const APPX_SCRIPT: &str = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
ConvertTo-Json -Compress -InputObject @((\
@(Get-AppxPackage *Claude*) + @(Get-AppxPackage -Publisher '*Anthropic*') \
| Sort-Object PackageFullName -Unique) | ForEach-Object { $p = $_; \
$e = @(); try { $e = @((Get-AppxPackageManifest -Package $p.PackageFullName).Package.Applications.Application \
| ForEach-Object { [string]$_.Executable }) } catch {}; \
[pscustomobject]@{ Name = $p.Name; Publisher = $p.Publisher; InstallLocation = $p.InstallLocation; \
PackageFamilyName = $p.PackageFamilyName; Executables = $e } })";

/// Lightweight PackageFamilyName query (same filter as APPX_SCRIPT, without manifest parsing).
const FAMILY_SCRIPT: &str = "[Console]::OutputEncoding = [Text.Encoding]::UTF8; \
ConvertTo-Json -Compress -InputObject @((\
@(Get-AppxPackage *Claude*) + @(Get-AppxPackage -Publisher '*Anthropic*') \
| Sort-Object PackageFullName -Unique) | Select-Object Name, Publisher, PackageFamilyName)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeSource {
    Cache,
    Lookup,
    OldInstall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaudeLookup {
    Found {
        app: CachedClaude,
        source: ClaudeSource,
    },
    /// Lookup completed and found no Claude package (nor the old install).
    NotInstalled,
    /// Lookup did not complete (e.g. PowerShell timed out twice): never reported as NotInstalled.
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppxPackage {
    pub name: Option<String>,
    pub publisher: Option<String>,
    pub install_location: Option<String>,
    pub package_family_name: Option<String>,
    pub executables: Vec<String>,
}

fn is_claude_exe_name(exe: &str) -> bool {
    let lower = exe.to_ascii_lowercase();
    if lower == "claude.exe" {
        return true;
    }
    lower
        .strip_suffix("claude.exe")
        .is_some_and(|prefix| prefix.ends_with('\\') || prefix.ends_with('/'))
}

fn parse_executables(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

pub fn parse_appx_packages(raw: &str) -> Result<Vec<AppxPackage>, serde_json::Error> {
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let parsed: Value = serde_json::from_str(raw)?;
    let items: Vec<&Value> = match &parsed {
        Value::Array(arr) => arr.iter().collect(),
        other => vec![other],
    };
    let mut out = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        out.push(AppxPackage {
            name: obj.get("Name").and_then(Value::as_str).map(str::to_string),
            publisher: obj
                .get("Publisher")
                .and_then(Value::as_str)
                .map(str::to_string),
            install_location: obj
                .get("InstallLocation")
                .and_then(Value::as_str)
                .map(str::to_string),
            package_family_name: obj
                .get("PackageFamilyName")
                .and_then(Value::as_str)
                .map(str::to_string),
            executables: parse_executables(obj.get("Executables")),
        });
    }
    Ok(out)
}

fn claude_exes(p: &AppxPackage) -> Vec<&str> {
    p.executables
        .iter()
        .map(String::as_str)
        .filter(|e| is_claude_exe_name(e))
        .collect()
}

/// Picks Claude.exe and its PackageFamilyName from Get-AppxPackage output (guards 5 and 7).
/// Package: exact Name == "Claude" first, else published by Anthropic with a Claude.exe in its manifest.
/// Exe: manifest's Claude.exe first, else `app\Claude.exe`. Only an exe that exists is returned.
pub fn pick_claude_package(
    packages: &[AppxPackage],
    exists: impl Fn(&str) -> bool,
) -> Option<CachedClaude> {
    let named = packages
        .iter()
        .filter(|p| p.name.as_deref() == Some("Claude"));
    let anthropic = packages.iter().filter(|p| {
        p.name.as_deref() != Some("Claude")
            && p.publisher
                .as_deref()
                .is_some_and(|pub_str| pub_str.to_ascii_lowercase().contains("anthropic"))
            && !claude_exes(p).is_empty()
    });

    for pkg in named.chain(anthropic) {
        let Some(loc) = pkg.install_location.as_deref().filter(|s| !s.is_empty()) else {
            continue;
        };
        let family = pkg
            .package_family_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut candidates = claude_exes(pkg);
        candidates.push(r"app\Claude.exe");
        for rel in candidates {
            let exe = win32_join(loc, rel);
            if exists(&exe) {
                return Some(CachedClaude { exe, family });
            }
        }
    }
    None
}

/// Resolves the full path to Windows PowerShell from `%SystemRoot%` (never relies on `PATH`).
pub fn powershell_exe_path(system_root: Option<&str>) -> Result<PathBuf, String> {
    let root = system_root
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "SystemRoot environment variable is missing".to_string())?;
    Ok(PathBuf::from(root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe"))
}

/// Runs a PowerShell command using the absolute `%SystemRoot%` executable with a strict timeout.
#[cfg(target_os = "windows")]
pub fn run_powershell(script: &str, timeout_ms: u64) -> Result<String, String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{WaitForSingleObject, CREATE_NO_WINDOW};

    let system_root = std::env::var("SystemRoot")
        .or_else(|_| std::env::var("WINDIR"))
        .ok();
    let ps_exe = powershell_exe_path(system_root.as_deref())?;

    let mut child = Command::new(&ps_exe)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to start {}: {e}", ps_exe.display()))?;

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let wait_ms = u32::try_from(timeout_ms).unwrap_or(u32::MAX - 1);
    let waited = unsafe { WaitForSingleObject(child.as_raw_handle() as HANDLE, wait_ms) };
    if waited != WAIT_OBJECT_0 {
        let _ = child.kill();
        let _ = child.wait();
        let _ = out_handle.join();
        let _ = err_handle.join();
        return Err(format!("PowerShell timed out after {timeout_ms} ms"));
    }

    let status = child.wait().map_err(|e| e.to_string())?;
    let stdout_bytes = out_handle.join().unwrap_or_default();
    let stderr_bytes = err_handle.join().unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes).into_owned();

    if !status.success() {
        let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("PowerShell exited with status {status}")
        } else {
            stderr
        });
    }
    Ok(stdout)
}

#[cfg(not(target_os = "windows"))]
pub fn run_powershell(_script: &str, _timeout_ms: u64) -> Result<String, String> {
    Err("PowerShell lookup is only supported on Windows".to_string())
}

/// Runs the Get-AppxPackage script (15 s timeout, one retry) and falls back to the old non-MSIX install.
pub fn look_up_claude_app<FRun, FExists>(
    mut run: FRun,
    local_appdata: Option<&str>,
    exists: FExists,
) -> ClaudeLookup
where
    FRun: FnMut(&str, u64) -> Result<String, String>,
    FExists: Fn(&str) -> bool,
{
    let mut out: Option<String> = None;
    let mut reason = String::new();

    for attempt in 0..LOOKUP_TRIES {
        match run(APPX_SCRIPT, LOOKUP_TIMEOUT_MS) {
            Ok(stdout) => {
                out = Some(stdout.trim().to_string());
                break;
            }
            Err(err) => {
                reason = err;
                eprintln!(
                    "Get-AppxPackage failed (try {} of {LOOKUP_TRIES}): {reason}",
                    attempt + 1
                );
            }
        }
    }

    if let Some(ref text) = out {
        match parse_appx_packages(text) {
            Ok(pkgs) => {
                if let Some(app) = pick_claude_package(&pkgs, &exists) {
                    return ClaudeLookup::Found {
                        app,
                        source: ClaudeSource::Lookup,
                    };
                }
            }
            Err(err) => {
                reason = format!("unexpected Get-AppxPackage output: {err}");
                out = None;
            }
        }
    }

    if let Some(local) = local_appdata.filter(|s| !s.trim().is_empty()) {
        let old = win32_join(local, r"AnthropicClaude\claude.exe");
        if exists(&old) {
            return ClaudeLookup::Found {
                app: CachedClaude {
                    exe: old,
                    family: None,
                },
                source: ClaudeSource::OldInstall,
            };
        }
    }

    if out.is_none() {
        ClaudeLookup::Failed { reason }
    } else {
        ClaudeLookup::NotInstalled
    }
}

/// Uses the cached `Claude.exe` while it still exists on disk; otherwise runs `look_up` and saves
/// any new MSIX lookup result (a save failure only warns and never fails the lookup).
pub fn find_claude_app<FExists, FLookUp, FSave>(
    cached: Option<&CachedClaude>,
    exists: FExists,
    look_up: FLookUp,
    save: FSave,
) -> ClaudeLookup
where
    FExists: Fn(&str) -> bool,
    FLookUp: FnOnce() -> ClaudeLookup,
    FSave: FnOnce(&CachedClaude) -> Result<(), String>,
{
    if let Some(app) = cached {
        if exists(&app.exe) {
            return ClaudeLookup::Found {
                app: app.clone(),
                source: ClaudeSource::Cache,
            };
        }
    }
    let found = look_up();
    if let ClaudeLookup::Found {
        ref app,
        source: ClaudeSource::Lookup,
    } = found
    {
        if cached != Some(app) {
            if let Err(err) = save(app) {
                eprintln!("Could not save the Claude.exe path: {err}");
            }
        }
    }
    found
}

/// Production helper that looks up Claude using disk checks and Windows PowerShell.
pub fn find_claude_live(
    cached: Option<&CachedClaude>,
    save: impl FnOnce(&CachedClaude) -> Result<(), String>,
) -> ClaudeLookup {
    let local_appdata = std::env::var("LOCALAPPDATA").ok();
    find_claude_app(
        cached,
        |p| Path::new(p).exists(),
        || {
            look_up_claude_app(run_powershell, local_appdata.as_deref(), |p| {
                Path::new(p).exists()
            })
        },
        save,
    )
}

pub fn lookup_error(lookup: &ClaudeLookup) -> Option<ActionError> {
    match lookup {
        ClaudeLookup::Found { .. } => None,
        ClaudeLookup::NotInstalled => Some(ActionError::NotInstalled),
        ClaudeLookup::Failed { .. } => Some(ActionError::LookupFailed),
    }
}

/// Picks the package named `"Claude"`, else one published by Anthropic (guard 7).
fn parse_package_family(raw: &str) -> Result<Option<String>, serde_json::Error> {
    let pkgs = parse_appx_packages(raw)?;
    let usable: Vec<&AppxPackage> = pkgs
        .iter()
        .filter(|p| {
            p.package_family_name
                .as_deref()
                .is_some_and(|s| !s.is_empty())
        })
        .collect();
    let picked = usable
        .iter()
        .find(|p| p.name.as_deref() == Some("Claude"))
        .or_else(|| {
            usable.iter().find(|p| {
                p.publisher
                    .as_deref()
                    .is_some_and(|pub_str| pub_str.to_ascii_lowercase().contains("anthropic"))
            })
        });
    Ok(picked.and_then(|p| p.package_family_name.clone()))
}

pub(super) fn lookup_package_family_live() -> Result<Option<String>, String> {
    let out = run_powershell(FAMILY_SCRIPT, LOOKUP_TIMEOUT_MS)?;
    parse_package_family(&out).map_err(|e| format!("unexpected Get-AppxPackage output: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const LOC: &str = r"C:\Program Files\WindowsApps\Claude_3.6556.2.0_x64__pzs8sxrjxfjjc";
    const EXE: &str =
        r"C:\Program Files\WindowsApps\Claude_3.6556.2.0_x64__pzs8sxrjxfjjc\app\Claude.exe";
    const OLD: &str = r"C:\Users\alex\AppData\Local\AnthropicClaude\claude.exe";
    const LOCAL: &str = r"C:\Users\alex\AppData\Local";
    const ANTHROPIC: &str = r#"CN="Anthropic, PBC", O="Anthropic, PBC", C=US"#;

    fn pkg_json(has_exe: bool) -> String {
        serde_json::json!([{
            "Name": "Claude",
            "InstallLocation": if has_exe { LOC } else { r"C:\gone" },
            "PackageFamilyName": "Claude_pzs8sxrjxfjjc"
        }])
        .to_string()
    }

    #[test]
    fn powershell_path_uses_system_root_never_bare_name() {
        let p = powershell_exe_path(Some(r"C:\Windows")).expect("valid");
        assert_eq!(
            p,
            PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
        );
        assert!(powershell_exe_path(None).is_err());
        assert!(powershell_exe_path(Some("   ")).is_err());
    }

    #[test]
    fn lookup_extracts_exe_and_family_with_15s_timeout() {
        let mut timeouts = Vec::new();
        let res = look_up_claude_app(
            |script, timeout_ms| {
                assert!(script.contains("Get-AppxPackage"));
                assert!(script.contains("PackageFamilyName"));
                timeouts.push(timeout_ms);
                Ok(pkg_json(true))
            },
            Some(LOCAL),
            |p| p == EXE,
        );
        assert_eq!(
            res,
            ClaudeLookup::Found {
                app: CachedClaude {
                    exe: EXE.to_string(),
                    family: Some("Claude_pzs8sxrjxfjjc".to_string()),
                },
                source: ClaudeSource::Lookup,
            }
        );
        assert_eq!(timeouts, vec![15_000]);
    }

    #[test]
    fn lookup_retries_once_on_timeout_and_distinguishes_failed_from_not_installed() {
        let mut calls = 0usize;
        let retried = look_up_claude_app(
            |_, _| {
                calls += 1;
                if calls == 1 {
                    return Err("timeout".to_string());
                }
                Ok(pkg_json(true))
            },
            Some(LOCAL),
            |p| p == EXE,
        );
        assert!(matches!(retried, ClaudeLookup::Found { .. }));
        assert_eq!(calls, 2);

        let mut fail_calls = 0usize;
        let failed = look_up_claude_app(
            |_, _| {
                fail_calls += 1;
                Err("timeout".to_string())
            },
            Some(LOCAL),
            |_| false,
        );
        assert_eq!(fail_calls, 2);
        assert_eq!(lookup_error(&failed), Some(ActionError::LookupFailed));

        // Even after two PowerShell failures, the old install fallback still works.
        let old_found =
            look_up_claude_app(|_, _| Err("timeout".to_string()), Some(LOCAL), |p| p == OLD);
        assert_eq!(
            old_found,
            ClaudeLookup::Found {
                app: CachedClaude {
                    exe: OLD.to_string(),
                    family: None,
                },
                source: ClaudeSource::OldInstall,
            }
        );

        // Completed lookup with no package or missing exe -> NotInstalled.
        for empty in ["[]", "", &pkg_json(false)] {
            let res = look_up_claude_app(|_, _| Ok(empty.to_string()), Some(LOCAL), |_| false);
            assert_eq!(res, ClaudeLookup::NotInstalled);
            assert_eq!(lookup_error(&res), Some(ActionError::NotInstalled));
        }
    }

    #[test]
    fn pick_claude_package_follows_guards_5_and_7() {
        let loc = r"C:\Program Files\WindowsApps\Claude_5.1.0.0_x64__pzs8sxrjxfjjc";
        let named = AppxPackage {
            name: Some("Claude".to_string()),
            publisher: Some(ANTHROPIC.to_string()),
            install_location: Some(loc.to_string()),
            package_family_name: Some("Claude_x".to_string()),
            executables: vec![r"bin\Claude.exe".to_string()],
        };
        let bin_exe = format!(r"{loc}\bin\Claude.exe");
        let app_exe = format!(r"{loc}\app\Claude.exe");

        assert_eq!(
            pick_claude_package(std::slice::from_ref(&named), |p| p == bin_exe),
            Some(CachedClaude {
                exe: bin_exe.clone(),
                family: Some("Claude_x".to_string()),
            })
        );

        let no_manifest = AppxPackage {
            executables: Vec::new(),
            ..named.clone()
        };
        assert_eq!(
            pick_claude_package(&[no_manifest], |p| p == app_exe),
            Some(CachedClaude {
                exe: app_exe.clone(),
                family: Some("Claude_x".to_string()),
            })
        );

        let renamed = AppxPackage {
            name: Some("AnthropicClaudeDesktop".to_string()),
            executables: vec![r"app\Claude.exe".to_string(), r"app\helper.exe".to_string()],
            ..named.clone()
        };
        assert_eq!(
            pick_claude_package(std::slice::from_ref(&renamed), |p| p == app_exe).map(|a| a.exe),
            Some(app_exe.clone())
        );

        let wrong_pub = AppxPackage {
            publisher: Some("CN=Someone Else".to_string()),
            ..renamed.clone()
        };
        assert_eq!(pick_claude_package(&[wrong_pub], |p| p == app_exe), None);

        let no_claude_exe = AppxPackage {
            executables: vec![r"app\helper.exe".to_string()],
            ..renamed.clone()
        };
        assert_eq!(
            pick_claude_package(&[no_claude_exe], |p| p == app_exe),
            None
        );

        // Exact Name == "Claude" wins over another Anthropic package.
        let other = AppxPackage {
            install_location: Some(r"C:\Other".to_string()),
            executables: vec![r"app\Claude.exe".to_string()],
            ..renamed
        };
        let picked = pick_claude_package(&[other, named], |p| {
            p == bin_exe || p == r"C:\Other\app\Claude.exe"
        });
        assert_eq!(picked.map(|a| a.exe), Some(bin_exe));
        assert_eq!(pick_claude_package(&[], |_| false), None);
    }

    #[test]
    fn find_claude_app_uses_cache_saves_on_change_and_ignores_save_error() {
        let old_app = CachedClaude {
            exe:
                r"C:\Program Files\WindowsApps\Claude_4.4212.0.0_x64__pzs8sxrjxfjjc\app\Claude.exe"
                    .to_string(),
            family: Some("Claude_pzs8sxrjxfjjc".to_string()),
        };
        let new_app = CachedClaude {
            exe:
                r"C:\Program Files\WindowsApps\Claude_4.16336.0.0_x64__pzs8sxrjxfjjc\app\Claude.exe"
                    .to_string(),
            family: Some("Claude_pzs8sxrjxfjjc".to_string()),
        };

        // Cache hit: no lookup, no save.
        let mut lookups = 0usize;
        let mut saved = Vec::new();
        let hit = find_claude_app(
            Some(&new_app),
            |p| p == new_app.exe,
            || {
                lookups += 1;
                ClaudeLookup::NotInstalled
            },
            |app| {
                saved.push(app.clone());
                Ok(())
            },
        );
        assert_eq!(
            hit,
            ClaudeLookup::Found {
                app: new_app.clone(),
                source: ClaudeSource::Cache,
            }
        );
        assert_eq!(lookups, 0);
        assert!(saved.is_empty());

        // Stale cache: looks up again and saves new path.
        let stale = find_claude_app(
            Some(&old_app),
            |p| p == new_app.exe,
            || ClaudeLookup::Found {
                app: new_app.clone(),
                source: ClaudeSource::Lookup,
            },
            |app| {
                saved.push(app.clone());
                Ok(())
            },
        );
        assert_eq!(
            stale,
            ClaudeLookup::Found {
                app: new_app.clone(),
                source: ClaudeSource::Lookup,
            }
        );
        assert_eq!(saved, vec![new_app.clone()]);

        // Failed save never fails the lookup.
        let save_err = find_claude_app(
            None,
            |_| false,
            || ClaudeLookup::Found {
                app: new_app.clone(),
                source: ClaudeSource::Lookup,
            },
            |_| Err("disk full".to_string()),
        );
        assert!(matches!(save_err, ClaudeLookup::Found { .. }));
    }

    #[test]
    fn stored_claude_version_fixtures_parse_packages_and_manifest() {
        let fixtures_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("test")
            .join("fixtures");
        let mut dirs: Vec<PathBuf> = fs::read_dir(&fixtures_root)
            .expect("test/fixtures should exist")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|n| n.starts_with("claude-"))
            })
            .collect();
        dirs.sort();
        assert!(!dirs.is_empty(), "expected claude-* fixture directories");

        for dir in dirs {
            let pkgs_raw =
                fs::read_to_string(dir.join("appx-packages.json")).expect("read appx-packages");
            let manifest_raw =
                fs::read_to_string(dir.join("manifest-applications.json")).expect("read manifest");
            let manifest: Value = serde_json::from_str(&manifest_raw).expect("parse manifest");
            let manifest_exes: Vec<String> = manifest["applications"]
                .as_array()
                .expect("applications array")
                .iter()
                .filter_map(|a| a["Executable"].as_str().map(str::to_string))
                .collect();

            let mut pkgs = parse_appx_packages(&pkgs_raw).expect("parse appx packages");
            for p in &mut pkgs {
                p.executables = manifest_exes.clone();
            }
            let loc = pkgs[0]
                .install_location
                .as_deref()
                .expect("InstallLocation");
            let expected = format!(r"{loc}\app\Claude.exe");
            let picked = pick_claude_package(&pkgs, |p| p.eq_ignore_ascii_case(&expected))
                .expect("fixture should resolve Claude.exe");
            assert!(picked.exe.eq_ignore_ascii_case(&expected));
            assert!(picked.family.is_some());
            assert_eq!(
                parse_package_family(&pkgs_raw).expect("parse family"),
                picked.family
            );
        }
    }
}
