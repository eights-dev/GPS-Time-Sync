//! System tray (Windows), menu bar (macOS) or StatusNotifier (Linux) icon.

use std::sync::mpsc::Sender;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCmd {
    Toggle,
    SyncNow,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    GpsLocked,
    NtpFallback,
    Problem,
}

impl Health {
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Health::GpsLocked => [46, 160, 67],
            Health::NtpFallback => [222, 150, 20],
            Health::Problem => [200, 50, 50],
        }
    }
}

pub struct Tray {
    icon: TrayIcon,
    health: Health,
    tooltip: String,
}

impl Tray {
    /// Must be called on the main thread after the event loop has started
    /// (i.e. from eframe's app-creation closure) for macOS / Windows.
    pub fn create(ctx: eframe::egui::Context, tx: Sender<TrayCmd>) -> Result<Self, String> {
        let toggle = MenuItem::new("Show / Hide window", true, None);
        let sync = MenuItem::new("Correct clock now", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&toggle, &sync, &PredefinedMenuItem::separator(), &quit])
            .map_err(|e| e.to_string())?;

        let (toggle_id, sync_id, quit_id) = (toggle.id().clone(), sync.id().clone(), quit.id().clone());

        // Handlers run on whatever thread the platform uses; they forward a command and wake
        // eframe, whose `App::logic` runs even while the window is hidden.
        {
            let tx = tx.clone();
            let ctx = ctx.clone();
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
                let cmd = if e.id == toggle_id {
                    TrayCmd::Toggle
                } else if e.id == sync_id {
                    TrayCmd::SyncNow
                } else if e.id == quit_id {
                    TrayCmd::Quit
                } else {
                    return;
                };
                let _ = tx.send(cmd);
                ctx.request_repaint();
            })));
        }
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                let _ = tx.send(TrayCmd::Toggle);
                ctx.request_repaint();
            }
        }));

        let health = Health::Problem;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false) // left click toggles the window; right click opens the menu
            .with_tooltip("GPS Time Sync")
            .with_icon(make_icon(health))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            icon,
            health,
            tooltip: String::new(),
        })
    }

    pub fn update(&mut self, health: Health, tooltip: &str) {
        if health != self.health {
            let _ = self.icon.set_icon(Some(make_icon(health)));
            self.health = health;
        }
        if tooltip != self.tooltip {
            let _ = self.icon.set_tooltip(Some(tooltip));
            self.tooltip = tooltip.to_string();
        }
    }
}

fn make_icon(h: Health) -> Icon {
    let (rgba, w, hgt) = icon_rgba(h.rgb(), 32);
    Icon::from_rgba(rgba, w, hgt).expect("valid icon")
}

/// A filled disc with a white "satellite crosshair", drawn with simple anti-aliasing.
pub fn icon_rgba(rgb: [u8; 3], size: u32) -> (Vec<u8>, u32, u32) {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let c = size as f32 / 2.0;
    let r = c - 1.0;
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let d = (fx * fx + fy * fy).sqrt();
            let cover = (r - d + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let ring = ((d - r * 0.55).abs() < size as f32 * 0.05) as u8 as f32;
            let cross = ((fx.abs() < size as f32 * 0.045) || (fy.abs() < size as f32 * 0.045)) && d < r * 0.85;
            let dot = d < size as f32 * 0.11;
            let white = ring > 0.0 || cross || dot;
            let px = if white { [255, 255, 255] } else { rgb };
            let i = ((y * size + x) * 4) as usize;
            out[i..i + 3].copy_from_slice(&px);
            out[i + 3] = (cover * 255.0) as u8;
        }
    }
    (out, size, size)
}
