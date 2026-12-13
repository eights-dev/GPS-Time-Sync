//! Background thread:
//! * scheduled syncs at the user's interval (GPS first, NTP fallback),
//! * continuous "hold": every second, keep the clock within ±HOLD_LIMIT_MS of the
//!   reference by stepping it whenever the offset reaches half that. With GPS the offset is measured
//!   every second; on NTP it is measured every 64 s and the clock's measured drift rate
//!   is used to correct in between,
//! * on-demand NTP comparisons for latency calibration.

use crate::clock;
use crate::ntp::{self, NtpResult};
use crate::state::{
    FINE_SYNC_NS, HOLD_LIMIT_MS, NtpCheck, STEP_THRESHOLD_NS, SharedRef, Source, SyncRecord, lock, repaint,
};
use chrono::Local;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const HOLD_TICK: Duration = Duration::from_secs(1);
/// NTP poll interval while holding on NTP (the public pool asks clients not to poll faster than 64 s).
const NTP_POLL: Duration = Duration::from_secs(64);
/// Faster polling until the drift rate has been learned (like ntpd's iburst).
const NTP_POLL_FAST: Duration = Duration::from_secs(32);
/// How much NTP history the drift fit uses.
const NTP_HISTORY: Duration = Duration::from_secs(30 * 60);
const NTP_RETRY: Duration = Duration::from_secs(15);
const MIN_STEP_GAP: Duration = Duration::from_secs(2);
const MAX_PLAUSIBLE_PPM: f64 = 500.0;
/// Hold corrections aim this far past zero (against the drift): 40 % of the limit.
const CENTER_BIAS_NS: i64 = (HOLD_LIMIT_MS * 1e6 * 0.4) as i64;

pub fn spawn(shared: SharedRef, ctx: eframe::egui::Context) {
    std::thread::Builder::new()
        .name("sync-engine".into())
        .spawn(move || run(shared, ctx))
        .expect("spawn engine thread");
}

/// NTP history for the hold loop. Each entry stores the clock's *natural* offset
/// (measured offset + all corrections applied so far), so a straight-line fit gives the
/// drift rate regardless of how many corrections happened in between.
struct NtpTrack {
    hist: VecDeque<(Instant, i64, i64)>, // (when, natural offset ns, round-trip delay ns)
    retry_at: Option<Instant>,
    /// True once the history yields a drift fit; until then poll fast.
    has_fit: bool,
}

impl NtpTrack {
    fn clear(&mut self) {
        self.hist.clear();
        self.retry_at = None;
        self.has_fit = false;
    }

    /// Predicted *natural* offset right now, plus the fitted drift (ns/s) when the history
    /// is long enough. Uses only low-delay samples: a high round-trip delay usually means
    /// an asymmetric, noisy path. Without a fit, extrapolates the latest sample using
    /// `prior_slope` (e.g. the drift measured earlier from GPS).
    fn predict(&self, now: Instant, prior_slope: Option<f64>) -> Option<(f64, Option<f64>)> {
        let min_delay = self.hist.iter().map(|h| h.2).min()?;
        let pts: Vec<(f64, f64)> = self
            .hist
            .iter()
            .filter(|h| h.2 <= min_delay * 2 + 5_000_000)
            .map(|h| (-(now.duration_since(h.0).as_secs_f64()), h.1 as f64))
            .collect();
        let (t_last, o_last) = *pts.last()?;
        let span = t_last - pts[0].0;
        if pts.len() < 3 || span < 45.0 {
            return Some((o_last - prior_slope.unwrap_or(0.0) * t_last, None));
        }
        let n = pts.len() as f64;
        let mt = pts.iter().map(|p| p.0).sum::<f64>() / n;
        let mo = pts.iter().map(|p| p.1).sum::<f64>() / n;
        let (mut sxy, mut sxx) = (0.0, 0.0);
        for (t, o) in &pts {
            sxy += (t - mt) * (o - mo);
            sxx += (t - mt) * (t - mt);
        }
        let slope = sxy / sxx;
        Some((mo - slope * mt, Some(slope))) // the fitted line evaluated at t = 0 (now)
    }
}

