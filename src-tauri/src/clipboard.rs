// Native Windows clipboard access via windows-sys (no external crate, no browser clipboard permission).
// Step 4 uses write_text for Copy diagnostics; Step 8 will extend this module with read_text and clear_if_matches.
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
pub fn write_text(text: &str) -> io::Result<()> {
    use std::mem::size_of;
    use std::ptr;
    use std::thread;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    const CF_UNICODETEXT: u32 = 13;
    const OPEN_RETRIES: usize = 10;
    const OPEN_RETRY_DELAY: Duration = Duration::from_millis(15);

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    let wide = encode_utf16_nul(text);
    let byte_len = wide.len().checked_mul(size_of::<u16>()).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "Clipboard text is too large")
    })?;

    let mut opened = false;
    for attempt in 0..OPEN_RETRIES {
        if unsafe { OpenClipboard(ptr::null_mut()) } != 0 {
            opened = true;
            break;
        }
        if attempt + 1 < OPEN_RETRIES {
            thread::sleep(OPEN_RETRY_DELAY);
        }
    }
    if !opened {
        return Err(io::Error::last_os_error());
    }
    let _clip = ClipboardGuard;

    if unsafe { EmptyClipboard() } == 0 {
        return Err(io::Error::last_os_error());
    }

    let hmem: HGLOBAL = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) };
    if hmem.is_null() {
        return Err(io::Error::last_os_error());
    }

    let locked = unsafe { GlobalLock(hmem) } as *mut u16;
    if locked.is_null() {
        let err = io::Error::last_os_error();
        unsafe {
            GlobalFree(hmem);
        }
        return Err(err);
    }

    unsafe {
        ptr::copy_nonoverlapping(wide.as_ptr(), locked, wide.len());
        GlobalUnlock(hmem);
    }

    // On success, the system owns `hmem` and must not be freed by us.
    let set_res = unsafe { SetClipboardData(CF_UNICODETEXT, hmem as HANDLE) };
    if set_res.is_null() {
        let err = io::Error::last_os_error();
        unsafe {
            GlobalFree(hmem);
        }
        return Err(err);
    }

    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn write_text(_text: &str) -> io::Result<()> {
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
