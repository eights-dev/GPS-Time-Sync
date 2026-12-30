use crate::config::Settings;
use crate::ntp::NtpResult;
use chrono::{DateTime, Local, NaiveDateTime};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub type SharedRef = Arc<Mutex<Shared>>;

// Clock-discipline policy, built around WSJT-X / FT8 / FT4 requirements:
// keep within ±0.3 s of UTC, time always advancing smoothly, no steps during decoding.

/// Target: the clock is kept well inside this (FT8 decodes best within ±0.3 s).
pub const FT8_TARGET_MS: f64 = 300.0;
/// Offsets below this are slewed (clock runs ≤0.05 % fast/slow). Above it, one step is
/// made, timed just after an FT8/FT4 cycle boundary.
pub const STEP_THRESHOLD_NS: i64 = 200_000_000;
/// At or above this FT8 can't decode anyway, so the step is made immediately.
pub const STEP_NOW_NS: i64 = 1_000_000_000;
/// Offsets smaller than this are left alone (no point adjusting for less than 1 ms).
pub const DEADBAND_NS: i64 = 1_000_000;

/// Whether the window is shown. Background threads only ask for repaints when it is:
/// a hidden window has nothing to redraw (and some platforms would still paint it).
static UI_VISIBLE: AtomicBool = AtomicBool::new(true);

pub fn set_ui_visible(v: bool) {
    UI_VISIBLE.store(v, Ordering::Relaxed);
}

/// Repaint the UI from a background thread, but only if it is visible.
pub fn repaint(ctx: &eframe::egui::Context) {
    if UI_VISIBLE.load(Ordering::Relaxed) {
        ctx.request_repaint();
    }
}

pub fn lock(s: &SharedRef) -> MutexGuard<'_, Shared> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Conn {
    Searching,
    Connected { port: String, baud: u32 },
    Error(String),
}

/// One timing sample per NMEA burst: the GPS epoch time, the system clock reading at the
/// moment the burst's first bytes arrived, and the monotonic instant of that moment.
#[derive(Debug, Clone, Copy)]
pub struct TimeSample {
    pub gps_ns: i64,
    pub sys_ns: i64,
    pub rx: Instant,
}

#[derive(Debug, Clone)]
pub struct GpsStatus {
    pub conn: Conn,
    pub valid_fix: bool,
    pub last_valid: Option<Instant>,
    pub last_data: Option<Instant>,
    pub fix_type: u8, // from GSA: 1 none, 2 = 2D, 3 = 3D
    pub quality: u8,  // from GGA
    pub satellites: u8,
    pub in_view: BTreeMap<String, u8>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub altitude_m: Option<f64>,
    /// Speed over ground (km/h) and course over ground (degrees true).
    pub speed_kmh: Option<f64>,
    pub course_deg: Option<f64>,
    pub gps_time: Option<NaiveDateTime>,
    pub warning: Option<String>,
    pub samples: VecDeque<TimeSample>,
    /// Satellites from GSV, keyed by (talker, PRN).
    pub sats: BTreeMap<(String, u16), Sat>,
    /// PRNs used in the fix (from GSA) and when they were last reported.
    pub used: BTreeMap<u16, Instant>,
    /// USB identity of the port (e.g. "u-blox 7 - GPS/GNSS Receiver [1546:01A7]").
    pub usb_desc: Option<String>,
    /// Set when the receiver answered a UBX MON-VER poll.
    pub ublox: Option<crate::ubx::Version>,
    /// Latest UBX NAV-TIMEUTC (u-blox only).
    pub time_utc: Option<(crate::ubx::TimeUtc, Instant)>,
}

#[derive(Debug, Clone, Copy)]
pub struct Sat {
    pub elevation: Option<u8>,
    pub azimuth: Option<u16>,
    pub snr: Option<u8>,
    pub seen: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Constellation {
    Gps,
    Sbas,
    Glonass,
    Qzss,
    Galileo,
    BeiDou,
    Other,
}

impl Constellation {
    pub fn name(self) -> &'static str {
        match self {
            Constellation::Gps => "GPS",
            Constellation::Sbas => "SBAS",
            Constellation::Glonass => "GLONASS",
            Constellation::Qzss => "QZSS",
            Constellation::Galileo => "Galileo",
            Constellation::BeiDou => "BeiDou",
            Constellation::Other => "Other",
        }
    }

