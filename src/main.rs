// Hide the console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod clock;
mod config;
mod engine;
mod gps;
mod maidenhead;
mod nmea;
mod ntp;
mod state;
mod tray;
mod ubx;

use eframe::egui;
use std::sync::Arc;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();

    // Privileged helper mode for macOS / Linux: `gps-time-sync --adjust-by <ns>` (run via sudo).
    if args.get(1).map(String::as_str) == Some(clock::HELPER_FLAG) {
        clock::run_helper(&args);
    }

    // Linux: Wayland doesn't let apps hide/show their own windows. If XWayland is
    // available, run under X11 so hide-to-tray works. Done before any threads start.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var_os("DISPLAY").is_some() {
        unsafe { std::env::remove_var("WAYLAND_DISPLAY") };
    }

    let settings = config::Settings::load();
    let start_visible = !(settings.start_hidden || args.iter().any(|a| a == "--hidden"));

    let (rgba, w, h) = tray::icon_rgba(tray::Health::GpsLocked.rgb(), 64);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("GPS Time Sync")
            .with_inner_size([600.0, 820.0])
            .with_min_inner_size([360.0, 240.0])
            .with_visible(start_visible)
            .with_icon(Arc::new(egui::IconData {
                rgba,
                width: w,
                height: h,
            })),
        ..Default::default()
    };

    eframe::run_native(
        "GPS Time Sync",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, settings, start_visible)))),
    )
}
