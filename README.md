# GPS Time Sync

**Keep your computer's clock accurate using a USB GPS receiver, with automatic NTP fallback.**
A small, cross-platform desktop app for Windows, macOS and Linux, written in Rust, plus a monitor-only [mobile app](mobile/README.md) for Android and iOS.

![GPS Time Sync screenshot](docs/screenshot.png)

Precise time matters for digital amateur-radio modes (FT8, FT4, JS8, WSPR), logging, data acquisition, and machines that are offline or on networks without reliable NTP. Plug in an inexpensive USB GPS dongle and GPS Time Sync keeps the system clock well within ±0.3 s of UTC, typically within a few ms. It disciplines the clock smoothly, the way NTP clients do, so WSJT-X sees time running forward at a steady rate. When the GPS loses lock, it switches to NTP. The app also shows your 6-character Maidenhead grid square.

---

## Contents

- [Features](#features)
- [Supported receivers](#supported-receivers)
- [Mobile app (Android / iOS)](#mobile-app-android--ios)
- [Download / Build](#download--build)
- [Permissions (required to set the clock)](#permissions-required-to-set-the-clock)
- [Using with FT8 / FT4 (WSJT-X, JTDX, MSHV)](#using-with-ft8--ft4-wsjt-x-jtdx-mshv)
- [Using the app](#using-the-app)
- [How timing works](#how-timing-works)
- [Accuracy](#accuracy)
- [u-blox receivers](#u-blox-receivers)
- [Settings reference](#settings-reference)
- [Troubleshooting](#troubleshooting)
- [Command line](#command-line)
- [Project layout](#project-layout)
- [Development](#development)
- [License](#license)

---

## Features

- **Sets the system clock from GPS** (NMEA 0183 over USB serial).
- **Smooth, WSJT-X-friendly clock discipline:**
  - Your PC clock's drift is cancelled by adjusting the clock's *rate* (frequency correction).
  - Any remaining offset is *slewed* out: the clock runs at most 0.05% fast or slow until it's gone.
  - Time never jumps and never runs backwards during normal operation.
- **Not constantly adjusting:** the offset is measured every second, but the clock is only adjusted at your chosen interval (1–30 min).
- **Large errors handled safely:** an error over 200 ms (startup, wake from sleep, another program changing the time) is stepped once, just after an FT8/FT4 cycle boundary.
- **NTP fallback:** whenever GPS can't be used (no fix yet, lock lost, or a u-blox still waiting for valid UTC), the app uses an NTP server (default `pool.ntp.org`). It polls every 64 s and corrects for drift in between.
- **FT8 / FT4 readiness indicator:** shows at a glance whether the clock is good enough for WSJT-X/JTDX.
- **Detects external clock changes:** catches another program changing the time and the PC waking from sleep with a stale clock, then puts the time right.
- **Maidenhead locator:** a large 6-character grid square (e.g. `EM12is`), plus latitude, longitude and altitude.
- **UTM coordinates:** zone, band, easting and northing (WGS-84, including the Norway and Svalbard zone exceptions).
- **Bearing:** course over ground and speed while moving.
- **Beam heading:** enter a target grid square or lat/lon to get the short-path and long-path azimuth and distance, like a ham beam-heading tool.
- **Satellite view:** a sky plot and per-satellite signal strength for GPS, SBAS/WAAS, GLONASS, QZSS, Galileo and BeiDou.
- **u-blox support:** recognizes u-blox receivers (e.g. the u-blox 7 in most USB dongles) and configures them for timing. It won't use GPS time until the receiver confirms its UTC time is valid.
- **System tray / menu bar:** hides to the Windows system tray or the macOS/Linux menu bar; click the icon to bring it back. The icon is green with GPS lock, amber on NTP, and red on error. Hover over it for the grid square and last sync.
- **Resizable window:** every section reflows and scales down to about 300 px wide. Sections collapse, and the window shrinks to fit, so there's no dead space.
- **Detailed log:** connection events, fix status, raw NMEA sentences, and every clock correction, shown in a readable white-on-black panel.
- **Auto-detect:** finds the receiver on any USB serial port and works out the baud rate.
- **Lightweight:** about 10 MB native binary. It uses almost no CPU while hidden in the tray, and needs no runtime or installer.

## Supported receivers

| Receiver | Support |
|---|---|
| **u-blox 6 / 7 / M8 / M9 / M10** (VK-162, VK-172, "G-Mouse", UBX-G7020-KT …) | Full: auto-detect, timing configuration, UTC-validity check, time-accuracy readout. Constellation selection on u-blox 7. |
| **Any NMEA 0183 receiver** on USB serial (Prolific PL2303, SiRF, BU-353, CH340/CP210x/FTDI adapters …) | Standard: RMC/GGA/GSA/GSV/ZDA, any talker ID (GP, GN, GL, GA, BD …), NMEA 2.3 and 4.x |

Baud rates 4800–115200 are auto-detected. USB CDC-ACM devices (most u-blox dongles) work at any baud setting.

## Mobile app (Android / iOS)

[`mobile/`](mobile/README.md) is a Flutter app for phones and tablets. It is **monitor only, and never changes the device clock**: iOS doesn't allow it, and Android only lets system apps do it. It shows:
- GPS time and the device clock's offset (Android), plus device clock vs NTP and an FT8/FT4 readiness check
- coordinates, Maidenhead grid square and UTM
- course and speed
- compass azimuth (true north)
- beam heading to a target, with a compass arrow that shows which way to turn
- satellites (Android)

It uses the **internal GPS first**. On Android a **USB GPS dongle** (USB-OTG) can be used as a backup or on its own. See [mobile/README.md](mobile/README.md) for build steps. The CI workflow builds the Android APK and an unsigned iOS app.

## Download / Build

### Pre-built binaries

Tagged releases include binaries for Windows, macOS and Linux on the **Releases** page. They're built by GitHub Actions (`.github/workflows/build.yml`). Builds from the latest commit are available as artifacts on the **Actions** tab.

### Build from source

1. Install Rust from <https://rustup.rs>.
2. Install the platform prerequisites:

   | OS | Prerequisites |
   |---|---|
   | Windows | Visual Studio Build Tools (MSVC) with the Windows SDK; rustup offers to install them. The SDK's resource compiler embeds the app icon in the .exe. |
   | macOS | Xcode Command Line Tools: `xcode-select --install` |
   | Debian / Ubuntu | `sudo apt install build-essential pkg-config libudev-dev libxkbcommon-dev libgl1-mesa-dev` |
   | Fedora | `sudo dnf install gcc pkgconf-pkg-config systemd-devel libxkbcommon-devel mesa-libGL-devel` |

3. Build:

   ```bash
   git clone https://github.com/<your-username>/gps-time-sync.git
   cd gps-time-sync
   cargo build --release
   ```

The binary is `target/release/gps-time-sync` (`gps-time-sync.exe` on Windows).

### App icon

The app icon is the tray icon's design, rendered at full resolution. On Windows it's embedded in the .exe by `build.rs`, so it shows in Explorer, the taskbar, Alt-Tab and pinned shortcuts. On macOS it appears in the Dock, and on Linux in the window switcher and taskbar.

**Linux: add a launcher with the icon** to your desktop's application menu:

```bash
install -Dm755 target/release/gps-time-sync ~/.local/bin/gps-time-sync
install -Dm644 assets/icon-256.png ~/.local/share/icons/hicolor/256x256/apps/gps-time-sync.png
install -Dm644 assets/gps-time-sync.desktop ~/.local/share/applications/gps-time-sync.desktop
sudo setcap cap_sys_time+ep ~/.local/bin/gps-time-sync
```

`assets/icon.icns` is included for building a macOS `.app` bundle. To change the icon, edit and run `tools/make_icons.py`; it regenerates every format.

## Permissions (required to set the clock)

Changing the system clock is a privileged operation on every OS.

### Windows
The executable includes a manifest requesting **Administrator** rights, so Windows shows a UAC prompt at launch.

- **Start at login:** create a Task Scheduler task with *Run with highest privileges* and the trigger *At log on*. The Startup folder can't elevate.
- **Optional:** turn off *Settings → Time & language → Date & time → Set time automatically* so the Windows Time service doesn't override the GPS time.

### Linux
Grant only the clock capability instead of running as root:

```bash
sudo setcap cap_sys_time+ep ./gps-time-sync   # re-run after every rebuild
sudo usermod -aG dialout $USER                # serial port access; log out/in afterwards
sudo timedatectl set-ntp false                # stop systemd-timesyncd/chrony from competing
```

### macOS
macOS only lets root set the clock. Either run it with `sudo ./gps-time-sync`, or (recommended) run it as your normal user and allow just the clock-setting helper:

```bash
sudo visudo -f /etc/sudoers.d/gps-time-sync
# add this line (adjust the user name and path):
youruser ALL=(root) NOPASSWD: /usr/local/bin/gps-time-sync --adjust-by *, /usr/local/bin/gps-time-sync --slew-by *
```

When the app can't adjust the clock directly, it runs `sudo -n gps-time-sync --slew-by <ns>` (or `--adjust-by <ns>` for a step). This fallback also works on Linux, where `setcap` is simpler.
Turn off *System Settings → General → Date & Time → Set time automatically*.

## Using with FT8 / FT4 (WSJT-X, JTDX, MSHV)

FT8 and FT4 transmit in fixed time slots (15 s and 7.5 s) starting at :00, :15, :30 and :45. How clock error affects decoding:

| Clock error | Effect |
|---|---|
| 0 to ±0.5 s | Virtually everything decodes |
| ±1 to ±2 s | Decoding becomes unreliable (FT4 needs to be within about ±1 s) |
| over ±2 s | WSJT-X fails to decode, and others can't decode you |

The WSJT-X User Guide also requires the clock to be **monotonically increasing** and **smoothly continuous**: no sudden jumps, especially backwards, while decoding. GPS Time Sync is built around that:

- **Accuracy:** the clock is kept well within **±0.3 s**, typically a few ms.
- **Smooth:** drift is cancelled by a frequency correction, and offsets are slewed. The clock runs at most 0.05% (0.5 ms per second) fast or slow, so time always advances steadily.
- **Not constantly adjusted:** the clock is only changed at your interval (1–30 min, default 5). A typical correction is a few-ms slew lasting a few seconds.
- **Steps only as a last resort:** an error over 200 ms is stepped once, **1.5–2.5 s after a :00/:15/:30/:45 boundary**. That's when the previous FT8/FT4 decode has finished and before the next one starts. Only an error of 1 s or more, where decoding is already impossible, is stepped immediately.

**Recommended setup**

1. **Start it with Windows.** In Task Scheduler, create a task with the trigger *At log on* and *Run with highest privileges*. Set the program to `gps-time-sync.exe` with the argument `--hidden`, so it starts in the tray before you open WSJT-X/JTDX.
2. **Turn off Windows' own time sync:** *Settings → Time & language → Date & time → Set time automatically → Off*. Otherwise the two compete. The app detects and undoes such changes, but there's no reason to have both.
3. **Leave the defaults:** *Keep the system clock corrected automatically* on, *Correct every 5 min*, NTP fallback on.
4. **Check the FT8 / FT4 line** at the top of the status panel. It shows **READY** once the clock is synced from GPS or NTP. With a u-blox receiver after a cold start, GPS time is used only once *UTC status* is valid, because the receiver may be off by whole seconds until then. NTP covers that time.

**Good to know**

- **Corrections are invisible to WSJT-X.** Once the drift is learned, each correction is a slew of a few ms spread over several seconds. A large error at startup is either slewed (up to 200 ms) or stepped once between decodes.
- **The DT column** in WSJT-X/JTDX shows *other* stations' timing relative to you, including their clock errors. With your clock on GPS, most stations should show DT within ±0.5 s. A consistent offset on all of them usually means *your* clock is off, so check this app's status.
- **Portable / field operation without internet:** GPS alone is enough. Give the receiver a clear sky view and wait for the fix (and *UTC status: valid* on u-blox) before operating.
- **Laptop sleep/hibernate:** on wake, the app detects the clock jump, discards stale timing data and re-syncs within seconds.

## Using the app

1. **Plug in the GPS dongle** and place it where it can see the sky, such as a window or outdoors (see [Troubleshooting](#troubleshooting)).
2. **Start the app** (as Administrator on Windows). With *GPS port* left on **Auto-detect**, it finds the receiver. The log shows `GPS: CONNECTED to COM11 @ 9600 baud – receiving NMEA`.
3. **Wait for a fix:**
   - The *Fix* line turns green and the grid square appears.
   - A cold start can take 30 s to a few minutes.
   - On u-blox receivers, *UTC status* must also show **valid** before GPS time is used.
4. **That's it.** For the first few minutes the app corrects every 1, 2 and 4 minutes while it learns your PC clock's drift, then at your interval.
5. **Optional: calibrate latency.** Once you have a fix, click **Compare with NTP** a few times. If it suggests a consistent value, click **Set latency to … ms**. See [Accuracy](#accuracy).

### Window and tray

| Action | Result |
|---|---|
| Close button (×) or **Hide to tray / menu bar** | Hides the window; the app keeps running in the tray / menu bar |
| Left-click the tray icon | Show / hide the window |
| Right-click the tray icon | Menu: *Show / Hide window*, *Correct clock now*, *Quit* |
| **Quit** (window or tray menu) | Exits the app |

The window can be resized freely. Every section reflows, and the satellite view switches to a stacked layout when narrow. The **Satellites**, **Clock sync**, **Settings** and **Log** sections collapse:
- **Log open:** the log box fills whatever height is left.
- **Log collapsed:** the window shrinks or grows to fit its contents when you open or close a section. Resizing the window yourself never changes it back.

The Hide/Quit buttons stay pinned to the bottom edge.

### Status panel

| Field | Meaning |
|---|---|
| FT8 / FT4 | **READY** within ±0.3 s (showing how close), **DEGRADED** up to 1 s, **NOT READY** beyond |
| Receiver | Port, baud rate, and whether NMEA data is arriving |
| Receiver type | u-blox model (configured for timing) or generic NMEA, with the USB device ID |
| Fix | 2D/3D fix, SBAS/DGPS, satellites used / in view |
| UTC status | u-blox only: whether the time is valid UTC, and the receiver's time-accuracy estimate |
| Clock offset | GPS time minus system time right now, with measurement jitter |
| Drift correction | Frequency correction applied to the clock rate (ppm), and how many times it has been refined |
| Clock correction | *steady*, *slewing* (with the amount left), or *step scheduled*; slew and step counts |
| Course / speed | Course over ground and speed while moving; *stationary* below 1 km/h |
| Time source | GPS, NTP fallback, or none, with the reason GPS isn't usable (e.g. *no GPS fix*) |

Below the coordinates is the **UTM** position. The **Beam heading** section takes a target, either a grid square (`EM12`, `JN58td`, 2–8 characters) or `lat, lon` (e.g. `48.86, 2.35` or `33.9S 18.4E`). It shows the short-path and long-path azimuth and distance from your GPS position. The target is remembered between runs.

## How timing works

1. **Measuring.** A GPS receiver outputs one burst of NMEA sentences per second, starting shortly after the second boundary those sentences describe.
   - The app timestamps the first bytes of each burst with both the system clock and a monotonic clock, and pairs that with the burst's RMC time.
   - Stale buffered data, the first partial burst after connecting, and outliers more than 100 ms off are discarded.
2. **Estimating.** The clock's current rate is fitted over the last 20 s of samples, and the median of the last 8 s, projected to the present moment, gives the **current offset**.
3. **Correcting** (at the interval: 1, 2, 4 … minutes while learning, then your setting):
   - **Frequency:** the drift seen since the last correction refines the clock-rate correction. This is a frequency-locked loop, like an NTP client's. It only uses measurements taken while the clock rate has been steady, so a slew in progress can't skew it.
     - Linux: `adjtimex`
     - Windows: `SetSystemTimeAdjustmentPrecise`, the mechanism Windows Time uses
     - macOS has no public frequency control, so drift there is slewed out at each correction.
   - **Phase:** the remaining offset is slewed out at up to 500 ppm. Linux/macOS use `adjtime`; Windows uses a temporary extra clock rate. Offsets under 1 ms are left alone.
4. **Large errors.** An offset over 200 ms for 3 seconds in a row is stepped once, 1.5–2.5 s after the next :00/:15/:30/:45 boundary. An offset of 1 s or more is stepped immediately.
5. **Clock-jump detection.** Every 200 ms the app compares the system clock with a monotonic clock. Something else changing the time (Windows Time, another sync tool, a user) or the PC resuming from sleep shows up as a jump. It's logged, and then the normal rules above put the time right. Jumps of 1 s or more also discard the timing history.
6. **NTP fallback.** With no usable GPS, NTP is polled every 64 s, the minimum the public NTP pool asks for:
   - Each query sends three requests and keeps the one with the lowest round-trip delay.
   - Between polls, the offset is predicted from the corrections applied since.
   - The frequency is refined more cautiously than with GPS, because NTP over the internet is noisier.
7. **On exit,** Windows gets control of the clock rate back. Linux keeps the learned frequency, as NTP daemons do.

Closed-loop tests used a simulated receiver drifting 40 ppm from the PC clock, with real kernel slewing and frequency correction:

| Start | What the app did | Result |
|---|---|---|
| 150 ms off | Slewed out, no steps | Within about ±6 ms after 5 min |
| 600 ms off | One step, 2.3 s into the cycle | Within ±2 ms after |
| +250 ms change by another program | One step back, 2.4 s into the cycle | Within ±2 ms after |
| NTP only, 80 ms off | Slewed out, no steps | Within ±7 ms |

In normal operation the clock never moved more than 0.55 ms in any second compared with the hardware clock.

## Accuracy

The app keeps the clock aligned with the time it **measures**. How close that is to true UTC depends on the source:

- **GPS (NMEA only).** USB dongles don't expose the receiver's precise once-per-second pulse (PPS), so timing comes from when the NMEA data arrives. Every receiver sends it a fixed time after the true second, usually 20–150 ms.
  - The **Receiver latency** setting corrects for this; calibrate it with **Compare with NTP**.
  - Once calibrated, expect a few ms from UTC. The *Clock offset* row shows the measurement jitter.
- **NTP over the internet:** typically a few ms. A LAN NTP server is better.
- **Sub-millisecond UTC** needs a receiver with a PPS output and OS-level PPS support. That's outside this app's scope.

Either way, it's far inside the ±0.3 s that FT8/FT4 decode best with.

GPS time is UTC, and computer clocks run on UTC internally, so your time-zone setting has no effect.

## u-blox receivers

Most USB GPS dongles use a u-blox chip; the u-blox 7 enumerates as USB `1546:01A7`. Auto-detect checks u-blox devices first. On connect, the app sends a UBX version poll (MON-VER). If a u-blox answers, it applies this RAM-only configuration. Unplugging restores the receiver's defaults, and the app re-applies the settings on every connect.

| Setting | Why |
|---|---|
| Enable **UBX NAV-TIMEUTC** | Reports whether the time is **valid UTC**, i.e. whether the receiver knows the current GPS–UTC leap-second count. After a cold start a receiver can report a "valid" fix while its time is off by whole seconds until the almanac arrives, which can take up to 12.5 minutes. **GPS time isn't used until UTC is valid** (NTP covers the gap). Also provides the receiver's time-accuracy estimate. |
| Enable ZDA, disable GLL and VTG | ZDA carries a 4-digit year. Removing unneeded sentences shortens the once-per-second burst. |
| Dynamic model: **stationary** | Better for a fixed antenna. Untick *Stationary antenna* for portable/mobile use. |
| Constellation (u-blox 7, optional) | *GPS + QZSS + SBAS* (best in North America; SBAS = WAAS) or *GLONASS*. u-blox 7 can't track both at once; M8 and newer can. Default: *Leave unchanged*. |

Each configuration message and the receiver's ACK/NAK reply is shown in the log. Receivers that don't answer the UBX poll within about 4 s are used as plain NMEA receivers.

## Settings reference

Settings are saved automatically to:

| OS | Path |
|---|---|
| Windows | `%APPDATA%\GpsTimeSync\GpsTimeSync\config\settings.json` |
| macOS | `~/Library/Application Support/com.GpsTimeSync.GpsTimeSync/settings.json` |
| Linux | `~/.config/gpstimesync/settings.json` |

| Setting | Default | Description |
|---|---|---|
| GPS port | Auto-detect | Serial port, or auto-detect (u-blox USB devices first, then other USB serial ports) |
| Baud rate | 9600 | Starting baud rate; other rates are tried automatically if no valid NMEA is found |
| Receiver latency | 0 ms | Fixed delay from the GPS second to the first NMEA byte; calibrate with *Compare with NTP* |
| NTP fallback / server | on / `pool.ntp.org` | Server used when GPS is unusable (`host`, `host:port`, or IP) |
| Log GPS data every | 10 s | Interval for the GPS summary and raw RMC/GGA lines in the log |
| u-blox: detect and configure | on | See [u-blox receivers](#u-blox-receivers) |
| u-blox: stationary antenna | on | Dynamic model stationary vs portable |
| Constellation | Leave unchanged | u-blox 7: GPS+QZSS+SBAS or GLONASS |
| Start hidden | off | Start in the tray / menu bar |
| Keep the system clock corrected automatically | on | Master switch for all clock corrections |
| Correct every | 5 min | How often the clock is adjusted (1–30 min). The offset is still measured every second. |

The policy limits are constants in `src/state.rs` (`STEP_THRESHOLD_NS` = 200 ms, `STEP_NOW_NS` = 1 s, `DEADBAND_NS` = 1 ms) and `src/engine.rs` (`SAFE_STEP_WINDOW`).

## Troubleshooting

| Symptom | Fix |
|---|---|
| **Windows: `Access is denied`** on the COM port | Another program has the port open (COM ports are exclusive). Close other GPS software, any second copy of this app (check the tray), and tools like u-center. Windows may also have installed a **GNSS / location sensor driver** that holds u-blox dongles: in Device Manager → *Sensors*, disable it, then replug the dongle. Sysinternals *Process Explorer → Find Handle* (search `USBSER`) shows which process holds the port. |
| Auto-detect finds nothing | Check the log: it lists the ports it checked and any it couldn't open. Select the port manually. |
| `receiving data but no valid NMEA` | Wrong baud rate or not a GPS. The app tries the other rates automatically; the log shows a sample of the bytes received. |
| Connected but **no fix** | The antenna needs open sky: a window or outdoors. Check the **Satellites** panel: no bars means nothing is received, and bars below about 25–30 dB-Hz mean the signal is too weak. Keep the dongle away from the PC and **USB 3 ports** (they emit RF noise near the GPS band); use a USB 2 extension cable. A first fix after a long time unplugged can take up to 15 minutes. |
| `UTC NOT yet valid` (u-blox) | Normal after a cold start: the receiver is waiting for leap-second data (up to 12.5 minutes). NTP is used meanwhile. |
| `permission denied setting clock` | See [Permissions](#permissions-required-to-set-the-clock). |
| Log shows `System clock was changed by another program` | Something else is setting the time. The app puts it right (slew, or one step between FT8 cycles if over 200 ms), but turn off the OS's automatic time sync (Windows Time, systemd-timesyncd/chrony, macOS "Set time automatically") so the two don't compete. |
| Log shows `Windows Time is also adjusting the clock` | Windows Time is changing the clock rate the app manages. Turn off *Settings → Time & language → Date & time → Set time automatically*. |
| WSJT-X/JTDX: DT is offset the same way for every station | Your own clock is off. Check that the **FT8 / FT4** line shows READY and that *Update the system clock automatically* is on. |
| Linux: no tray icon on GNOME | Install the *AppIndicator and KStatusNotifierItem Support* extension (Ubuntu ships it). KDE, XFCE, Cinnamon and MATE work out of the box. |
| Linux Wayland: window won't hide | Wayland doesn't let apps hide/show their own windows. The app uses XWayland automatically when available; make sure XWayland is installed. |
| Linux: can't open `/dev/ttyACM0` | Add yourself to the `dialout` group (see [Permissions](#linux)) and log out and back in. |

## Command line

```text
gps-time-sync                           start normally
gps-time-sync --hidden                  start hidden in the tray / menu bar
gps-time-sync --adjust-by <nanoseconds> privileged helpers used through sudo on macOS/Linux:
gps-time-sync --slew-by <nanoseconds>     step / slew the clock by an offset,
gps-time-sync --set-freq <ppm>            set the frequency correction (Linux)
```

## Project layout

```text
src/
├── main.rs        startup, window options, privileged helper mode
├── app.rs         egui UI (status, satellites, clock sync, settings, log), responsive layout,
│                  window fit-to-content, FT8 readiness, hide/show, tray commands
├── tray.rs        system tray / menu-bar icon, menu and colours
├── app_icon.rs    application icon (window / taskbar / Dock); Windows taskbar icon from the .exe
├── gps.rs         serial auto-detect, NMEA + UBX reader thread, timing samples, u-blox setup, logging
├── nmea.rs        NMEA 0183 parser: RMC, GGA, GSA, GSV, ZDA, checksums
├── ubx.rs         u-blox UBX protocol: frames, MON-VER / NAV-TIMEUTC / ACK, config messages, stream splitter
├── engine.rs      clock discipline: frequency-locked loop, slews, FT8-cycle-timed steps, GPS → NTP fallback,
│                  clock-jump detection (external changes, resume from sleep)
├── ntp.rs         SNTPv4 client
├── clock.rs       clock control per OS: frequency (adjtimex / SetSystemTimeAdjustmentPrecise),
│                  slew (adjtime / Windows rate), step (clock_settime / SetSystemTime / settimeofday)
├── state.rs       shared state, GPS offset estimator, policy constants
├── maidenhead.rs  6-character Maidenhead locator
├── geo.rs         UTM, great-circle beam heading and distance, grid → lat/lon, target parsing
└── config.rs      settings persistence (JSON)
assets/            app icon: icon.ico (Windows), icon.icns (macOS), PNGs, Linux .desktop file
tools/make_icons.py  regenerates the icon files
mobile/            Flutter app for Android / iOS (monitor only), see mobile/README.md
build.rs           embeds the Windows "requireAdministrator" manifest, app icon and version info
```

Built with [egui/eframe](https://github.com/emilk/egui) (OpenGL renderer), [tray-icon](https://github.com/tauri-apps/tray-icon) and [serialport](https://github.com/serialport/serialport-rs). It runs three threads: UI, GPS reader and sync engine.

## Development

```bash
cargo test            # NMEA, UBX framing/splitter, Maidenhead, UTM/beam heading, NTP client (fake server)
cargo clippy --all-targets
cargo fmt
cargo run             # debug build (Linux: needs CAP_SYS_TIME or sudo to actually set the clock)
```

On every push, the CI workflow builds and tests the desktop app on Windows, macOS and Linux, and builds the mobile app (Android APK, unsigned iOS). Pushing a tag such as `v0.1.0` also creates a GitHub Release with the desktop binaries, the Android APK and the unsigned iOS build attached.

## License

MIT. See [LICENSE](LICENSE).
