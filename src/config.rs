use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Serial port name; empty = auto-detect.
    pub port: String,
    pub baud: u32,
    /// Minutes between clock corrections (1–30). The offset is measured continuously, but
    /// the clock is only adjusted (smoothly) at this interval.
    pub interval_min: u32,
    /// Automatic periodic syncing on/off.
    pub auto_sync: bool,
    pub ntp_fallback: bool,
    pub ntp_server: String,
    /// Delay between the GPS second boundary and the first NMEA byte reaching the app.
    /// Receiver/adapter dependent; calibrate with "Compare with NTP".
    pub latency_ms: f64,
    pub start_hidden: bool,
    /// How often (seconds) raw NMEA from the receiver is written to the log.
    pub nmea_log_secs: u32,
    /// Detect u-blox receivers (UBX MON-VER) and configure them for timing.
    pub ublox_configure: bool,
    /// u-blox dynamic model "stationary" (better for a fixed station) vs "portable".
    pub ublox_stationary: bool,
    /// u-blox 7 constellation: "unchanged", "gps" (GPS+QZSS+SBAS) or "glonass".
    pub ublox_gnss: String,
    /// Beam-heading target: a grid square or "lat, lon".
    pub target: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            port: String::new(),
            baud: 9600,
            interval_min: 5,
            auto_sync: true,
            ntp_fallback: true,
            ntp_server: "pool.ntp.org".into(),
            latency_ms: 0.0,
            start_hidden: false,
            nmea_log_secs: 10,
            ublox_configure: true,
            ublox_stationary: true,
            ublox_gnss: "unchanged".into(),
            target: String::new(),
        }
    }
}

impl Settings {
    /// Settings that require reopening the receiver when changed.
    pub fn receiver_key(&self) -> (String, u32, bool, bool, String) {
        (
            self.port.clone(),
            self.baud,
            self.ublox_configure,
            self.ublox_stationary,
            self.ublox_gnss.clone(),
        )
    }

    pub fn path() -> Option<PathBuf> {
        directories::ProjectDirs::from("com", "GpsTimeSync", "GpsTimeSync")
            .map(|d| d.config_dir().join("settings.json"))
    }

    pub fn load() -> Self {
        let mut s: Settings = Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        s.interval_min = s.interval_min.clamp(1, 30);
        s.nmea_log_secs = s.nmea_log_secs.clamp(1, 60);
        s
    }

    pub fn save(&self) -> Result<(), String> {
        let p = Self::path().ok_or("no config directory")?;
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(p, json).map_err(|e| e.to_string())
    }
}
