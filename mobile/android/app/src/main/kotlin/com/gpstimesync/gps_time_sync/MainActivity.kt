package com.gpstimesync.gps_time_sync

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.GeomagneticField
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.location.GnssStatus
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.location.OnNmeaMessageListener
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Surface
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodChannel

/**
 * Native side of the internal GPS for the Flutter app (see lib/src/internal_gps.dart):
 *  - gts/control  (method): requestPermission
 *  - gts/gnss     (events): location (with GPS-derived UTC → device clock offset),
 *                           satellites (GnssStatus), nmea, log
 *  - gts/compass  (events): true-north heading from the rotation-vector sensor
 * Read-only: nothing here changes the device clock.
 */
class MainActivity : FlutterActivity() {
    private companion object {
        const val REQ_LOCATION = 4711
    }

    private val main = Handler(Looper.getMainLooper())
    private lateinit var lm: LocationManager
    private lateinit var sm: SensorManager
    private var gnssSink: EventChannel.EventSink? = null
    private var compassSink: EventChannel.EventSink? = null
    private var pendingPermission: MethodChannel.Result? = null
    private var listening = false
    private var lastLocation: Location? = null

    // Created only on API levels that have them (so older devices never load the classes).
    private var gnssCallback: Any? = null
    private var nmeaListener: Any? = null

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        lm = getSystemService(Context.LOCATION_SERVICE) as LocationManager
        sm = getSystemService(Context.SENSOR_SERVICE) as SensorManager
        val messenger = flutterEngine.dartExecutor.binaryMessenger

