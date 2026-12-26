//! Clock discipline, designed around WSJT-X / FT8 / FT4 requirements:
//!
//! * **Smooth and monotonic.** Drift is cancelled with a *frequency* correction (the clock is
//!   made to tick slightly faster or slower) and any remaining offset is *slewed* out
//!   (clock runs at most 0.05 % fast or slow until it's gone). Time always moves forward
//!   at a steady rate, the way NTP clients do it.
//! * **Not constantly adjusted.** The offset is measured every second but corrections are
//!   only made at the user's interval (1–30 min). The interval starts at 1 minute and doubles
//!   up to the setting while the drift is being learned.
//! * **Within ±0.3 s.** Offsets up to 200 ms are slewed. Above that (startup, resume from
//!   sleep, another program changing the time) one step is made, 1.5–2.5 s after a
//!   :00/:15/:30/:45 boundary, when the previous FT8/FT4 decode has finished. Only at 1 s or
//!   more, where decoding is impossible anyway, is the step made immediately.
//!
//! Also: on-demand NTP comparisons for latency calibration, and detection of the clock
//! being changed by something else.

use crate::clock;
use crate::ntp::{self, NtpResult};
use crate::state::{
    DEADBAND_NS, NtpCheck, STEP_NOW_NS, STEP_THRESHOLD_NS, SharedRef, Source, SyncRecord, lock, repaint,
};
use chrono::Local;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_secs(1);
/// NTP poll interval (the public pool asks clients not to poll faster than 64 s).
const NTP_POLL: Duration = Duration::from_secs(64);
const NTP_RETRY: Duration = Duration::from_secs(15);
/// First correction interval while learning the drift; doubles up to the user's setting.
const LEARN_INTERVAL: Duration = Duration::from_secs(60);
/// Minimum time between corrections for a frequency estimate.
const FLL_MIN_SPAN: Duration = Duration::from_secs(50);
/// The clock rate must have been steady this long (no slew, no frequency change) before a
/// measurement is used to refine the frequency (matches the estimator's 20 s rate window).
const RATE_SETTLE: Duration = Duration::from_secs(25);
/// Safe moment for a step: this many seconds after a 15 s boundary. FT8/FT4 decoding of the
/// previous period is finished by then, and it is also 1.5–2.5 s into an FT4 (7.5 s) period.
const SAFE_STEP_WINDOW: (f64, f64) = (1.5, 2.5);
/// The offset must exceed the step threshold this many seconds in a row (ignores glitches).
const CONFIRM_TICKS: u32 = 3;

pub fn spawn(shared: SharedRef, ctx: eframe::egui::Context) {
    std::thread::Builder::new()
        .name("clock-discipline".into())
        .spawn(move || run(shared, ctx))
        .expect("spawn engine thread");
}

#[derive(Default)]
struct Engine {
    /// Last NTP poll: when, and the clock's *natural* offset then (offset + corrections
    /// applied so far), so the current offset can be predicted between polls.
    ntp_last: Option<(Instant, i64)>,
    ntp_retry_at: Option<Instant>,
    /// Frequency-locked loop reference: natural offset at the last correction.
    fll_ref: Option<(Instant, i64, Source)>,
    /// Corrections done since start (or since a reset): sets the learning interval.
    learn_count: u32,
    over_count: u32,
    last_source: Option<Source>,
    /// When the clock's rate last changed (slew running, or frequency changed). Frequency
    /// is only refined from measurements taken after the rate has been steady a while.
    rate_changed: Option<Instant>,
    watch: ClockWatch,
}

fn run(shared: SharedRef, ctx: eframe::egui::Context) {
    let mut e = Engine::default();
    let mut last_tick = Instant::now() - TICK;
    // Adopt the frequency correction already in effect (e.g. from a previous run).
    lock(&shared).disc.freq_ppm = clock::frequency_ppm();
    loop {
        std::thread::sleep(Duration::from_millis(200));
        e.watch.check(&shared, &mut e.ntp_last, &mut e.fll_ref);

        let do_check = {
            let mut s = lock(&shared);
            let c = s.request_ntp_check && !s.ntp_check_running;
            if c {
                s.request_ntp_check = false;
                s.ntp_check_running = true;
            }
            c
        };
        if do_check {
            perform_ntp_check(&shared);
            lock(&shared).ntp_check_running = false;
            repaint(&ctx);
        }

        if last_tick.elapsed() >= TICK {
            last_tick = Instant::now();
            e.tick(&shared);
        }
    }
}

