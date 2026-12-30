// Small SNTPv4 client (ported from the desktop app's src/ntp.rs). Used only to *measure*
// the device clock; the mobile app never changes it.

import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

class NtpResult {
  /// Server time minus device time (ms): positive = device clock is behind.
  final double offsetMs;
  final double delayMs;
  final int stratum;
  const NtpResult(this.offsetMs, this.delayMs, this.stratum);
}

const int _ntpUnixDelta = 2208988800;

/// Query [server] a few times and keep the lowest-delay answer.
Future<NtpResult> queryNtp(String server, {int attempts = 4}) async {
  var host = server.trim();
  var port = 123;
  final colon = host.lastIndexOf(':');
  if (colon > 0 && !host.contains(']') && host.indexOf(':') == colon) {
    port = int.tryParse(host.substring(colon + 1)) ?? 123;
    host = host.substring(0, colon);
  }
  final addrs = await InternetAddress.lookup(host);
  if (addrs.isEmpty) throw Exception('cannot resolve $server');
  final addr = addrs.first;
  NtpResult? best;
  Object? lastError;
  for (var i = 0; i < attempts; i++) {
    try {
      final r = await _exchange(addr, port);
      if (best == null || r.delayMs < best.delayMs) best = r;
    } catch (e) {
      lastError = e;
    }
    await Future<void>.delayed(const Duration(milliseconds: 150));
  }
  if (best == null) throw Exception('NTP $server: ${lastError ?? 'no response'}');
  return best;
}

Future<NtpResult> _exchange(InternetAddress addr, int port) async {
  final sock = await RawDatagramSocket.bind(
      addr.type == InternetAddressType.IPv6 ? InternetAddress.anyIPv6 : InternetAddress.anyIPv4, 0);
  try {
    final req = Uint8List(48);
    req[0] = 0x23; // LI 0, VN 4, mode 3 (client)
    final t1Us = DateTime.now().microsecondsSinceEpoch;
    final sw = Stopwatch()..start(); // monotonic, immune to clock changes mid-exchange
    final t1Wire = _toNtp(t1Us);
    ByteData.view(req.buffer).setInt64(40, t1Wire); // bit pattern of the 64-bit NTP timestamp
    final done = Completer<Uint8List>();
    final sub = sock.listen((ev) {
      if (ev == RawSocketEvent.read) {
        final d = sock.receive();
        if (d != null && !done.isCompleted) done.complete(d.data);
      }
    });
    sock.send(req, addr, port);
    final resp = await done.future.timeout(const Duration(seconds: 2));
    await sub.cancel();
    final t4Us = t1Us + sw.elapsedMicroseconds;
    if (resp.length < 48) throw Exception('short packet');
    final bd = ByteData.view(resp.buffer, resp.offsetInBytes, resp.length);
    final li = resp[0] >> 6, mode = resp[0] & 7, stratum = resp[1];
    if (mode != 4 && mode != 5) throw Exception('unexpected mode $mode');
    if (li == 3 || stratum == 0 || stratum > 15) throw Exception('server unsynchronised');
    if (bd.getInt64(24) != t1Wire) throw Exception('originate mismatch');
    final t2Us = _fromNtp(bd.getInt64(32));
    final t3Us = _fromNtp(bd.getInt64(40));
    final offset = ((t2Us - t1Us) + (t3Us - t4Us)) / 2;
    final delay = (t4Us - t1Us) - (t3Us - t2Us);
    return NtpResult(offset / 1000, (delay < 0 ? 0 : delay) / 1000, stratum);
  } finally {
    sock.close();
  }
}

int _toNtp(int unixUs) {
  final secs = unixUs ~/ 1000000 + _ntpUnixDelta;
  final fracUs = unixUs % 1000000;
  final frac = (fracUs * 4294967296) ~/ 1000000;
  return ((secs & 0xFFFFFFFF) << 32) | frac;
}

int _fromNtp(int ts) {
  var secs = (ts >> 32) & 0xFFFFFFFF;
  if (secs < 0x80000000) secs += 1 << 32; // NTP era 1 (after 2036)
  final frac = ts & 0xFFFFFFFF;
  return (secs - _ntpUnixDelta) * 1000000 + (frac * 1000000) ~/ 4294967296;
}
