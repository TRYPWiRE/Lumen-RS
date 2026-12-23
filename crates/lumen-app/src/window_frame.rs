//! The window's own frame on Windows (the thin border around it and its corners), coloured from the theme so
//! nothing of the system's white or grey frame shows. Lumen draws its own title bar (see `menus::menu_bar`);
//! this covers what Windows itself still draws around a borderless window.
//!
//! Windows 11 gets rounded corners and a border in the theme's colour. On Windows 10 (and Linux) Windows draws
//! nothing there, so Lumen paints a 1px outline itself; `apply` says which.

use egui::Color32;

/// Colour the system frame from the theme. Returns true when Windows draws the border (Windows 11), so Lumen
/// shouldn't paint its own outline as well.
#[cfg(windows)]
#[allow(unsafe_code)] // the one Windows call that colours the frame (Lumen denies unsafe code everywhere else)
pub fn apply(frame: &eframe::Frame, dark: bool, border: Color32, caption: Color32, text: Color32) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(hwnd: isize, attribute: u32, value: *const core::ffi::c_void, size: u32) -> i32;
    }
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_CAPTION_COLOR: u32 = 35;
    const DWMWA_TEXT_COLOR: u32 = 36;
    const DWMWCP_ROUND: u32 = 2;

    let Ok(handle) = frame.window_handle() else { return false };
    let RawWindowHandle::Win32(w) = handle.as_raw() else { return false };
    let hwnd = w.hwnd.get();
    let set = |attribute: u32, value: u32| -> bool {
        // SAFETY: a live window handle from eframe, and a 4-byte value as each of these attributes takes
        unsafe { DwmSetWindowAttribute(hwnd, attribute, &value as *const u32 as *const core::ffi::c_void, 4) == 0 }
    };
    // COLORREF is 0x00BBGGRR
    let colorref = |c: Color32| c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16;
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
    // (only seen if Windows ever shows its own caption, e.g. in some snap animations)
    set(DWMWA_CAPTION_COLOR, colorref(caption));
    set(DWMWA_TEXT_COLOR, colorref(text));
    let rounded = set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
    let bordered = set(DWMWA_BORDER_COLOR, colorref(border));
    rounded && bordered
}

#[cfg(not(windows))]
pub fn apply(_frame: &eframe::Frame, _dark: bool, _border: Color32, _caption: Color32, _text: Color32) -> bool {
    false
}

/// Is the V key held down right now? egui drops Ctrl+V entirely when the clipboard holds a picture rather than
/// text (no paste event, no key press), so on Windows Lumen asks the keyboard directly.
#[cfg(windows)]
#[allow(unsafe_code)] // one read-only Windows call
pub fn v_key_down() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    // SAFETY: takes a virtual-key code and only reads the keyboard state
    unsafe { (GetAsyncKeyState(0x56) as u16) & 0x8000 != 0 }
}

#[cfg(not(windows))]
pub fn v_key_down() -> bool {
    false
}
