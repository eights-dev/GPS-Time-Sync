//! Platform-specific system clock stepping.
//!
//! The public entry point is [`adjust_by`], which shifts the clock by an offset
//! (true time − system time). Working with an offset instead of an absolute
//! time means no accuracy is lost if the call is delayed (e.g. by a helper process).

/// Command-line flag used for the privileged helper mode on macOS / Linux.
pub const HELPER_FLAG: &str = "--adjust-by";

/// Step the system clock by `offset_ns`. On macOS/Linux, if the process lacks
/// permission, falls back to `sudo -n <this-exe> --adjust-by <ns>` (see README).
pub fn adjust_by(offset_ns: i64) -> Result<String, String> {
    match adjust_direct(offset_ns) {
        Ok(()) => Ok("clock set directly".into()),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::EPERM) => adjust_via_sudo(offset_ns)
            .map(|_| "clock set via sudo helper".into())
            .map_err(|se| format!("permission denied setting clock ({e}); sudo helper also failed: {se}")),
        Err(e) => Err(format!("failed to set clock: {e}")),
    }
}

#[cfg(target_os = "linux")]
pub fn adjust_direct(offset_ns: i64) -> std::io::Result<()> {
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
pub fn adjust_direct(offset_ns: i64) -> std::io::Result<()> {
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

#[cfg(windows)]
pub fn adjust_direct(offset_ns: i64) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::SystemInformation::{GetSystemTimePreciseAsFileTime, SetSystemTime};
    use windows_sys::Win32::System::Time::FileTimeToSystemTime;
    unsafe {
        let mut ft: FILETIME = std::mem::zeroed();
        GetSystemTimePreciseAsFileTime(&mut ft);
        // FILETIME = 100 ns ticks since 1601-01-01 UTC
        let ticks = ((ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64) as i64;
        // SYSTEMTIME has 1 ms resolution: add 0.5 ms so conversion rounds instead of truncating.
        let new_ticks = (ticks + offset_ns / 100 + 5_000) as u64;
        let nft = FILETIME {
            dwLowDateTime: new_ticks as u32,
            dwHighDateTime: (new_ticks >> 32) as u32,
        };
        let mut st: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&nft, &mut st) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SetSystemTime enables SE_SYSTEMTIME_NAME itself; the process must be elevated.
        if SetSystemTime(&st) == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn adjust_via_sudo(offset_ns: i64) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let out = std::process::Command::new("sudo")
        .arg("-n") // never prompt; requires a NOPASSWD sudoers rule
        .arg(&exe)
        .arg(HELPER_FLAG)
        .arg(offset_ns.to_string())
        .output()
        .map_err(|e| format!("cannot run sudo: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Entry point for `gps-time-sync --adjust-by <ns>` (run as root by sudo).
pub fn run_helper(args: &[String]) -> ! {
    let code = match args.get(2).and_then(|s| s.parse::<i64>().ok()) {
        // Refuse absurd values (> ~50 years) as a basic sanity check.
        Some(ns) if ns.unsigned_abs() < 50 * 365 * 86_400 * 1_000_000_000u64 => match adjust_direct(ns) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("adjust failed: {e}");
                1
            }
        },
        _ => {
            eprintln!("usage: {} {HELPER_FLAG} <offset_nanoseconds>", args[0]);
            2
        }
    };
    std::process::exit(code)
}
