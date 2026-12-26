//! Platform-specific system clock control, in the gentlest form each OS offers:
//!
//! * **Frequency** ([`set_frequency_ppm`]): makes the clock tick slightly faster/slower so
//!   the PC's crystal drift is cancelled. Linux: `adjtimex(ADJ_FREQUENCY)`; Windows:
//!   `SetSystemTimeAdjustmentPrecise` (what Windows Time uses). Not available on macOS.
//! * **Slew** ([`slew`]): removes an offset by running the clock up to 500 ppm (0.05 %) fast
//!   or slow until it's gone. Time keeps moving forward smoothly; never a jump.
//!   Linux/macOS: `adjtime`; Windows: a temporary extra rate on top of the frequency.
//! * **Step** ([`step`]): sets the clock outright. Only for large errors (see engine.rs).
//!
//! All corrections are expressed as offsets (true time − system time), so nothing is lost
//! if a call is delayed (e.g. through the sudo helper on macOS/Linux).

use std::time::Duration;

/// Maximum slew / frequency rate, as for Linux `adjtime` and NTP (500 ppm = 0.5 ms per second).
pub const MAX_RATE_PPM: f64 = 500.0;

/// Helper-mode flags for macOS / Linux (`sudo -n gps-time-sync <flag> <value>`).
pub const HELPER_STEP: &str = "--adjust-by";
pub const HELPER_SLEW: &str = "--slew-by";
pub const HELPER_FREQ: &str = "--set-freq";

// ---------------------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------------------

/// Step the clock by `offset_ns`.
pub fn step(offset_ns: i64) -> Result<(), String> {
    with_helper_fallback(
        step_direct(offset_ns),
        HELPER_STEP,
        offset_ns.to_string(),
        "set the clock",
    )
}

/// Slew the clock by `offset_ns` (replaces any slew still in progress). Returns roughly how
/// long the slew will take.
pub fn slew(offset_ns: i64) -> Result<Duration, String> {
    with_helper_fallback(
        slew_direct(offset_ns),
        HELPER_SLEW,
        offset_ns.to_string(),
        "slew the clock",
    )?;
    Ok(slew_duration(offset_ns))
}

/// Offset still to be slewed (ns), if the platform can tell.
pub fn slew_remaining_ns() -> i64 {
    slew_remaining_direct().unwrap_or(0)
}

/// Frequency correction currently in effect (ppm, + = clock runs faster), or None where
/// the platform has no frequency control (macOS).
pub fn frequency_ppm() -> Option<f64> {
    frequency_direct()
}

/// Set the frequency correction (ppm, clamped to ±500).
pub fn set_frequency_ppm(ppm: f64) -> Result<(), String> {
    let ppm = ppm.clamp(-MAX_RATE_PPM, MAX_RATE_PPM);
    with_helper_fallback(
        set_frequency_direct(ppm),
        HELPER_FREQ,
        format!("{ppm:.4}"),
        "set the clock frequency",
    )
}

/// Periodic housekeeping (Windows: ends a slew on time, notices if Windows Time took over
/// the clock rate). Returns a warning to log, if any.
pub fn service() -> Option<String> {
    service_direct()
}

/// Hand the clock back on exit. Windows: our rate adjustment would otherwise stay in force
/// after the app quits. Linux keeps the (learned) kernel frequency, as NTP daemons do.
pub fn release() {
    release_direct();
}

fn slew_duration(offset_ns: i64) -> Duration {
    // Linux/macOS adjtime and our Windows slew both run at up to 500 ppm.
    Duration::from_secs_f64((offset_ns.unsigned_abs() as f64 / 1e9) / (MAX_RATE_PPM * 1e-6))
}

// ---------------------------------------------------------------------------------------
// macOS / Linux
// ---------------------------------------------------------------------------------------

#[cfg(unix)]
fn with_helper_fallback(r: std::io::Result<()>, flag: &str, arg: String, what: &str) -> Result<(), String> {
    match r {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EPERM) => via_sudo(flag, &arg)
            .map_err(|se| format!("permission denied trying to {what} ({e}); sudo helper also failed: {se}")),
        Err(e) => Err(format!("failed to {what}: {e}")),
    }
}

