// Shared data types for the mobile app.

enum GnssSystem { gps, sbas, glonass, qzss, beidou, galileo, navic, other }

extension GnssSystemName on GnssSystem {
  String get label => switch (this) {
        GnssSystem.gps => 'GPS',
        GnssSystem.sbas => 'SBAS',
        GnssSystem.glonass => 'GLONASS',
        GnssSystem.qzss => 'QZSS',
        GnssSystem.beidou => 'BeiDou',
        GnssSystem.galileo => 'Galileo',
        GnssSystem.navic => 'NavIC',
        GnssSystem.other => 'Other',
      };
  String get prefix => switch (this) {
        GnssSystem.gps => 'G',
        GnssSystem.sbas => 'S',
        GnssSystem.glonass => 'R',
        GnssSystem.qzss => 'J',
        GnssSystem.beidou => 'C',
        GnssSystem.galileo => 'E',
        GnssSystem.navic => 'I',
        GnssSystem.other => '?',
      };
}

/// Android GnssStatus constellation type → system.
GnssSystem systemFromAndroid(int t) => switch (t) {
      1 => GnssSystem.gps,
      2 => GnssSystem.sbas,
      3 => GnssSystem.glonass,
      4 => GnssSystem.qzss,
      5 => GnssSystem.beidou,
      6 => GnssSystem.galileo,
      7 => GnssSystem.navic,
      _ => GnssSystem.other,
    };

/// NMEA talker + PRN → (system, satellite number), same rules as the desktop app
/// (NMEA 2.3 numbering: SBAS 33–64 = PRN 120–151, GLONASS 65–96).
(GnssSystem, int) systemFromNmea(String talker, int prn) {
  switch (talker) {
    case 'GL':
      return (GnssSystem.glonass, prn >= 65 ? prn - 64 : prn);
    case 'GA':
      return (GnssSystem.galileo, prn > 300 ? prn - 300 : prn);
    case 'BD' || 'GB':
      return (GnssSystem.beidou, prn > 200 ? prn - 200 : prn);
    case 'GQ' || 'QZ':
      return (GnssSystem.qzss, prn);
  }
  if (prn >= 1 && prn <= 32) return (GnssSystem.gps, prn);
  if (prn >= 33 && prn <= 64) return (GnssSystem.sbas, prn + 87);
  if (prn >= 120 && prn <= 158) return (GnssSystem.sbas, prn);
  if (prn >= 65 && prn <= 96) return (GnssSystem.glonass, prn - 64);
  if (prn >= 193 && prn <= 200) return (GnssSystem.qzss, prn);
  return (GnssSystem.other, prn);
}

class Satellite {
  final GnssSystem system;
  final int number;
  final double? cn0, elevation, azimuth;
  final bool used;
  const Satellite(this.system, this.number, this.cn0, this.elevation, this.azimuth, this.used);
  String get label => '${system.prefix}$number';
}

enum SourceKind { internal, usb }

class Fix {
  final SourceKind source;
  final double lat, lon;
  final double? altitudeM, accuracyM, speedMps, courseDeg;

  /// UTC time of the fix.
  final DateTime time;

  /// GPS time minus device clock (ms), when the source can tell (Android internal GPS,
  /// USB dongle). iOS doesn't expose GPS time.
  final double? clockOffsetMs;

  /// Device time when this fix arrived (for staleness).
  final DateTime received;

  const Fix({
    required this.source,
    required this.lat,
    required this.lon,
    this.altitudeM,
    this.accuracyM,
    this.speedMps,
    this.courseDeg,
    required this.time,
    this.clockOffsetMs,
    required this.received,
  });

  bool get fresh => DateTime.now().difference(received).inMilliseconds.abs() < 5000;
}

enum SourceMode { auto, internal, usb }
