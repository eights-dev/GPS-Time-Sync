//! The application icon (window, taskbar, macOS Dock): the tray icon's design rendered at
//! full resolution. Source images are in `assets/` (icon.ico / icon.icns / PNGs).

use eframe::egui;

const ICON_PNG: &[u8] = include_bytes!("../assets/icon-256.png");

/// Icon for the window, the Linux/X11 taskbar and the macOS Dock (eframe applies it).
pub fn window_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(ICON_PNG).unwrap_or_else(|_| {
        let (rgba, width, height) = crate::tray::icon_rgba(crate::tray::Health::GpsLocked.rgb(), 64);
        egui::IconData { rgba, width, height }
    })
}

/// Windows: set the large (taskbar / Alt-Tab) and small (title bar) icons on the window
/// right away, from the icon embedded in the .exe by build.rs. eframe only manages this
/// once its window is the active one, which an elevated (UAC) launch often isn't.
#[cfg(windows)]
pub fn apply_native(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON,
        SendMessageW, WM_SETICON,
    };

    let Ok(handle) = cc.window_handle() else { return };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return;
    };
    let hwnd = win.hwnd.get() as *mut core::ffi::c_void;
    // SAFETY: plain Win32 calls on our own window; the icon resource (ID 1) is part of this .exe.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        for (which, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            let px = GetSystemMetrics(metric);
            // MAKEINTRESOURCEW(1)
            let icon = LoadImageW(module, 1 as *const u16, IMAGE_ICON, px, px, LR_DEFAULTCOLOR);
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, which as usize, icon as isize);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn apply_native(_cc: &eframe::CreationContext<'_>) {}
