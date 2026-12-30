use crate::config::Settings;
use crate::engine::fmt_offset;
use crate::state::{Conn, Constellation, FT8_TARGET_MS, STEP_THRESHOLD_NS, Shared, SharedRef, lock};
use crate::tray::{Health, Tray, TrayCmd};
use crate::{engine, geo, gps, maidenhead};
use chrono::Utc;
use eframe::egui::{self, Color32, RichText};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MIN_LOG_H: f32 = 110.0;
const BAUDS: [u32; 7] = [4800, 9600, 19200, 38400, 57600, 115200, 230400];
const OK: Color32 = Color32::from_rgb(46, 160, 67);
const WARN: Color32 = Color32::from_rgb(222, 150, 20);
const BAD: Color32 = Color32::from_rgb(210, 60, 60);

pub struct App {
    shared: SharedRef,
    tray: Option<Tray>,
    tray_rx: Receiver<TrayCmd>,
    visible: bool,
    edit: Settings,
    ports: Vec<String>,
    last_tray_update: Instant,
    /// Log joined into one string, rebuilt only when the log changes (one cached text layout
    /// instead of up to 1000 labels per frame).
    log_text: (u64, String),
    /// Height given to the log box; it grows to fill the window so there's no dead space.
    log_h: f32,
    /// Content height last frame, to fit the window when sections are collapsed/expanded.
    last_content_h: f32,
    /// Open state of [satellites, clock sync, settings, log] last frame.
    last_open: Option<[bool; 5]>,
    /// A section was opened/closed: fit the window once its animation finishes.
    fit_pending: bool,
    /// Satellite panel layout (stacked when narrow), with hysteresis.
    sats_stacked: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, visible: bool) -> Self {
        let ctx = cc.egui_ctx.clone();
        crate::app_icon::apply_native(cc);
        let shared: SharedRef = Arc::new(Mutex::new(Shared::new(settings.clone())));
        lock(&shared).log(format!(
            "Started. Settings: {}",
            Settings::path()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(none)".into())
        ));

        let (tx, tray_rx) = channel();
        let tray = match Tray::create(ctx.clone(), tx) {
            Ok(t) => Some(t),
            Err(e) => {
                lock(&shared).log(format!("Tray icon unavailable: {e}"));
                None
            }
        };
        // Never leave the user with an invisible app and no tray icon.
        let visible = if tray.is_none() && !visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            true
        } else {
            visible
        };

        crate::state::set_ui_visible(visible);
        gps::spawn(shared.clone(), ctx.clone());
        engine::spawn(shared.clone(), ctx);

        Self {
            shared,
            tray,
            tray_rx,
            visible,
            edit: settings,
            ports: gps::list_ports(),
            last_tray_update: Instant::now() - Duration::from_secs(10),
            log_text: (u64::MAX, String::new()),
            log_h: MIN_LOG_H,
            last_content_h: 0.0,
            last_open: None,
            fit_pending: false,
            sats_stacked: false,
        }
    }

    fn set_visible(&mut self, ctx: &egui::Context, v: bool) {
        self.visible = v;
        crate::state::set_ui_visible(v);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(v));
        if v {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn quit(&mut self) {
        let _ = lock(&self.shared).settings.save();
        crate::clock::release(); // Windows: give the clock rate back to the system
        self.tray.take(); // drop → removes the icon cleanly (no ghost icon on Windows)
        std::process::exit(0);
    }

    /// Push edited settings to the worker threads and persist them.
    fn commit_settings(&mut self) {
        let mut s = lock(&self.shared);
        if s.settings == self.edit {
            return;
        }
        if s.settings.interval_min != self.edit.interval_min {
            // A shorter interval takes effect right away; a longer one after the next correction.
            let latest = Instant::now() + Duration::from_secs(self.edit.interval_min as u64 * 60);
            s.next_sync = s.next_sync.min(latest);
        }
        if s.settings.auto_sync != self.edit.auto_sync && self.edit.auto_sync {
            s.next_sync = Instant::now() + Duration::from_secs(2);
        }
        s.settings = self.edit.clone();
        if let Err(e) = s.settings.save() {
            s.log(format!("Could not save settings: {e}"));
        }
    }

    fn health_and_tooltip(s: &Shared) -> (Health, String) {
        let grid = match (s.gps.lat, s.gps.lon) {
            (Some(la), Some(lo)) if s.gps.valid_fix => maidenhead::locator6(la, lo).unwrap_or_default(),
            _ => "------".into(),
        };
        let (health, state) = if s.gps.locked() {
            (Health::GpsLocked, "GPS locked")
        } else if s.settings.ntp_fallback {
            (Health::NtpFallback, "No GPS lock – NTP fallback")
        } else {
            (Health::Problem, "No GPS lock")
        };
        let health = match &s.last_sync {
            Some(r) if !r.ok && health != Health::GpsLocked => Health::Problem,
            _ => health,
        };
        let last = match &s.last_sync {
            Some(r) => match (r.source, r.offset_ns, r.ok) {
                (Some(src), Some(off), true) => {
                    format!("\nLast sync {} via {src} ({})", r.at.format("%H:%M"), fmt_offset(off))
                }
                _ => format!("\nLast sync {} failed", r.at.format("%H:%M")),
            },
            None => String::new(),
        };
        (health, format!("GPS Time Sync\n{grid} · {state}{last}"))
    }
}

