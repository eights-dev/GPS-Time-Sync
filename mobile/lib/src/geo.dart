// Position maths, ported from the desktop app's src/geo.rs and src/maidenhead.rs
// (same formulas, same test values).

import 'dart:math' as math;

const double _a = 6378137.0; // WGS-84 semi-major axis (m)
const double _f = 1 / 298.257223563; // WGS-84 flattening
const double _k0 = 0.9996; // UTM scale factor
const double earthRadiusKm = 6371.0088; // mean Earth radius for great-circle maths

double _rad(double d) => d * math.pi / 180.0;
double _deg(double r) => r * 180.0 / math.pi;
double _mod(double x, double m) => ((x % m) + m) % m;

/// 6-character Maidenhead locator, e.g. "EM12is".
String? locator6(double lat, double lon) {
  if (!lat.isFinite || !lon.isFinite || lat < -90 || lat > 90 || lon < -180 || lon > 180) {
    return null;
  }
  final x = math.min(lon + 180.0, 360.0 - 1e-9);
  final y = math.min(lat + 90.0, 180.0 - 1e-9);
  final a = 'A'.codeUnitAt(0), z = '0'.codeUnitAt(0), s = 'a'.codeUnitAt(0);
  return String.fromCharCodes([
    a + (x / 20).floor(),
    a + (y / 10).floor(),
    z + ((x % 20) / 2).floor(),
    z + (y % 10).floor(),
    s + math.min(((x % 2) * 12).floor(), 23),
    s + math.min(((y % 1) * 24).floor(), 23),
  ]);
}

/// Centre of a 2/4/6/8-character Maidenhead locator as (lat, lon).
(double, double)? gridCenter(String grid) {
  final g = grid.trim().toUpperCase();
  if (g.isEmpty || g.length.isOdd || g.length > 8) return null;
  double lon = -180, lat = -90, w = 20, h = 10;
  for (var i = 0; i < g.length ~/ 2; i++) {
    final c1 = g.codeUnitAt(2 * i), c2 = g.codeUnitAt(2 * i + 1);
    int ia, ib;
    double div;
    bool letters(int lo, int hi) => c1 >= lo && c1 <= hi && c2 >= lo && c2 <= hi;
    if (i == 0 && letters(0x41, 0x52)) {
      ia = c1 - 0x41;
      ib = c2 - 0x41;
      div = 18;
    } else if ((i == 1 || i == 3) && letters(0x30, 0x39)) {
      ia = c1 - 0x30;
      ib = c2 - 0x30;
      div = 10;
    } else if (i == 2 && letters(0x41, 0x58)) {
      ia = c1 - 0x41;
      ib = c2 - 0x41;
      div = 24;
    } else {
      return null;
    }
    if (i == 0) {
      w = 360 / div;
      h = 180 / div;
    } else {
      w /= div;
      h /= div;
    }
    lon += ia * w;
    lat += ib * h;
  }
  return (lat + h / 2, lon + w / 2);
}

/// A target typed by the user: a Maidenhead locator, or "lat, lon" in decimal degrees
/// (comma or space separated; N/S/E/W suffixes allowed).
(double, double)? parseTarget(String input) {
  final s = input.trim();
  if (s.isEmpty) return null;
  final g = gridCenter(s);
  if (g != null) return g;
  final parts = s.split(RegExp(r'[,\s]+')).where((p) => p.isNotEmpty).toList();
  if (parts.length != 2) return null;
  double? num(String p, String pos, String neg) {
    var v = p.toUpperCase().replaceAll('°', '');
    var sign = 1.0;
    if (v.endsWith(pos)) {
      v = v.substring(0, v.length - 1);
    } else if (v.endsWith(neg)) {
      v = v.substring(0, v.length - 1);
      sign = -1.0;
    }
    final x = double.tryParse(v);
    return x == null ? null : x * sign;
  }

  final lat = num(parts[0], 'N', 'S');
  final lon = num(parts[1], 'E', 'W');
  if (lat == null || lon == null || lat.abs() > 90 || lon.abs() > 180) return null;
  return (lat, lon);
}

