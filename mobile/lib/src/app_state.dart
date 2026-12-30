// App state: GPS sources (internal first, USB dongle as backup on Android), compass,
// NTP clock check and settings. The mobile app only *monitors* the device clock.

import 'dart:async';
import 'dart:io' show Platform;

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:usb_serial/usb_serial.dart';

import 'internal_gps.dart';
import 'model.dart';
import 'ntp.dart';
import 'usb_gps.dart';

class AppState extends ChangeNotifier {
  // ---- settings (persisted) ----
  SourceMode mode = SourceMode.auto;
  String target = '';
  int usbBaud = 9600;
  String ntpServer = 'pool.ntp.org';
  int nmeaLogSecs = 10;

  // ---- live data ----
  Fix? internalFix, usbFix;
  List<Satellite> internalSats = const [], usbSats = const [];
  double? heading, headingAccuracy;
  NtpResult? ntp;
  DateTime? ntpAt;
  String? ntpError;
  bool ntpRunning = false;
  List<UsbDevice> usbDevices = const [];
  final log = <String>[];
  int logVersion = 0;

  late final InternalGps _internal;
  UsbGps? _usb;
  Timer? _tick, _ntpTimer;
  SharedPreferences? _prefs;
  DateTime _lastNmeaLog = DateTime.fromMillisecondsSinceEpoch(0);
  final _recentNmea = <String, String>{};

  static bool get usbSupported => Platform.isAndroid;

  bool get usbConnected => _usb?.connected ?? false;
  String? get usbDeviceName => _usb?.deviceName;

  AppState() {
    _internal = InternalGps(
      onFix: (f) {
        internalFix = f;
        notifyListeners();
      },
      onSatellites: (s) => internalSats = s,
      onHeading: (h, acc) {
        heading = h;
        headingAccuracy = acc;
      },
      onNmea: (l) => _noteNmea('internal', l),
      onLog: addLog,
    );
    if (usbSupported) {
      _usb = UsbGps(
        onFix: (f) {
          usbFix = f;
          notifyListeners();
        },
        onSatellites: (s) => usbSats = s,
        onNmea: (l) => _noteNmea('usb', l),
        onLog: addLog,
        onChanged: notifyListeners,
      );
    }
  }

  Future<void> init() async {
    _prefs = await SharedPreferences.getInstance();
    final p = _prefs!;
    mode = SourceMode.values.asNameMap()[p.getString('mode') ?? ''] ?? SourceMode.auto;
    if (!usbSupported) mode = SourceMode.internal;
    target = p.getString('target') ?? '';
    usbBaud = p.getInt('usbBaud') ?? 9600;
    ntpServer = p.getString('ntpServer') ?? 'pool.ntp.org';
    addLog('Started (${Platform.operatingSystem}). This app never changes the device clock.');

    if (mode != SourceMode.usb) await _internal.start();
    if (usbSupported) {
      _usb!.watch(() {
        addLog('USB device attached');
        refreshUsb(autoConnect: true);
      });
      await refreshUsb(autoConnect: mode != SourceMode.internal);
    }
    _tick = Timer.periodic(const Duration(seconds: 1), (_) => notifyListeners());
    checkNtp();
    _ntpTimer = Timer.periodic(const Duration(minutes: 5), (_) => checkNtp());
  }

  // ---- source selection ----

  /// The fix to show: in Automatic mode the internal GPS first, the USB dongle when the
  /// internal GPS has no current fix.
  Fix? get fix {
    switch (mode) {
      case SourceMode.internal:
        return internalFix;
      case SourceMode.usb:
        return usbFix;
      case SourceMode.auto:
        if (internalFix?.fresh ?? false) return internalFix;
        if (usbFix?.fresh ?? false) return usbFix;
        return internalFix ?? usbFix;
    }
  }

  List<Satellite> get satellites => fix?.source == SourceKind.usb ? usbSats : internalSats;