impl eframe::App for App {
    /// Runs every frame *and* while the window is hidden (woken by tray events / repaint requests).
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        crate::clock::release();
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(cmd) = self.tray_rx.try_recv() {
            match cmd {
                TrayCmd::Toggle => {
                    let v = !self.visible;
                    self.set_visible(ctx, v);
                }
                TrayCmd::SyncNow => lock(&self.shared).request_sync = true,
                TrayCmd::Quit => self.quit(),
            }
        }

        // Closing the window hides it to the tray; "Quit" really exits.
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.tray.is_some() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.set_visible(ctx, false);
            } else {
                let _ = lock(&self.shared).settings.save();
            }
        }

        if self.last_tray_update.elapsed() >= Duration::from_secs(if self.visible { 2 } else { 5 }) {
            self.last_tray_update = Instant::now();
            let (h, tip) = Self::health_and_tooltip(&lock(&self.shared));
            if let Some(t) = &mut self.tray {
                t.update(h, &tip);
            }
        }
        // Visible: 2 Hz for the clock display. Hidden: only the tray tooltip needs refreshing.
        ctx.request_repaint_after(Duration::from_millis(if self.visible { 500 } else { 5000 }));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Footer pinned to the bottom edge so it's always reachable at any window size.
        egui::Panel::bottom("footer").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = match (&self.tray, cfg!(windows)) {
                    (Some(_), true) => "Hide to system tray",
                    (Some(_), false) => "Hide to menu bar",
                    (None, _) => "Minimize",
                };
                if ui.button(label).clicked() {
                    if self.tray.is_some() {
                        self.set_visible(&ctx, false);
                    } else {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                }
                if ui.button("Quit").clicked() {
                    self.quit();
                }
            });
        });
        egui::CentralPanel::default().show(ui, |ui| {
            let view_h = ui.available_height();
            let out = egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.status_ui(ui);
                ui.add_space(4.0);
                let sats = self.sats_ui(ui);
                ui.add_space(4.0);
                let beam = self.beam_ui(ui);
                ui.add_space(4.0);
                let sync = self.sync_ui(ui);
                ui.add_space(4.0);
                let settings = self.settings_ui(ui);
                ui.add_space(4.0);
                let log = self.log_ui(ui);
                // Real content extent (min_rect would report at least the viewport height).
                (
                    [sats, beam, sync, settings, log],
                    ui.cursor().min.y - ui.max_rect().min.y,
                )
            });
            let (open, content_h) = out.inner;
            self.layout_fit(&ctx, view_h, content_h, open);
        });
        self.commit_settings();
    }
}

impl App {
    /// Removes dead space at the bottom of the window:
    /// * Log open: the log box absorbs whatever height is left over.
    /// * Log closed: the window is resized to fit, but only right after the user opens or
    ///   closes a section. Width changes (dragging the window edge) never resize the window.
    fn layout_fit(&mut self, ctx: &egui::Context, view_h: f32, content_h: f32, open: [bool; 5]) {
        let stable = (content_h - self.last_content_h).abs() < 0.5; // e.g. collapse animation finished
        self.last_content_h = content_h;
        if self.last_open.is_some_and(|prev| prev != open) {
            self.fit_pending = true;
        }
        self.last_open = Some(open);

        if open[4] {
            // Log open: let it fill the leftover height (never changes the window size).
            let others = content_h - self.log_h;
            let want = (view_h - others).max(MIN_LOG_H).floor();
            if (want - self.log_h).abs() >= 1.0 {
                self.log_h = want;
                ctx.request_repaint();
            }
            self.fit_pending = false;
            return;
        }
        if !self.fit_pending {
            return;
        }
        if !stable {
            ctx.request_repaint(); // wait for the open/close animation to finish
            return;
        }
        self.fit_pending = false;
        let spare = view_h - content_h;
        if spare.abs() > 2.0 {
            let (inner, monitor) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().monitor_size));
            if let Some(inner) = inner {
                let max_h = monitor.map(|m| m.y * 0.9).unwrap_or(f32::MAX);
                let h = (inner.height() - spare).clamp(200.0, max_h);
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(inner.width(), h)));
            }
        }
    }
}

