// GPS Time Sync – mobile (Android / iOS). Monitor only: shows GPS time and the device
// clock's offset, position, Maidenhead grid, UTM, course/speed, compass azimuth and beam
// heading to a target. It never changes the device clock.

import 'dart:io' show Platform;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'src/app_state.dart';
import 'src/geo.dart' as geo;
import 'src/model.dart';
import 'src/usb_gps.dart';
import 'src/widgets.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  final state = AppState();
  runApp(GpsTimeSyncApp(state));
  state.init();
}

const _ok = Color(0xFF2EA043);
const _warn = Color(0xFFDE9614);
const _bad = Color(0xFFD23C3C);

class GpsTimeSyncApp extends StatelessWidget {
  final AppState state;
  const GpsTimeSyncApp(this.state, {super.key});

  @override
  Widget build(BuildContext context) => MaterialApp(
        title: 'GPS Time Sync',
        debugShowCheckedModeBanner: false,
        theme: ThemeData(colorSchemeSeed: _ok, useMaterial3: true),
        darkTheme: ThemeData(colorSchemeSeed: _ok, brightness: Brightness.dark, useMaterial3: true),
        themeMode: ThemeMode.dark,
        home: ListenableBuilder(listenable: state, builder: (ctx, _) => HomePage(state)),
      );
}

class HomePage extends StatelessWidget {
  final AppState s;
  const HomePage(this.s, {super.key});

  @override
  Widget build(BuildContext context) {
    final wide = MediaQuery.sizeOf(context).width >= 720; // tablets: two columns
    final cards = <Widget>[
      _LocationCard(s),
      _TimeCard(s),
      _DirectionCard(s),
      _BeamCard(s),
      _SatellitesCard(s),
      _SourceCard(s),
      _LogCard(s),
    ];
    return Scaffold(
      appBar: AppBar(title: const Text('GPS Time Sync')),
      body: SafeArea(
        child: wide
            ? SingleChildScrollView(
                padding: const EdgeInsets.all(8),
                keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
                child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
                  Expanded(child: Column(children: [cards[0], cards[1], cards[2], cards[3]])),
                  Expanded(child: Column(children: [cards[4], cards[5], cards[6]])),
                ]),
              )
            : ListView(
                padding: const EdgeInsets.all(8),
                keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
                children: cards,
              ),
      ),
    );
  }
}

// ---------------------------------------------------------------------------------------

class _Section extends StatelessWidget {
  final String title;
  final List<Widget> children;
  final Widget? trailing;
  const _Section(this.title, this.children, {this.trailing});

  @override
  Widget build(BuildContext context) => Card(
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Row(children: [
              Expanded(child: Text(title, style: Theme.of(context).textTheme.titleMedium)),
              if (trailing != null) trailing!,
            ]),
            const SizedBox(height: 8),
            ...children,
          ]),
        ),
      );
}

/// Label/value row whose value wraps on narrow screens.
class _Row extends StatelessWidget {
  final String label;
  final String value;
  final Color? color;
  final bool mono;
  const _Row(this.label, this.value, {this.color, this.mono = false});

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 2),
        child: Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
          SizedBox(width: 130, child: Text(label, style: TextStyle(color: Theme.of(context).hintColor))),
          Expanded(
            child: SelectableText(value,
                style: TextStyle(color: color, fontFamily: mono ? 'monospace' : null, fontFeatures: const [
                  FontFeature.tabularFigures(),
                ])),
          ),
        ]),
      );
}

String _utc(DateTime t) {
  final u = t.toUtc();
  String two(int v) => v.toString().padLeft(2, '0');
  return '${u.year}-${two(u.month)}-${two(u.day)} ${two(u.hour)}:${two(u.minute)}:${two(u.second)}';
}

String _deg(double d) => '${d.toStringAsFixed(1).padLeft(5, '0')}° ${geo.compassPoint(d)}';

// ---------------------------------------------------------------------------------------

class _LocationCard extends StatelessWidget {
  final AppState s;
  const _LocationCard(this.s);

