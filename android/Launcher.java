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
        startActivity(new Intent(this, NativeActivity.class));
        finish();
    }
}
