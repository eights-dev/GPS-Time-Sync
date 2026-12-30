// Replaces the default `flutter create` widget test (which expects a counter app).

import 'package:flutter_test/flutter_test.dart';
import 'package:gps_time_sync/src/app_state.dart';

void main() {
  test('offset formatting', () {
    expect(fmtOffset(12.34), '+12.3 ms');
    expect(fmtOffset(-0.5), '-0.5 ms');
    expect(fmtOffset(12500), '+12.500 s');
  });
}