  @override
  Widget build(BuildContext context) {
    final f = s.fix;
    final grid = f == null ? '------' : (geo.locator6(f.lat, f.lon) ?? '------');
    final utm = f == null ? null : geo.utm(f.lat, f.lon);
    final stale = f != null && !f.fresh;
    final src = f == null ? 'waiting for a fix…' : (f.source == SourceKind.usb ? 'USB GPS dongle' : 'internal GPS');
    return _Section('Location', [
      Center(
        child: Column(children: [
          Text('Maidenhead grid square', style: TextStyle(color: Theme.of(context).hintColor)),
          FittedBox(
            child: Text(grid,
                style: TextStyle(
                    fontSize: 52,
                    fontFamily: 'monospace',
                    fontWeight: FontWeight.bold,
                    color: stale || f == null ? Theme.of(context).hintColor : null)),
          ),
        ]),
      ),
      const SizedBox(height: 6),
      if (f != null) ...[
        _Row('Coordinates', '${f.lat.toStringAsFixed(6)}°, ${f.lon.toStringAsFixed(6)}°', mono: true),
        if (f.altitudeM != null) _Row('Altitude', '${f.altitudeM!.toStringAsFixed(0)} m'),
        if (f.accuracyM != null) _Row('Accuracy', '±${f.accuracyM!.toStringAsFixed(0)} m'),
        _Row('UTM', utm?.toString() ?? '— (outside 80°S–84°N)', mono: true),
      ],
      _Row('Source', stale ? '$src (no current fix – last known)' : src, color: stale ? _warn : (f == null ? _warn : _ok)),
    ]);
  }
}

class _TimeCard extends StatelessWidget {
  final AppState s;
  const _TimeCard(this.s);

  @override
  Widget build(BuildContext context) {
    final now = DateTime.now().toUtc();
    final g = s.gpsOffsetMs;
    final best = s.bestOffset;
    final (ftColor, ftText) = switch (best) {
      null => (_warn, 'checking… (waiting for GPS time or NTP)'),
      (final src, final ms) when ms.abs() < 100 => (_ok, 'READY · device clock within ${fmtOffset(ms.abs()).substring(1)} of $src'),
      (final src, final ms) when ms.abs() < 300 => (_ok, 'READY · device clock ${fmtOffset(ms)} from $src (target ±0.3 s)'),
      (final src, final ms) when ms.abs() < 1000 => (_warn, 'DEGRADED · device clock ${fmtOffset(ms)} from $src'),
      (final src, final ms) => (_bad, 'NOT READY · device clock ${fmtOffset(ms)} from $src'),
    };
    return _Section('Time', [
      _Row('FT8 / FT4', ftText, color: ftColor),
      if (g != null)
        _Row('GPS time (UTC)', _utc(now.add(Duration(microseconds: (g * 1000).round()))), mono: true)
      else if (Platform.isIOS)
        const _Row('GPS time', 'not exposed by iOS – the device clock is checked against NTP')
      else
        const _Row('GPS time (UTC)', '— (waiting for a GPS fix)'),
      _Row('Device clock (UTC)', _utc(now), mono: true),
      _Row('Device vs GPS', g == null ? '—' : '${fmtOffset(g)} (GPS − device)', mono: true),
      _Row(
        'Device vs NTP',
        s.ntpError != null && s.ntp == null
            ? 'failed: ${s.ntpError}'
            : s.ntp == null
                ? (s.ntpRunning ? 'checking…' : '—')
                : '${fmtOffset(s.ntp!.offsetMs)} · ${s.ntpServer}, round trip ${s.ntp!.delayMs.toStringAsFixed(0)} ms',
        mono: true,
      ),
      const SizedBox(height: 4),
      Row(children: [
        FilledButton.tonal(onPressed: s.ntpRunning ? null : s.checkNtp, child: const Text('Check NTP now')),
      ]),
      const SizedBox(height: 6),
      Text(
        'This app never changes the device clock. If it is off, turn on automatic date & time '
        '(${Platform.isIOS ? 'Settings › General › Date & Time' : 'Settings › System › Date & time'}).',
        style: TextStyle(fontSize: 12, color: Theme.of(context).hintColor),
      ),
    ]);
  }
}

class _DirectionCard extends StatelessWidget {
  final AppState s;
  const _DirectionCard(this.s);

  @override
  Widget build(BuildContext context) {
    final f = s.fix;
    final course = switch (f) {
      Fix(speedMps: final v?, courseDeg: final c?) when v >= 0.3 =>
        '${_deg(c)} · ${(v * 3.6).toStringAsFixed(1)} km/h (${(v * 2.23694).toStringAsFixed(1)} mph)',
      Fix(speedMps: final v?) => 'stationary (${(v * 3.6).toStringAsFixed(1)} km/h)',
      _ => '—',
    };
    final h = s.heading;
    final target = geo.parseTarget(s.target);
    final sp = (f != null && target != null) ? geo.path((f.lat, f.lon), target).azimuthSp : null;
    return _Section('Direction', [
      _Row('Bearing (course)', course, mono: true),
      _Row(
        'Compass azimuth',
        h == null ? 'no compass on this device' : '${_deg(h)} true${_accuracy(s.headingAccuracy)}',
        mono: true,
      ),
      if (h != null && sp != null) _Row('Turn to target', _turn(sp - h), color: Colors.orange),
      const SizedBox(height: 8),
      Center(child: CompassRose(heading: h, target: sp)),
      if (h != null)
        Text('Hold the device flat. Orange = short-path beam heading to the target.',
            style: TextStyle(fontSize: 12, color: Theme.of(context).hintColor)),
    ]);
  }

