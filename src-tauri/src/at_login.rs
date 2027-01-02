// "Open when Windows starts" (1.2.0). The truth is the person's own Run key in the registry, never the launcher config:
// Task Manager and the uninstaller change it too.
use std::path::Path;

use tauri::AppHandle;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ,
    RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};

use crate::clipboard::encode_utf16_nul;

/// Where Windows keeps them, under HKEY_CURRENT_USER. Tests use other keys.
struct Keys<'a> {
    run: &'a str,
    /// Task Manager's own switch: a first byte that is odd means "disabled".
    approved: &'a str,
}

const KEYS: Keys = Keys {
    run: r"Software\Microsoft\Windows\CurrentVersion\Run",
    approved: r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
};

/// Value bytes, or None when it is missing, of another type or longer than any path.
fn read(key: &str, name: &str, kind: u32) -> Option<Vec<u8>> {
    let mut buffer = vec![0u8; 2048];
    let mut size = buffer.len() as u32;
    let (key, name) = (encode_utf16_nul(key), encode_utf16_nul(name));
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            kind,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    (code == ERROR_SUCCESS).then(|| {
        buffer.truncate(size as usize);
        buffer
    })
}

fn remove(key: &str, name: &str) -> Result<(), String> {
    let (key, name) = (encode_utf16_nul(key), encode_utf16_nul(name));
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) } {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        code => Err(format!("registry error {code}")),
    }
}

fn wide_bytes(text: &str) -> Vec<u8> {
    encode_utf16_nul(text)
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn text(bytes: &[u8]) -> String {
    let wide: Vec<u16> = bytes
        .as_chunks()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .take_while(|&unit| unit != 0)
        .collect();
    String::from_utf16_lossy(&wide)
}

fn command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// On only when Windows will start this very launcher: an entry left by another folder counts as off. Windows does not
/// tell upper from lower case in a path, and a process may be told its own with another drive letter.
fn is_on(keys: &Keys, name: &str, exe: &Path) -> bool {
    let wanted = wide_bytes(&command(exe).to_lowercase());
    read(keys.run, name, RRF_RT_REG_SZ)
        .is_some_and(|v| wide_bytes(&text(&v).to_lowercase()) == wanted)
        && read(keys.approved, name, RRF_RT_REG_BINARY)
            .and_then(|v| v.first().copied())
            .is_none_or(|first| first % 2 == 0)
}

fn set(keys: &Keys, name: &str, exe: &Path, on: bool) -> Result<(), String> {
    if !on {
        return remove(keys.run, name);
    }
    let data = wide_bytes(&command(exe));
    let (key, wide_name) = (encode_utf16_nul(keys.run), encode_utf16_nul(name));
    let code = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            wide_name.as_ptr(),
            REG_SZ,
            data.as_ptr().cast(),
            data.len() as u32,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(format!("registry error {code}"));
    }
    // The person asked for it here, so an older "disabled" in Task Manager no longer counts.
    remove(keys.approved, name)
}

/// The installer removes the value with the product's name on uninstall, so that is the name used.
fn entry(app: &AppHandle) -> Result<(String, std::path::PathBuf), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok((app.package_info().name.clone(), exe))
}

#[tauri::command(async)]
pub fn get_at_login(app: AppHandle) -> Result<bool, String> {
    let (name, exe) = entry(&app)?;
    Ok(is_on(&KEYS, &name, &exe))
}

#[tauri::command(async)]
pub fn set_at_login(app: AppHandle, on: bool) -> Result<(), String> {
    let (name, exe) = entry(&app)?;
    set(&KEYS, &name, &exe, on)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{RegDeleteTreeW, REG_BINARY};

    /// A key of its own, gone at the end even when the test fails.
    struct TestKey(String);
    impl Drop for TestKey {
        fn drop(&mut self) {
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, encode_utf16_nul(&self.0).as_ptr()) };
        }
    }

    fn write(key: &str, name: &str, kind: u32, data: &[u8]) {
        let (key, name) = (encode_utf16_nul(key), encode_utf16_nul(name));
        let code = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                kind,
                data.as_ptr().cast(),
                data.len() as u32,
            )
        };
        assert_eq!(code, ERROR_SUCCESS);
    }

    #[test]
    fn turns_on_and_off_and_respects_task_manager() {
        let root = TestKey(format!(
            r"Software\multi-account-launcher-test-{}",
            std::process::id()
        ));
        let (run, approved) = (format!(r"{}\Run", root.0), format!(r"{}\Approved", root.0));
        let keys = Keys {
            run: &run,
            approved: &approved,
        };
        let exe = Path::new(r"C:\Users\John Doe\Launcher\launcher.exe");

        assert!(!is_on(&keys, "Launcher", exe), "nothing there yet");
        set(&keys, "Launcher", exe, false).expect("turning off what is off");
        set(&keys, "Launcher", exe, true).unwrap();
        assert!(is_on(&keys, "Launcher", exe));
        assert_eq!(
            read(&run, "Launcher", RRF_RT_REG_SZ),
            Some(wide_bytes(
                "\"C:\\Users\\John Doe\\Launcher\\launcher.exe\""
            )),
            "quoted: the path has a space"
        );
        assert!(
            is_on(
                &keys,
                "Launcher",
                Path::new(r"c:\users\john doe\launcher\Launcher.exe")
            ),
            "the same file with other letter case"
        );
        assert!(
            !is_on(&keys, "Launcher", Path::new(r"D:\Old\launcher.exe")),
            "an entry of another folder"
        );

        write(&approved, "Launcher", REG_BINARY, &[3, 0, 0, 0]);
        assert!(!is_on(&keys, "Launcher", exe), "disabled in Task Manager");
        write(&approved, "Launcher", REG_BINARY, &[2, 0, 0, 0]);
        assert!(is_on(&keys, "Launcher", exe), "enabled again there");
        write(&approved, "Launcher", REG_BINARY, &[3, 0, 0, 0]);
        set(&keys, "Launcher", exe, true).unwrap();
        assert!(is_on(&keys, "Launcher", exe), "turned on here wins");

        set(&keys, "Launcher", exe, false).unwrap();
        assert!(!is_on(&keys, "Launcher", exe));
        assert_eq!(read(&run, "Launcher", RRF_RT_REG_SZ), None);
    }
}
