//! Background thread: finds the GPS receiver on a serial port, reads NMEA,
//! logs what it receives, and records timing samples.
//!
//! Timing method: a receiver emits one burst of sentences per second, starting
//! shortly after the second boundary the sentences describe. We timestamp the
//! first bytes of each burst (after a quiet gap) with both the system clock and the
//! monotonic clock and pair that with the RMC time from the same burst. A
//! configurable latency covers the fixed delay between the true second boundary
//! and the first byte arriving.

use crate::nmea::{self, Sentence};
use crate::ntp::unix_ns_now;
use crate::state::{Conn, GpsStatus, Sat, SharedRef, TimeSample, lock, repaint};
use crate::ubx::{self, Item, Msg};
use chrono::Datelike;
use serialport::{SerialPort, SerialPortType};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

const BURST_GAP: Duration = Duration::from_millis(100);
const NO_DATA_TIMEOUT: Duration = Duration::from_secs(5);
const MIN_PLAUSIBLE_YEAR: i32 = 2025;
const PROBE_TIME: Duration = Duration::from_millis(2500);
const ALL_BAUDS: [u32; 5] = [4800, 9600, 38400, 115200, 19200];

pub fn spawn(shared: SharedRef, ctx: eframe::egui::Context) {
    std::thread::Builder::new()
        .name("gps-reader".into())
        .spawn(move || run(shared, ctx))
        .expect("spawn gps thread");
}

/// Ports worth showing in the UI drop-down.
pub fn list_ports() -> Vec<String> {
    let mut v: Vec<String> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.port_name)
        .filter(|n| !n.starts_with("/dev/tty.")) // macOS: use the /dev/cu.* twin (doesn't block on DCD)
        .collect();
    v.sort();
    v.dedup();
    v
}

fn run(shared: SharedRef, ctx: eframe::egui::Context) {
    // Only log an error again when it changes, so a retry loop doesn't flood the log.
    let mut last_err_logged = String::new();
    loop {
        let (want_port, want_baud, key) = {
            let s = lock(&shared);
            (s.settings.port.clone(), s.settings.baud, s.settings.receiver_key())
        };
        {
            let mut s = lock(&shared);
            s.gps = GpsStatus::default();
        }
        repaint(&ctx);

        let found = if want_port.is_empty() {
            autodetect(want_baud)
        } else {
            open_manual(&want_port, want_baud)
        };

        match found {
            Ok(Found {
                port,
                name,
                baud,
                first_line,
            }) => {
                let usb = usb_description(&name);
                {
                    let mut s = lock(&shared);
                    s.gps.conn = Conn::Connected {
                        port: name.clone(),
                        baud,
                    };
                    s.gps.usb_desc = usb.clone();
                    let note = if !want_port.is_empty() && baud != want_baud {
                        format!(" (detected; the setting says {want_baud})")
                    } else {
                        String::new()
                    };
                    s.log(format!("GPS: CONNECTED to {name} @ {baud} baud{note} – receiving NMEA"));
                    if let Some(u) = &usb {
                        s.log(format!("GPS: USB device: {u}"));
                    }
                    s.log(format!("GPS: first sentence: {first_line}"));
                }
                last_err_logged.clear();
                repaint(&ctx);
                let why = read_loop(port, &key, &shared, &ctx);
                let mut s = lock(&shared);
                s.log(format!("GPS: DISCONNECTED from {name} – {why}"));
                s.gps = GpsStatus::default();
            }
            Err(e) => {
                let mut s = lock(&shared);
                if e != last_err_logged {
                    s.log(format!("GPS: {e}"));
                    last_err_logged = e.clone();
                }
                s.gps.conn = Conn::Error(e);
            }
        }
        repaint(&ctx);
        // Retry after a pause, but react quickly if the user changes the port.
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(150));
            if lock(&shared).settings.receiver_key() != key {
                break;
            }
        }
    }
}

/// "product [VID:PID]" for USB serial ports, used for logging and to recognise u-blox.
fn usb_description(name: &str) -> Option<String> {
    let ports = serialport::available_ports().ok()?;
    let p = ports.into_iter().find(|p| p.port_name.eq_ignore_ascii_case(name))?;
    match p.port_type {
        SerialPortType::UsbPort(u) => {
            let prod = u
                .product
                .or(u.manufacturer)
                .unwrap_or_else(|| "USB serial device".into());
            Some(format!("{prod} [{:04X}:{:04X}]", u.vid, u.pid))
        }
        _ => None,
    }
}