/// One labelled row: a label column that scales with the window and a value column whose
/// text wraps instead of overflowing.
fn row<R>(ui: &mut egui::Ui, label: impl Into<egui::WidgetText>, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let label_w = (ui.available_width() * 0.36).clamp(84.0, 170.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(label_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(label_w);
                ui.add(egui::Label::new(label).wrap());
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_max_width(ui.available_width());
                add(ui)
            },
        )
        .inner
    })
    .inner
}

/// Is the clock good enough for FT8/FT4 right now? WSJT-X decodes virtually everything
/// within ±0.5 s; ±1–2 s degrades sharply (FT4, with 7.5 s cycles, needs ±1 s). We keep it
/// well inside ±0.3 s.
fn ft8_status(s: &Shared) -> (Color32, String) {
    if !s.settings.auto_sync {
        return (WARN, "clock not managed (automatic correction is off)".into());
    }
    if let Some(e) = &s.disc.last_error
        && s.disc.offset_ns.is_none()
    {
        return (BAD, format!("NOT READY – {e}"));
    }
    match (s.disc.source, s.disc.offset_ns) {
        (Some(src), Some(o)) => {
            let ms = (o as f64 / 1e6).abs();
            let within = fmt_offset(o.abs()).trim_start_matches('+').to_string();
            if ms < 100.0 {
                (
                    OK,
                    format!(
                        "READY · clock within {within} of {src} (target ±{:.1} s)",
                        FT8_TARGET_MS / 1000.0
                    ),
                )
            } else if ms < FT8_TARGET_MS {
                (OK, format!("READY · clock within {within} of {src}, being corrected"))
            } else if ms < 1000.0 {
                (
                    WARN,
                    format!("DEGRADED · clock {} from {src}, being corrected", fmt_offset(o)),
                )
            } else {
                (
                    BAD,
                    format!("NOT READY · clock {} from {src}, correcting", fmt_offset(o)),
                )
            }
        }
        _ => (WARN, "NOT READY yet – waiting for GPS lock or NTP".into()),
    }
}

type SatRow = (Constellation, String, crate::state::Sat, bool);

fn sky_plot(ui: &mut egui::Ui, sats: &[SatRow], size: f32) {
    let (resp, painter) = ui.allocate_painter(egui::vec2(size, size), egui::Sense::hover());
    let c = resp.rect.center();
    let r = size / 2.0 - 14.0;
    let text = ui.visuals().text_color();
    let stroke = egui::Stroke::new(1.0, ui.visuals().weak_text_color());
    for f in [1.0, 2.0 / 3.0, 1.0 / 3.0] {
        painter.circle_stroke(c, r * f, stroke);
    }
    painter.line_segment([c - egui::vec2(r, 0.0), c + egui::vec2(r, 0.0)], stroke);
    painter.line_segment([c - egui::vec2(0.0, r), c + egui::vec2(0.0, r)], stroke);
    let font = egui::FontId::proportional(10.0);
    for (t, d) in [
        ("N", (0.0, -1.0)),
        ("E", (1.0, 0.0)),
        ("S", (0.0, 1.0)),
        ("W", (-1.0, 0.0)),
    ] {
        let p = c + egui::vec2(d.0, d.1) * (r + 8.0);
        painter.text(p, egui::Align2::CENTER_CENTER, t, font.clone(), text);
    }
    for (con, label, sat, used) in sats {
        if let (Some(el), Some(az)) = (sat.elevation, sat.azimuth) {
            let rr = r * (90.0 - el.min(90) as f32) / 90.0;
            let a = (az as f32).to_radians();
            let p = c + egui::vec2(rr * a.sin(), -rr * a.cos());
            let col = constellation_color(*con);
            if *used {
                painter.circle_filled(p, 5.0, col);
            } else {
                painter.circle_stroke(p, 5.0, egui::Stroke::new(1.5, col));
            }
            painter.text(
                p + egui::vec2(0.0, -9.0),
                egui::Align2::CENTER_CENTER,
                label,
                font.clone(),
                text,
            );
        }
    }
}

