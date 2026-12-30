// Custom-drawn widgets: compass rose with target arrow, satellite sky plot, signal bars.

import 'dart:math' as math;

import 'package:flutter/material.dart';

import 'model.dart';

Color systemColor(GnssSystem s) => switch (s) {
      GnssSystem.gps => const Color(0xFF4285F4),
      GnssSystem.sbas => const Color(0xFFAA6EDC),
      GnssSystem.glonass => const Color(0xFFDC5046),
      GnssSystem.qzss => const Color(0xFF00AAA0),
      GnssSystem.galileo => const Color(0xFFE6AA28),
      GnssSystem.beidou => const Color(0xFFF07828),
      GnssSystem.navic => const Color(0xFF8BC34A),
      GnssSystem.other => Colors.grey,
    };

/// A compass rose rotated so the top of the widget is the way the device points
/// ([heading], degrees true). [target] (degrees true) is drawn as an orange arrow.
class CompassRose extends StatelessWidget {
  final double? heading, target;
  const CompassRose({super.key, this.heading, this.target});

  @override
  Widget build(BuildContext context) => CustomPaint(
        size: const Size.square(150),
        painter: _RosePainter(heading, target, Theme.of(context).colorScheme),
      );
}

class _RosePainter extends CustomPainter {
  final double? heading, target;
  final ColorScheme cs;
  _RosePainter(this.heading, this.target, this.cs);

  @override
  void paint(Canvas canvas, Size size) {
    final c = size.center(Offset.zero);
    final r = size.width / 2 - 14;
    final ring = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.5
      ..color = cs.outline;
    canvas.drawCircle(c, r, ring);
    final rot = -(heading ?? 0) * math.pi / 180;
    void text(String s, double deg, Color col, {double size = 12, FontWeight w = FontWeight.normal}) {
      final a = deg * math.pi / 180 + rot;
      final p = c + Offset(math.sin(a), -math.cos(a)) * (r + 1);
      final tp = TextPainter(
        text: TextSpan(text: s, style: TextStyle(color: col, fontSize: size, fontWeight: w)),
        textDirection: TextDirection.ltr,
      )..layout();
      canvas.drawCircle(p, 8, Paint()..color = cs.surface);
      tp.paint(canvas, p - Offset(tp.width / 2, tp.height / 2));
    }

    for (var d = 0; d < 360; d += 30) {
      final a = d * math.pi / 180 + rot;
      final dir = Offset(math.sin(a), -math.cos(a));
      canvas.drawLine(c + dir * (r - 8), c + dir * r, ring);
    }
    text('N', 0, Colors.redAccent, w: FontWeight.bold);
    text('E', 90, cs.onSurface);
    text('S', 180, cs.onSurface);
    text('W', 270, cs.onSurface);

    if (target != null) {
      final a = target! * math.pi / 180 + rot;
      final dir = Offset(math.sin(a), -math.cos(a));
      final p = Paint()
        ..color = Colors.orange
        ..strokeWidth = 4
        ..strokeCap = StrokeCap.round;
      canvas.drawLine(c, c + dir * (r - 12), p);
      canvas.drawCircle(c + dir * (r - 12), 5, Paint()..color = Colors.orange);
    }
    // Device direction marker (top).
    final m = Path()
      ..moveTo(c.dx, c.dy - r + 14)
      ..lineTo(c.dx - 7, c.dy - r + 28)
      ..lineTo(c.dx + 7, c.dy - r + 28)
      ..close();
    canvas.drawPath(m, Paint()..color = heading == null ? cs.outline : cs.primary);
    canvas.drawCircle(c, 3, Paint()..color = cs.onSurface);
  }

  @override
  bool shouldRepaint(_RosePainter o) => o.heading != heading || o.target != target;
}

class SkyPlot extends StatelessWidget {
  final List<Satellite> sats;
  const SkyPlot(this.sats, {super.key});
  @override
  Widget build(BuildContext context) =>
      CustomPaint(size: const Size.square(170), painter: _SkyPainter(sats, Theme.of(context).colorScheme));
}