#[cfg(unix)]
fn via_sudo(flag: &str, arg: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = std::process::Command::new("sudo")
        .arg("-n") // never prompt; requires a NOPASSWD sudoers rule
        .arg(&exe)
        .arg(flag)
        .arg(arg)
        .output()
        .map_err(|e| format!("cannot run sudo: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(target_os = "linux")]
fn step_direct(offset_ns: i64) -> std::io::Result<()> {
    unsafe {
        let mut ts: libc::timespec = std::mem::zeroed();
        if libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let total = ts.tv_sec as i128 * 1_000_000_000 + ts.tv_nsec as i128 + offset_ns as i128;
        ts.tv_sec = total.div_euclid(1_000_000_000) as libc::time_t;
        ts.tv_nsec = total.rem_euclid(1_000_000_000) as _;
        if libc::clock_settime(libc::CLOCK_REALTIME, &ts) != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "linux")))]
fn step_direct(offset_ns: i64) -> std::io::Result<()> {
    unsafe {
        let mut tv: libc::timeval = std::mem::zeroed();
        if libc::gettimeofday(&mut tv, std::ptr::null_mut()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let total_us = tv.tv_sec as i128 * 1_000_000 + tv.tv_usec as i128 + (offset_ns as i128) / 1000;
        tv.tv_sec = total_us.div_euclid(1_000_000) as libc::time_t;
        tv.tv_usec = total_us.rem_euclid(1_000_000) as _;
        if libc::settimeofday(&tv, std::ptr::null()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn slew_direct(offset_ns: i64) -> std::io::Result<()> {
    // Normalised form (0 <= tv_usec < 1e6), which macOS requires for negative deltas.
    let us = offset_ns / 1000;
    let tv = libc::timeval {
        tv_sec: us.div_euclid(1_000_000) as libc::time_t,
        tv_usec: us.rem_euclid(1_000_000) as _,
    };
    // SAFETY: adjtime with a valid delta; the previous remaining slew is replaced.
    if unsafe { libc::adjtime(&tv, std::ptr::null_mut()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn slew_remaining_direct() -> Option<i64> {
    let mut old: libc::timeval = unsafe { std::mem::zeroed() };
    // SAFETY: a null delta only queries the remaining adjustment.
    if unsafe { libc::adjtime(std::ptr::null(), &mut old) } != 0 {
        return None;
    }
    Some((old.tv_sec as i64 * 1_000_000 + old.tv_usec as i64) * 1000)
}

#[cfg(target_os = "linux")]
fn frequency_direct() -> Option<f64> {
    let mut t: libc::timex = unsafe { std::mem::zeroed() };
    // SAFETY: modes = 0 only reads the kernel clock state.
    (unsafe { libc::adjtimex(&mut t) } >= 0).then(|| t.freq as f64 / 65536.0)
}

#[cfg(target_os = "linux")]
fn set_frequency_direct(ppm: f64) -> std::io::Result<()> {
    let mut t: libc::timex = unsafe { std::mem::zeroed() };
    t.modes = libc::ADJ_FREQUENCY;
    t.freq = (ppm * 65536.0).round() as _; // kernel unit: ppm << 16
    // SAFETY: sets only the frequency offset.
    if unsafe { libc::adjtimex(&mut t) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "linux")))]
fn frequency_direct() -> Option<f64> {
    None
}

#[cfg(all(unix, not(target_os = "linux")))]
fn set_frequency_direct(_ppm: f64) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "no frequency control on this OS",
    ))
}

#[cfg(unix)]
fn service_direct() -> Option<String> {
    None
}

#[cfg(unix)]
fn release_direct() {}

// ---------------------------------------------------------------------------------------
// Windows: SetSystemTimeAdjustmentPrecise changes how much time is added to the clock per
// tick. Rate = adjustment / increment. We own the rate while running and give it back to
// the system on exit.
// ---------------------------------------------------------------------------------------

#[cfg(windows)]
mod win {
    use std::sync::Mutex;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID, SYSTEMTIME};
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::SystemInformation::{
        GetSystemTimeAdjustmentPrecise, GetSystemTimePreciseAsFileTime, SetSystemTime, SetSystemTimeAdjustmentPrecise,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::System::Time::FileTimeToSystemTime;

    pub struct State {
        increment: u64,
        freq_ppm: f64,
        /// Extra slew rate and when it ends.
        slew: Option<(f64, Instant)>,
        /// The adjustment we last set, to notice if something else changes it.
        last_set: Option<u64>,
        warned_takeover: bool,
    }

    pub static STATE: Mutex<Option<State>> = Mutex::new(None);

    fn enable_systemtime_privilege() {
        // "SeSystemtimePrivilege" as UTF-16
        let name: Vec<u16> = "SeSystemtimePrivilege".encode_utf16().chain(Some(0)).collect();
        // SAFETY: standard token-privilege adjustment on our own process.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
                return;
            }
            let mut luid = LUID {
                LowPart: 0,
                HighPart: 0,
            };
            if LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) != 0 {
                let tp = TOKEN_PRIVILEGES {
                    PrivilegeCount: 1,
                    Privileges: [LUID_AND_ATTRIBUTES {
                        Luid: luid,
                        Attributes: SE_PRIVILEGE_ENABLED,
                    }],
                };
                AdjustTokenPrivileges(token, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut());
            }
            CloseHandle(token);
        }
    }

    fn query() -> Option<(u64, u64, bool)> {
        let (mut adj, mut inc, mut disabled) = (0u64, 0u64, 0i32);
        // SAFETY: plain query into local variables.
        let ok = unsafe { GetSystemTimeAdjustmentPrecise(&mut adj, &mut inc, &mut disabled) } != 0;
        (ok && inc > 0).then_some((adj, inc, disabled != 0))
    }

    /// Initialise on first use: enable the privilege and adopt the current rate.
    pub fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
        let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
        if g.is_none() {
            enable_systemtime_privilege();
            let (adj, inc, disabled) = query()?;
            let freq_ppm = if disabled {
                0.0
            } else {
                (adj as f64 / inc as f64 - 1.0) * 1e6
            };
            *g = Some(State {
                increment: inc,
                freq_ppm,
                slew: None,
                last_set: None,
                warned_takeover: false,
            });
        }
        g.as_mut().map(f)
    }

    impl State {
        fn total_ppm(&self) -> f64 {
            self.freq_ppm + self.slew.map(|s| s.0).unwrap_or(0.0)
        }

        pub fn apply(&mut self) -> std::io::Result<()> {
            let ppm = self.total_ppm().clamp(-1000.0, 1000.0);
            let adj = (self.increment as f64 * (1.0 + ppm * 1e-6)).round() as u64;
            // SAFETY: sets the system clock rate; requires SeSystemtimePrivilege (enabled above).
            if unsafe { SetSystemTimeAdjustmentPrecise(adj, 0) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            self.last_set = Some(adj);
            Ok(())
        }

        pub fn set_freq(&mut self, ppm: f64) -> std::io::Result<()> {
            self.freq_ppm = ppm;
            self.apply()
        }

        pub fn freq(&self) -> f64 {
            self.freq_ppm
        }

        pub fn slew(&mut self, offset_ns: i64) -> std::io::Result<()> {
            if offset_ns == 0 {
                self.slew = None;
                return self.apply();
            }
            // Spread small offsets over at least 30 s; large ones go at the 500 ppm maximum.
            let rate = (offset_ns as f64 / 30e9 * 1e6).clamp(-super::MAX_RATE_PPM, super::MAX_RATE_PPM);
            let secs = (offset_ns as f64 / 1e9) / (rate * 1e-6);
            self.slew = Some((rate, Instant::now() + std::time::Duration::from_secs_f64(secs.abs())));
            self.apply()
        }

        pub fn remaining_ns(&self) -> i64 {
            match self.slew {
                Some((rate, end)) => {
                    let left = end.saturating_duration_since(Instant::now()).as_secs_f64();
                    (rate * 1e-6 * left * 1e9) as i64
                }
                None => 0,
            }
        }

        pub fn service(&mut self) -> Option<String> {
            if let Some((_, end)) = self.slew
                && Instant::now() >= end
            {
                self.slew = None;
                let _ = self.apply();
            }
            // Did something else (Windows Time) change the rate behind our back?
            if let (Some(mine), Some((adj, _, disabled))) = (self.last_set, query())
                && (adj != mine || disabled)
            {
                let _ = self.apply();
                if !self.warned_takeover {
                    self.warned_takeover = true;
                    return Some(
                        "Windows Time is also adjusting the clock. Turn off \"Set time automatically\" \
                         (Settings → Time & language) so the two don't compete."
                            .into(),
                    );
                }
            }
            None
        }
    }

    pub fn release() {
        let mut g = STATE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(s) = g.take()
            && s.last_set.is_some()
        {
            // SAFETY: TRUE = return rate control to the system.
            unsafe { SetSystemTimeAdjustmentPrecise(s.increment, 1) };
        }
    }

    pub fn step(offset_ns: i64) -> std::io::Result<()> {
        // SAFETY: plain Win32 time calls; SetSystemTime enables the privilege itself.
        unsafe {
            let mut ft: windows_sys::Win32::Foundation::FILETIME = std::mem::zeroed();
            GetSystemTimePreciseAsFileTime(&mut ft);
            // FILETIME = 100 ns ticks since 1601-01-01 UTC
            let ticks = ((ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64) as i64;
            // SYSTEMTIME has 1 ms resolution: add 0.5 ms so conversion rounds instead of truncating.
            let new_ticks = (ticks + offset_ns / 100 + 5_000) as u64;
            let nft = windows_sys::Win32::Foundation::FILETIME {
                dwLowDateTime: new_ticks as u32,
                dwHighDateTime: (new_ticks >> 32) as u32,
            };
            let mut st: SYSTEMTIME = std::mem::zeroed();
            if FileTimeToSystemTime(&nft, &mut st) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            if SetSystemTime(&st) == 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn with_helper_fallback(r: std::io::Result<()>, _flag: &str, _arg: String, what: &str) -> Result<(), String> {
    r.map_err(|e| format!("failed to {what}: {e} (is the app running as Administrator?)"))
}

#[cfg(windows)]
fn step_direct(offset_ns: i64) -> std::io::Result<()> {
    win::step(offset_ns)
}

#[cfg(windows)]
fn unavailable() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Unsupported, "clock rate control unavailable")
}

#[cfg(windows)]
fn slew_direct(offset_ns: i64) -> std::io::Result<()> {
    win::with_state(|s| s.slew(offset_ns)).unwrap_or_else(|| Err(unavailable()))
}

#[cfg(windows)]
fn slew_remaining_direct() -> Option<i64> {
    win::with_state(|s| s.remaining_ns())
}

#[cfg(windows)]
fn frequency_direct() -> Option<f64> {
    win::with_state(|s| s.freq())
}

#[cfg(windows)]
fn set_frequency_direct(ppm: f64) -> std::io::Result<()> {
    win::with_state(|s| s.set_freq(ppm)).unwrap_or_else(|| Err(unavailable()))
}

#[cfg(windows)]
fn service_direct() -> Option<String> {
    win::with_state(|s| s.service()).flatten()
}

#[cfg(windows)]
fn release_direct() {
    win::release();
}

// ---------------------------------------------------------------------------------------
// Privileged helper (macOS / Linux): `gps-time-sync --adjust-by|--slew-by|--set-freq <value>`
// ---------------------------------------------------------------------------------------

/// Entry point for the helper flags (run as root by sudo).
pub fn run_helper(args: &[String]) -> ! {
    let flag = args.get(1).map(String::as_str).unwrap_or("");
    let value = args.get(2).map(String::as_str).unwrap_or("");
    let result = match flag {
        HELPER_STEP | HELPER_SLEW => match value.parse::<i64>() {
            // Refuse absurd values (> ~50 years) as a basic sanity check.
            Ok(ns) if ns.unsigned_abs() < 50 * 365 * 86_400 * 1_000_000_000u64 => {
                if flag == HELPER_STEP {
                    step_direct(ns)
                } else {
                    slew_direct(ns)
                }
            }
            _ => Err(std::io::Error::other("bad value")),
        },
        HELPER_FREQ => match value.parse::<f64>() {
            Ok(p) if p.abs() <= MAX_RATE_PPM => set_frequency_direct(p),
            _ => Err(std::io::Error::other("bad value")),
        },
        _ => Err(std::io::Error::other("unknown flag")),
    };
    match result {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!(
                "{flag} failed: {e}\nusage: {} {HELPER_STEP}|{HELPER_SLEW} <nanoseconds> | {HELPER_FREQ} <ppm>",
                args[0]
            );
            std::process::exit(1)
        }
    }
}

/// True if `arg` is one of the helper flags.
pub fn is_helper_flag(arg: &str) -> bool {
    matches!(arg, HELPER_STEP | HELPER_SLEW | HELPER_FREQ)
}