impl Engine {
    fn tick(&mut self, shared: &SharedRef) {
        if let Some(w) = clock::service() {
            lock(shared).log(w);
        }
        {
            let mut s = lock(shared);
            s.disc.slew_remaining_ns = clock::slew_remaining_ns();
            s.disc.freq_ppm = clock::frequency_ppm();
            if s.disc.slew_remaining_ns != 0 {
                self.rate_changed = Some(Instant::now());
            }
        }

        let auto = lock(shared).settings.auto_sync;
        let Some((source, offset)) = self.measure(shared) else {
            let mut s = lock(shared);
            s.disc.source = None;
            s.disc.offset_ns = None;
            return;
        };
        if self.last_source != Some(source) {
            // Different references can differ by a few ms: restart frequency learning.
            self.fll_ref = None;
            self.learn_count = 0;
            let mut s = lock(shared);
            let why = s.gps.unusable_reason();
            let msg = match source {
                Source::Gps => "Clock reference: GPS".to_string(),
                Source::Ntp => format!("Clock reference: NTP {} ({why})", s.settings.ntp_server),
            };
            s.log(msg);
            s.next_sync = s.next_sync.min(Instant::now());
            self.last_source = Some(source);
        }
        {
            let mut s = lock(shared);
            s.disc.source = Some(source);
            s.disc.offset_ns = Some(offset);
        }
        if !auto {
            return;
        }

        // ---- large errors: one step, at a safe moment in the FT8/FT4 cycle ----
        let pending = lock(shared).disc.pending_step_ns;
        if pending.is_some() {
            if offset.abs() < STEP_THRESHOLD_NS / 2 {
                let mut s = lock(shared);
                s.disc.pending_step_ns = None;
                s.log("Scheduled step cancelled: the offset is back within range");
            } else if offset.abs() >= STEP_NOW_NS || safe_moment(offset) {
                self.step(shared, source, offset);
            } else {
                lock(shared).disc.pending_step_ns = Some(offset);
            }
            return;
        }
        if offset.abs() >= STEP_THRESHOLD_NS {
            self.over_count += 1;
            if self.over_count >= CONFIRM_TICKS {
                self.over_count = 0;
                if offset.abs() >= STEP_NOW_NS {
                    lock(shared).log(format!(
                        "Clock is {} off – too far for FT8 to decode, stepping it now",
                        fmt_offset(offset)
                    ));
                    self.step(shared, source, offset);
                } else {
                    let mut s = lock(shared);
                    s.disc.pending_step_ns = Some(offset);
                    s.log(format!(
                        "Clock is {} off – it will be stepped once, {:.1}–{:.1} s after the next FT8/FT4 cycle boundary",
                        fmt_offset(offset),
                        SAFE_STEP_WINDOW.0,
                        SAFE_STEP_WINDOW.1
                    ));
                }
            }
            return;
        }
        self.over_count = 0;

        // ---- scheduled smooth correction ----
        let due = {
            let mut s = lock(shared);
            let due = s.request_sync || Instant::now() >= s.next_sync;
            s.request_sync = false;
            due
        };
        if due {
            self.correct(shared, source, offset);
        }
    }

    /// Current offset (reference − system): GPS when usable, otherwise NTP (polled every
    /// 64 s, predicted in between from the corrections applied since).
    fn measure(&mut self, shared: &SharedRef) -> Option<(Source, i64)> {
        let (est, ntp_on, server, applied) = {
            let s = lock(shared);
            (
                s.gps.estimate(s.settings.latency_ms),
                s.settings.ntp_fallback,
                s.settings.ntp_server.clone(),
                s.disc.applied_ns(),
            )
        };
        if let Some(e) = est {
            return Some((Source::Gps, e.offset_ns));
        }
        if !ntp_on {
            return None;
        }
        let poll_due = self.ntp_last.map(|(t, _)| t.elapsed() >= NTP_POLL).unwrap_or(true)
            && self.ntp_retry_at.map(|t| Instant::now() >= t).unwrap_or(true);
        if poll_due {
            match ntp::query(&server, 3) {
                Ok(r) => {
                    let applied = lock(shared).disc.applied_ns();
                    self.ntp_last = Some((Instant::now(), r.offset_ns + applied));
                    self.ntp_retry_at = None;
                    let mut s = lock(shared);
                    s.disc.ntp_ref = Some(Instant::now());
                    if s.disc.last_error.as_deref().is_some_and(|e| e.starts_with("NTP")) {
                        s.disc.last_error = None;
                    }
                    return Some((Source::Ntp, r.offset_ns));
                }
                Err(e) => {
                    self.ntp_retry_at = Some(Instant::now() + NTP_RETRY);
                    let mut s = lock(shared);
                    if s.disc.last_error.as_deref() != Some(e.as_str()) {
                        s.log(format!("{e} (retrying every {} s)", NTP_RETRY.as_secs()));
                    }
                    s.disc.last_error = Some(e);
                }
            }
        }
        self.ntp_last.map(|(_, natural)| (Source::Ntp, natural - applied))
    }

