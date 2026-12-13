//! u-blox UBX binary protocol: framing, the few messages we use, and a stream
//! splitter that separates UBX frames from NMEA lines on the same serial port.
//!
//! References: u-blox 7 Receiver Description incl. Protocol Specification (protocol v14);
//! the same messages work on u-blox 6/8/M8.

pub const SYNC1: u8 = 0xB5;
pub const SYNC2: u8 = 0x62;

// Classes / IDs
pub const NAV_TIMEUTC: (u8, u8) = (0x01, 0x21);
pub const ACK_NAK: (u8, u8) = (0x05, 0x00);
pub const ACK_ACK: (u8, u8) = (0x05, 0x01);
pub const CFG_MSG: (u8, u8) = (0x06, 0x01);
pub const CFG_NAV5: (u8, u8) = (0x06, 0x24);
pub const CFG_GNSS: (u8, u8) = (0x06, 0x3E);
pub const MON_VER: (u8, u8) = (0x0A, 0x04);

// Standard NMEA message IDs (class 0xF0) for CFG-MSG
pub const NMEA_GLL: u8 = 0x01;
pub const NMEA_VTG: u8 = 0x05;
pub const NMEA_ZDA: u8 = 0x08;

/// Build a complete UBX frame (sync chars, header, payload, Fletcher checksum).
pub fn frame(class: u8, id: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(payload.len() + 8);
    f.extend_from_slice(&[SYNC1, SYNC2, class, id]);
    f.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    f.extend_from_slice(payload);
    let (a, b) = checksum(&f[2..]);
    f.push(a);
    f.push(b);
    f
}

fn checksum(bytes: &[u8]) -> (u8, u8) {
    let (mut a, mut b) = (0u8, 0u8);
    for &x in bytes {
        a = a.wrapping_add(x);
        b = b.wrapping_add(a);
    }
    (a, b)
}

pub fn poll(msg: (u8, u8)) -> Vec<u8> {
    frame(msg.0, msg.1, &[])
}

/// CFG-MSG (short form): set the output rate of a message on the port we are talking on.
pub fn cfg_msg(class: u8, id: u8, rate: u8) -> Vec<u8> {
    frame(CFG_MSG.0, CFG_MSG.1, &[class, id, rate])
}

