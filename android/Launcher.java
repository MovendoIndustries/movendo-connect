package com.movendo.connect;

import android.Manifest.permission;
import android.app.Activity;
import android.app.AlertDialog;
import android.app.NativeActivity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;

public final class Launcher extends Activity {
    private static native void initBluetooth();
    private final String[] required = Build.VERSION.SDK_INT >= 31
        ? new String[]{permission.BLUETOOTH_SCAN, permission.BLUETOOTH_CONNECT}
        : new String[]{permission.ACCESS_FINE_LOCATION};

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (allowed()) launch();
        else requestPermissions(required, 1);
    }

    private boolean allowed() {
        for (String p : required)
            if (checkSelfPermission(p) != PackageManager.PERMISSION_GRANTED) return false;
        return true;
    }

    @Override public void onRequestPermissionsResult(int code, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(code, permissions, results);
        if (allowed()) launch();
        else new AlertDialog.Builder(this)
            .setMessage(Build.VERSION.SDK_INT >= 31
                ? "Allow Nearby devices in Settings to find your Movendo."
                : "Allow location access and enable Location for Bluetooth scanning.")
            .setPositiveButton("Settings", (d, i) -> startActivityForResult(new Intent(
                Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + getPackageName())), 2))
            .setNegativeButton("Close", (d, i) -> finish())
            .setOnCancelListener(d -> finish()).show();
    }

    @Override protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (allowed()) launch();
        else finish();
    }

    private void launch() {
        // Initialize from Java so JNI resolves btleplug with the app class loader.
        System.loadLibrary("movendo_connect");
        initBluetooth();
        startActivity(new Intent(this, MapsActivity.class));
        finish();
    }

    private static native boolean requested();
    private static native void fix(double lon, double lat, double age);
    public static final class MapsActivity extends NativeActivity implements android.location.LocationListener {
        private final android.os.Handler handler = new android.os.Handler(android.os.Looper.getMainLooper());
        private android.location.LocationManager manager;
        private final Runnable timeout = () -> { stopLocation(); fix(0,0,-1); };
        private final Runnable check = new Runnable() {
            public void run() {
                if (requested()) {
                    if (checkSelfPermission(permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED)
                        locate();
                    else requestPermissions(new String[]{permission.ACCESS_COARSE_LOCATION}, 4);
                }
                handler.postDelayed(this, 750);
            }
        };
        @Override protected void onResume() { super.onResume(); handler.post(check); }
        @Override protected void onPause() {
            handler.removeCallbacks(check);
            if (manager != null) timeout.run();
            super.onPause();
        }
        @Override public void onRequestPermissionsResult(int code,String[] p,int[] result) {
            super.onRequestPermissionsResult(code,p,result);
            if (code==4) {
                if (result.length>0 && result[0]==PackageManager.PERMISSION_GRANTED) locate();
                else fix(0,0,-1);
            }
        }
        private android.os.CancellationSignal cancellation;

        @SuppressWarnings("deprecation") // API 26–29 lack getCurrentLocation.
        private void locate() {
            manager = getSystemService(android.location.LocationManager.class);
            try {
                String provider = android.location.LocationManager.NETWORK_PROVIDER;
                if (Build.VERSION.SDK_INT >= 30) {
                    android.os.CancellationSignal signal = new android.os.CancellationSignal();
                    cancellation = signal;
                    manager.getCurrentLocation(provider, signal, getMainExecutor(), point -> {
                        if (signal.isCanceled()) return;
                        if (point == null) timeout.run();
                        else onLocationChanged(point);
                    });
                } else {
                    manager.requestSingleUpdate(provider, this, null);
                }
                handler.postDelayed(timeout,15000);
            } catch (RuntimeException unavailable) { timeout.run(); }
        }
        private void stopLocation() {
            handler.removeCallbacks(timeout);
            if (cancellation != null) {
                cancellation.cancel();
                cancellation = null;
            } else if (manager != null) {
                manager.removeUpdates(this);
            }
            manager=null;
        }
        public void onLocationChanged(android.location.Location p) {
            stopLocation();
            fix(p.getLongitude(),p.getLatitude(),
                (android.os.SystemClock.elapsedRealtimeNanos()-p.getElapsedRealtimeNanos())/1e9);
        }
        public void onProviderDisabled(String provider) { timeout.run(); }
        public void onProviderEnabled(String provider) {}
        public void onStatusChanged(String provider,int status,Bundle extras) {}
    }
}
