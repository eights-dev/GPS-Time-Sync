import CoreLocation
import Flutter
import UIKit

@main
@objc class AppDelegate: FlutterAppDelegate {
  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    GeneratedPluginRegistrant.register(with: self)
    if let registrar = self.registrar(forPlugin: "GtsLocation") {
      GtsLocation.shared.attach(messenger: registrar.messenger())
    }
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }
}

/// Native side of the internal GPS for the Flutter app (see lib/src/internal_gps.dart).
/// iOS gives position, speed, course and true heading. It does not expose GPS time or
/// satellite information. Read-only: nothing here changes the device clock.
final class GtsLocation: NSObject, CLLocationManagerDelegate, FlutterStreamHandler {
  static let shared = GtsLocation()

  private let manager = CLLocationManager()
  private var gnssSink: FlutterEventSink?
  private var compassSink: FlutterEventSink?
  private var pendingPermission: FlutterResult?
  private var compassHandler: CompassStream?

  func attach(messenger: FlutterBinaryMessenger) {
    manager.delegate = self
    manager.desiredAccuracy = kCLLocationAccuracyBest
    manager.distanceFilter = kCLDistanceFilterNone
    manager.headingFilter = 1

    FlutterMethodChannel(name: "gts/control", binaryMessenger: messenger).setMethodCallHandler { [weak self] call, result in
      guard let self else { return }
      if call.method == "requestPermission" {
        self.requestPermission(result)
      } else {
        result(FlutterMethodNotImplemented)
      }
    }
    FlutterEventChannel(name: "gts/gnss", binaryMessenger: messenger).setStreamHandler(self)
    let compass = CompassStream(owner: self)
    compassHandler = compass
    FlutterEventChannel(name: "gts/compass", binaryMessenger: messenger).setStreamHandler(compass)
  }

  // MARK: permission

  private var status: CLAuthorizationStatus {
    if #available(iOS 14.0, *) { return manager.authorizationStatus }
    return CLLocationManager.authorizationStatus()
  }

  private var authorized: Bool { status == .authorizedWhenInUse || status == .authorizedAlways }

  private func requestPermission(_ result: @escaping FlutterResult) {
    switch status {
    case .notDetermined:
      pendingPermission = result
      manager.requestWhenInUseAuthorization()
    default:
      result(authorized)
    }
  }

  private func authorizationChanged() {
    if status == .notDetermined { return }
    pendingPermission?(authorized)
    pendingPermission = nil
    if authorized && gnssSink != nil { manager.startUpdatingLocation() }
  }

  @available(iOS 14.0, *)
  func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) { authorizationChanged() }

  func locationManager(_ manager: CLLocationManager, didChangeAuthorization status: CLAuthorizationStatus) {
    if #unavailable(iOS 14.0) { authorizationChanged() }
  }

  // MARK: GNSS stream

  func onListen(withArguments arguments: Any?, eventSink events: @escaping FlutterEventSink) -> FlutterError? {
    gnssSink = events
    if authorized {
      manager.startUpdatingLocation()
      events(["type": "log", "message": "Internal GPS started"])
    }
    return nil
  }

  func onCancel(withArguments arguments: Any?) -> FlutterError? {
    manager.stopUpdatingLocation()
    gnssSink = nil
    return nil
  }

  func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
    guard let l = locations.last, let sink = gnssSink else { return }
    var m: [String: Any] = [
      "type": "location",
      "lat": l.coordinate.latitude,
      "lon": l.coordinate.longitude,
      "timeMs": Int64(l.timestamp.timeIntervalSince1970 * 1000),
    ]
    if l.verticalAccuracy >= 0 { m["alt"] = l.altitude }
    if l.horizontalAccuracy >= 0 { m["accuracy"] = l.horizontalAccuracy }
    if l.speed >= 0 { m["speed"] = l.speed }
    if l.course >= 0 { m["course"] = l.course }
    sink(m)
  }

  func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
    gnssSink?(["type": "log", "message": "Location error: \(error.localizedDescription)"])
  }

  // MARK: compass

  fileprivate func startHeading(_ sink: @escaping FlutterEventSink) -> FlutterError? {
    guard CLLocationManager.headingAvailable() else {
      return FlutterError(code: "NO_COMPASS", message: "This device has no compass", details: nil)
    }
    compassSink = sink
    manager.startUpdatingHeading()
    return nil
  }

  fileprivate func stopHeading() {
    manager.stopUpdatingHeading()
    compassSink = nil
  }

  func locationManager(_ manager: CLLocationManager, didUpdateHeading h: CLHeading) {
    // trueHeading is valid (≥ 0) once iOS knows the location; otherwise use magnetic.
    let heading = h.trueHeading >= 0 ? h.trueHeading : h.magneticHeading
    var m: [String: Any] = ["heading": heading, "trueNorth": h.trueHeading >= 0]
    if h.headingAccuracy >= 0 { m["accuracy"] = h.headingAccuracy }
    compassSink?(m)
  }
}

private final class CompassStream: NSObject, FlutterStreamHandler {
  private unowned let owner: GtsLocation
  init(owner: GtsLocation) { self.owner = owner }

  func onListen(withArguments arguments: Any?, eventSink events: @escaping FlutterEventSink) -> FlutterError? {
    owner.startHeading(events)
  }

  func onCancel(withArguments arguments: Any?) -> FlutterError? {
    owner.stopHeading()
    return nil
  }
}
