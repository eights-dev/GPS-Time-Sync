//! Position maths: UTM coordinates, great-circle distance and beam headings, Maidenhead
//! decoding, and parsing of a target given as a grid square or as latitude/longitude.

const A: f64 = 6_378_137.0; // WGS-84 semi-major axis (m)
const F: f64 = 1.0 / 298.257_223_563; // WGS-84 flattening
const K0: f64 = 0.9996; // UTM scale factor on the central meridian
/// Mean Earth radius (IUGG) for great-circle maths: < 0.5 % from the ellipsoid, plenty for
/// beam headings.
const R_KM: f64 = 6371.0088;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Utm {
    pub zone: u8,
    pub band: char,
    pub easting: f64,
    pub northing: f64,
}

impl std::fmt::Display for Utm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}{} {:.0}E {:.0}N",
            self.zone, self.band, self.easting, self.northing
        )
    }
}

/// WGS-84 → UTM (zone, latitude band, easting, northing in metres), including the Norway
/// (32V) and Svalbard (31X–37X) zone exceptions. None outside UTM's 80°S–84°N range.
pub fn utm(lat: f64, lon: f64) -> Option<Utm> {
    if !(-80.0..84.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let lon = if lon >= 180.0 { lon - 360.0 } else { lon };
    let mut zone = (((lon + 180.0) / 6.0).floor() as i32 + 1).clamp(1, 60) as u8;
    if (56.0..64.0).contains(&lat) && (3.0..12.0).contains(&lon) {
        zone = 32;
    }
    if (72.0..84.0).contains(&lat) && (0.0..42.0).contains(&lon) {
        zone = match lon {
            l if l < 9.0 => 31,
            l if l < 21.0 => 33,
            l if l < 33.0 => 35,
            _ => 37,
        };
    }
    let band = b"CDEFGHJKLMNPQRSTUVWX"[(((lat + 80.0) / 8.0).floor() as usize).min(19)] as char;

    // Snyder, "Map Projections – A Working Manual", transverse Mercator series.
    let e2 = F * (2.0 - F);
    let ep2 = e2 / (1.0 - e2);
    let phi = lat.to_radians();
    let lam0 = ((zone as f64 - 1.0) * 6.0 - 180.0 + 3.0).to_radians();
    let (s, c) = phi.sin_cos();
    let n = A / (1.0 - e2 * s * s).sqrt();
    let t = phi.tan().powi(2);
    let cc = ep2 * c * c;
    let a = c * (lon.to_radians() - lam0);
    let e4 = e2 * e2;
    let e6 = e4 * e2;
    let m = A
        * ((1.0 - e2 / 4.0 - 3.0 * e4 / 64.0 - 5.0 * e6 / 256.0) * phi
            - (3.0 * e2 / 8.0 + 3.0 * e4 / 32.0 + 45.0 * e6 / 1024.0) * (2.0 * phi).sin()
            + (15.0 * e4 / 256.0 + 45.0 * e6 / 1024.0) * (4.0 * phi).sin()
            - (35.0 * e6 / 3072.0) * (6.0 * phi).sin());
    let easting = K0
        * n
        * (a + (1.0 - t + cc) * a.powi(3) / 6.0
            + (5.0 - 18.0 * t + t * t + 72.0 * cc - 58.0 * ep2) * a.powi(5) / 120.0)
        + 500_000.0;
    let mut northing = K0
        * (m + n
            * phi.tan()
            * (a * a / 2.0
                + (5.0 - t + 9.0 * cc + 4.0 * cc * cc) * a.powi(4) / 24.0
                + (61.0 - 58.0 * t + t * t + 600.0 * cc - 330.0 * ep2) * a.powi(6) / 720.0));
    if lat < 0.0 {
        northing += 10_000_000.0;
    }
    Some(Utm {
        zone,
        band,
        easting,
        northing,
    })
}

/// Great-circle path from `from` to `to` (degrees).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Path {
    /// Short-path beam heading, degrees true (0–360).
    pub azimuth_sp: f64,
    /// Long-path beam heading (the other way round the Earth).
    pub azimuth_lp: f64,
    pub distance_sp_km: f64,
    pub distance_lp_km: f64,
}

pub fn path(from: (f64, f64), to: (f64, f64)) -> Path {
    let (p1, l1) = (from.0.to_radians(), from.1.to_radians());
    let (p2, l2) = (to.0.to_radians(), to.1.to_radians());
    let dl = l2 - l1;
    let y = dl.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
    let az = y.atan2(x).to_degrees().rem_euclid(360.0);
    // Haversine distance
    let h = ((p2 - p1) / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    let d = 2.0 * R_KM * h.sqrt().min(1.0).asin();
    Path {
        azimuth_sp: az,
        azimuth_lp: (az + 180.0).rem_euclid(360.0),
        distance_sp_km: d,
        distance_lp_km: 2.0 * std::f64::consts::PI * R_KM - d,
    }
}

/// 16-point compass name for a heading in degrees.
pub fn compass_point(deg: f64) -> &'static str {
    const P: [&str; 16] = [
        "N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE", "S", "SSW", "SW", "WSW", "W", "WNW", "NW", "NNW",
    ];
    P[((deg.rem_euclid(360.0) + 11.25) / 22.5) as usize % 16]
}