    /// Scheduled correction: refine the frequency from the drift seen since the last
    /// correction, then slew out the remaining offset.
    fn correct(&mut self, shared: &SharedRef, source: Source, offset: i64) {
        let now = Instant::now();
        let applied = lock(shared).disc.applied_ns();
        let natural = offset + applied;
        let mut notes = Vec::new();

        // Frequency-locked loop: residual drift since the last correction. Only when the clock
        // rate has been steady long enough for the offset measurement to be clean.
        let rate_steady = self.rate_changed.is_none_or(|t| now.duration_since(t) >= RATE_SETTLE);
        if let Some((t0, n0, src0)) = self.fll_ref
            && src0 == source
            && rate_steady
            && now.duration_since(t0) >= FLL_MIN_SPAN
            && let Some(cur) = clock::frequency_ppm()
        {
            let residual_ppm = (natural - n0) as f64 / now.duration_since(t0).as_secs_f64() / 1000.0;
            // GPS measurements are precise; NTP over the internet is noisier.
            let gain = if source == Source::Gps { 0.9 } else { 0.4 };
            if residual_ppm.abs() >= 0.05 {
                let new = (cur + gain * residual_ppm).clamp(-clock::MAX_RATE_PPM, clock::MAX_RATE_PPM);
                match clock::set_frequency_ppm(new) {
                    Ok(()) => {
                        self.rate_changed = Some(now);
                        let mut s = lock(shared);
                        s.disc.freq_ppm = Some(new);
                        s.disc.freq_updates += 1;
                        notes.push(format!("drift correction {new:+.2} ppm (was {cur:+.2})"));
                    }
                    Err(e) => notes.push(format!("frequency not changed: {e}")),
                }
            } else {
                notes.push(format!("drift correction {cur:+.2} ppm (unchanged)"));
            }
        }

        // Phase: slew out the offset (replaces any slew still running).
        let ok;
        if offset.abs() >= DEADBAND_NS {
            let before = clock::slew_remaining_ns();
            match clock::slew(offset) {
                Ok(dur) => {
                    let mut s = lock(shared);
                    s.disc.slews_total_ns += offset - before; // the old remainder was replaced
                    s.disc.slews += 1;
                    s.disc.slew_remaining_ns = offset;
                    s.disc.last_error = None;
                    notes.insert(0, format!("slewing it out over {}", fmt_secs(dur)));
                    ok = true;
                }
                Err(e) => {
                    let mut s = lock(shared);
                    s.disc.last_error = Some(e.clone());
                    notes.insert(0, e);
                    ok = false;
                }
            }
        } else {
            notes.insert(0, "no adjustment needed".to_string());
            ok = true;
        }

        // Keep the older reference when the frequency couldn't be refined this time: the
        // natural-offset bookkeeping stays valid across slews, and a longer span is better.
        if rate_steady || self.fll_ref.is_none_or(|r| r.2 != source) {
            self.fll_ref = Some((now, natural, source));
        }
        self.learn_count += 1;
        let message = format!(
            "Correction ({source}): offset {} – {}",
            fmt_offset(offset),
            notes.join(", ")
        );
        let mut s = lock(shared);
        let user = Duration::from_secs(s.settings.interval_min as u64 * 60);
        let learn = LEARN_INTERVAL * 2u32.saturating_pow(self.learn_count.saturating_sub(1).min(5));
        s.next_sync = now + learn.min(user);
        s.log(message.clone());
        s.last_sync = Some(SyncRecord {
            at: Local::now(),
            source: Some(source),
            offset_ns: Some(offset),
            ok,
            message,
        });
    }

