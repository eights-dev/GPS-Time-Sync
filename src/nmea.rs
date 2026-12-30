//! Minimal, dependency-free NMEA 0183 parser for the sentences we need:
//! RMC (time/date/position/validity), GGA (fix quality/satellites/altitude),
//! GSA (2D/3D fix) and ZDA (time with 4-digit year).

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

#[derive(Debug, Clone, PartialEq)]
pub enum Sentence {
    Rmc(Rmc),
    Gga(Gga),
    /// Fix type (1 none, 2 = 2D, 3 = 3D) and the PRNs used in the solution.
    Gsa {
        fix_type: u8,
        used: Vec<u16>,
    },
    /// One GSV message: satellites in view for one talker (GP, GL, GA, BD, GB, GQ …).
    Gsv(Gsv),
    Zda {
        datetime: NaiveDateTime,
    },
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rmc {
    pub time: Option<NaiveTime>,
    pub date: Option<NaiveDate>,
    /// Status 'A' (and the NMEA 2.3+ mode indicator not 'N').
    pub valid: bool,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Speed over ground (knots) and course over ground (degrees true), when moving.
    pub speed_kn: Option<f64>,
    pub course_deg: Option<f64>,
}

impl Rmc {
    pub fn datetime(&self) -> Option<NaiveDateTime> {
        Some(NaiveDateTime::new(self.date?, self.time?))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Gsv {
    pub talker: String,
    pub total_msgs: u8,
    pub msg_num: u8,
    pub in_view: u8,
    pub sats: Vec<SatInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SatInfo {
    pub prn: u16,
    pub elevation: Option<u8>,
    pub azimuth: Option<u16>,
    /// C/N0 in dB-Hz; None = not tracked.
    pub snr: Option<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Gga {
    pub time: Option<NaiveTime>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// 0 = invalid, 1 = GPS, 2 = DGPS, 4/5 = RTK, 6 = dead reckoning …
    pub quality: u8,
    pub satellites: u8,
    pub altitude_m: Option<f64>,
}

/// Validates framing and checksum. Returns the comma-separated body (without `$` and `*hh`).
pub fn checked_body(line: &str) -> Option<&str> {
    let line = line.trim();
    let rest = line.strip_prefix('$').or_else(|| line.strip_prefix('!'))?;
    let (body, cs) = rest.rsplit_once('*')?;
    let expected = u8::from_str_radix(cs.get(..2)?, 16).ok()?;
    let actual = body.bytes().fold(0u8, |acc, b| acc ^ b);
    (actual == expected).then_some(body)
}

pub fn parse(line: &str) -> Option<Sentence> {
    let body = checked_body(line)?;
    let f: Vec<&str> = body.split(',').collect();
    let id = f.first()?;
    if id.len() < 5 {
        return Some(Sentence::Other);
    }
    // Talker can be GP, GN, GL, GA, BD, GB, GQ … — only the sentence type matters.
    let kind = &id[id.len() - 3..];
    Some(match kind {
        "RMC" if f.len() >= 10 => {
            let status_ok = f[2] == "A";
            // NMEA 2.3+: field 12 is the mode indicator; 'N' = data not valid.
            let mode_ok = f.get(12).map(|m| !m.starts_with('N')).unwrap_or(true);
            Sentence::Rmc(Rmc {
                time: parse_time(f[1]),
                date: parse_date_ddmmyy(f[9]),
                valid: status_ok && mode_ok,
                lat: parse_coord(f[3], f[4], 2),
                lon: parse_coord(f[5], f[6], 3),
                speed_kn: f[7].parse().ok(),
                course_deg: f[8].parse().ok(),
            })
        }
        "GGA" if f.len() >= 10 => Sentence::Gga(Gga {
            time: parse_time(f[1]),
            lat: parse_coord(f[2], f[3], 2),
            lon: parse_coord(f[4], f[5], 3),
            quality: f[6].parse().unwrap_or(0),
            satellites: f[7].parse().unwrap_or(0),
            altitude_m: f[9].parse().ok(),
        }),
        "GSV" if f.len() >= 4 => Sentence::Gsv(Gsv {
            talker: id[..id.len() - 3].to_string(),
            total_msgs: f[1].parse().unwrap_or(1),
            msg_num: f[2].parse().unwrap_or(1),
            in_view: f[3].parse().unwrap_or(0),
            sats: f[4..]
                .chunks(4)
                .filter_map(|c| {
                    let prn = c.first()?.parse().ok()?;
                    Some(SatInfo {
                        prn,
                        elevation: c.get(1).and_then(|v| v.parse().ok()),
                        azimuth: c.get(2).and_then(|v| v.parse().ok()),
                        snr: c.get(3).and_then(|v| v.parse().ok()),
                    })
                })
                .collect(),
        }),
        "GSA" if f.len() >= 3 => Sentence::Gsa {
            fix_type: f[2].parse().unwrap_or(1),
            used: f.iter().skip(3).take(12).filter_map(|v| v.parse().ok()).collect(),
        },
        "ZDA" if f.len() >= 5 => {
            let t = parse_time(f[1]);
            let d = (|| NaiveDate::from_ymd_opt(f[4].parse().ok()?, f[3].parse().ok()?, f[2].parse().ok()?))();
            match (d, t) {
                (Some(d), Some(t)) => Sentence::Zda {
                    datetime: NaiveDateTime::new(d, t),
                },
                _ => Sentence::Other,
            }
        }
        _ => Sentence::Other,
    })
}

/// `hhmmss` or `hhmmss.sss`
fn parse_time(s: &str) -> Option<NaiveTime> {
    if s.len() < 6 {
        return None;
    }
    let h: u32 = s.get(0..2)?.parse().ok()?;
    let m: u32 = s.get(2..4)?.parse().ok()?;
    let sec: f64 = s.get(4..)?.parse().ok()?;
    let whole = sec.trunc() as u32;
    let nanos = ((sec - sec.trunc()) * 1e9).round() as u32;
    // Leap second (60) is represented by chrono as nanos >= 1e9 on second 59.
    if whole == 60 {
        return NaiveTime::from_hms_nano_opt(h, m, 59, 1_000_000_000 + nanos.min(999_999_999));
    }
    NaiveTime::from_hms_nano_opt(h, m, whole, nanos.min(999_999_999))
}

/// `ddmmyy` → assumes 20yy (GPS receivers report 2-digit years).
fn parse_date_ddmmyy(s: &str) -> Option<NaiveDate> {
    if s.len() != 6 {
        return None;
    }
    let d: u32 = s.get(0..2)?.parse().ok()?;
    let m: u32 = s.get(2..4)?.parse().ok()?;
    let y: i32 = s.get(4..6)?.parse().ok()?;
    NaiveDate::from_ymd_opt(2000 + y, m, d)
}

/// `ddmm.mmmm` / `dddmm.mmmm` + hemisphere → signed decimal degrees.
fn parse_coord(v: &str, hemi: &str, deg_digits: usize) -> Option<f64> {
    if v.len() < deg_digits + 2 {
        return None;
    }
    let deg: f64 = v.get(..deg_digits)?.parse().ok()?;
    let min: f64 = v.get(deg_digits..)?.parse().ok()?;
    let val = deg + min / 60.0;
    match hemi {
        "N" | "E" => Some(val),
        "S" | "W" => Some(-val),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rmc_valid() {
        let s = parse("$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A").unwrap();
        let Sentence::Rmc(r) = s else { panic!() };
        assert!(r.valid);
        assert_eq!(r.datetime().unwrap().to_string(), "2094-03-23 12:35:19");
        assert!((r.lat.unwrap() - 48.1173).abs() < 1e-4);
        assert!((r.lon.unwrap() - 11.516_666).abs() < 1e-4);
        assert_eq!((r.speed_kn, r.course_deg), (Some(22.4), Some(84.4)));
    }

    #[test]
    fn rmc_mode_n_invalid_and_gn_talker() {
        let body = "GNRMC,001031.00,A,3854.92800,N,07703.90000,W,0.0,,131226,,,N";
        let cs = body.bytes().fold(0u8, |a, b| a ^ b);
        let s = parse(&format!("${body}*{cs:02X}")).unwrap();
        let Sentence::Rmc(r) = s else { panic!() };
        assert!(!r.valid);
        assert!(r.lon.unwrap() < 0.0);
    }

    #[test]
    fn gga() {
        let s = parse("$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47").unwrap();
        let Sentence::Gga(g) = s else { panic!() };
        assert_eq!(g.quality, 1);
        assert_eq!(g.satellites, 8);
        assert_eq!(g.altitude_m, Some(545.4));
    }

    #[test]
    fn gsv() {
        let s = parse("$GPGSV,3,1,11,03,03,111,00,04,15,270,00,06,01,010,00,13,06,292,00*74").unwrap();
        let Sentence::Gsv(g) = s else { panic!() };
        assert_eq!(
            (g.talker.as_str(), g.total_msgs, g.msg_num, g.in_view, g.sats.len()),
            ("GP", 3, 1, 11, 4)
        );
        assert_eq!(
            g.sats[1],
            SatInfo {
                prn: 4,
                elevation: Some(15),
                azimuth: Some(270),
                snr: Some(0)
            }
        );
    }

    #[test]
    fn gsa_used() {
        let body = "GPGSA,A,3,04,05,,09,12,,,24,,,,,2.5,1.3,2.1";
        let cs = body.bytes().fold(0u8, |a, b| a ^ b);
        let Sentence::Gsa { fix_type, used } = parse(&format!("${body}*{cs:02X}")).unwrap() else {
            panic!()
        };
        assert_eq!(fix_type, 3);
        assert_eq!(used, vec![4, 5, 9, 12, 24]);
    }

    #[test]
    fn zda() {
        let s = parse("$GPZDA,201530.00,04,07,2002,00,00*60").unwrap();
        assert_eq!(
            s,
            Sentence::Zda {
                datetime: "2002-07-04T20:15:30".parse().unwrap()
            }
        );
    }

    #[test]
    fn bad_checksum_rejected() {
        assert!(parse("$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*48").is_none());
        assert!(parse("garbage").is_none());
    }
}