    /// Classify a satellite from its NMEA talker and PRN. Handles the NMEA 2.3 numbering
    /// u-blox 6/7 use (GPS 1–32, SBAS 33–64 = PRN 120–151, GLONASS 65–96, QZSS 193–197)
    /// and NMEA 4.x talkers from newer receivers. Returns the constellation and a label
    /// like "G12", "S133", "R7", "J193".
    pub fn classify(talker: &str, prn: u16) -> (Constellation, String) {
        let c = match talker {
            "GL" => Constellation::Glonass,
            "GA" => Constellation::Galileo,
            "BD" | "GB" => Constellation::BeiDou,
            "GQ" | "QZ" => Constellation::Qzss,
            _ => match prn {
                1..=32 => Constellation::Gps,
                33..=64 | 120..=158 => Constellation::Sbas,
                65..=96 => Constellation::Glonass,
                193..=200 => Constellation::Qzss,
                201..=237 => Constellation::BeiDou,
                301..=336 => Constellation::Galileo,
                _ => Constellation::Other,
            },
        };
        let label = match c {
            Constellation::Gps => format!("G{prn}"),
            Constellation::Sbas => format!("S{}", if prn <= 64 { prn + 87 } else { prn }),
            Constellation::Glonass => format!("R{}", if prn >= 65 { prn - 64 } else { prn }),
            Constellation::Qzss => format!("J{prn}"),
            Constellation::Galileo => format!("E{}", if prn > 300 { prn - 300 } else { prn }),
            Constellation::BeiDou => format!("C{}", if prn > 200 { prn - 200 } else { prn }),
            Constellation::Other => format!("?{prn}"),
        };
        (c, label)
    }
}

impl Default for GpsStatus {
    fn default() -> Self {
        Self {
            conn: Conn::Searching,
            valid_fix: false,
            last_valid: None,
            last_data: None,
            fix_type: 0,
            quality: 0,
            satellites: 0,
            in_view: BTreeMap::new(),
            lat: None,
            lon: None,
            altitude_m: None,
            speed_kmh: None,
            course_deg: None,
            gps_time: None,
            warning: None,
            samples: VecDeque::new(),
            sats: BTreeMap::new(),
            used: BTreeMap::new(),
            usb_desc: None,
            ublox: None,
            time_utc: None,
        }
    }
}

/// How long timing samples are kept.
const DRIFT_WINDOW: Duration = Duration::from_secs(30);
/// Recent samples used for outlier rejection and the lock check.
const OFFSET_WINDOW: Duration = Duration::from_secs(20);
/// Samples used for the current offset (seconds).
const OFFSET_WINDOW_S: f64 = 8.0;
/// Samples used for the current clock rate (seconds).
const RATE_WINDOW_S: f64 = 20.0;
const MIN_SAMPLES: usize = 3;
const OUTLIER_NS: i64 = 100_000_000;

#[derive(Debug, Clone, Copy)]
pub struct GpsEstimate {
    /// GPS time minus system time right now (ns). Positive = system clock is behind.
    pub offset_ns: i64,
    /// Standard deviation of the per-second measurements around the fit (timing jitter).
    pub jitter_ns: i64,
}

impl GpsStatus {
    pub fn total_in_view(&self) -> u32 {
        self.in_view.values().map(|&v| v as u32).sum()
    }

    /// Satellites currently reported (seen in GSV within the last few seconds), with
    /// constellation, label and whether they are used in the fix.
    pub fn visible_sats(&self) -> Vec<(Constellation, String, Sat, bool)> {
        let mut v: Vec<_> = self
            .sats
            .iter()
            .filter(|(_, s)| s.seen.elapsed() < Duration::from_secs(4))
            .map(|((talker, prn), s)| {
                let (c, label) = Constellation::classify(talker, *prn);
                let used = self
                    .used
                    .get(prn)
                    .map(|t| t.elapsed() < Duration::from_secs(3))
                    .unwrap_or(false);
                (c, label, *s, used)
            })
            .collect();
        v.sort_by(|a, b| (a.0, a.1.len(), &a.1).cmp(&(b.0, b.1.len(), &b.1)));
        v
    }