  static String _accuracy(double? a) => a == null || a <= 0 ? '' : ' (±${a.toStringAsFixed(0)}°)';

  static String _turn(double d) {
    final r = ((d + 540) % 360) - 180;
    if (r.abs() < 3) return 'on target';
    return '${r.abs().toStringAsFixed(0)}° ${r > 0 ? 'right' : 'left'}';
  }
}

class _BeamCard extends StatefulWidget {
  final AppState s;
  const _BeamCard(this.s);
  @override
  State<_BeamCard> createState() => _BeamCardState();
}

class _BeamCardState extends State<_BeamCard> {
  late final TextEditingController _c = TextEditingController(text: widget.s.target);
  final FocusNode _focus = FocusNode();

  @override
  void initState() {
    super.initState();
    _focus.addListener(() => setState(() {})); // show/hide the "hide keyboard" button
  }

  @override
  void dispose() {
    _focus.dispose();
    _c.dispose();
    super.dispose();
  }

  // iOS keeps the keyboard open until the field loses focus, so drop focus explicitly.
  void _hideKeyboard() => _focus.unfocus();

  @override
  Widget build(BuildContext context) {
    final s = widget.s;
    final f = s.fix;
    final target = geo.parseTarget(s.target);
    String dist(double km) => '${km.toStringAsFixed(0)} km (${(km / 1.609344).toStringAsFixed(0)} mi)';
    return _Section('Beam heading', [
      TextField(
        controller: _c,
        focusNode: _focus,
        decoration: InputDecoration(
          labelText: 'Target',
          hintText: 'grid (EM12, JN58td) or lat, lon',
          border: const OutlineInputBorder(),
          isDense: true,
          suffixIcon: _focus.hasFocus
              ? IconButton(
                  icon: const Icon(Icons.keyboard_hide),
                  tooltip: 'Hide keyboard',
                  onPressed: _hideKeyboard,
                )
              : null,
        ),
        textCapitalization: TextCapitalization.characters,
        autocorrect: false,
        enableSuggestions: false,
        textInputAction: TextInputAction.done, // "Done" key on the iOS keyboard
        onSubmitted: (_) => _hideKeyboard(),
        onTapOutside: (_) => _hideKeyboard(), // tap anywhere else to close
        onChanged: s.setTarget,
      ),
      const SizedBox(height: 8),
      if (s.target.trim().isEmpty)
        Text('Enter a grid square or coordinates.', style: TextStyle(color: Theme.of(context).hintColor))
      else if (target == null)
        const Text('Not a grid square (2–8 characters) or "lat, lon"', style: TextStyle(color: _warn))
      else if (f == null)
        Text('Waiting for a GPS position…', style: TextStyle(color: Theme.of(context).hintColor))
      else ...[
        () {
          final p = geo.path((f.lat, f.lon), target);
          return Column(children: [
            _Row('Short path', '${_deg(p.azimuthSp)} · ${dist(p.distanceSpKm)}', mono: true),
            _Row('Long path', '${_deg(p.azimuthLp)} · ${dist(p.distanceLpKm)}', mono: true),
            _Row('Target position',
                '${target.$1.toStringAsFixed(4)}°, ${target.$2.toStringAsFixed(4)}° · ${geo.locator6(target.$1, target.$2)}',
                mono: true),
          ]);
        }(),
      ],
    ]);
  }
}

class _SatellitesCard extends StatelessWidget {
  final AppState s;
  const _SatellitesCard(this.s);