fn run(shared: SharedRef, ctx: eframe::egui::Context) {
    let mut last_hold = Instant::now();
    let mut nt = NtpTrack {
        hist: VecDeque::new(),
        retry_at: None,
        has_fit: false,
    };
    let mut clocks = ClockWatch::default();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        clocks.check(&shared, &mut nt);
        let (do_sync, do_check, hold_on) = {
            let mut s = lock(&shared);
            let due = s.settings.auto_sync && Instant::now() >= s.next_sync;
            let do_sync = (due || s.request_sync) && !s.sync_running;
            let do_check = s.request_ntp_check && !s.ntp_check_running;
            if do_sync {
                s.request_sync = false;
                s.sync_running = true;
            }
            if do_check {
                s.request_ntp_check = false;
                s.ntp_check_running = true;
            }
            (do_sync, do_check, s.settings.auto_sync && s.settings.hold_enabled)
        };
        if do_sync {
            perform_sync(&shared, &mut nt);
            let mut s = lock(&shared);
            s.sync_running = false;
            s.next_sync = Instant::now() + Duration::from_secs(s.settings.interval_min as u64 * 60);
            repaint(&ctx);
        }
        if do_check {
            perform_ntp_check(&shared);
            lock(&shared).ntp_check_running = false;
            repaint(&ctx);
        }
        if hold_on && last_hold.elapsed() >= HOLD_TICK {
            last_hold = Instant::now();
            hold_tick(&shared, &mut nt);
        } else if !hold_on {
            lock(&shared).hold.source = None;
        }
    }
}

/// Detects the system clock jumping by something other than our own corrections:
/// another program setting the time (Windows Time, a second sync tool, a user), or the
/// PC resuming from sleep/hibernate with a stale clock. Compares wall-clock progress with
/// the monotonic clock every engine tick.
#[derive(Default)]
struct ClockWatch {
    last: Option<(Instant, i64, i64)>, // (monotonic, system ns, total corrections applied so far)
}

/// Jumps larger than this are reported (thread scheduling noise is microseconds).
const JUMP_DETECT_NS: i64 = 20_000_000;
/// Above this, history is discarded and an immediate full sync is started.
const JUMP_RESET_NS: i64 = 1_000_000_000;

impl ClockWatch {
    fn check(&mut self, shared: &SharedRef, nt: &mut NtpTrack) {
        let mono = Instant::now();
        let sys = ntp::unix_ns_now();
        let applied = lock(shared).hold.total_applied_ns;
        if let Some((m0, s0, a0)) = self.last {
            let expected = mono.duration_since(m0).as_nanos() as i64 + (applied - a0);
            let jump = (sys - s0) - expected;
            if jump.abs() > JUMP_DETECT_NS {
                let mut s = lock(shared);
                if jump.abs() < JUMP_RESET_NS {
                    // Treat it like a correction so GPS samples and NTP drift history stay
                    // consistent; the hold loop then undoes it within a second or two.
                    s.gps.apply_step(jump);
                    s.hold.total_applied_ns += jump;
                    s.log(format!(
                        "System clock was changed by another program ({}) – correcting it back",
                        fmt_offset(jump)
                    ));
                } else {
                    s.gps.samples.clear();
                    s.hold.ntp_ref = None;
                    s.hold.residual_ns = None;
                    s.request_sync = true;
                    nt.clear();
                    s.log(format!(
                        "System clock jumped {} (resume from sleep, or changed by another program) – resynchronising now",
                        fmt_offset(jump)
                    ));
                }
            }
        }
        // Re-read after any adjustment above so it isn't counted twice.
        let applied = lock(shared).hold.total_applied_ns;
        self.last = Some((mono, sys, applied));
    }
}

/// Size of the correction for a measured offset. With a known drift rate, aim
/// slightly past zero (against the drift) so the error swings ±~1 ms around zero
/// instead of 0 → 1 ms on one side, and corrections are needed half as often.
fn correction_for(offset_ns: i64, drift_ppm: Option<f64>) -> i64 {
    match drift_ppm {
        Some(d) if d.abs() >= 2.0 => offset_ns + (CENTER_BIAS_NS as f64 * d.signum()) as i64,
        _ => offset_ns,
    }
}