/// Centre of a Maidenhead locator of 2, 4, 6 or 8 characters (e.g. "EM", "EM12", "EM12is",
/// "EM12is45"), as (lat, lon).
pub fn grid_center(grid: &str) -> Option<(f64, f64)> {
    let g: Vec<u8> = grid.trim().bytes().collect();
    if g.is_empty() || !g.len().is_multiple_of(2) || g.len() > 8 {
        return None;
    }
    let up = |b: u8| b.to_ascii_uppercase();
    let (mut lon, mut lat) = (-180.0, -90.0);
    let (mut w, mut h) = (20.0, 10.0); // size of the current cell
    for (i, pair) in g.chunks(2).enumerate() {
        let (a, b) = (up(pair[0]), up(pair[1]));
        let (ia, ib, div) = match i {
            0 if (b'A'..=b'R').contains(&a) && (b'A'..=b'R').contains(&b) => (a - b'A', b - b'A', 18.0),
            1 | 3 if a.is_ascii_digit() && b.is_ascii_digit() => (a - b'0', b - b'0', 10.0),
            2 if (b'A'..=b'X').contains(&a) && (b'A'..=b'X').contains(&b) => (a - b'A', b - b'A', 24.0),
            _ => return None,
        };
        if i > 0 {
            w /= div;
            h /= div;
        } else {
            w = 360.0 / div;
            h = 180.0 / div;
        }
        lon += ia as f64 * w;
        lat += ib as f64 * h;
    }
    Some((lat + h / 2.0, lon + w / 2.0))
}

/// A target given by the user: a Maidenhead locator, or "lat, lon" in decimal degrees
/// (comma or space separated; N/S/E/W suffixes allowed, e.g. "48.86N 2.35E").
pub fn parse_target(input: &str) -> Option<(f64, f64)> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(p) = grid_center(s) {
        return Some(p);
    }
    let parts: Vec<&str> = s
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() != 2 {
        return None;
    }
    let num = |p: &str, pos: char, neg: char| -> Option<f64> {
        let up = p.to_ascii_uppercase();
        let (v, sign) = if let Some(v) = up.strip_suffix(pos) {
            (v.to_string(), 1.0)
        } else if let Some(v) = up.strip_suffix(neg) {
            (v.to_string(), -1.0)
        } else {
            (up.clone(), 1.0)
        };
        v.trim_end_matches('°').parse::<f64>().ok().map(|x| x * sign)
    };
    let lat = num(parts[0], 'N', 'S')?;
    let lon = num(parts[1], 'E', 'W')?;
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    /// Reference values from pyproj (EPSG:326xx / 327xx).
    #[test]
    fn utm_against_pyproj() {
        let cases = [
            (40.748433, -73.985656, 18, 'T', 585632.081, 4511326.154), // New York
            (-33.856784, 151.215297, 56, 'H', 334900.261, 6252290.522), // Sydney
            (60.39, 5.32, 32, 'V', 297230.22, 6700510.175),            // Bergen (Norway exception)
            (78.22, 15.65, 33, 'X', 514813.527, 8683004.153),          // Svalbard exception
            (51.477928, -0.001545, 30, 'U', 708210.243, 5707238.645),  // Greenwich
        ];
        for (lat, lon, zone, band, e, n) in cases {
            let u = utm(lat, lon).unwrap();
            assert_eq!((u.zone, u.band), (zone, band), "{lat},{lon}");
            assert!(
                close(u.easting, e, 0.5) && close(u.northing, n, 0.5),
                "{lat},{lon}: {u:?}"
            );
        }
        assert!(utm(85.0, 0.0).is_none());
    }

    #[test]
    fn beam_heading() {
        // Fort Worth → Paris; ellipsoidal reference (pyproj): 43.11°, 7988.5 km.
        let p = path((32.75, -97.33), (48.86, 2.35));
        assert!(close(p.azimuth_sp, 43.11, 0.4), "{p:?}");
        assert!(close(p.distance_sp_km, 7988.5, 40.0), "{p:?}");
        assert!(close(p.azimuth_lp, 223.11, 0.4));
        assert!(close(p.distance_sp_km + p.distance_lp_km, 40030.2, 1.0));
        assert_eq!(compass_point(43.0), "NE");
        assert_eq!(compass_point(359.0), "N");
    }

    #[test]
    fn grids_and_targets() {
        let (la, lo) = grid_center("EM12is").unwrap();
        assert_eq!(crate::maidenhead::locator6(la, lo).unwrap(), "EM12is");
        let (la, lo) = grid_center("jn58td").unwrap();
        assert!(close(la, 48.146, 0.03) && close(lo, 11.625, 0.05));
        assert!(grid_center("EM12is45").is_some());
        assert_eq!(grid_center("FN"), Some((45.0, -70.0)));
        assert!(grid_center("ZZ12").is_none());
        assert_eq!(parse_target("48.86, 2.35"), Some((48.86, 2.35)));
        assert_eq!(parse_target("33.9S 18.4E"), Some((-33.9, 18.4)));
        assert_eq!(parse_target("FN31"), grid_center("FN31"));
        assert!(parse_target("hello").is_none());
    }
}
