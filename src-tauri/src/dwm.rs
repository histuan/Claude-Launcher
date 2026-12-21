#[cfg(target_os = "windows")]
pub fn style_titlebar(
    window: &tauri::WebviewWindow,
    dark: bool,
    bg_rgb: (u8, u8, u8),
    text_rgb: (u8, u8, u8),
) {
    use std::mem::size_of;
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    };

    let Ok(hwnd) = window.hwnd() else { return };
    let dark_val: i32 = if dark { 1 } else { 0 };
    // COLORREF uses 0x00BBGGRR order.
    let caption: u32 = ((bg_rgb.2 as u32) << 16) | ((bg_rgb.1 as u32) << 8) | (bg_rgb.0 as u32);
    let text: u32 = ((text_rgb.2 as u32) << 16) | ((text_rgb.1 as u32) << 8) | (text_rgb.0 as u32);

    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd.0 as _,
            DWMWA_USE_IMMERSIVE_DARK_MODE as _,
            &dark_val as *const i32 as *const _,
            size_of::<i32>() as u32,
        );
        // On Windows 10 these two attributes return an HRESULT error (safely ignored); on Windows 11 they paint the bar.
        let _ = DwmSetWindowAttribute(
            hwnd.0 as _,
            DWMWA_CAPTION_COLOR as _,
            &caption as *const u32 as *const _,
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd.0 as _,
            DWMWA_TEXT_COLOR as _,
            &text as *const u32 as *const _,
            size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn style_titlebar(
    _window: &tauri::WebviewWindow,
    _dark: bool,
    _bg_rgb: (u8, u8, u8),
    _text_rgb: (u8, u8, u8),
) {
}
