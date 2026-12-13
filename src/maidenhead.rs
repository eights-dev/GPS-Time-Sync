//! Maidenhead Locator System (QTH locator / grid square).

/// Returns the 6-character Maidenhead locator (e.g. `EM12kp`) for a WGS-84 position,
/// or `None` if the coordinates are out of range.
///
/// Field (2 letters, A–R) + square (2 digits) + subsquare (2 letters, a–x).
pub fn locator6(lat: f64, lon: f64) -> Option<String> {
    if !lat.is_finite() || !lon.is_finite() || !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    // Shift to positive ranges; nudge the exact upper edges (lat 90 / lon 180) inside the grid.
    let lon = (lon + 180.0).min(360.0 - 1e-9);
    let lat = (lat + 90.0).min(180.0 - 1e-9);

    let field_lon = (lon / 20.0).floor() as u8;
    let field_lat = (lat / 10.0).floor() as u8;
    let sq_lon = ((lon % 20.0) / 2.0).floor() as u8;
    let sq_lat = (lat % 10.0).floor() as u8;
    let sub_lon = ((lon % 2.0) * 12.0).floor() as u8;
    let sub_lat = ((lat % 1.0) * 24.0).floor() as u8;

    Some(format!(
        "{}{}{}{}{}{}",
        (b'A' + field_lon) as char,
        (b'A' + field_lat) as char,
        (b'0' + sq_lon) as char,
        (b'0' + sq_lat) as char,
        (b'a' + sub_lon.min(23)) as char,
        (b'a' + sub_lat.min(23)) as char,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_locators() {
        assert_eq!(locator6(48.14666, 11.60833).unwrap(), "JN58td"); // Munich
        assert_eq!(locator6(38.92, -77.065).unwrap(), "FM18lw"); // Washington, DC
        assert_eq!(locator6(-34.91, -56.21166).unwrap(), "GF15vc"); // Montevideo
        assert_eq!(locator6(41.714775, -72.727260).unwrap(), "FN31pr"); // ARRL HQ, Newington CT
        assert_eq!(locator6(-41.28333, 174.745).unwrap(), "RE78ir"); // Wellington, NZ
    }

    #[test]
    fn edges() {
        assert_eq!(locator6(-90.0, -180.0).unwrap(), "AA00aa");
        assert_eq!(locator6(90.0, 180.0).unwrap(), "RR99xx");
        assert!(locator6(91.0, 0.0).is_none());
        assert!(locator6(0.0, f64::NAN).is_none());
    }
}
