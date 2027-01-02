// Copy diagnostics context & clipboard write commands.
// The redaction and report formatting stay in pure TypeScript (src/core/diagnostics.ts) via tauriBridge.ts.
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::accounts::{self, AccountsState};
use crate::claude::{self, ClaudeLookup};
use crate::clipboard;
use crate::log::TimingsLog;
use crate::store::{ClaudeCheck, ConfigStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DiagnosticsAccountState {
    SignedIn,
    SignedOut,
    Checking,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsAccountContext {
    pub label: Option<String>,
    pub state: DiagnosticsAccountState,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsPaths {
    pub claude_exe: Option<String>,
    pub main_profile: Option<String>,
    pub extra_profiles: String,
    pub log: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub struct DiagnosticsEnv {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub localappdata: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appdata: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub userprofile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsContext {
    pub launcher_version: String,
    pub found_claude_exe: Option<String>,
    pub windows_version: String,
    pub accounts: Vec<DiagnosticsAccountContext>,
    pub paths: DiagnosticsPaths,
    pub log: String,
    pub env: DiagnosticsEnv,
    pub personal: Vec<String>,
    pub claude_check: Option<ClaudeCheck>,
    pub detection_unsure: bool,
    pub simulated: bool,
}

/// Maps config's `signedIn` to a diagnostics state until Step 5 adds live cookie checks.
/// Never claims "signedIn" when `signedIn` is `None`.
pub fn account_state(signed_in: Option<bool>) -> DiagnosticsAccountState {
    match signed_in {
        Some(true) => DiagnosticsAccountState::SignedIn,
        Some(false) => DiagnosticsAccountState::SignedOut,
        None => DiagnosticsAccountState::Unknown,
    }
}

/// Formats the Windows edition name and kernel version matching Node's `${os.version()} ${os.release()}`.
/// Windows 11 still keeps "Windows 10 ..." in the registry ProductName; build >= 22000 maps it to "Windows 11".
pub fn format_windows_version(
    product_name: Option<&str>,
    major: u32,
    minor: u32,
    build: u32,
) -> String {
    let raw_name = product_name.map(str::trim).filter(|s| !s.is_empty());
    let name = match raw_name {
        Some(n) if major == 10 && build >= 22_000 => {
            if let Some(rest) = n.strip_prefix("Windows 10") {
                format!("Windows 11{rest}")
            } else {
                n.to_string()
            }
        }
        Some(n) => n.to_string(),
        None if major == 10 && build >= 22_000 => "Windows 11".to_string(),
        None => format!("Windows {major}"),
    };
    format!("{name} {major}.{minor}.{build}")
}

#[cfg(target_os = "windows")]
mod win {
    use std::mem::size_of;
    use std::ptr;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};

    #[repr(C)]
    #[allow(non_snake_case)]
    struct OsVersionInfoW {
        dwOSVersionInfoSize: u32,
        dwMajorVersion: u32,
        dwMinorVersion: u32,
        dwBuildNumber: u32,
        dwPlatformId: u32,
        szCSDVersion: [u16; 128],
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(lp_version_information: *mut OsVersionInfoW) -> i32;
    }

    fn rtl_version() -> Option<(u32, u32, u32)> {
        let mut info = OsVersionInfoW {
            dwOSVersionInfoSize: size_of::<OsVersionInfoW>() as u32,
            dwMajorVersion: 0,
            dwMinorVersion: 0,
            dwBuildNumber: 0,
            dwPlatformId: 0,
            szCSDVersion: [0; 128],
        };
        let status = unsafe { RtlGetVersion(&mut info) };
        if status == 0 {
            Some((info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber))
        } else {
            None
        }
    }

    fn registry_product_name() -> Option<String> {
        let subkey: Vec<u16> = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let value: Vec<u16> = "ProductName"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        let mut bytes: u32 = 0;
        let first = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut bytes,
            )
        };
        if first != ERROR_SUCCESS || bytes < 2 {
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
        let second = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                buf.as_mut_ptr() as *mut _,
                &mut bytes,
            )
        };
        if second != ERROR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let text = String::from_utf16_lossy(&buf[..len]).trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    pub fn windows_version() -> String {
        let name = registry_product_name();
        match rtl_version() {
            Some((major, minor, build)) => {
                super::format_windows_version(name.as_deref(), major, minor, build)
            }
            None => name.unwrap_or_else(|| "Windows".to_string()),
        }
    }
}

#[cfg(target_os = "windows")]
pub use win::windows_version;

#[cfg(not(target_os = "windows"))]
pub fn windows_version() -> String {
    std::env::consts::OS.to_string()
}

fn push_personal(out: &mut Vec<String>, value: Option<String>) {
    if let Some(text) = value {
        let trimmed = text.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
}

#[tauri::command(async)]
pub fn get_diagnostics_context(
    app: AppHandle,
    store: State<'_, ConfigStore>,
    accounts: State<'_, AccountsState>,
    log: State<'_, TimingsLog>,
) -> DiagnosticsContext {
    let found = accounts::find_claude_logged(&store, &log);
    let found_claude_exe = match found {
        ClaudeLookup::Found { app: found_app, .. } => Some(found_app.exe),
        _ => None,
    };

    let cfg = store.current();
    let running = accounts.last_running();
    let checks = accounts.card_checks(&cfg.accounts, &running);
    let unknown = accounts.unknown_accounts(&cfg.accounts);
    let account_rows = cfg
        .accounts
        .iter()
        .map(|a| {
            let state = if a.profile_dir.is_none() {
                account_state(a.signed_in)
            } else if checks.checking.iter().any(|id| id == &a.id) {
                DiagnosticsAccountState::Checking
            } else if checks.signed_out.iter().any(|id| id == &a.id) {
                DiagnosticsAccountState::SignedOut
            } else if unknown.iter().any(|id| id == &a.id) {
                DiagnosticsAccountState::Unknown
            } else {
                DiagnosticsAccountState::SignedIn
            };
            DiagnosticsAccountContext {
                label: a.label.clone(),
                state,
                running: running.iter().any(|id| id == &a.id),
            }
        })
        .collect();

    let userprofile = std::env::var("USERPROFILE").ok();
    let extra_profiles = userprofile
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|home| claude::win32_join(home, "ClaudeProfiles"))
        .unwrap_or_else(|| "ClaudeProfiles".to_string());

    let mut personal = Vec::new();
    push_personal(&mut personal, cfg.greeting_name.clone());
    push_personal(&mut personal, cfg.windows_name.clone());
    push_personal(&mut personal, accounts.cached_windows_name());
    for account in cfg.all_accounts() {
        push_personal(&mut personal, account.email.clone());
        push_personal(&mut personal, account.real_name.clone());
    }

    let log_text = log.read_text();

    DiagnosticsContext {
        launcher_version: app.package_info().version.to_string(),
        found_claude_exe,
        windows_version: windows_version(),
        accounts: account_rows,
        paths: DiagnosticsPaths {
            claude_exe: cfg.claude_app.map(|c| c.exe),
            main_profile: accounts.main_profile(),
            extra_profiles,
            log: store.timings_log_path(),
        },
        log: log_text,
        env: DiagnosticsEnv {
            localappdata: std::env::var("LOCALAPPDATA").ok(),
            appdata: std::env::var("APPDATA").ok(),
            userprofile,
            username: std::env::var("USERNAME").ok(),
        },
        personal,
        claude_check: accounts.latest_claude_check().or(cfg.claude_check),
        detection_unsure: accounts.detection_unsure(),
        simulated: false,
    }
}

#[tauri::command(async)]
pub fn write_diagnostics_clipboard(log: State<'_, TimingsLog>, text: String) -> bool {
    match clipboard::write_text(&text) {
        Ok(()) => {
            log.write("diagnostics: copied to the clipboard");
            true
        }
        Err(err) => {
            eprintln!("Could not copy the diagnostics: {err}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_state_never_claims_signed_in_when_unknown() {
        assert_eq!(account_state(Some(true)), DiagnosticsAccountState::SignedIn);
        assert_eq!(
            account_state(Some(false)),
            DiagnosticsAccountState::SignedOut
        );
        assert_eq!(account_state(None), DiagnosticsAccountState::Unknown);
    }

    #[test]
    fn format_windows_version_maps_windows_11_and_keeps_windows_10() {
        assert_eq!(
            format_windows_version(Some("Windows 10 Home Single Language"), 10, 0, 26_300),
            "Windows 11 Home Single Language 10.0.26300"
        );
        assert_eq!(
            format_windows_version(Some("Windows 10 Pro"), 10, 0, 22_000),
            "Windows 11 Pro 10.0.22000"
        );
        assert_eq!(
            format_windows_version(Some("Windows 10 Pro"), 10, 0, 19_045),
            "Windows 10 Pro 10.0.19045"
        );
        assert_eq!(
            format_windows_version(None, 10, 0, 26_100),
            "Windows 11 10.0.26100"
        );
        assert_eq!(
            format_windows_version(None, 10, 0, 19_045),
            "Windows 10 10.0.19045"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn live_windows_version_contains_name_and_build_number() {
        let ver = windows_version();
        assert!(ver.starts_with("Windows "), "unexpected version: {ver}");
        assert!(
            ver.split_whitespace()
                .last()
                .is_some_and(|build| build.split('.').count() == 3),
            "expected major.minor.build suffix in: {ver}"
        );
    }

    #[test]
    fn diagnostics_env_serializes_with_uppercase_windows_var_names() {
        let env = DiagnosticsEnv {
            localappdata: Some(r"C:\Users\johnd\AppData\Local".to_string()),
            appdata: Some(r"C:\Users\johnd\AppData\Roaming".to_string()),
            userprofile: Some(r"C:\Users\johnd".to_string()),
            username: Some("johnd".to_string()),
        };
        let value = serde_json::to_value(env).expect("serialize env");
        assert_eq!(value["LOCALAPPDATA"], r"C:\Users\johnd\AppData\Local");
        assert_eq!(value["APPDATA"], r"C:\Users\johnd\AppData\Roaming");
        assert_eq!(value["USERPROFILE"], r"C:\Users\johnd");
        assert_eq!(value["USERNAME"], "johnd");
    }
}