/// u-blox AG USB vendor ID (u-blox 5/6/7/8 receivers, e.g. 1546:01A7 = u-blox 7).
const UBLOX_VID: u16 = 0x1546;

struct Found {
    port: Box<dyn SerialPort>,
    name: String,
    baud: u32,
    first_line: String,
}

fn open(name: &str, baud: u32, timeout: Duration) -> serialport::Result<Box<dyn SerialPort>> {
    let mut p = serialport::new(name, baud).timeout(timeout).open()?;
    // Some USB receivers (CDC-ACM) only transmit once DTR is asserted.
    let _ = p.write_data_terminal_ready(true);
    Ok(p)
}

/// Turn an open() failure into an actionable message. On Windows, "Access is denied"
/// on a port that still exists means another program has it open (COM ports are exclusive).
fn describe_open_error(name: &str, e: &serialport::Error) -> String {
    let exists = serialport::available_ports()
        .map(|v| v.iter().any(|p| p.port_name.eq_ignore_ascii_case(name)))
        .unwrap_or(false);
    let msg = e.to_string();
    if exists && (msg.to_lowercase().contains("denied") || e.kind() == serialport::ErrorKind::NoDevice) {
        if cfg!(windows) {
            format!(
                "port is in use by another program ({msg}). Close other GPS/serial software, \
                 another copy of this app, or disable the Windows GNSS/location sensor driver for this device."
            )
        } else {
            format!(
                "port is busy or not accessible ({msg}). Close other programs using it (e.g. gpsd) and check permissions."
            )
        }
    } else {
        msg
    }
}

fn baud_order(preferred: u32) -> Vec<u32> {
    let mut v = vec![preferred];
    v.extend(ALL_BAUDS.iter().copied().filter(|b| *b != preferred));
    v
}

/// Open a user-selected port. If the configured baud yields no valid NMEA, try the others.
fn open_manual(name: &str, baud: u32) -> Result<Found, String> {
    let mut tried = Vec::new();
    let mut last_probe = Probe::default();
    for b in baud_order(baud) {
        let mut port = open(name, b, Duration::from_millis(200))
            .map_err(|e| format!("{name}: {}", describe_open_error(name, &e)))?;
        let p = probe_nmea(&mut *port, PROBE_TIME);
        if let Some(first_line) = p.first_valid.clone() {
            return Ok(Found {
                port,
                name: name.to_string(),
                baud: b,
                first_line,
            });
        }
        tried.push(format!("{b}: {} bytes", p.bytes));
        last_probe = if p.bytes > last_probe.bytes { p } else { last_probe };
        // A CDC-ACM device that sends nothing at all won't start at another baud; one retry is enough.
        if tried.len() >= 2 && last_probe.bytes == 0 {
            break;
        }
    }
    if last_probe.bytes == 0 {
        Err(format!(
            "{name}: opened, but the device sent no data (tried {}). Is this the GPS port? Unplug/replug the dongle.",
            tried.join(", ")
        ))
    } else {
        Err(format!(
            "{name}: receiving data but no valid NMEA at any baud rate ({}). Sample: {}",
            tried.join(", "),
            last_probe.sample
        ))
    }
}

