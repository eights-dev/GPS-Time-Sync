# GPS Time Sync – mobile (Android / iOS)

A phone and tablet companion to the desktop app. It is **monitor only: it never changes the device clock.** iOS doesn't allow apps to set the clock at all, and Android only lets system apps do it.

## What it shows

| | Android | iOS |
|---|---|---|
| Maidenhead grid square, coordinates, altitude, accuracy | ✓ | ✓ |
| UTM (zone, band, easting, northing) | ✓ | ✓ |
| Bearing: course over ground and speed | ✓ | ✓ |
| Compass azimuth (true north) | ✓ (rotation-vector sensor + magnetic declination) | ✓ (iOS true heading) |
| Beam heading to a target grid or lat/lon: short and long path, distance, and "turn X° left/right" on the compass | ✓ | ✓ |
| GPS time and the device clock's offset from it | ✓ | – (iOS doesn't expose GPS time) |
| Device clock vs NTP, FT8/FT4 readiness (±0.3 s target) | ✓ | ✓ |
| Satellites: sky plot and signal strength per system | ✓ | – (not available on iOS) |
| USB GPS dongle (u-blox, PL2303, CH34x, CP210x, FTDI) | ✓ via USB-OTG | – (iOS doesn't support USB-serial GPS) |
| Log with raw NMEA | ✓ | ✓ (USB not available) |

**GPS source (Android):**
- **Automatic** (default): uses the internal GPS, and switches to a plugged-in USB dongle when the internal GPS has no fix.
- **Internal only** or **USB dongle only**.

When a known GPS dongle is plugged in, Android offers to open the app and grant it USB access.

**Phone clocks and FT8:** if the *FT8 / FT4* line isn't READY, turn on automatic date & time:
- Android: *Settings › System › Date & time*
- iOS: *Settings › General › Date & Time*

## Build

You need the Flutter SDK (stable) with the Android SDK, and on a Mac, Xcode for iOS. Run once from this folder:

```bash
cd mobile
flutter create --org com.gpstimesync --project-name gps_time_sync --platforms=android,ios .
flutter pub get
dart run flutter_launcher_icons
```

`flutter create` adds the standard Gradle and Xcode project files around the files already here. It doesn't overwrite existing files, so the native code in `MainActivity.kt` and `AppDelegate.swift`, the Android manifest and `Info.plist` are kept. Commit the generated files afterwards.

**Android:**

```bash
flutter run                    # on a connected phone (USB debugging on)
flutter build apk --release    # → build/app/outputs/flutter-apk/app-release.apk
```

**iOS (on a Mac):**
1. Open `ios/Runner.xcworkspace` in Xcode.
2. Select your team under *Signing & Capabilities*.
3. Run on your device, or `flutter build ios`.

The GitHub Actions workflow builds an Android APK and an unsigned iOS app on every push, and attaches them to tagged releases. An unsigned iOS build can't be installed directly; build it from Xcode with your Apple ID.

## Code

```text
lib/main.dart             UI (one scrolling page; two columns on tablets)
lib/src/app_state.dart    sources (internal first / USB backup), NTP check, settings, log
lib/src/internal_gps.dart platform channels to the phone's GNSS and compass
lib/src/usb_gps.dart      Android USB dongle: NMEA, satellites, burst timing for the clock offset
lib/src/nmea.dart         NMEA 0183 parser (port of the desktop src/nmea.rs)
lib/src/geo.dart          Maidenhead, UTM, great-circle maths (port of src/geo.rs)
lib/src/ntp.dart          SNTP client (measure only)
lib/src/widgets.dart      compass rose, sky plot, signal bars
android/app/src/main/kotlin/.../MainActivity.kt   GNSS location / status / NMEA, compass
ios/Runner/AppDelegate.swift                       CoreLocation location + heading
test/                     unit tests (same reference values as the Rust tests)
```

On Android, the device clock offset comes from the GPS provider's GNSS-derived UTC, projected to "now" with the monotonic clock. With a USB dongle it comes from when each once-per-second NMEA burst arrives, as in the desktop app, without the latency calibration (good to roughly ±0.1 s, far inside FT8's needs).
