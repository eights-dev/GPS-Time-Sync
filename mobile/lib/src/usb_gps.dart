// USB GPS dongle on Android (USB host / OTG), via the usb_serial plugin. Supports CDC-ACM
// (u-blox and most modern dongles), Prolific PL2303, CH34x, CP210x and FTDI adapters.
// Parsing and timing follow the desktop app: NMEA with checksum, and the device clock
// offset from the arrival of each once-per-second burst paired with its RMC time.

import 'dart:async';
import 'dart:typed_data';

import 'package:usb_serial/usb_serial.dart';

import 'model.dart';
import 'nmea.dart' as nmea;

class UsbGps {
  final void Function(Fix) onFix;
  final void Function(List<Satellite>) onSatellites;
  final void Function(String nmea) onNmea;
  final void Function(String message) onLog;
  final void Function() onChanged;

  UsbPort? _port;
  StreamSubscription<Uint8List>? _sub;
  StreamSubscription<UsbEvent>? _events;
  String? deviceName;
  bool get connected => _port != null;

  // Line assembly and burst timing.
  final _line = <int>[];
  DateTime? _lastRx, _burstStart;
  bool _burstSampled = true;
  int _bursts = 0;
  final _offsets = <(DateTime, double)>[];

  // Latest sentence data.
  double? _alt;
  final _sats = <String, (Satellite, DateTime)>{};
  final _used = <int, DateTime>{};

  UsbGps({
    required this.onFix,
    required this.onSatellites,
    required this.onNmea,
    required this.onLog,
    required this.onChanged,
  });

  Future<List<UsbDevice>> devices() => UsbSerial.listDevices();

  /// Calls [onAttached] whenever a USB device is plugged in.
  void watch(void Function() onAttached) {
    _events ??= UsbSerial.usbEventStream?.listen((e) {
      if (e.event == UsbEvent.ACTION_USB_ATTACHED) {
        onAttached();
      } else if (e.event == UsbEvent.ACTION_USB_DETACHED && e.device?.deviceName == deviceName) {
        onLog('USB GPS unplugged');
        disconnect();
      }
    });
  }

  Future<bool> connect(UsbDevice d, int baud) async {
    await disconnect();
    final port = await d.create();
    if (port == null) {
      onLog('USB: ${_name(d)} is not a supported serial device');
      return false;
    }
    if (!await port.open()) {
      onLog('USB: could not open ${_name(d)} (permission denied?)');
      return false;
    }
    await port.setDTR(true); // some CDC-ACM receivers only send once DTR is set
    await port.setRTS(true);
    await port.setPortParameters(baud, UsbPort.DATABITS_8, UsbPort.STOPBITS_1, UsbPort.PARITY_NONE);
    _port = port;
    deviceName = d.deviceName;
    _bursts = 0;
    _offsets.clear();
    _sub = port.inputStream?.listen(_onBytes, onError: (Object e) {
      onLog('USB read error: $e');
      disconnect();
    }, onDone: disconnect);
    onLog('USB: CONNECTED to ${_name(d)} @ $baud baud');
    onChanged();
    return true;
  }

  Future<void> disconnect() async {
    await _sub?.cancel();
    _sub = null;
    final p = _port;
    _port = null;
    deviceName = null;
    if (p != null) {
      await p.close();
      onChanged();
    }
  }

  static String _name(UsbDevice d) {
    final prod = d.productName ?? d.manufacturerName ?? 'USB device';
    final vid = (d.vid ?? 0).toRadixString(16).padLeft(4, '0');
    final pid = (d.pid ?? 0).toRadixString(16).padLeft(4, '0');
    return '$prod [$vid:$pid]';
  }

  static String describe(UsbDevice d) => _name(d);

  void _onBytes(Uint8List data) {
    final now = DateTime.now();
    if (_lastRx == null || now.difference(_lastRx!).inMilliseconds > 100) {
      _burstStart = now;
      _bursts++;
      _burstSampled = _bursts < 2; // first burst may have started before we listened
    }
    _lastRx = now;
    for (final b in data) {
      if (b == 0x0A) {
        final text = String.fromCharCodes(_line).trim();
        _line.clear();
        if (text.isNotEmpty) _handle(text, now);
      } else if (_line.length < 512) {
        _line.add(b);
      } else {
        _line.clear();
      }
    }
  }

  void _handle(String text, DateTime now) {
    final s = nmea.parse(text);
    if (s == null) return;
    onNmea(text);
    switch (s) {
      case final nmea.Rmc r:
        final utc = r.utc;
        if (r.valid && utc != null && r.lat != null && r.lon != null) {
          if (!_burstSampled && _burstStart != null && utc.year >= 2025) {
            _offsets.add((now, utc.difference(_burstStart!).inMicroseconds / 1000.0));
            _offsets.removeWhere((o) => now.difference(o.$1).inSeconds > 30);
            _burstSampled = true;
          }
          onFix(Fix(
            source: SourceKind.usb,
            lat: r.lat!,
            lon: r.lon!,
            altitudeM: _alt,
            speedMps: r.speedKn == null ? null : r.speedKn! * 0.514444,
            courseDeg: r.courseDeg,
            time: utc,
            clockOffsetMs: _medianOffset(),
            received: now,
          ));
        }
      case final nmea.Gga g:
        _alt = g.quality > 0 ? g.altitudeM : _alt;
      case final nmea.Gsa g:
        for (final p in g.used) {
          _used[p] = now;
        }
      case final nmea.Gsv g:
        for (final sat in g.sats) {
          final (sys, n) = systemFromNmea(g.talker, sat.prn);
          final used = _used[sat.prn] != null && now.difference(_used[sat.prn]!).inSeconds < 3;
          _sats['${g.talker}${sat.prn}'] = (
            Satellite(sys, n, sat.snr?.toDouble(), sat.elevation?.toDouble(), sat.azimuth?.toDouble(), used),
            now
          );
        }
        if (g.msgNum >= g.totalMsgs) {
          _sats.removeWhere((_, v) => now.difference(v.$2).inSeconds > 4);
          onSatellites(_sats.values.map((v) => v.$1).toList());
        }
      default:
        break;
    }
  }

  /// Median of recent per-second offsets (GPS − device clock), needs a few samples.
  double? _medianOffset() {
    if (_offsets.length < 3) return null;
    final v = _offsets.map((o) => o.$2).toList()..sort();
    final n = v.length;
    return n.isOdd ? v[n ~/ 2] : (v[n ~/ 2 - 1] + v[n ~/ 2]) / 2;
  }

  Future<void> dispose() async {
    await _events?.cancel();
    await disconnect();
  }
}
