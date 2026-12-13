//! Small SNTPv4 client (RFC 4330 / 5905 client mode).
//! Sends a few requests and keeps the sample with the lowest round-trip delay.

use std::net::{ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const NTP_UNIX_DELTA: i64 = 2_208_988_800; // seconds between 1900-01-01 and 1970-01-01

#[derive(Debug, Clone, Copy)]
pub struct NtpResult {
    /// True time minus system time, in nanoseconds. Add this to the clock to correct it.
    pub offset_ns: i64,
    pub delay_ns: i64,
    pub stratum: u8,
}

pub fn query(server: &str, attempts: usize) -> Result<NtpResult, String> {
    // Accept "host", "host:port", "[v6]:port"; a bare IPv6 literal gets port 123.
    let has_port = (server.matches(':').count() == 1) || (server.starts_with('[') && server.contains("]:"));
    let host = if has_port {
        server.to_string()
    } else if server.contains(':') && !server.starts_with('[') {
        format!("[{server}]:123")
    } else {
        format!("{server}:123")
    };
    let addr = host
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {server}: {e}"))?
        .next()
        .ok_or_else(|| format!("no address for {server}"))?;
    let bind = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let sock = UdpSocket::bind(bind).map_err(|e| format!("socket: {e}"))?;
    sock.set_read_timeout(Some(Duration::from_secs(2))).ok();
    sock.connect(addr).map_err(|e| format!("connect {addr}: {e}"))?;

    let mut best: Option<NtpResult> = None;
    let mut last_err = String::from("no response");
    for _ in 0..attempts.max(1) {
        match one_exchange(&sock) {
            Ok(r) => {
                if best.map(|b| r.delay_ns < b.delay_ns).unwrap_or(true) {
                    best = Some(r);
                }
            }
            Err(e) => last_err = e,
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    best.ok_or_else(|| format!("NTP {server}: {last_err}"))
}

fn one_exchange(sock: &UdpSocket) -> Result<NtpResult, String> {
    let mut req = [0u8; 48];
    req[0] = 0b00_100_011; // LI=0, VN=4, Mode=3 (client)

    let t1_sys = unix_ns_now();
    let t1_mono = Instant::now();
    let t1_wire = unix_ns_to_ntp(t1_sys);
    req[40..48].copy_from_slice(&t1_wire.to_be_bytes());
    sock.send(&req).map_err(|e| format!("send: {e}"))?;

    let mut buf = [0u8; 128];
    let n = sock.recv(&mut buf).map_err(|e| format!("recv: {e}"))?;
    // t4 derived from the monotonic clock so a clock step mid-exchange can't corrupt it.
    let t4_sys = t1_sys + t1_mono.elapsed().as_nanos() as i64;
    if n < 48 {
        return Err("short packet".into());
    }
    let li = buf[0] >> 6;
    let mode = buf[0] & 0x7;
    let stratum = buf[1];
    if mode != 4 && mode != 5 {
        return Err(format!("unexpected mode {mode}"));
    }
    if li == 3 || stratum == 0 || stratum > 15 {
        return Err(format!("server unsynchronised (LI={li}, stratum={stratum})"));
    }
    let originate = u64::from_be_bytes(buf[24..32].try_into().unwrap());
    if originate != t1_wire {
        return Err("originate timestamp mismatch".into());
    }
    let t2 = ntp_to_unix_ns(u64::from_be_bytes(buf[32..40].try_into().unwrap()));
    let t3 = ntp_to_unix_ns(u64::from_be_bytes(buf[40..48].try_into().unwrap()));
    if t3 == 0 {
        return Err("zero transmit timestamp".into());
    }
    let offset = ((t2 - t1_sys) + (t3 - t4_sys)) / 2;
    let delay = (t4_sys - t1_sys) - (t3 - t2);
    Ok(NtpResult {
        offset_ns: offset,
        delay_ns: delay.max(0),
        stratum,
    })
}

pub fn unix_ns_now() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i64,
        Err(e) => -(e.duration().as_nanos() as i64),
    }
}

fn unix_ns_to_ntp(ns: i64) -> u64 {
    let secs = ns.div_euclid(1_000_000_000) + NTP_UNIX_DELTA;
    let frac_ns = ns.rem_euclid(1_000_000_000) as u64;
    let frac = (frac_ns << 32) / 1_000_000_000;
    ((secs as u64 & 0xFFFF_FFFF) << 32) | frac
}

fn ntp_to_unix_ns(ts: u64) -> i64 {
    if ts == 0 {
        return 0;
    }
    let mut secs = (ts >> 32) as i64;
    // NTP era 1 starts in Feb 2036: small values mean the next era.
    if secs < 0x8000_0000 {
        secs += 1 << 32;
    }
    let frac = ts & 0xFFFF_FFFF;
    let frac_ns = ((frac * 1_000_000_000) >> 32) as i64;
    (secs - NTP_UNIX_DELTA) * 1_000_000_000 + frac_ns
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fake NTP server on localhost whose clock runs 2.5 s ahead.
    #[test]
    fn query_against_fake_server() {
        let srv = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = srv.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0u8; 48];
            for _ in 0..4 {
                let (_, from) = srv.recv_from(&mut buf).unwrap();
                let rx = unix_ns_to_ntp(unix_ns_now() + 2_500_000_000);
                let mut resp = [0u8; 48];
                resp[0] = 0b00_100_100; // VN4, mode 4 (server)
                resp[1] = 2; // stratum
                resp[24..32].copy_from_slice(&buf[40..48]); // originate = client's transmit
                resp[32..40].copy_from_slice(&rx.to_be_bytes());
                let tx = unix_ns_to_ntp(unix_ns_now() + 2_500_000_000);
                resp[40..48].copy_from_slice(&tx.to_be_bytes());
                srv.send_to(&resp, from).unwrap();
            }
        });
        let r = query(&addr.to_string(), 4).unwrap();
        assert!(
            (r.offset_ns - 2_500_000_000).abs() < 5_000_000,
            "offset {}",
            r.offset_ns
        );
        assert_eq!(r.stratum, 2);
    }
    #[test]
    fn roundtrip() {
        let now = 1_797_000_000_123_456_789i64;
        let back = ntp_to_unix_ns(unix_ns_to_ntp(now));
        assert!((back - now).abs() < 2);
        // after the 2036 era rollover
        let later = 2_200_000_000_500_000_000i64;
        assert!((ntp_to_unix_ns(unix_ns_to_ntp(later)) - later).abs() < 2);
    }
}