/// Probe likely ports/baud rates for valid NMEA.
fn autodetect(preferred_baud: u32) -> Result<Found, String> {
    let ports = serialport::available_ports().map_err(|e| format!("cannot list serial ports: {e}"))?;
    let mut candidates: Vec<(u8, String)> = ports
        .into_iter()
        .filter(|p| !p.port_name.starts_with("/dev/tty."))
        .filter_map(|p| {
            let n = p.port_name.to_lowercase();
            let rank = match &p.port_type {
                SerialPortType::UsbPort(u) if u.vid == UBLOX_VID => 0,
                SerialPortType::UsbPort(_) => 1,
                _ if n.contains("usb") || n.contains("acm") => 2,
                // Built-in COM ports on Windows are cheap to probe; skip legacy /dev/ttyS* on Unix.
                _ if cfg!(windows) => 3,
                _ => return None,
            };
            Some((rank, p.port_name))
        })
        .collect();
    candidates.sort();

    let mut problems: Vec<String> = Vec::new();
    for (_, name) in &candidates {
        for baud in baud_order(preferred_baud) {
            let mut port = match open(name, baud, Duration::from_millis(200)) {
                Ok(p) => p,
                Err(e) => {
                    problems.push(format!("{name}: {}", describe_open_error(name, &e)));
                    break;
                }
            };
            let p = probe_nmea(&mut *port, PROBE_TIME);
            if let Some(first_line) = p.first_valid {
                return Ok(Found {
                    port,
                    name: name.clone(),
                    baud,
                    first_line,
                });
            }
            if p.bytes == 0 {
                break; // silent port: don't waste time on other bauds
            }
        }
    }
    let names: Vec<&str> = candidates.iter().map(|c| c.1.as_str()).collect();
    let mut msg = format!(
        "no GPS receiver found by auto-detect (checked: {})",
        if names.is_empty() {
            "no USB serial ports".to_string()
        } else {
            names.join(", ")
        }
    );
    if !problems.is_empty() {
        msg.push_str(&format!(". Could not open: {}", problems.join("; ")));
    }
    Err(msg)
}

#[derive(Default, Clone)]
struct Probe {
    first_valid: Option<String>,
    bytes: usize,
    sample: String,
}