    fn step(&mut self, shared: &SharedRef, source: Source, offset: i64) {
        // Cancel any slew first so it doesn't keep adding to the corrected clock.
        let before = clock::slew_remaining_ns();
        if before != 0 && clock::slew(0).is_ok() {
            lock(shared).disc.slews_total_ns -= before;
        }
        let result = clock::step(offset);
        let mut s = lock(shared);
        s.disc.pending_step_ns = None;
        match result {
            Ok(()) => {
                s.gps.apply_step(offset);
                s.disc.steps_total_ns += offset;
                s.disc.steps += 1;
                s.disc.slew_remaining_ns = 0;
                s.disc.last_error = None;
                let phase = cycle_phase(0);
                let msg = format!(
                    "Step ({source}): clock set by {} at {:.1} s into the 15 s cycle",
                    fmt_offset(offset),
                    phase
                );
                s.log(msg.clone());
                s.last_sync = Some(SyncRecord {
                    at: Local::now(),
                    source: Some(source),
                    offset_ns: Some(offset),
                    ok: true,
                    message: msg,
                });
                // Re-check soon after the step; the learning restarts.
                s.next_sync = Instant::now() + Duration::from_secs(15);
                self.learn_count = 0;
                self.fll_ref = None;
            }
            Err(e) => {
                if s.disc.last_error.as_deref() != Some(e.as_str()) {
                    s.log(format!("Step failed: {e}"));
                }
                s.disc.last_error = Some(e);
            }
        }
    }
}

/// Seconds into the current 15 s FT8 cycle, by true time (system time + offset).
fn cycle_phase(offset_ns: i64) -> f64 {
    let true_ns = ntp::unix_ns_now() + offset_ns;
    (true_ns.rem_euclid(15_000_000_000)) as f64 / 1e9
}

fn safe_moment(offset_ns: i64) -> bool {
    let p = cycle_phase(offset_ns);
    p >= SAFE_STEP_WINDOW.0 && p < SAFE_STEP_WINDOW.1
}

/// Detects the system clock jumping by something other than our own steps: another program
/// setting the time (Windows Time, a second sync tool, a user), or the PC resuming from
/// sleep with a stale clock. Compares wall-clock progress with the monotonic clock every
/// 200 ms. (Slews and frequency corrections change the rate by at most 0.05 %, far below
/// the detection threshold.)
#[derive(Default)]
struct ClockWatch {
    last: Option<(Instant, i64, i64)>, // (monotonic, system ns, steps total)
}

/// Jumps larger than this are reported (thread scheduling noise is microseconds).
const JUMP_DETECT_NS: i64 = 20_000_000;
/// Above this, history is discarded and the clock is re-synchronised.
const JUMP_RESET_NS: i64 = 1_000_000_000;

impl ClockWatch {
    fn check(
        &mut self,
        shared: &SharedRef,
        ntp_last: &mut Option<(Instant, i64)>,
        fll: &mut Option<(Instant, i64, Source)>,
    ) {
        let mono = Instant::now();
        let sys = ntp::unix_ns_now();
        let steps = lock(shared).disc.steps_total_ns;
        if let Some((m0, s0, st0)) = self.last {
            let expected = mono.duration_since(m0).as_nanos() as i64 + (steps - st0);
            let jump = (sys - s0) - expected;
            if jump.abs() > JUMP_DETECT_NS {
                let mut s = lock(shared);
                *fll = None;
                if jump.abs() < JUMP_RESET_NS {
                    // Count it like a step so GPS samples and NTP prediction stay consistent;
                    // the normal policy then puts the time right (slew, or a timed step).
                    s.gps.apply_step(jump);
                    s.disc.steps_total_ns += jump;
                    s.log(format!(
                        "System clock was changed by another program ({}) – it will be corrected",
                        fmt_offset(jump)
                    ));
                } else {
                    s.gps.samples.clear();
                    s.disc.ntp_ref = None;
                    *ntp_last = None;
                    s.request_sync = true;
                    s.log(format!(
                        "System clock jumped {} (resume from sleep, or changed by another program) – resynchronising",
                        fmt_offset(jump)
                    ));
                }
            }
        }
        let steps = lock(shared).disc.steps_total_ns;
        self.last = Some((mono, sys, steps));
    }
}

fn perform_ntp_check(shared: &SharedRef) {
    let (server, latency) = {
        let s = lock(shared);
        (s.settings.ntp_server.clone(), s.settings.latency_ms)
    };
    let ntp: Result<NtpResult, String> = ntp::query(&server, 6);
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

pub fn fmt_offset(ns: i64) -> String {
    let ms = ns as f64 / 1e6;
    if ms.abs() >= 10_000.0 {
        format!("{:+.3} s", ms / 1000.0)
    } else {
        format!("{ms:+.2} ms")
    }
}

pub fn fmt_secs(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s < 90.0 {
        format!("{s:.0} s")
    } else {
        format!("{:.1} min", s / 60.0)
    }
}