  @override
  Widget build(BuildContext context) {
    final sats = [...s.satellites]..sort((a, b) {
        final c = a.system.index.compareTo(b.system.index);
        return c != 0 ? c : a.number.compareTo(b.number);
      });
    final used = sats.where((x) => x.used).length;
    final systems = {for (final x in sats) x.system}.toList()..sort((a, b) => a.index.compareTo(b.index));
    return _Section('Satellites (${sats.length} in view, $used used)', [
      if (Platform.isIOS && s.fix?.source != SourceKind.usb)
        Text('iOS does not provide satellite information.', style: TextStyle(color: Theme.of(context).hintColor))
      else if (sats.isEmpty)
        Text('No satellite data yet.', style: TextStyle(color: Theme.of(context).hintColor))
      else ...[
        Center(child: SkyPlot(sats)),
        const SizedBox(height: 8),
        SignalBars(sats),
        Wrap(spacing: 12, children: [
          for (final sys in systems)
            Row(mainAxisSize: MainAxisSize.min, children: [
              Container(width: 10, height: 10, color: systemColor(sys)),
              const SizedBox(width: 4),
              Text(sys.label, style: TextStyle(color: systemColor(sys))),
            ]),
          Text('filled = used in fix · dB-Hz', style: TextStyle(fontSize: 11, color: Theme.of(context).hintColor)),
        ]),
      ],
    ]);
  }
}

class _SourceCard extends StatelessWidget {
  final AppState s;
  const _SourceCard(this.s);

  @override
  Widget build(BuildContext context) {
    if (!AppState.usbSupported) {
      return const _Section('GPS source', [
        _Row('Source', 'Internal GPS'),
        Text('iPhone and iPad don\'t support USB serial GPS dongles, so the internal GPS is used.'),
      ]);
    }
    return _Section('GPS source', [
      SegmentedButton<SourceMode>(
        segments: const [
          ButtonSegment(value: SourceMode.auto, label: Text('Automatic')),
          ButtonSegment(value: SourceMode.internal, label: Text('Internal')),
          ButtonSegment(value: SourceMode.usb, label: Text('USB dongle')),
        ],
        selected: {s.mode},
        onSelectionChanged: (v) => s.setMode(v.first),
      ),
      const SizedBox(height: 6),
      Text(
        switch (s.mode) {
          SourceMode.auto => 'Uses the internal GPS; switches to the USB dongle when the internal GPS has no fix.',
          SourceMode.internal => 'Internal GPS only.',
          SourceMode.usb => 'USB GPS dongle only (plug it in with a USB-OTG adapter).',
        },
        style: TextStyle(fontSize: 12, color: Theme.of(context).hintColor),
      ),
      const SizedBox(height: 8),
      _Row('Internal GPS', _status(s.internalFix)),
      if (s.mode != SourceMode.internal) ...[
        _Row('USB dongle', s.usbConnected ? 'connected · ${_status(s.usbFix)}' : 'not connected',
            color: s.usbConnected ? _ok : null),
        Row(children: [
          const Text('Baud '),
          DropdownButton<int>(
            value: s.usbBaud,
            items: [4800, 9600, 19200, 38400, 57600, 115200]
                .map((b) => DropdownMenuItem(value: b, child: Text('$b')))
                .toList(),
            onChanged: (b) => b == null ? null : s.setBaud(b),
          ),
          const Spacer(),
          if (s.usbConnected)
            TextButton(onPressed: s.disconnectUsb, child: const Text('Disconnect'))
          else
            TextButton(onPressed: () => s.refreshUsb(), child: const Text('Rescan')),
        ]),
        for (final d in s.usbDevices)
          ListTile(
            dense: true,
            contentPadding: EdgeInsets.zero,
            leading: const Icon(Icons.usb),
            title: Text(UsbGps.describe(d)),
            trailing: s.usbDeviceName == d.deviceName
                ? const Icon(Icons.check, color: _ok)
                : TextButton(onPressed: () => s.connectUsb(d), child: const Text('Connect')),
          ),
        if (s.usbDevices.isEmpty)
          Text('No USB devices found.', style: TextStyle(color: Theme.of(context).hintColor)),
      ],
    ]);
  }

  static String _status(Fix? f) {
    if (f == null) return 'no fix yet';
    if (!f.fresh) return 'no current fix';
    return 'fix · ${geo.locator6(f.lat, f.lon) ?? ''}';
  }
}

class _LogCard extends StatelessWidget {
  final AppState s;
  const _LogCard(this.s);

  @override
  Widget build(BuildContext context) {
    final text = s.log.join('\n');
    return _Section(
      'Log',
      [
        Container(
          height: 220,
          width: double.infinity,
          padding: const EdgeInsets.all(8),
          decoration: BoxDecoration(color: const Color(0xFF0A0A0A), borderRadius: BorderRadius.circular(6)),
          child: SingleChildScrollView(
            reverse: true,
            child: SelectableText(text,
                style: const TextStyle(color: Colors.white, fontFamily: 'monospace', fontSize: 11.5)),
          ),
        ),
      ],
      trailing: IconButton(
        tooltip: 'Copy log',
        icon: const Icon(Icons.copy, size: 18),
        onPressed: () => Clipboard.setData(ClipboardData(text: text)),
      ),
    );
  }
}