/// CFG-NAV5 changing only the dynamic platform model (0 = portable, 2 = stationary).
pub fn cfg_nav5_dyn_model(model: u8) -> Vec<u8> {
    let mut p = [0u8; 36];
    p[0..2].copy_from_slice(&0x0001u16.to_le_bytes()); // mask: apply dynModel only
    p[2] = model;
    frame(CFG_NAV5.0, CFG_NAV5.1, &p)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GnssSelect {
    /// GPS + QZSS + SBAS (u-blox 7 default)
    Gps,
    /// GLONASS only (u-blox 7 can't track GPS and GLONASS at the same time)
    Glonass,
}

/// CFG-GNSS for u-blox 7: enable either GPS(+QZSS+SBAS) or GLONASS.
/// Block layout: gnssId, resTrkCh, maxTrkCh, reserved, flags(X4, bit0 = enable).
pub fn cfg_gnss_ublox7(sel: GnssSelect) -> Vec<u8> {
    let gps = sel == GnssSelect::Gps;
    let blocks: [(u8, u8, u8, bool); 4] = [
        (0, 8, 16, gps),  // GPS
        (1, 1, 3, gps),   // SBAS (only alongside GPS)
        (5, 0, 3, gps),   // QZSS (only alongside GPS)
        (6, 8, 14, !gps), // GLONASS
    ];
    let mut p = vec![0u8, 0, 0xFF, blocks.len() as u8]; // msgVer, numTrkChHw (ro), numTrkChUse = all, count
    for (id, res, max, en) in blocks {
        p.extend_from_slice(&[id, res, max, 0]);
        p.extend_from_slice(&(en as u32).to_le_bytes());
    }
    frame(CFG_GNSS.0, CFG_GNSS.1, &p)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    Ack { class: u8, id: u8 },
    Nak { class: u8, id: u8 },
    Version(Version),
    TimeUtc(TimeUtc),
    Other { class: u8, id: u8 },
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Version {
    pub sw: String,
    pub hw: String,
    pub extensions: Vec<String>,
}

impl Version {
    /// Human-readable generation from the hardware version string.
    pub fn model(&self) -> &'static str {
        match self.hw.as_str() {
            "00040005" | "00040007" => "u-blox 6",
            "00070000" => "u-blox 7",
            "00080000" => "u-blox M8",
            "00190000" => "u-blox M9",
            "000A0000" => "u-blox M10",
            _ => "u-blox",
        }
    }
    pub fn is_ublox7(&self) -> bool {
        self.hw == "00070000"
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimeUtc {
    pub t_acc_ns: u32,
    pub valid_tow: bool,
    pub valid_wkn: bool,
    /// UTC fully valid, i.e. the receiver knows the current GPS–UTC leap seconds.
    pub valid_utc: bool,
}

pub fn decode(class: u8, id: u8, p: &[u8]) -> Msg {
    match (class, id) {
        ACK_ACK if p.len() >= 2 => Msg::Ack { class: p[0], id: p[1] },
        ACK_NAK if p.len() >= 2 => Msg::Nak { class: p[0], id: p[1] },
        MON_VER if p.len() >= 40 => {
            let s = |b: &[u8]| String::from_utf8_lossy(b).trim_end_matches('\0').trim().to_string();
            Msg::Version(Version {
                sw: s(&p[0..30]),
                hw: s(&p[30..40]),
                extensions: p[40..].chunks(30).map(s).filter(|x| !x.is_empty()).collect(),
            })
        }
        NAV_TIMEUTC if p.len() >= 20 => {
            let valid = p[19];
            Msg::TimeUtc(TimeUtc {
                t_acc_ns: u32::from_le_bytes(p[4..8].try_into().unwrap()),
                valid_tow: valid & 1 != 0,
                valid_wkn: valid & 2 != 0,
                valid_utc: valid & 4 != 0,
            })
        }
        _ => Msg::Other { class, id },
    }
}

/// What came off the wire.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Nmea(String),
    Ubx(Msg),
}

/// Splits a byte stream containing both NMEA text lines and UBX binary frames.
#[derive(Default)]
pub struct Splitter {
    line: Vec<u8>,
    ubx: Vec<u8>,
    in_ubx: bool,
}

impl Splitter {
    pub fn push(&mut self, b: u8) -> Option<Item> {
        if self.in_ubx {
            self.ubx.push(b);
            let n = self.ubx.len();
            if n == 2 && b != SYNC2 {
                self.in_ubx = false; // false start
                self.ubx.clear();
                return None;
            }
            if n >= 6 {
                let len = u16::from_le_bytes([self.ubx[4], self.ubx[5]]) as usize;
                if len > 2048 {
                    self.in_ubx = false;
                    self.ubx.clear();
                    return None;
                }
                if n == 6 + len + 2 {
                    self.in_ubx = false;
                    let f = std::mem::take(&mut self.ubx);
                    let (a, c) = checksum(&f[2..6 + len]);
                    if a == f[6 + len] && c == f[7 + len] {
                        return Some(Item::Ubx(decode(f[2], f[3], &f[6..6 + len])));
                    }
                }
            }
            return None;
        }
        match b {
            SYNC1 => {
                // UBX start; abandons any partial (corrupt) NMEA line.
                self.line.clear();
                self.in_ubx = true;
                self.ubx.clear();
                self.ubx.push(b);
                None
            }
            b'\n' => {
                let text = String::from_utf8_lossy(&self.line).trim().to_string();
                self.line.clear();
                (!text.is_empty()).then_some(Item::Nmea(text))
            }
            _ => {
                if self.line.len() < 512 {
                    self.line.push(b);
                } else {
                    self.line.clear();
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_frames() {
        // Well-known MON-VER poll frame.
        assert_eq!(poll(MON_VER), vec![0xB5, 0x62, 0x0A, 0x04, 0x00, 0x00, 0x0E, 0x34]);
        // CFG-MSG enable ZDA on current port: B5 62 06 01 03 00 F0 08 01 03 20
        assert_eq!(
            cfg_msg(0xF0, NMEA_ZDA, 1),
            vec![0xB5, 0x62, 0x06, 0x01, 0x03, 0x00, 0xF0, 0x08, 0x01, 0x03, 0x20]
        );
    }

    #[test]
    fn splitter_mixed_stream() {
        let mut timeutc = vec![0u8; 20];
        timeutc[4..8].copy_from_slice(&25u32.to_le_bytes());
        timeutc[19] = 0b111;
        let mut stream = b"$GPRMC,1*00\r\n".to_vec();
        stream.extend(frame(0x01, 0x21, &timeutc));
        stream.extend(b"$GPGGA,2*00\r\n");
        stream.extend(frame(0x05, 0x01, &[0x06, 0x01]));
        let mut sp = Splitter::default();
        let items: Vec<Item> = stream.into_iter().filter_map(|b| sp.push(b)).collect();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0], Item::Nmea("$GPRMC,1*00".into()));
        assert!(matches!(
            items[1],
            Item::Ubx(Msg::TimeUtc(TimeUtc {
                t_acc_ns: 25,
                valid_utc: true,
                ..
            }))
        ));
        assert_eq!(items[2], Item::Nmea("$GPGGA,2*00".into()));
        assert_eq!(items[3], Item::Ubx(Msg::Ack { class: 0x06, id: 0x01 }));
    }

    #[test]
    fn mon_ver_decode() {
        let mut p = vec![0u8; 100];
        p[..13].copy_from_slice(b"1.00 (59842)\0");
        p[30..38].copy_from_slice(b"00070000");
        p[70..84].copy_from_slice(b"PROTVER 14.00\0");
        let Msg::Version(v) = decode(0x0A, 0x04, &p) else {
            panic!()
        };
        assert!(v.is_ublox7());
        assert_eq!(v.model(), "u-blox 7");
        assert_eq!(v.extensions, vec!["PROTVER 14.00".to_string()]);
    }
}
