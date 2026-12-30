// The phone/tablet's own GNSS receiver, through the native code in
// android/.../MainActivity.kt and ios/Runner/AppDelegate.swift.
//
// Android provides: position, speed, course, GPS-derived UTC (so the device clock offset),
// satellites (GnssStatus), raw NMEA and a true-north compass heading.
// iOS provides: position, speed, course and true heading (no GPS time, no satellites).

import 'dart:async';

import 'package:flutter/services.dart';

import 'model.dart';

class InternalGps {
  static const _events = EventChannel('gts/gnss');
  static const _compass = EventChannel('gts/compass');
  static const _control = MethodChannel('gts/control');

  final void Function(Fix) onFix;
  final void Function(List<Satellite>) onSatellites;
  final void Function(double heading, double? accuracy) onHeading;
  final void Function(String nmea) onNmea;
  final void Function(String message) onLog;

  StreamSubscription<dynamic>? _sub, _compassSub;

  InternalGps({
    required this.onFix,
    required this.onSatellites,
    required this.onHeading,
    required this.onNmea,
    required this.onLog,
  });

  /// Asks for location permission (if needed) and starts the GNSS and compass streams.
  Future<void> start() async {
    try {
      final ok = await _control.invokeMethod<bool>('requestPermission') ?? false;
      if (!ok) {
        onLog('Location permission not granted – internal GPS unavailable');
      }
    } catch (e) {
      // PlatformException, or MissingPluginException when the native side isn't present.
      onLog('Permission request failed: $e');
    }
    _sub ??= _events.receiveBroadcastStream().listen(_onEvent, onError: (Object e) {
      onLog('Internal GPS error: $e');
    });
    _compassSub ??= _compass.receiveBroadcastStream().listen((dynamic e) {
      final m = Map<String, dynamic>.from(e as Map);
      final h = (m['heading'] as num?)?.toDouble();
      if (h != null) onHeading(h, (m['accuracy'] as num?)?.toDouble());
    }, onError: (Object e) => onLog('Compass unavailable: $e'));
  }

  Future<void> stop() async {
    await _sub?.cancel();
    await _compassSub?.cancel();
    _sub = null;
    _compassSub = null;
  }

  void _onEvent(dynamic e) {
    final m = Map<String, dynamic>.from(e as Map);
    switch (m['type']) {
      case 'location':
        double? d(String k) => (m[k] as num?)?.toDouble();
        final t = (m['timeMs'] as num?)?.toInt();
        if (d('lat') == null || d('lon') == null || t == null) return;
        onFix(Fix(
          source: SourceKind.internal,
          lat: d('lat')!,
          lon: d('lon')!,
          altitudeM: d('alt'),
          accuracyM: d('accuracy'),
          speedMps: d('speed'),
          courseDeg: d('course'),
          time: DateTime.fromMillisecondsSinceEpoch(t, isUtc: true),
          clockOffsetMs: d('offsetMs'),
          received: DateTime.now(),
        ));
      case 'satellites':
        final list = (m['list'] as List?) ?? const [];
        onSatellites([
          for (final raw in list)
            () {
              final s = Map<String, dynamic>.from(raw as Map);
              return Satellite(
                systemFromAndroid((s['c'] as num).toInt()),
                (s['svid'] as num).toInt(),
                (s['cn0'] as num?)?.toDouble(),
                (s['el'] as num?)?.toDouble(),
                (s['az'] as num?)?.toDouble(),
                s['used'] == true,
              );
            }(),
        ]);
      case 'nmea':
        final line = m['line'] as String?;
        if (line != null) onNmea(line);
      case 'log':
        final msg = m['message'] as String?;
        if (msg != null) onLog(msg);
    }
  }
}
