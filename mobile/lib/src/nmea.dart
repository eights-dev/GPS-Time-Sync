// NMEA 0183 parser (RMC, GGA, GSA, GSV, ZDA with checksum), ported from the desktop
// app's src/nmea.rs. Used for USB dongles on Android and the phone's own NMEA output.

/// Validates `$...*hh` framing and checksum; returns the body without `$` and `*hh`.
String? checkedBody(String line) {
  var l = line.trim();
  if (l.startsWith(r'$') || l.startsWith('!')) {
    l = l.substring(1);
  } else {
    return null;
  }
  final star = l.lastIndexOf('*');
  if (star < 0 || star + 3 > l.length) return null;
  final body = l.substring(0, star);
  final expected = int.tryParse(l.substring(star + 1, star + 3), radix: 16);
  if (expected == null) return null;
  var cs = 0;
  for (final u in body.codeUnits) {
    cs ^= u;
  }
  return cs == expected ? body : null;
}

sealed class Sentence {}

class Rmc extends Sentence {
  final DateTime? utc;
  final bool valid;
  final double? lat, lon, speedKn, courseDeg;
  Rmc(this.utc, this.valid, this.lat, this.lon, this.speedKn, this.courseDeg);
}

class Gga extends Sentence {
  final int quality, satellites;
  final double? lat, lon, altitudeM;
  Gga(this.quality, this.satellites, this.lat, this.lon, this.altitudeM);
}

class Gsa extends Sentence {
  final int fixType;
  final List<int> used;
  Gsa(this.fixType, this.used);
}

class SatInfo {
  final int prn;
  final int? elevation, azimuth, snr;
  const SatInfo(this.prn, this.elevation, this.azimuth, this.snr);
}

class Gsv extends Sentence {
  final String talker;
  final int totalMsgs, msgNum, inView;
  final List<SatInfo> sats;
  Gsv(this.talker, this.totalMsgs, this.msgNum, this.inView, this.sats);
}

class Zda extends Sentence {
  final DateTime utc;
  Zda(this.utc);
}

class Other extends Sentence {}

Sentence? parse(String line) {
  final body = checkedBody(line);
  if (body == null) return null;
  final f = body.split(',');
  final id = f[0];
  if (id.length < 5) return Other();
  final kind = id.substring(id.length - 3);
  String at(int i) => i < f.length ? f[i] : '';
  switch (kind) {
    case 'RMC' when f.length >= 10:
      final status = at(2) == 'A';
      final mode = at(12);
      final valid = status && !mode.startsWith('N');
      return Rmc(_dateTime(at(9), at(1)), valid, _coord(at(3), at(4), 2), _coord(at(5), at(6), 3),
          double.tryParse(at(7)), double.tryParse(at(8)));
    case 'GGA' when f.length >= 10:
      return Gga(int.tryParse(at(6)) ?? 0, int.tryParse(at(7)) ?? 0, _coord(at(2), at(3), 2),
          _coord(at(4), at(5), 3), double.tryParse(at(9)));
    case 'GSA' when f.length >= 3:
      final used = <int>[];
      for (var i = 3; i < 15 && i < f.length; i++) {
        final v = int.tryParse(f[i]);
        if (v != null) used.add(v);
      }
      return Gsa(int.tryParse(at(2)) ?? 1, used);
    case 'GSV' when f.length >= 4:
      final sats = <SatInfo>[];
      for (var i = 4; i < f.length; i += 4) {
        final prn = int.tryParse(at(i));
        if (prn == null) break;
        sats.add(SatInfo(prn, int.tryParse(at(i + 1)), int.tryParse(at(i + 2)), int.tryParse(at(i + 3))));
      }
      return Gsv(id.substring(0, id.length - 3), int.tryParse(at(1)) ?? 1, int.tryParse(at(2)) ?? 1,
          int.tryParse(at(3)) ?? 0, sats);
    case 'ZDA' when f.length >= 5:
      final t = _time(at(1));
      final d = int.tryParse(at(2)), m = int.tryParse(at(3)), y = int.tryParse(at(4));
      if (t == null || d == null || m == null || y == null) return Other();
      return Zda(DateTime.utc(y, m, d).add(t));
    default:
      return Other();
  }
}

/// `hhmmss[.sss]` as a Duration since midnight.
Duration? _time(String s) {
  if (s.length < 6) return null;
  final h = int.tryParse(s.substring(0, 2)), m = int.tryParse(s.substring(2, 4));
  final sec = double.tryParse(s.substring(4));
  if (h == null || m == null || sec == null) return null;
  return Duration(hours: h, minutes: m, microseconds: (sec * 1e6).round());
}

/// `ddmmyy` + `hhmmss` → UTC (2-digit years are 20yy).
DateTime? _dateTime(String date, String time) {
  final t = _time(time);
  if (date.length != 6 || t == null) return null;
  final d = int.tryParse(date.substring(0, 2)), m = int.tryParse(date.substring(2, 4));
  final y = int.tryParse(date.substring(4, 6));
  if (d == null || m == null || y == null || m < 1 || m > 12 || d < 1 || d > 31) return null;
  return DateTime.utc(2000 + y, m, d).add(t);
}

/// `ddmm.mmmm` / `dddmm.mmmm` + hemisphere → signed degrees.
double? _coord(String v, String hemi, int degDigits) {
  if (v.length < degDigits + 2) return null;
  final deg = double.tryParse(v.substring(0, degDigits));
  final min = double.tryParse(v.substring(degDigits));
  if (deg == null || min == null) return null;
  final val = deg + min / 60;
  switch (hemi) {
    case 'N' || 'E':
      return val;
    case 'S' || 'W':
      return -val;
    default:
      return null;
  }
}