/// Correct the clock for a measured offset and keep all bookkeeping consistent.
/// Returns the applied correction on success.
fn step(shared: &SharedRef, source: Source, offset_ns: i64, what: &str, center: bool) -> Option<i64> {
    let drift = if center { lock(shared).hold.drift_ppm } else { None };
    let delta = correction_for(offset_ns, drift);
    match clock::adjust_by(delta) {
        Ok(_) => {
            let mut s = lock(shared);
            s.gps.apply_step(delta);
            s.hold.total_applied_ns += delta;
            s.hold.last_step = Some((Local::now(), source, delta));
            s.hold.last_step_mono = Some(Instant::now());
            s.hold.corrections += 1;
            s.hold.residual_ns = Some(offset_ns - delta);
            s.hold.last_error = None;
            let drift = s
                .hold
                .drift_ppm
                .map(|d| format!(", clock drift {d:+.1} ppm"))
                .unwrap_or_default();
            s.log(format!(
                "{what}: clock was {} off, corrected by {} ({source}{drift})",
                fmt_offset(offset_ns),
                fmt_offset(delta)
            ));
            Some(delta)
        }
        Err(e) => {
            let mut s = lock(shared);
            if s.hold.last_error.as_deref() != Some(e.as_str()) {
                s.log(format!("{what}: {e}"));
            }
            s.hold.last_error = Some(e);
            None
        }
    }
}

fn hold_tick(shared: &SharedRef, nt: &mut NtpTrack) {
    let (settings, est, recently_stepped) = {
        let s = lock(shared);
        let recent = s
            .hold
            .last_step_mono
            .map(|t| t.elapsed() < MIN_STEP_GAP)
            .unwrap_or(false);
        (s.settings.clone(), s.gps.estimate(s.settings.latency_ms), recent)
    };

    if let Some(e) = est {
        {
            let mut s = lock(shared);
            if s.hold.source != Some(Source::Gps) {
                s.log(format!("Hold: using GPS (keeping clock within ±{HOLD_LIMIT_MS} ms)"));
            }
            s.hold.source = Some(Source::Gps);
            if e.drift_ppm.is_some() {
                s.hold.drift_ppm = e.drift_ppm;
            }
            s.hold.residual_ns = Some(e.offset_ns);
            s.hold.ntp_ref = None; // if GPS drops, measure NTP immediately
        }
        nt.clear();
        if e.offset_ns.abs() >= STEP_THRESHOLD_NS && !recently_stepped {
            let _ = step(shared, Source::Gps, e.offset_ns, "Hold", true);
        }
        return;
    }

    if !settings.ntp_fallback {
        lock(shared).hold.source = None;
        return;
    }

    let (ntp_ref, prior_drift) = {
        let mut s = lock(shared);
        if s.hold.source != Some(Source::Ntp) {
            let why = s.gps.unusable_reason();
            s.log(format!(
                "Hold: {why} – using NTP {} (polled every {}–{} s, drift-compensated in between)",
                settings.ntp_server,
                NTP_POLL_FAST.as_secs(),
                NTP_POLL.as_secs()
            ));
            s.hold.source = Some(Source::Ntp);
        }
        (s.hold.ntp_ref, s.hold.drift_ppm)
    };

    let poll = if nt.has_fit { NTP_POLL } else { NTP_POLL_FAST };
    let due = ntp_ref.map(|t| t.elapsed() >= poll).unwrap_or(true)
        && nt.retry_at.map(|t| Instant::now() >= t).unwrap_or(true);
    if due && let Err(e) = ntp_measure(shared, &settings.ntp_server, nt) {
        nt.retry_at = Some(Instant::now() + NTP_RETRY);
        let mut s = lock(shared);
        if s.hold.last_error.as_deref() != Some(e.as_str()) {
            s.log(format!("Hold: {e} (retrying every {} s)", NTP_RETRY.as_secs()));
        }
        s.hold.last_error = Some(e);
        return;
    }

    // Predict the current offset from the NTP history (and drift) and correct it.
    let prior = prior_drift.map(|ppm| ppm * 1000.0);
    let Some((natural_now, slope)) = nt.predict(Instant::now(), prior) else {
        return;
    };
    nt.has_fit = slope.is_some();
    let predicted = {
        let mut s = lock(shared);
        if let Some(sl) = slope {
            let ppm = sl / 1000.0;
            if ppm.abs() < MAX_PLAUSIBLE_PPM {
                s.hold.drift_ppm = Some(ppm);
            }
        }
        let p = natural_now as i64 - s.hold.total_applied_ns;
        s.hold.residual_ns = Some(p);
        p
    };
    if predicted.abs() >= STEP_THRESHOLD_NS && !recently_stepped {
        let what = if due { "Hold (NTP)" } else { "Hold (drift compensation)" };
        let _ = step(shared, Source::Ntp, predicted, what, true);
    }
}