fn probe_nmea(port: &mut dyn SerialPort, within: Duration) -> Probe {
    let start = Instant::now();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    let mut out = Probe::default();
    while start.elapsed() < within {
        match port.read(&mut chunk) {
            Ok(n) if n > 0 => {
                buf.extend_from_slice(&chunk[..n]);
                out.bytes += n;
                for line in buf.split(|&b| b == b'\n') {
                    if let Ok(s) = std::str::from_utf8(line)
                        && nmea::checked_body(s).is_some()
                    {
                        out.first_valid = Some(s.trim().to_string());
                        return out;
                    }
                }
                if buf.len() > 8192 {
                    break; // lots of bytes, no valid NMEA: wrong baud
                }
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::TimedOut => {}
            Err(_) => break,
        }
    }
    out.sample = printable_sample(&buf, 60);
    out
}

/// Show received bytes safely: printable ASCII as-is, everything else as \xNN.
fn printable_sample(buf: &[u8], max: usize) -> String {
    let mut s = String::new();
    for &b in buf.iter().take(max) {
        match b {
            b'\r' => s.push_str("\\r"),
            b'\n' => s.push_str("\\n"),
            0x20..=0x7e => s.push(b as char),
            _ => s.push_str(&format!("\\x{b:02X}")),
        }
    }
    if buf.len() > max {
        s.push('…');
    }
    s
}

/// Per-connection bookkeeping used for logging and u-blox setup.
struct ReadCtx {
    burst_start: Option<(Instant, i64)>,
    bursts_seen: u32,
    burst_sampled: bool,
    last_rmc: Option<String>,
    last_gga: Option<String>,
    last_nmea_log: Instant,
    last_fix: Option<bool>,
    last_utc_valid: Option<bool>,
    sentences: u64,
    bad_lines: u64,
    ubx_msgs: u64,
    /// u-blox handshake: when MON-VER was sent, and whether we've concluded.
    ver_polled_at: Option<Instant>,
    ver_retries: u8,
    identified: bool,
    pending_cfg: std::collections::VecDeque<Vec<u8>>,
    cfg_names: Vec<((u8, u8), &'static str)>,
}

fn read_loop(
    mut port: Box<dyn SerialPort>,
    key: &(String, u32, bool, bool, String),
    shared: &SharedRef,
    ctx: &eframe::egui::Context,
) -> String {
    let _ = port.set_timeout(Duration::from_millis(250));
    // Drop anything queued earlier: stale sentences would pair old GPS times with fresh timestamps.
    let _ = port.clear(serialport::ClearBuffer::Input);
    let mut chunk = [0u8; 1024];
    let mut splitter = ubx::Splitter::default();
    let mut last_rx: Option<Instant> = None;
    let mut last_good = Instant::now();
    let ublox_enabled = key.2;
    let mut rc = ReadCtx {
        burst_start: None,
        bursts_seen: 0,
        burst_sampled: true,
        last_rmc: None,
        last_gga: None,
        last_nmea_log: Instant::now(),
        last_fix: None,
        last_utc_valid: None,
        sentences: 0,
        bad_lines: 0,
        ubx_msgs: 0,
        ver_polled_at: None,
        ver_retries: 0,
        identified: !ublox_enabled,
        pending_cfg: Default::default(),
        cfg_names: Vec::new(),
    };
    if ublox_enabled {
        // Ask "are you a u-blox?" – generic NMEA receivers simply ignore this.
        let _ = port.write_all(&ubx::poll(ubx::MON_VER));
        rc.ver_polled_at = Some(Instant::now());
    }

    loop {
        let log_every = {
            let s = lock(shared);
            if &s.settings.receiver_key() != key {
                return "settings changed – reopening".into();
            }
            Duration::from_secs(s.settings.nmea_log_secs.max(1) as u64)
        };

        // u-blox handshake timeout → treat as a generic NMEA receiver.
        if !rc.identified
            && rc
                .ver_polled_at
                .map(|t| t.elapsed() > Duration::from_millis(1500))
                .unwrap_or(false)
        {
            if rc.ver_retries < 2 {
                rc.ver_retries += 1;
                let _ = port.write_all(&ubx::poll(ubx::MON_VER));
                rc.ver_polled_at = Some(Instant::now());
            } else {
                rc.identified = true;
                lock(shared).log("GPS: no UBX reply – using it as a generic NMEA receiver (no u-blox features)");
            }
        }
        // Send queued u-blox configuration, one message per loop (the receiver ACKs each).
        if let Some(frame) = rc.pending_cfg.pop_front() {
            let _ = port.write_all(&frame);
        }

        match port.read(&mut chunk) {
            Ok(0) => {}
            Ok(n) => {
                let now = Instant::now();
                let now_sys = unix_ns_now();
                if last_rx.map(|t| now.duration_since(t) > BURST_GAP).unwrap_or(true) {
                    rc.burst_start = Some((now, now_sys));
                    rc.bursts_seen += 1;
                    repaint(ctx); // once per second is plenty for the UI
                    // The first burst after opening may have started before we were listening.
                    rc.burst_sampled = rc.bursts_seen < 2;
                }
                last_rx = Some(now);
                for &b in &chunk[..n] {
                    match splitter.push(b) {
                        Some(Item::Nmea(text)) => match nmea::parse(&text) {
                            Some(sentence) => {
                                last_good = now;
                                rc.sentences += 1;
                                handle(sentence, &text, shared, &mut rc);
                            }
                            None => rc.bad_lines += 1,
                        },
                        Some(Item::Ubx(msg)) => {
                            last_good = now;
                            rc.ubx_msgs += 1;
                            handle_ubx(msg, key, shared, &mut rc);
                        }
                        None => {}
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::TimedOut => {}
            Err(e) => return format!("read error: {e} (device unplugged?)"),
        }

        if rc.last_nmea_log.elapsed() >= log_every {
            rc.last_nmea_log = Instant::now();
            log_summary(shared, &mut rc);
        }
        if last_good.elapsed() > NO_DATA_TIMEOUT {
            return "no valid NMEA data for 5 s".into();
        }
    }
}

fn log_summary(shared: &SharedRef, rc: &mut ReadCtx) {
    let mut s = lock(shared);
    let g = &s.gps;
    let mut per: BTreeMap<&'static str, (u32, u32)> = BTreeMap::new(); // name -> (in view, used)
    for (c, _, _, used) in g.visible_sats() {
        let e = per.entry(c.name()).or_default();
        e.0 += 1;
        e.1 += used as u32;
    }
    let sats = if per.is_empty() {
        format!("{} used / {} in view", g.satellites, g.total_in_view())
    } else {
        per.iter()
            .map(|(n, (v, u))| format!("{n} {u}/{v}"))
            .collect::<Vec<_>>()
            .join(", ")
            + " (used/in view)"
    };
    let utc = match (g.utc_valid(), g.time_utc) {
        (Some(true), Some((t, _))) => format!(", UTC valid, receiver time accuracy {} ns", t.t_acc_ns),
        (Some(false), _) => ", UTC NOT yet valid (leap seconds unknown)".to_string(),
        _ => String::new(),
    };
    let summary = format!(
        "GPS data: {} NMEA{}{} , fix {}, {sats}{utc}",
        rc.sentences,
        if rc.ubx_msgs > 0 {
            format!(" + {} UBX", rc.ubx_msgs)
        } else {
            String::new()
        },
        if rc.bad_lines > 0 {
            format!(" ({} bad)", rc.bad_lines)
        } else {
            String::new()
        },
        if g.valid_fix {
            "VALID"
        } else {
            "NONE (receiver still searching)"
        },
    )
    .replace(" ,", ",");
    let (rmc, gga) = (rc.last_rmc.take(), rc.last_gga.take());
    s.log(summary);
    if let Some(l) = rmc {
        s.log(format!("  {l}"));
    }
    if let Some(l) = gga {
        s.log(format!("  {l}"));
    }
    rc.sentences = 0;
    rc.bad_lines = 0;
    rc.ubx_msgs = 0;
}

fn handle_ubx(msg: Msg, key: &(String, u32, bool, bool, String), shared: &SharedRef, rc: &mut ReadCtx) {
    let mut s = lock(shared);
    match msg {
        Msg::Version(v) => {
            if s.gps.ublox.is_some() {
                return;
            }
            s.log(format!(
                "GPS: {} detected – hardware {}, firmware {}{}",
                v.model(),
                v.hw,
                v.sw,
                if v.extensions.is_empty() {
                    String::new()
                } else {
                    format!(", {}", v.extensions.join(", "))
                }
            ));
            // Timing-oriented configuration (RAM only: unplugging the dongle restores its defaults).
            let (stationary, gnss) = (key.3, key.4.as_str());
            let mut cfg: Vec<(Vec<u8>, (u8, u8), &'static str)> = vec![
                (
                    ubx::cfg_msg(0x01, ubx::NAV_TIMEUTC.1, 1),
                    ubx::CFG_MSG,
                    "enable NAV-TIMEUTC (UTC validity / accuracy)",
                ),
                (ubx::cfg_msg(0xF0, ubx::NMEA_ZDA, 1), ubx::CFG_MSG, "enable ZDA"),
                (ubx::cfg_msg(0xF0, ubx::NMEA_GLL, 0), ubx::CFG_MSG, "disable GLL"),
                (ubx::cfg_msg(0xF0, ubx::NMEA_VTG, 0), ubx::CFG_MSG, "disable VTG"),
                (
                    ubx::cfg_nav5_dyn_model(if stationary { 2 } else { 0 }),
                    ubx::CFG_NAV5,
                    if stationary {
                        "dynamic model: stationary"
                    } else {
                        "dynamic model: portable"
                    },
                ),
            ];
            if v.is_ublox7() {
                match gnss {
                    "gps" => cfg.push((
                        ubx::cfg_gnss_ublox7(ubx::GnssSelect::Gps),
                        ubx::CFG_GNSS,
                        "constellation: GPS + QZSS + SBAS",
                    )),
                    "glonass" => cfg.push((
                        ubx::cfg_gnss_ublox7(ubx::GnssSelect::Glonass),
                        ubx::CFG_GNSS,
                        "constellation: GLONASS",
                    )),
                    _ => {}
                }
            } else if gnss != "unchanged" {
                s.log("GPS: constellation selection is only implemented for u-blox 7 – leaving it unchanged");
            }
            let names: Vec<&str> = cfg.iter().map(|c| c.2).collect();
            s.log(format!("GPS: configuring receiver: {}", names.join(", ")));
            rc.cfg_names = cfg.iter().map(|c| (c.1, c.2)).collect();
            rc.pending_cfg = cfg.into_iter().map(|c| c.0).collect();
            s.gps.ublox = Some(v);
            rc.identified = true;
        }
        Msg::Ack { class, id } => {
            if let Some(pos) = rc.cfg_names.iter().position(|(m, _)| *m == (class, id)) {
                let (_, what) = rc.cfg_names.remove(pos);
                if (class, id) == ubx::CFG_GNSS {
                    s.log(format!(
                        "GPS: receiver accepted {what} – it restarts tracking; a new fix can take a minute"
                    ));
                }
                if rc.cfg_names.is_empty() {
                    s.log("GPS: receiver configuration accepted");
                }
            }
        }
        Msg::Nak { class, id } => {
            let what = rc
                .cfg_names
                .iter()
                .position(|(m, _)| *m == (class, id))
                .map(|p| rc.cfg_names.remove(p).1)
                .unwrap_or("a configuration message");
            s.log(format!("GPS: receiver REJECTED {what} (UBX NAK {class:02X}-{id:02X})"));
        }
        Msg::TimeUtc(t) => {
            s.gps.time_utc = Some((t, Instant::now()));
            if rc.last_utc_valid != Some(t.valid_utc) {
                if t.valid_utc {
                    s.log(format!(
                        "GPS: UTC is valid (leap seconds known), receiver time accuracy {} ns",
                        t.t_acc_ns
                    ));
                } else {
                    s.log(
                        "GPS: receiver time is NOT yet valid UTC (leap-second data not received). \
                         Waiting before using it – this can take up to 12.5 minutes after a cold start.",
                    );
                }
                rc.last_utc_valid = Some(t.valid_utc);
            }
        }
        Msg::Other { .. } => {}
    }
}

fn handle(sentence: Sentence, raw: &str, shared: &SharedRef, rc: &mut ReadCtx) {
    let now = Instant::now();
    let mut s = lock(shared);
    s.gps.last_data = Some(now);
    let mut fix_msg: Option<String> = None;
    match sentence {
        Sentence::Rmc(r) => {
            rc.last_rmc = Some(raw.to_string());
            let utc_valid = s.gps.utc_valid();
            let g = &mut s.gps;
            g.valid_fix = r.valid;
            if rc.last_fix != Some(r.valid) {
                fix_msg = Some(if r.valid {
                    "GPS: FIX ACQUIRED".to_string()
                } else if rc.last_fix.is_none() {
                    "GPS: no fix yet – receiver is searching for satellites (needs a clear sky view)".to_string()
                } else {
                    "GPS: FIX LOST".to_string()
                });
                rc.last_fix = Some(r.valid);
            }
            if r.valid {
                g.last_valid = Some(now);
                if let (Some(lat), Some(lon)) = (r.lat, r.lon) {
                    g.lat = Some(lat);
                    g.lon = Some(lon);
                }
                g.speed_kmh = r.speed_kn.map(|k| k * 1.852);
                g.course_deg = r.course_deg;
            }
            if let Some(dt) = r.datetime() {
                g.gps_time = Some(dt);
                if dt.year() < MIN_PLAUSIBLE_YEAR {
                    g.warning = Some(format!(
                        "Receiver reports year {} – likely GPS week-rollover bug; time ignored",
                        dt.year()
                    ));
                } else if utc_valid == Some(false) {
                    g.warning = Some(
                        "Receiver doesn't know the GPS–UTC leap seconds yet (time could be off by seconds); \
                         not using GPS time until it does"
                            .into(),
                    );
                    g.samples.clear();
                } else {
                    g.warning = None;
                    if r.valid
                        && !rc.burst_sampled
                        && let (Some((rx, sys)), Some(ns)) = (rc.burst_start, dt.and_utc().timestamp_nanos_opt())
                    {
                        g.push_sample(TimeSample {
                            gps_ns: ns,
                            sys_ns: sys,
                            rx,
                        });
                        rc.burst_sampled = true;
                    }
                }
            }
        }
        Sentence::Gga(gga) => {
            rc.last_gga = Some(raw.to_string());
            let g = &mut s.gps;
            g.quality = gga.quality;
            g.satellites = gga.satellites;
            if gga.quality > 0 {
                g.altitude_m = gga.altitude_m;
                if let (Some(lat), Some(lon)) = (gga.lat, gga.lon) {
                    g.lat = Some(lat);
                    g.lon = Some(lon);
                }
            }
        }
        Sentence::Gsa { fix_type, used } => {
            s.gps.fix_type = fix_type;
            for prn in used {
                s.gps.used.insert(prn, now);
            }
        }
        Sentence::Gsv(gsv) => {
            let g = &mut s.gps;
            g.in_view.insert(gsv.talker.clone(), gsv.in_view);
            for sat in gsv.sats {
                g.sats.insert(
                    (gsv.talker.clone(), sat.prn),
                    Sat {
                        elevation: sat.elevation,
                        azimuth: sat.azimuth,
                        snr: sat.snr,
                        seen: now,
                    },
                );
            }
            g.sats.retain(|_, v| v.seen.elapsed() < Duration::from_secs(10));
        }
        Sentence::Zda { .. } | Sentence::Other => {}
    }
    if let Some(m) = fix_msg {
        s.log(m);
    }
}