class _SkyPainter extends CustomPainter {
  final List<Satellite> sats;
  final ColorScheme cs;
  _SkyPainter(this.sats, this.cs);

  @override
  void paint(Canvas canvas, Size size) {
    final c = size.center(Offset.zero);
    final r = size.width / 2 - 14;
    final line = Paint()
      ..style = PaintingStyle.stroke
      ..color = cs.outlineVariant;
    for (final f in [1.0, 2 / 3, 1 / 3]) {
      canvas.drawCircle(c, r * f, line);
    }
    canvas.drawLine(c - Offset(r, 0), c + Offset(r, 0), line);
    canvas.drawLine(c - Offset(0, r), c + Offset(0, r), line);
    void label(String s, Offset p, Color col) {
      final tp = TextPainter(
        text: TextSpan(text: s, style: TextStyle(color: col, fontSize: 10)),
        textDirection: TextDirection.ltr,
      )..layout();
      tp.paint(canvas, p - Offset(tp.width / 2, tp.height / 2));
    }

    label('N', c + Offset(0, -r - 8), cs.onSurface);
    label('E', c + Offset(r + 8, 0), cs.onSurface);
    label('S', c + Offset(0, r + 8), cs.onSurface);
    label('W', c + Offset(-r - 8, 0), cs.onSurface);
    for (final s in sats) {
      if (s.elevation == null || s.azimuth == null) continue;
      final rr = r * (90 - s.elevation!.clamp(0, 90)) / 90;
      final a = s.azimuth! * math.pi / 180;
      final p = c + Offset(rr * math.sin(a), -rr * math.cos(a));
      final col = systemColor(s.system);
      if (s.used) {
        canvas.drawCircle(p, 5, Paint()..color = col);
      } else {
        canvas.drawCircle(
            p,
            5,
            Paint()
              ..style = PaintingStyle.stroke
              ..strokeWidth = 1.5
              ..color = col);
      }
      label(s.label, p + const Offset(0, -10), cs.onSurface);
    }
  }

  @override
  bool shouldRepaint(_SkyPainter o) => true;
}

class SignalBars extends StatelessWidget {
  final List<Satellite> sats;
  const SignalBars(this.sats, {super.key});
  @override
  Widget build(BuildContext context) => LayoutBuilder(
        builder: (ctx, box) => CustomPaint(
          size: Size(box.maxWidth, 140),
          painter: _BarsPainter(sats, Theme.of(context).colorScheme),
        ),
      );
}

class _BarsPainter extends CustomPainter {
  final List<Satellite> sats;
  final ColorScheme cs;
  _BarsPainter(this.sats, this.cs);

  @override
  void paint(Canvas canvas, Size size) {
    if (sats.isEmpty) return;
    final bw = math.min(size.width / sats.length, 30.0);
    final showLabels = bw >= 16;
    final base = size.height - (showLabels ? 16 : 4);
    const top = 14.0;
    void label(String s, Offset p) {
      final tp = TextPainter(
        text: TextSpan(text: s, style: TextStyle(color: cs.onSurface, fontSize: math.min(10, bw * 0.45))),
        textDirection: TextDirection.ltr,
      )..layout();
      tp.paint(canvas, p - Offset(tp.width / 2, tp.height / 2));
    }

    for (var i = 0; i < sats.length; i++) {
      final s = sats[i];
      final snr = (s.cn0 ?? 0).clamp(0, 55).toDouble();
      final x0 = i * bw + 2;
      final rect = Rect.fromLTRB(x0, base - (base - top) * snr / 55, x0 + bw - 4, base);
      final col = systemColor(s.system);
      canvas.drawRRect(RRect.fromRectAndRadius(rect, const Radius.circular(2)),
          Paint()..color = s.used ? col : col.withValues(alpha: 0.35));
      if (bw >= 12 && s.cn0 != null) label(snr.toStringAsFixed(0), Offset(rect.center.dx, rect.top - 7));
      if (showLabels) label(s.label, Offset(rect.center.dx, base + 8));
    }
  }

  @override
  bool shouldRepaint(_BarsPainter o) => true;
}