class Utm {
  final int zone;
  final String band;
  final double easting, northing;
  const Utm(this.zone, this.band, this.easting, this.northing);
  @override
  String toString() => '$zone$band ${easting.round()}E ${northing.round()}N';
}

/// WGS-84 → UTM, including the Norway (32V) and Svalbard (31X–37X) exceptions.
Utm? utm(double lat, double lon) {
  if (lat < -80 || lat >= 84 || lon < -180 || lon > 180) return null;
  if (lon >= 180) lon -= 360;
  var zone = ((lon + 180) / 6).floor() + 1;
  zone = zone.clamp(1, 60);
  if (lat >= 56 && lat < 64 && lon >= 3 && lon < 12) zone = 32;
  if (lat >= 72 && lat < 84 && lon >= 0 && lon < 42) {
    zone = lon < 9 ? 31 : lon < 21 ? 33 : lon < 33 ? 35 : 37;
  }
  const bands = 'CDEFGHJKLMNPQRSTUVWX';
  final band = bands[math.min(((lat + 80) / 8).floor(), 19)];

  final e2 = _f * (2 - _f), ep2 = e2 / (1 - e2);
  final phi = _rad(lat), lam0 = _rad((zone - 1) * 6.0 - 180 + 3);
  final s = math.sin(phi), c = math.cos(phi);
  final n = _a / math.sqrt(1 - e2 * s * s);
  final t = math.pow(math.tan(phi), 2).toDouble();
  final cc = ep2 * c * c;
  final a = c * (_rad(lon) - lam0);
  final e4 = e2 * e2, e6 = e4 * e2;
  final m = _a *
      ((1 - e2 / 4 - 3 * e4 / 64 - 5 * e6 / 256) * phi -
          (3 * e2 / 8 + 3 * e4 / 32 + 45 * e6 / 1024) * math.sin(2 * phi) +
          (15 * e4 / 256 + 45 * e6 / 1024) * math.sin(4 * phi) -
          (35 * e6 / 3072) * math.sin(6 * phi));
  final easting = _k0 *
          n *
          (a +
              (1 - t + cc) * math.pow(a, 3) / 6 +
              (5 - 18 * t + t * t + 72 * cc - 58 * ep2) * math.pow(a, 5) / 120) +
      500000;
  var northing = _k0 *
      (m +
          n *
              math.tan(phi) *
              (a * a / 2 +
                  (5 - t + 9 * cc + 4 * cc * cc) * math.pow(a, 4) / 24 +
                  (61 - 58 * t + t * t + 600 * cc - 330 * ep2) * math.pow(a, 6) / 720));
  if (lat < 0) northing += 10000000;
  return Utm(zone, band, easting, northing);
}

class GreatCircle {
  final double azimuthSp, azimuthLp, distanceSpKm, distanceLpKm;
  const GreatCircle(this.azimuthSp, this.azimuthLp, this.distanceSpKm, this.distanceLpKm);
}

/// Short/long-path beam heading (degrees true) and distance from [from] to [to].
GreatCircle path((double, double) from, (double, double) to) {
  final p1 = _rad(from.$1), l1 = _rad(from.$2), p2 = _rad(to.$1), l2 = _rad(to.$2);
  final dl = l2 - l1;
  final y = math.sin(dl) * math.cos(p2);
  final x = math.cos(p1) * math.sin(p2) - math.sin(p1) * math.cos(p2) * math.cos(dl);
  final az = _mod(_deg(math.atan2(y, x)), 360);
  final h = math.pow(math.sin((p2 - p1) / 2), 2) + math.cos(p1) * math.cos(p2) * math.pow(math.sin(dl / 2), 2);
  final d = 2 * earthRadiusKm * math.asin(math.min(1.0, math.sqrt(h)));
  return GreatCircle(az, _mod(az + 180, 360), d, 2 * math.pi * earthRadiusKm - d);
}

/// 16-point compass name for a heading.
String compassPoint(double deg) {
  const p = ['N', 'NNE', 'NE', 'ENE', 'E', 'ESE', 'SE', 'SSE', 'S', 'SSW', 'SW', 'WSW', 'W', 'WNW', 'NW', 'NNW'];
  return p[((_mod(deg, 360) + 11.25) / 22.5).floor() % 16];
}
