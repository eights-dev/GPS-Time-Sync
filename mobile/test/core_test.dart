// Same reference values as the desktop app's Rust tests (UTM values from pyproj).

import 'package:flutter_test/flutter_test.dart';
import 'package:gps_time_sync/src/geo.dart';
import 'package:gps_time_sync/src/model.dart';
import 'package:gps_time_sync/src/nmea.dart' as nmea;

void main() {
  test('Maidenhead locators', () {
    expect(locator6(48.14666, 11.60833), 'JN58td');
    expect(locator6(38.92, -77.065), 'FM18lw');
    expect(locator6(-41.28333, 174.745), 'RE78ir');
    expect(locator6(-90, -180), 'AA00aa');
    expect(locator6(90, 180), 'RR99xx');
  });

  test('UTM against pyproj', () {
    final cases = [
      (40.748433, -73.985656, 18, 'T', 585632.081, 4511326.154),
      (-33.856784, 151.215297, 56, 'H', 334900.261, 6252290.522),
      (60.39, 5.32, 32, 'V', 297230.22, 6700510.175), // Norway exception
      (78.22, 15.65, 33, 'X', 514813.527, 8683004.153), // Svalbard exception
    ];
    for (final (lat, lon, zone, band, e, n) in cases) {
      final u = utm(lat, lon)!;
      expect(u.zone, zone);
      expect(u.band, band);
      expect(u.easting, closeTo(e, 0.5));
      expect(u.northing, closeTo(n, 0.5));
    }
    expect(utm(85, 0), isNull);
  });

  test('beam heading and targets', () {
    final p = path((32.75, -97.33), (48.86, 2.35));
    expect(p.azimuthSp, closeTo(43.11, 0.4));
    expect(p.azimuthLp, closeTo(223.11, 0.4));
    expect(p.distanceSpKm, closeTo(7988.5, 40));
    expect(compassPoint(43), 'NE');
    final c = gridCenter('EM12is')!;
    expect(locator6(c.$1, c.$2), 'EM12is');
    expect(gridCenter('FN'), (45.0, -70.0));
    expect(parseTarget('33.9S 18.4E'), (-33.9, 18.4));
    expect(parseTarget('hello'), isNull);
  });

  test('NMEA', () {
    final r = nmea.parse(r'$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A');
    expect(r, isA<nmea.Rmc>());
    final rmc = r as nmea.Rmc;
    expect(rmc.valid, isTrue);
    expect(rmc.lat, closeTo(48.1173, 1e-4));
    expect(rmc.speedKn, 22.4);
    expect(rmc.courseDeg, 84.4);
    expect(rmc.utc, DateTime.utc(2094, 3, 23, 12, 35, 19));
    final gsv = nmea.parse(r'$GPGSV,3,1,11,03,03,111,00,04,15,270,00,06,01,010,00,13,06,292,00*74') as nmea.Gsv;
    expect(gsv.inView, 11);
    expect(gsv.sats.length, 4);
    expect(nmea.parse(r'$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*48'), isNull); // bad checksum
    expect(systemFromNmea('GP', 46), (GnssSystem.sbas, 133));
    expect(systemFromNmea('GL', 72), (GnssSystem.glonass, 8));
  });
}
