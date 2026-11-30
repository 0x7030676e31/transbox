//! A dark title bar matching the window. The toolkit's dark theme alone can
//! leave white text on a light bar, so set the documented attributes directly.
use super::theme;
use eframe::egui::Color32;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};

pub fn darken(window: &impl HasWindowHandle) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    // COLORREF is 0x00BBGGRR.
    let colorref = |color: Color32| u32::from_le_bytes([color.r(), color.g(), color.b(), 0]);
    // Colours need Windows 11; earlier versions reject them and keep the dark mode.
    for (attribute, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, 1),
        (DWMWA_CAPTION_COLOR, colorref(theme::BACKGROUND)),
        (DWMWA_TEXT_COLOR, colorref(theme::TEXT)),
    ] {
        // SAFETY: the handle belongs to the live window, and every attribute
        // takes a four-byte value that outlives the call.
        unsafe {
            DwmSetWindowAttribute(
                handle.hwnd.get() as _,
                attribute as u32,
                (&raw const value).cast(),
                size_of_val(&value) as u32,
            );
        }
    }
}