/// C/N0 bars, always exactly `width` wide: bars get narrower as the window shrinks, and the
/// labels shrink and then disappear when there's no room for them.
fn signal_bars(ui: &mut egui::Ui, sats: &[SatRow], width: f32, height: f32) {
    let width = width.max(40.0);
    let (resp, painter) = ui.allocate_painter(egui::vec2(width, height), egui::Sense::hover());
    let n = sats.len() as f32;
    let bw = (width / n).min(34.0);
    let font = egui::FontId::proportional((bw * 0.45).clamp(7.0, 10.0));
    let show_labels = bw >= 16.0;
    let show_values = bw >= 12.0;
    let text = ui.visuals().text_color();
    let base = resp.rect.bottom() - if show_labels { 16.0 } else { 4.0 };
    let top = resp.rect.top() + 14.0;
    let gap = (bw * 0.15).clamp(1.0, 4.0);
    for (i, (con, label, sat, used)) in sats.iter().enumerate() {
        let x0 = resp.rect.left() + i as f32 * bw + gap / 2.0;
        let snr = sat.snr.unwrap_or(0).min(55) as f32;
        let rect = egui::Rect::from_min_max(
            egui::pos2(x0, base - (base - top) * snr / 55.0),
            egui::pos2(x0 + bw - gap, base),
        );
        let col = constellation_color(*con);
        painter.rect_filled(rect, 2.0, if *used { col } else { col.gamma_multiply(0.35) });
        if show_values && sat.snr.is_some() {
            let p = egui::pos2(rect.center().x, rect.top() - 7.0);
            painter.text(p, egui::Align2::CENTER_CENTER, format!("{snr:.0}"), font.clone(), text);
        }
        if show_labels {
            let p = egui::pos2(rect.center().x, base + 8.0);
            painter.text(p, egui::Align2::CENTER_CENTER, label, font.clone(), text);
        }
    }
}

fn fmt_tacc(ns: u32) -> String {
    if ns >= 1_000_000 {
        format!("±{:.1} ms", ns as f64 / 1e6)
    } else if ns >= 1000 {
        format!("±{:.1} µs", ns as f64 / 1e3)
    } else {
        format!("±{ns} ns")
    }
}

fn constellation_color(c: Constellation) -> Color32 {
    match c {
        Constellation::Gps => Color32::from_rgb(66, 133, 244),
        Constellation::Sbas => Color32::from_rgb(170, 110, 220),
        Constellation::Glonass => Color32::from_rgb(220, 80, 70),
        Constellation::Qzss => Color32::from_rgb(0, 170, 160),
        Constellation::Galileo => Color32::from_rgb(230, 170, 40),
        Constellation::BeiDou => Color32::from_rgb(240, 120, 40),
        Constellation::Other => Color32::GRAY,
    }
}

