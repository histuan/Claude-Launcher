// Native Windows clipboard access via windows-sys (no external crate, no browser clipboard permission).
use std::io;

/// Encodes text as NUL-terminated UTF-16 for Win32 CF_UNICODETEXT, stripping any embedded NULs.
pub fn encode_utf16_nul(text: &str) -> Vec<u16> {
    text.chars()
        .filter(|&c| c != '\0')
        .flat_map(|c| {
            let mut buf = [0u16; 2];
            let encoded = c.encode_utf16(&mut buf);
            let len = encoded.len();
            (0..len).map(move |i| buf[i])
        })
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(target_os = "windows")]
const CF_UNICODETEXT: u32 = 13;

/// The clipboard, open until this is dropped: no other program changes it in between.
#[cfg(target_os = "windows")]
struct ClipboardGuard;

#[cfg(target_os = "windows")]
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::System::DataExchange::CloseClipboard() };
    }
}

#[cfg(target_os = "windows")]
impl ClipboardGuard {
    /// Another program may hold it for a moment.
    fn open() -> io::Result<Self> {
        for attempt in 0..10 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let window = std::ptr::null_mut();
            if unsafe { windows_sys::Win32::System::DataExchange::OpenClipboard(window) } != 0 {
                return Ok(Self);
            }
        }
        Err(io::Error::last_os_error())
    }
}

/// Empties the clipboard when `ours` recognises the text on it. Anything else is left alone.
#[cfg(target_os = "windows")]
pub fn clear_if(ours: &dyn Fn(&str) -> bool) -> io::Result<()> {
    use windows_sys::Win32::System::DataExchange::{EmptyClipboard, GetClipboardData};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    let _clip = ClipboardGuard::open()?;
    let data = unsafe { GetClipboardData(CF_UNICODETEXT) };
    if data.is_null() {
        return Ok(());
    }
    let locked = unsafe { GlobalLock(data) } as *const u16;
    if locked.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the block is locked and owned by the clipboard, open above; the size comes from Windows.
    let text = unsafe {
        let units = std::slice::from_raw_parts(locked, GlobalSize(data) / size_of::<u16>());
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        let text = String::from_utf16_lossy(&units[..end]);
        GlobalUnlock(data);
        text
    };
    if ours(&text) && unsafe { EmptyClipboard() } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// What tells Windows to keep a copied text out of the clipboard history (Win+V) and of other devices.
#[cfg(target_os = "windows")]
const PRIVATE_FORMATS: [windows_sys::core::PCWSTR; 3] = [
    windows_sys::w!("ExcludeClipboardContentFromMonitorProcessing"),
    windows_sys::w!("CanIncludeInClipboardHistory"),
    windows_sys::w!("CanUploadToCloudClipboard"),
];

pub fn write_text(text: &str) -> io::Result<()> {
    write(text, false)
}

/// For text that must leave no copy behind once it is taken off the clipboard.
pub fn write_private_text(text: &str) -> io::Result<()> {
    write(text, true)
}

#[cfg(target_os = "windows")]
fn write(text: &str, private: bool) -> io::Result<()> {
    use windows_sys::Win32::System::DataExchange::{EmptyClipboard, RegisterClipboardFormatW};

    let wide = encode_utf16_nul(text);
    let _clip = ClipboardGuard::open()?;
    if unsafe { EmptyClipboard() } == 0 {
        return Err(io::Error::last_os_error());
    }
    // Before the text: if one of them fails, there is no text on the clipboard without it.
    if private {
        for name in PRIVATE_FORMATS {
            let format = unsafe { RegisterClipboardFormatW(name) };
            if format == 0 {
                return Err(io::Error::last_os_error());
            }
            put(format, &[0u16; 2])?; // a zero DWORD: no
        }
    }
    put(CF_UNICODETEXT, &wide)
}

/// Adds one format to the clipboard, which the caller has open.
#[cfg(target_os = "windows")]
fn put(format: u32, units: &[u16]) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows_sys::Win32::System::DataExchange::SetClipboardData;
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    let hmem: HGLOBAL = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(units)) };
    if hmem.is_null() {
        return Err(io::Error::last_os_error());
    }
    let free_with_last_error = || {
        let err = io::Error::last_os_error();
        unsafe { GlobalFree(hmem) };
        Err(err)
    };
    let locked = unsafe { GlobalLock(hmem) } as *mut u16;
    if locked.is_null() {
        return free_with_last_error();
    }
    unsafe {
        std::ptr::copy_nonoverlapping(units.as_ptr(), locked, units.len());
        GlobalUnlock(hmem);
    }
    // On success, the system owns `hmem` and must not be freed by us.
    if unsafe { SetClipboardData(format, hmem as HANDLE) }.is_null() {
        return free_with_last_error();
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn clear_if(_ours: &dyn Fn(&str) -> bool) -> io::Result<()> {
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn write(_text: &str, _private: bool) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Clipboard write is only supported on Windows",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_utf16_nul_handles_ascii_unicode_and_embedded_nul() {
        let ascii = encode_utf16_nul("hello\nworld");
        assert_eq!(ascii.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&ascii[..ascii.len() - 1]).unwrap(),
            "hello\nworld"
        );

        let unicode = encode_utf16_nul("Café 🚀\0tail");
        assert_eq!(unicode.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&unicode[..unicode.len() - 1]).unwrap(),
            "Café 🚀tail"
        );

        assert_eq!(encode_utf16_nul(""), vec![0]);
    }

    #[test]
    fn clipboard_does_not_depend_on_feature_modules() {
        let code = include_str!("clipboard.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(!code.contains("crate::"));
    }
}