  Future<void> setMode(SourceMode m) async {
    mode = m;
    await _prefs?.setString('mode', m.name);
    if (m == SourceMode.usb) {
      await _internal.stop();
    } else {
      await _internal.start();
    }
    if (m == SourceMode.internal) {
      await _usb?.disconnect();
    } else {
      await refreshUsb(autoConnect: true);
    }
    addLog('GPS source: ${switch (m) {
      SourceMode.auto => 'automatic (internal first, USB dongle as backup)',
      SourceMode.internal => 'internal GPS only',
      SourceMode.usb => 'USB dongle only',
    }}');
    notifyListeners();
  }

  Future<void> refreshUsb({bool autoConnect = false}) async {
    final usb = _usb;
    if (usb == null) return;
    try {
      usbDevices = await usb.devices();
    } catch (e) {
      addLog('USB: cannot list devices: $e');
      usbDevices = const [];
    }
    if (autoConnect && !usb.connected && usbDevices.isNotEmpty) {
      await connectUsb(usbDevices.first);
    }
    notifyListeners();
  }

  Future<void> connectUsb(UsbDevice d) async {
    await _usb?.connect(d, usbBaud);
    notifyListeners();
  }

  Future<void> disconnectUsb() async {
    await _usb?.disconnect();
    notifyListeners();
  }

  Future<void> setBaud(int b) async {
    usbBaud = b;
    await _prefs?.setInt('usbBaud', b);
    if (usbConnected) {
      for (final d in usbDevices) {
        if (d.deviceName == usbDeviceName) {
          await connectUsb(d);
          break;
        }
      }
    }
    notifyListeners();
  }

  // ---- clock check (monitor only) ----

  /// GPS time minus device clock (ms), when the active source knows GPS time.
  double? get gpsOffsetMs => (fix?.fresh ?? false) ? fix!.clockOffsetMs : null;

  /// Best available device-clock offset: GPS if known, otherwise NTP (if recent).
  (String, double)? get bestOffset {
    final g = gpsOffsetMs;
    if (g != null) return ('GPS', g);
    final n = ntp;
    if (n != null && ntpAt != null && DateTime.now().difference(ntpAt!).inMinutes < 15) {
      return ('NTP', n.offsetMs);
    }
    return null;
  }

  Future<void> checkNtp() async {
    if (ntpRunning) return;
    ntpRunning = true;
    notifyListeners();
    try {
      ntp = await queryNtp(ntpServer);
      ntpAt = DateTime.now();
      ntpError = null;
      addLog('NTP $ntpServer: device clock offset ${fmtOffset(ntp!.offsetMs)} '
          '(round trip ${ntp!.delayMs.toStringAsFixed(1)} ms)');
    } catch (e) {
      ntpError = e.toString();
      addLog('NTP check failed: $e');
    } finally {
      ntpRunning = false;
      notifyListeners();
    }
  }

  Future<void> setNtpServer(String s) async {
    ntpServer = s.trim().isEmpty ? 'pool.ntp.org' : s.trim();
    await _prefs?.setString('ntpServer', ntpServer);
  }

  Future<void> setTarget(String t) async {
    target = t;
    await _prefs?.setString('target', t);
    notifyListeners();
  }

  // ---- log ----

  void addLog(String msg) {
    final t = DateTime.now();
    String two(int v) => v.toString().padLeft(2, '0');
    log.add('${two(t.hour)}:${two(t.minute)}:${two(t.second)}  $msg');
    if (log.length > 500) log.removeRange(0, log.length - 500);
    logVersion++;
    notifyListeners();
  }

  /// Raw NMEA goes to the log every few seconds (latest RMC/GGA per source).
  void _noteNmea(String source, String line) {
    if (line.length > 6) {
      final kind = line.substring(3, 6);
      if (kind == 'RMC' || kind == 'GGA') _recentNmea['$source $kind'] = line.trim();
    }
    if (DateTime.now().difference(_lastNmeaLog).inSeconds >= nmeaLogSecs && _recentNmea.isNotEmpty) {
      _lastNmeaLog = DateTime.now();
      for (final e in _recentNmea.entries) {
        addLog('${e.key.split(' ').first}: ${e.value}');
      }
      _recentNmea.clear();
    }
  }

  @override
  void dispose() {
    _tick?.cancel();
    _ntpTimer?.cancel();
    _internal.stop();
    _usb?.dispose();
    super.dispose();
  }
}

String fmtOffset(double ms) =>
    ms.abs() >= 10000 ? '${ms >= 0 ? '+' : ''}${(ms / 1000).toStringAsFixed(3)} s' : '${ms >= 0 ? '+' : ''}${ms.toStringAsFixed(1)} ms';