impl App {
    /// Beam heading and distance from the GPS position to a target station.
    fn beam_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let here = {
            let s = lock(&self.shared);
            s.gps.lat.zip(s.gps.lon)
        };
        egui::CollapsingHeader::new("Beam heading")
            .id_salt("section_beam")
            .default_open(true)
            .show(ui, |ui| {
                row(ui, "Target", |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.edit.target)
                            .hint_text("grid (EM12, JN58td) or lat, lon")
                            .desired_width(ui.available_width().min(260.0)),
                    );
                });
                let target = geo::parse_target(&self.edit.target);
                match (here, target) {
                    (_, None) if self.edit.target.trim().is_empty() => {
                        ui.label(RichText::new("Enter a grid square or coordinates to get the beam heading.").weak());
                    }
                    (_, None) => {
                        ui.colored_label(WARN, "Not a grid square (2–8 characters) or \"lat, lon\"");
                    }
                    (None, Some(_)) => {
                        ui.label(RichText::new("Waiting for a GPS position…").weak());
                    }
                    (Some(from), Some(to)) => {
                        let p = geo::path(from, to);
                        let dist = |km: f64| format!("{km:.0} km ({:.0} mi)", km / 1.609_344);
                        row(ui, "Short path", |ui| {
                            ui.monospace(format!(
                                "{:05.1}° {} · {}",
                                p.azimuth_sp,
                                geo::compass_point(p.azimuth_sp),
                                dist(p.distance_sp_km)
                            ))
                        });
                        row(ui, "Long path", |ui| {
                            ui.monospace(format!(
                                "{:05.1}° {} · {}",
                                p.azimuth_lp,
                                geo::compass_point(p.azimuth_lp),
                                dist(p.distance_lp_km)
                            ))
                        });
                        if let Some(g) = maidenhead::locator6(to.0, to.1) {
                            row(ui, "Target position", |ui| {
                                ui.monospace(format!("{:.4}°, {:.4}° · {g}", to.0, to.1))
                            });
                        }
                    }
                }
            })
            .body_returned
            .is_some()
    }

    /// Signal-strength bars and a sky plot from GSV/GSA data (works with any NMEA receiver).
    /// Side by side when the window is wide, stacked when narrow; everything scales to fit.
    fn sats_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let sats = lock(&self.shared).gps.visible_sats();
        let used = sats.iter().filter(|s| s.3).count();
        // Fixed id: the title includes live counts, and egui would otherwise treat every new
        // count as a new (default-open) section, re-opening it after the user collapsed it.
        egui::CollapsingHeader::new(format!("Satellites ({} in view, {used} used)", sats.len()))
            .id_salt("section_satellites")
            .default_open(true)
            .show(ui, |ui| {
                if sats.is_empty() {
                    ui.label(RichText::new("No satellite data yet (GSV sentences).").weak());
                    return;
                }
                let avail = ui.available_width();
                let gap = ui.spacing().item_spacing.x;
                // Hysteresis: switch layouts at different widths depending on direction, so a
                // scrollbar appearing/disappearing near the threshold can't flip it back and forth.
                self.sats_stacked = if self.sats_stacked {
                    avail < 460.0
                } else {
                    avail < 420.0
                };
                if !self.sats_stacked {
                    let sky = (avail * 0.34).min(170.0);
                    ui.horizontal(|ui| {
                        sky_plot(ui, &sats, sky);
                        signal_bars(ui, &sats, avail - sky - gap, sky.max(130.0));
                    });
                } else {
                    let sky = avail.min(170.0);
                    ui.vertical_centered(|ui| sky_plot(ui, &sats, sky));
                    signal_bars(ui, &sats, avail, 130.0);
                }
                ui.horizontal_wrapped(|ui| {
                    let mut seen: Vec<Constellation> = sats.iter().map(|s| s.0).collect();
                    seen.dedup();
                    for c in seen {
                        // Colour swatch drawn directly (doesn't depend on a font glyph).
                        let (r, p) = ui.allocate_painter(egui::vec2(10.0, 10.0), egui::Sense::hover());
                        p.rect_filled(r.rect, 2.0, constellation_color(c));
                        ui.colored_label(constellation_color(c), c.name());
                    }
                    ui.label(
                        RichText::new("· filled = used in fix · numbers = signal dB-Hz (40+ is strong)")
                            .weak()
                            .small(),
                    );
                });
            })
            .body_returned
            .is_some()
    }

    fn status_ui(&self, ui: &mut egui::Ui) {
        let s = lock(&self.shared);
        let g = &s.gps;
        let est = g.estimate(s.settings.latency_ms);

        ui.vertical_centered(|ui| {
            ui.label(RichText::new("Maidenhead grid square").weak());
            let (grid, color) = match (g.lat, g.lon) {
                (Some(la), Some(lo)) => (
                    maidenhead::locator6(la, lo).unwrap_or_else(|| "??????".into()),
                    if g.valid_fix {
                        ui.visuals().strong_text_color()
                    } else {
                        ui.visuals().weak_text_color()
                    },
                ),
                _ => ("------".into(), ui.visuals().weak_text_color()),
            };
            // Scale the big locator with the window width.
            let size = (ui.available_width() / 6.0).clamp(26.0, 46.0);
            ui.label(RichText::new(grid).size(size).monospace().strong().color(color));
            if let (Some(la), Some(lo)) = (g.lat, g.lon) {
                let alt = g.altitude_m.map(|a| format!(" · {a:.0} m")).unwrap_or_default();
                let stale = if g.valid_fix { "" } else { " (last known)" };
                ui.add(egui::Label::new(format!("{la:.5}°, {lo:.5}°{alt}{stale}")).wrap());
                if let Some(u) = geo::utm(la, lo) {
                    ui.add(egui::Label::new(RichText::new(format!("UTM {u}")).monospace()).wrap());
                }
            }
        });
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing.y = 3.0;

        row(ui, "FT8 / FT4", |ui| {
            let (c, t) = ft8_status(&s);
            ui.colored_label(c, t)
        });

        row(ui, "Receiver", |ui| match &g.conn {
            Conn::Searching => ui.colored_label(WARN, "Searching…"),
            Conn::Connected { port, baud } => match g.last_data.map(|t| t.elapsed().as_secs_f32()) {
                Some(age) if age < 3.0 => ui.colored_label(OK, format!("{port} @ {baud} baud · receiving NMEA")),
                Some(age) => ui.colored_label(WARN, format!("{port} @ {baud} baud · no data for {age:.0} s")),
                None => ui.colored_label(WARN, format!("{port} @ {baud} baud · waiting for data")),
            },
            Conn::Error(e) => ui.colored_label(BAD, e),
        });

        row(ui, "Receiver type", |ui| match (&g.ublox, &g.usb_desc) {
            (Some(v), _) => {
                let gnss = match s.settings.ublox_gnss.as_str() {
                    "gps" if v.is_ublox7() => " · GPS+QZSS+SBAS",
                    "glonass" if v.is_ublox7() => " · GLONASS",
                    _ => "",
                };
                ui.label(format!("{} (UBX, configured for timing{gnss})", v.model()))
            }
            (None, Some(u)) => ui.label(format!("Generic NMEA · {u}")),
            (None, None) if matches!(g.conn, Conn::Connected { .. }) => ui.label("Generic NMEA"),
            (None, None) => ui.label("—"),
        });

        row(ui, "Fix", |ui| {
            if g.locked() {
                let kind = match g.fix_type {
                    3 => "3D fix",
                    2 => "2D fix",
                    _ => "Fix",
                };
                let sbas = if g.quality == 2 { " + SBAS/DGPS" } else { "" };
                ui.colored_label(
                    OK,
                    format!("{kind}{sbas} · {} used / {} in view", g.satellites, g.total_in_view()),
                )
            } else if g.valid_fix {
                ui.colored_label(WARN, "Fix acquired, collecting timing samples…")
            } else if matches!(g.conn, Conn::Connected { .. }) {
                ui.colored_label(
                    WARN,
                    format!(
                        "No fix yet · {} used / {} in view (needs clear sky view)",
                        g.satellites,
                        g.total_in_view()
                    ),
                )
            } else {
                ui.colored_label(BAD, "No receiver")
            }
        });

        row(ui, "Course / speed", |ui| match (g.course_deg, g.speed_kmh) {
            // Below ~1 km/h a GPS course is just noise.
            (Some(c), Some(v)) if v >= 1.0 => ui.monospace(format!(
                "{c:05.1}° {} · {v:.1} km/h ({:.1} mph)",
                geo::compass_point(c),
                v / 1.609_344
            )),
            (_, Some(v)) => ui.monospace(format!("stationary ({v:.1} km/h)")),
            _ => ui.monospace("—"),
        });

        row(ui, "GPS time (UTC)", |ui| {
            ui.monospace(
                g.gps_time
                    .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or("—".into()),
            )
        });

        if let Some((t, _)) = g.time_utc {
            row(ui, "UTC status", |ui| match g.utc_valid() {
                Some(true) => ui.colored_label(OK, format!("valid · receiver time accuracy {}", fmt_tacc(t.t_acc_ns))),
                Some(false) => ui.colored_label(WARN, "waiting for leap-second data (up to 12.5 min after cold start)"),
                None => ui.colored_label(WARN, "no recent report"),
            });
        }

        row(ui, "System time (UTC)", |ui| {
            ui.monospace(Utc::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string())
        });

        row(ui, "Clock offset", |ui| match est {
            Some(e) => ui.monospace(format!(
                "{} (GPS − system, jitter ±{:.1} ms)",
                fmt_offset(e.offset_ns),
                e.jitter_ns as f64 / 1e6
            )),
            None => ui.monospace("—"),
        });

        row(ui, "Drift correction", |ui| {
            match (s.disc.freq_ppm, s.disc.freq_updates) {
                (Some(f), 0) => ui.monospace(format!("{f:+.2} ppm (learning the PC clock's drift…)")),
                (Some(f), n) => ui.monospace(format!(
                    "{f:+.2} ppm applied to the clock rate ({:+.1} ms/hour), refined {n}×",
                    f * 3.6
                )),
                (None, _) if cfg!(target_os = "macos") => {
                    ui.monospace("n/a on macOS – drift is slewed out at each correction")
                }
                (None, _) => ui.monospace("unavailable"),
            }
        });

        row(ui, "Clock correction", |ui| {
            if !s.settings.auto_sync {
                return ui.colored_label(ui.visuals().weak_text_color(), "off");
            }
            if let Some(p) = s.disc.pending_step_ns {
                return ui.colored_label(
                    WARN,
                    format!(
                        "step of {} scheduled just after the next FT8/FT4 cycle boundary",
                        fmt_offset(p)
                    ),
                );
            }
            let counts = format!("{} slews, {} steps since start", s.disc.slews, s.disc.steps);
            if s.disc.slew_remaining_ns.abs() >= 100_000 {
                ui.colored_label(
                    OK,
                    format!(
                        "slewing {} (smooth – time keeps running forward) · {counts}",
                        fmt_offset(s.disc.slew_remaining_ns)
                    ),
                )
            } else if s.disc.source.is_some() {
                ui.colored_label(OK, format!("steady · {counts}"))
            } else {
                ui.colored_label(WARN, "waiting for GPS lock or NTP")
            }
        });

        row(ui, "Time source", |ui| {
            if est.is_some() {
                ui.colored_label(OK, "GPS")
            } else if s.settings.ntp_fallback {
                ui.colored_label(
                    WARN,
                    format!("NTP fallback ({}) – {}", s.settings.ntp_server, g.unusable_reason()),
                )
            } else {
                ui.colored_label(BAD, format!("None – {}, NTP disabled", g.unusable_reason()))
            }
        });
        if let Some(w) = &g.warning {
            ui.add(egui::Label::new(RichText::new(w).color(BAD)).wrap());
        }
    }

    fn sync_ui(&mut self, ui: &mut egui::Ui) -> bool {
        egui::CollapsingHeader::new("Clock sync")
            .id_salt("section_clock_sync")
            .default_open(true)
            .show(ui, |ui| {
            ui.checkbox(&mut self.edit.auto_sync, "Keep the system clock corrected automatically");
            ui.horizontal_wrapped(|ui| {
                ui.label("Correct every");
                ui.spacing_mut().slider_width = (ui.available_width() - 70.0).clamp(60.0, 180.0);
                ui.add(egui::Slider::new(&mut self.edit.interval_min, 1..=30).suffix(" min").integer());
            });

            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "WSJT-X friendly: drift is cancelled by adjusting the clock rate, and offsets are slewed \
                         (the clock runs ≤0.05 % fast or slow), so time never jumps. Only an error over {} ms is \
                         stepped, once, just after an FT8/FT4 cycle boundary.",
                        STEP_THRESHOLD_NS / 1_000_000
                    ))
                    .small()
                    .weak(),
                )
                .wrap(),
            );

            let mut s = lock(&self.shared);
            if s.settings.auto_sync {
                let left = s.next_sync.saturating_duration_since(Instant::now()).as_secs();
                ui.label(format!("Next correction in {:02}:{:02}", left / 60, left % 60));
            } else {
                ui.label(RichText::new("Automatic correction is off").weak());
            }
            if let Some(r) = &s.last_sync {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Last: {}", r.at.format("%H:%M:%S")));
                    ui.colored_label(if r.ok { OK } else { BAD }, &r.message);
                });
            }

            ui.horizontal_wrapped(|ui| {
                if ui.button("Correct now").on_hover_text("Measure and correct now (smoothly)").clicked() {
                    s.request_sync = true;
                }
                if ui
                    .add_enabled(!s.ntp_check_running, egui::Button::new("Compare with NTP"))
                    .on_hover_text("Measure the clock against NTP without changing it.\nUse it to calibrate the receiver latency.")
                    .clicked()
                {
                    s.request_ntp_check = true;
                }
                if s.ntp_check_running {
                    ui.spinner();
                }
            });

            if let Some(c) = s.ntp_check.clone() {
                match &c.ntp {
                    Ok(n) => {
                        ui.add(
                            egui::Label::new(format!(
                                "{}  NTP offset {} (round trip {:.1} ms, stratum {})",
                                c.at.format("%H:%M:%S"),
                                fmt_offset(n.offset_ns),
                                n.delay_ns as f64 / 1e6,
                                n.stratum
                            ))
                            .wrap(),
                        );
                        if let Some(g) = c.gps {
                            let diff_ms = (n.offset_ns - g.offset_ns) as f64 / 1e6;
                            let suggested = (c.latency_ms + diff_ms).round();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(format!("GPS offset {}, so GPS differs from NTP by {diff_ms:+.1} ms.", fmt_offset(g.offset_ns)));
                                if diff_ms.abs() >= 2.0
                                    && (-500.0..=1500.0).contains(&suggested)
                                    && ui
                                        .small_button(format!("Set latency to {suggested:.0} ms"))
                                        .on_hover_text("NTP over the internet is typically good to a few ms;\nrepeat a few times and use a consistent value.")
                                        .clicked()
                                {
                                    self.edit.latency_ms = suggested;
                                }
                            });
                        }
                    }
                    Err(e) => {
                        ui.colored_label(BAD, e);
                    }
                }
            }
            })
            .body_returned
            .is_some()
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let open = egui::CollapsingHeader::new("Settings")
            .id_salt("section_settings")
            .default_open(false)
            .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            row(ui, "GPS port", |ui| {
                ui.horizontal_wrapped(|ui| {
                    let shown = if self.edit.port.is_empty() { "Auto-detect".to_string() } else { self.edit.port.clone() };
                    let w = (ui.available_width() - 70.0).clamp(90.0, 180.0);
                    egui::ComboBox::from_id_salt("port").selected_text(shown).width(w).truncate().show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.edit.port, String::new(), "Auto-detect");
                        for p in &self.ports {
                            ui.selectable_value(&mut self.edit.port, p.clone(), p);
                        }
                    });
                    if ui.small_button("Refresh").on_hover_text("Refresh port list").clicked() {
                        self.ports = gps::list_ports();
                    }
                });
            });
            row(ui, "Baud rate", |ui| {
                egui::ComboBox::from_id_salt("baud").selected_text(self.edit.baud.to_string()).show_ui(ui, |ui| {
                    for b in BAUDS {
                        ui.selectable_value(&mut self.edit.baud, b, b.to_string());
                    }
                });
            });
            row(ui, "Receiver latency", |ui| {
                ui.add(egui::DragValue::new(&mut self.edit.latency_ms).range(-500.0..=1500.0).speed(1.0).suffix(" ms"))
                    .on_hover_text(
                        "Delay from the GPS second boundary to the first NMEA byte arriving.\n\
                         Added to GPS time. Calibrate with \"Compare with NTP\".",
                    );
            });
            row(ui, "NTP fallback", |ui| {
                ui.checkbox(&mut self.edit.ntp_fallback, "Use NTP when GPS is unusable");
            });
            row(ui, "NTP server", |ui| {
                let w = ui.available_width().min(240.0);
                ui.add_enabled(self.edit.ntp_fallback, egui::TextEdit::singleline(&mut self.edit.ntp_server).desired_width(w));
            });
            row(ui, "Log GPS data every", |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 60.0).clamp(50.0, 160.0);
                ui.add(egui::Slider::new(&mut self.edit.nmea_log_secs, 1..=60).suffix(" s").integer())
                    .on_hover_text("Writes a summary plus the raw RMC/GGA sentences from the receiver to the log.");
            });
            row(ui, "u-blox receivers", |ui| {
                ui.checkbox(&mut self.edit.ublox_configure, "Detect and configure for timing")
                    .on_hover_text("Polls UBX MON-VER. If a u-blox answers: enables NAV-TIMEUTC (UTC validity),\nZDA, disables GLL/VTG and sets the dynamic model. RAM only – unplugging restores defaults.");
                ui.add_enabled(self.edit.ublox_configure, egui::Checkbox::new(&mut self.edit.ublox_stationary, "Stationary antenna (better timing)"))
                    .on_hover_text("u-blox 'stationary' dynamic model. Untick for portable/mobile use.");
            });
            row(ui, "Constellation", |ui| {
                ui.add_enabled_ui(self.edit.ublox_configure, |ui| {
                    let label = |v: &str| match v {
                        "gps" => "GPS + QZSS + SBAS",
                        "glonass" => "GLONASS",
                        _ => "Leave unchanged",
                    };
                    egui::ComboBox::from_id_salt("gnss").selected_text(label(&self.edit.ublox_gnss)).show_ui(ui, |ui| {
                        for v in ["unchanged", "gps", "glonass"] {
                            ui.selectable_value(&mut self.edit.ublox_gnss, v.to_string(), label(v));
                        }
                    })
                    .response
                    .on_hover_text("u-blox 7 tracks GPS (with QZSS + SBAS) OR GLONASS, not both at once.\nGPS+SBAS is the usual choice in North America.");
                });
            });
            row(ui, "Startup", |ui| {
                ui.checkbox(&mut self.edit.start_hidden, "Start hidden in the tray / menu bar");
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(if cfg!(windows) {
                    "Setting the clock requires running as Administrator (the app requests this at launch)."
                } else if cfg!(target_os = "macos") {
                    "Setting the clock requires root: run with sudo, or install the sudoers rule from the README."
                } else {
                    "Setting the clock requires CAP_SYS_TIME: sudo setcap cap_sys_time+ep <binary> (see README)."
                })
                .small()
                .weak(),
            );
            })
            .body_returned
            .is_some();
        if self.edit.ntp_server.trim().is_empty() {
            self.edit.ntp_server = "pool.ntp.org".into();
        }
        open
    }

    /// Returns whether the log section is expanded.
    fn log_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let log_h = self.log_h;
        egui::CollapsingHeader::new("Log")
            .id_salt("section_log")
            .default_open(true)
            .show(ui, |ui| {
                {
                    let mut s = lock(&self.shared);
                    if self.log_text.0 != s.log_version {
                        let text: Vec<&str> = s.log.iter().map(String::as_str).collect();
                        self.log_text = (s.log_version, text.join("\n"));
                    }
                    ui.horizontal(|ui| {
                        if ui.small_button("Copy log").clicked() {
                            ui.ctx().copy_text(self.log_text.1.clone());
                        }
                        if ui.small_button("Clear").clicked() {
                            s.log.clear();
                            s.log_version += 1;
                        }
                    });
                }
                // The log box is exactly `log_h` tall and takes up the window's spare height.
                let inner = (log_h - 40.0).max(60.0);
                egui::Frame::new()
                    .fill(Color32::from_rgb(10, 10, 10))
                    .inner_margin(6.0)
                    .corner_radius(4.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical()
                            .min_scrolled_height(inner)
                            .max_height(inner)
                            .stick_to_bottom(true)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&self.log_text.1)
                                            .monospace()
                                            .size(12.5)
                                            .color(Color32::WHITE),
                                    )
                                    .wrap_mode(egui::TextWrapMode::Wrap),
                                );
                            });
                    });
            })
            .body_returned
            .is_some()
    }
}