    /// Why GPS can't be used for timing right now (only meaningful when `estimate` is None).
    pub fn unusable_reason(&self) -> &'static str {
        if !matches!(self.conn, Conn::Connected { .. }) {
            "no GPS receiver connected"
        } else if !self.valid_fix {
            "no GPS fix"
        } else if self.utc_valid() == Some(false) {
            "GPS time not yet valid UTC (receiver waiting for leap-second data)"
        } else if self.warning.is_some() {
            "GPS date implausible"
        } else {
            "still collecting GPS timing samples"
        }
    }

    /// u-blox: Some(false) while the receiver doesn't yet know GPS–UTC leap seconds.
    /// None for receivers that don't report it (generic NMEA).
    pub fn utc_valid(&self) -> Option<bool> {
        self.time_utc
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(5))
            .map(|(t, _)| t.valid_utc)
    }

    pub fn locked(&self) -> bool {
        self.valid_fix
            && self
                .last_valid
                .map(|t| t.elapsed() < Duration::from_secs(3))
                .unwrap_or(false)
            && self.samples.iter().filter(|s| s.rx.elapsed() < OFFSET_WINDOW).count() >= MIN_SAMPLES
    }

    pub fn push_sample(&mut self, s: TimeSample) {
        self.samples.push_back(s);
        while self
            .samples
            .front()
            .map(|f| f.rx.elapsed() > DRIFT_WINDOW)
            .unwrap_or(false)
            || self.samples.len() > 300
        {
            self.samples.pop_front();
        }
    }

    /// The system clock was stepped by `delta_ns`: shift stored readings so that the
    /// sample history stays continuous (needed for drift estimation).
    pub fn apply_step(&mut self, delta_ns: i64) {
        for s in &mut self.samples {
            s.sys_ns += delta_ns;
        }
    }

    /// Current GPS − system offset: outlier rejection, linear drift fit over ~2 min,
    /// then the median of recent samples projected to "now".
    pub fn estimate(&self, latency_ms: f64) -> Option<GpsEstimate> {
        if !self.locked() {
            return None;
        }
        let lat_ns = (latency_ms * 1e6) as i64;
        let now = Instant::now();
        // (seconds before now — negative, offset ns)
        let pts: Vec<(f64, i64)> = self
            .samples
            .iter()
            .map(|s| (-now.duration_since(s.rx).as_secs_f64(), s.gps_ns + lat_ns - s.sys_ns))
            .collect();

        // Reject outliers (glitches, stale buffered data) relative to the recent median.
        let mut recent: Vec<i64> = pts
            .iter()
            .filter(|(t, _)| -t < OFFSET_WINDOW.as_secs_f64())
            .map(|p| p.1)
            .collect();
        if recent.len() < MIN_SAMPLES {
            return None;
        }
        recent.sort_unstable();
        let m0 = median(&recent);
        let inliers: Vec<(f64, i64)> = pts.into_iter().filter(|(_, o)| (o - m0).abs() <= OUTLIER_NS).collect();

        // Rate over the last 20 s only: the clock's rate changes whenever a slew starts or
        // ends, so a longer fit would mix rates and bias the projected offset.
        let rate_pts: Vec<(f64, i64)> = inliers.iter().copied().filter(|(t, _)| -t < RATE_WINDOW_S).collect();
        let span = rate_pts.first().map(|f| -f.0).unwrap_or(0.0);
        let slope = if rate_pts.len() >= 6 && span >= 5.0 {
            let n = rate_pts.len() as f64;
            let mt = rate_pts.iter().map(|p| p.0).sum::<f64>() / n;
            let mo = rate_pts.iter().map(|p| p.1 as f64).sum::<f64>() / n;
            let (mut sxy, mut sxx) = (0.0, 0.0);
            for (t, o) in &rate_pts {
                sxy += (t - mt) * (*o as f64 - mo);
                sxx += (t - mt) * (t - mt);
            }
            if sxx > 0.0 { sxy / sxx } else { 0.0 }
        } else {
            0.0
        };

        // Offset: the last few seconds of samples, each projected to "now", median.
        let mut proj: Vec<i64> = inliers
            .iter()
            .filter(|(t, _)| -t < OFFSET_WINDOW_S)
            .map(|(t, o)| (*o as f64 - slope * t) as i64)
            .collect();
        if proj.len() < MIN_SAMPLES {
            return None;
        }
        proj.sort_unstable();
        let offset = median(&proj);
        // Jitter: scatter of the 20 s of samples around the fitted line.
        let resid: Vec<f64> = rate_pts
            .iter()
            .map(|(t, o)| *o as f64 - slope * t - offset as f64)
            .collect();
        let var = if resid.is_empty() {
            0.0
        } else {
            resid.iter().map(|r| r * r).sum::<f64>() / resid.len() as f64
        };
        Some(GpsEstimate {
            offset_ns: offset,
            jitter_ns: var.sqrt() as i64,
        })
    }
}