        MethodChannel(messenger, "gts/control").setMethodCallHandler { call, result ->
            when (call.method) {
                "requestPermission" -> requestLocationPermission(result)
                else -> result.notImplemented()
            }
        }
        EventChannel(messenger, "gts/gnss").setStreamHandler(object : EventChannel.StreamHandler {
            override fun onListen(arguments: Any?, events: EventChannel.EventSink) {
                gnssSink = events
                startGnss()
            }

            override fun onCancel(arguments: Any?) {
                stopGnss()
                gnssSink = null
            }
        })
        EventChannel(messenger, "gts/compass").setStreamHandler(object : EventChannel.StreamHandler {
            override fun onListen(arguments: Any?, events: EventChannel.EventSink) {
                compassSink = events
                val sensor = sm.getDefaultSensor(Sensor.TYPE_ROTATION_VECTOR)
                if (sensor == null) {
                    events.error("NO_COMPASS", "This device has no compass (rotation vector sensor)", null)
                } else {
                    sm.registerListener(compassListener, sensor, SensorManager.SENSOR_DELAY_UI)
                }
            }

            override fun onCancel(arguments: Any?) {
                sm.unregisterListener(compassListener)
                compassSink = null
            }
        })
    }

    // ---- permission ----

    private fun hasLocation() =
        checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED

    private fun requestLocationPermission(result: MethodChannel.Result) {
        if (hasLocation()) {
            result.success(true)
            return
        }
        pendingPermission = result
        requestPermissions(
            arrayOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION),
            REQ_LOCATION,
        )
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == REQ_LOCATION) {
            val ok = hasLocation()
            pendingPermission?.success(ok)
            pendingPermission = null
            if (ok && gnssSink != null) startGnss()
        }
    }

    // ---- GNSS ----

    private fun send(map: Map<String, Any?>) {
        main.post { gnssSink?.success(map) }
    }

    private fun log(message: String) = send(mapOf("type" to "log", "message" to message))

    private val locationListener = object : LocationListener {
        override fun onLocationChanged(location: Location) = onLocation(location)
        override fun onProviderEnabled(provider: String) = log("Location (GPS) turned on")
        override fun onProviderDisabled(provider: String) = log("Location (GPS) is turned off in the device settings")
    }

    private fun onLocation(l: Location) {
        lastLocation = l
        // GPS provider fixes carry GNSS-derived UTC. Project it to "now" with the monotonic
        // clock, then compare with the wall clock: GPS time − device time.
        val wallNow = System.currentTimeMillis()
        val ageMs = (SystemClock.elapsedRealtimeNanos() - l.elapsedRealtimeNanos) / 1_000_000.0
        val offsetMs = (l.time + ageMs) - wallNow
        send(
            mapOf(
                "type" to "location",
                "lat" to l.latitude,
                "lon" to l.longitude,
                "alt" to if (l.hasAltitude()) l.altitude else null,
                "accuracy" to if (l.hasAccuracy()) l.accuracy.toDouble() else null,
                "speed" to if (l.hasSpeed()) l.speed.toDouble() else null,
                "course" to if (l.hasBearing()) l.bearing.toDouble() else null,
                "timeMs" to l.time,
                "offsetMs" to offsetMs,
            ),
        )
    }

    @SuppressLint("MissingPermission")
    private fun startGnss() {
        if (listening) return
        if (!hasLocation()) {
            log("Location permission not granted")
            return
        }
        if (!lm.isProviderEnabled(LocationManager.GPS_PROVIDER)) {
            log("Location (GPS) is turned off in the device settings")
        }
        lm.requestLocationUpdates(LocationManager.GPS_PROVIDER, 1000L, 0f, locationListener, Looper.getMainLooper())
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            val cb = object : GnssStatus.Callback() {
                override fun onSatelliteStatusChanged(status: GnssStatus) {
                    val list = (0 until status.satelliteCount).map { i ->
                        mapOf(
                            "c" to status.getConstellationType(i),
                            "svid" to status.getSvid(i),
                            "cn0" to status.getCn0DbHz(i).toDouble(),
                            "el" to status.getElevationDegrees(i).toDouble(),
                            "az" to status.getAzimuthDegrees(i).toDouble(),
                            "used" to status.usedInFix(i),
                        )
                    }
                    send(mapOf("type" to "satellites", "list" to list))
                }
            }
            lm.registerGnssStatusCallback(cb, main)
            gnssCallback = cb
            val nl = OnNmeaMessageListener { message, _ -> send(mapOf("type" to "nmea", "line" to message)) }
            lm.addNmeaListener(nl, main)
            nmeaListener = nl
        }
        listening = true
        log("Internal GPS started")
    }

    private fun stopGnss() {
        if (!listening) return
        lm.removeUpdates(locationListener)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            (gnssCallback as? GnssStatus.Callback)?.let { lm.unregisterGnssStatusCallback(it) }
            (nmeaListener as? OnNmeaMessageListener)?.let { lm.removeNmeaListener(it) }
        }
        gnssCallback = null
        nmeaListener = null
        listening = false
    }

    // ---- compass (true north) ----

    private val compassListener = object : SensorEventListener {
        private val rot = FloatArray(9)
        private val remapped = FloatArray(9)
        private val orientation = FloatArray(3)
        private var lastSent = 0L

        override fun onSensorChanged(event: SensorEvent) {
            val now = SystemClock.elapsedRealtime()
            if (now - lastSent < 200) return // 5 Hz is plenty for a display
            lastSent = now
            SensorManager.getRotationMatrixFromVector(rot, event.values)
            // Keep "up the screen" as the pointing direction whatever the screen rotation.
            @Suppress("DEPRECATION")
            val rotation = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) display?.rotation else windowManager.defaultDisplay.rotation
            val (x, y) = when (rotation) {
                Surface.ROTATION_90 -> SensorManager.AXIS_Y to SensorManager.AXIS_MINUS_X
                Surface.ROTATION_180 -> SensorManager.AXIS_MINUS_X to SensorManager.AXIS_MINUS_Y
                Surface.ROTATION_270 -> SensorManager.AXIS_MINUS_Y to SensorManager.AXIS_X
                else -> SensorManager.AXIS_X to SensorManager.AXIS_Y
            }
            SensorManager.remapCoordinateSystem(rot, x, y, remapped)
            SensorManager.getOrientation(remapped, orientation)
            var heading = Math.toDegrees(orientation[0].toDouble()) // magnetic north
            lastLocation?.let {
                heading += GeomagneticField(
                    it.latitude.toFloat(),
                    it.longitude.toFloat(),
                    it.altitude.toFloat(),
                    System.currentTimeMillis(),
                ).declination // → true north
            }
            heading = (heading % 360 + 360) % 360
            // values[4]: estimated heading accuracy (radians), -1 if unknown.
            val acc = if (event.values.size > 4 && event.values[4] >= 0) Math.toDegrees(event.values[4].toDouble()) else null
            compassSink?.success(mapOf("heading" to heading, "accuracy" to acc, "trueNorth" to (lastLocation != null)))
        }

        override fun onAccuracyChanged(sensor: Sensor, accuracy: Int) {}
    }

    override fun onDestroy() {
        stopGnss()
        sm.unregisterListener(compassListener)
        super.onDestroy()
    }
}