/// Query NTP and add the result to the drift history. Does not step the clock.
fn ntp_measure(shared: &SharedRef, server: &str, nt: &mut NtpTrack) -> Result<NtpResult, String> {
    let r = ntp::query(server, 3)?;
    nt.retry_at = None;
    let now = Instant::now();
    let mut s = lock(shared);
    nt.hist
        .push_back((now, r.offset_ns + s.hold.total_applied_ns, r.delay_ns));
    while nt
        .hist
        .front()
        .map(|h| now.duration_since(h.0) > NTP_HISTORY)
        .unwrap_or(false)
    {
        nt.hist.pop_front();
    }
    s.hold.ntp_ref = Some(now);
    s.hold.last_error = None;
    let drift = s
        .hold
        .drift_ppm
        .map(|d| format!(", clock drift {d:+.1} ppm"))
        .unwrap_or_default();
    s.log(format!(
        "NTP {server}: offset {} (round trip {:.1} ms, stratum {}{drift})",
        fmt_offset(r.offset_ns),
        r.delay_ns as f64 / 1e6,
        r.stratum
    ));
    Ok(r)
}

fn perform_sync(shared: &SharedRef, nt: &mut NtpTrack) {
    let (settings, gps_est, why) = {
        let s = lock(shared);
        (
            s.settings.clone(),
            s.gps.estimate(s.settings.latency_ms),
            s.gps.unusable_reason(),
        )
    };

    let (source, offset_ns, detail) = if let Some(e) = gps_est {
        (
            Source::Gps,
            e.offset_ns,
            format!("{} samples, jitter ±{:.1} ms", e.samples, e.jitter_ns as f64 / 1e6),
        )
    } else if settings.ntp_fallback {
        lock(shared).log(format!("Sync: {why} – using NTP ({})", settings.ntp_server));
        match ntp_measure(shared, &settings.ntp_server, nt) {
            Ok(r) => (
                Source::Ntp,
                r.offset_ns,
                format!("round trip {:.1} ms", r.delay_ns as f64 / 1e6),
            ),
            Err(e) => {
                record(shared, None, None, false, format!("Sync: {why}, and NTP failed: {e}"));
                return;
            }
        }
    } else {
        record(
            shared,
            None,
            None,
            false,
            format!("Sync: {why}, and NTP fallback is disabled"),
        );
        return;
    };

    if offset_ns.abs() < FINE_SYNC_NS {
        record(
            shared,
            Some(source),
            Some(offset_ns),
            true,
            format!(
                "Sync ({source}): clock within 1 ms ({:+.3} ms; {detail})",
                offset_ns as f64 / 1e6
            ),
        );
        return;
    }
    if step(shared, source, offset_ns, "Sync", false).is_some() {
        record(
            shared,
            Some(source),
            Some(offset_ns),
            true,
            format!("Sync ({source}): adjusted by {} ({detail})", fmt_offset(offset_ns)),
        );
    } else {
        let e = lock(shared).hold.last_error.clone().unwrap_or_default();
        record(
            shared,
            Some(source),
            Some(offset_ns),
            false,
            format!("Sync ({source}): {e}"),
        );
    }
}

fn perform_ntp_check(shared: &SharedRef) {
    let (server, latency) = {
        let s = lock(shared);
        (s.settings.ntp_server.clone(), s.settings.latency_ms)
    };
    let ntp = ntp::query(&server, 6);
    let gps = lock(shared).gps.estimate(latency);
    let mut s = lock(shared);
    match &ntp {
        Ok(r) => s.log(format!(
            "NTP check {server}: clock offset {} (round trip {:.1} ms){}",
            fmt_offset(r.offset_ns),
            r.delay_ns as f64 / 1e6,
            gps.map(|g| format!(", GPS offset {}", fmt_offset(g.offset_ns)))
                .unwrap_or_default()
        )),
        Err(e) => s.log(format!("NTP check failed: {e}")),
    }
    s.ntp_check = Some(NtpCheck {
        at: Local::now(),
        ntp,
        gps,
        latency_ms: latency,
    });
}

fn record(shared: &SharedRef, source: Option<Source>, offset_ns: Option<i64>, ok: bool, message: String) {
    let mut s = lock(shared);
    if !message.starts_with("Sync (") || !ok || offset_ns.map(|o| o.abs() < FINE_SYNC_NS).unwrap_or(true) {
        s.log(message.clone()); // successful steps were already logged by step()
    }
    s.last_sync = Some(SyncRecord {
        at: Local::now(),
        source,
        offset_ns,
        ok,
        message,
    });
}

pub fn fmt_offset(ns: i64) -> String {
    let ms = ns as f64 / 1e6;
    if ms.abs() >= 10_000.0 {
        format!("{:+.3} s", ms / 1000.0)
    } else {
        format!("{ms:+.2} ms")
    }
}