/// Median of a sorted, non-empty slice.
fn median(sorted: &[i64]) -> i64 {
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Gps,
    Ntp,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Source::Gps => "GPS",
            Source::Ntp => "NTP",
        })
    }
}

#[derive(Debug, Clone)]
pub struct SyncRecord {
    pub at: DateTime<Local>,
    pub source: Option<Source>,
    pub offset_ns: Option<i64>,
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct NtpCheck {
    pub at: DateTime<Local>,
    pub ntp: Result<NtpResult, String>,
    pub gps: Option<GpsEstimate>,
    /// Latency setting in effect when the GPS estimate was taken.
    pub latency_ms: f64,
}

/// Clock-discipline state (shown in the UI, maintained by engine.rs).
#[derive(Debug, Clone, Default)]
pub struct Disc {
    /// Reference in use right now.
    pub source: Option<Source>,
    /// Latest offset (reference − system): measured every second with GPS, predicted
    /// between polls with NTP.
    pub offset_ns: Option<i64>,
    /// Frequency correction applied to the clock (ppm, + = runs faster). None where the
    /// OS has no frequency control (macOS).
    pub freq_ppm: Option<f64>,
    /// Number of times the frequency has been refined from measurements.
    pub freq_updates: u32,
    /// Offset still being slewed out.
    pub slew_remaining_ns: i64,
    /// A step waiting for the next safe moment in the FT8/FT4 cycle.
    pub pending_step_ns: Option<i64>,
    pub slews: u64,
    pub steps: u64,
    /// Sum of all steps (ours and any detected from other programs): keeps GPS samples and
    /// the jump detector consistent.
    pub steps_total_ns: i64,
    /// Sum of all slews started (for NTP prediction between polls).
    pub slews_total_ns: i64,
    /// When NTP was last polled.
    pub ntp_ref: Option<Instant>,
    pub last_error: Option<String>,
}

impl Disc {
    /// Total correction actually applied so far (steps + completed part of slews).
    pub fn applied_ns(&self) -> i64 {
        self.steps_total_ns + self.slews_total_ns - self.slew_remaining_ns
    }
}

pub struct Shared {
    pub settings: Settings,
    pub gps: GpsStatus,
    pub disc: Disc,
    pub last_sync: Option<SyncRecord>,
    pub next_sync: Instant,
    pub ntp_check: Option<NtpCheck>,
    pub ntp_check_running: bool,
    pub request_sync: bool,
    pub request_ntp_check: bool,
    pub log: VecDeque<String>,
    /// Bumped on every log change so the UI only rebuilds its text when needed.
    pub log_version: u64,
}

impl Shared {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            gps: GpsStatus::default(),
            disc: Disc::default(),
            last_sync: None,
            // First correction as soon as GPS or NTP gives a measurement (see engine.rs).
            next_sync: Instant::now(),
            ntp_check: None,
            ntp_check_running: false,
            request_sync: false,
            request_ntp_check: false,
            log: VecDeque::new(),
            log_version: 0,
        }
    }

    pub fn log(&mut self, msg: impl Into<String>) {
        let line = format!("{}  {}", Local::now().format("%H:%M:%S"), msg.into());
        eprintln!("{line}");
        self.log.push_back(line);
        while self.log.len() > 1000 {
            self.log.pop_front();
        }
        self.log_version += 1;
    }
}
