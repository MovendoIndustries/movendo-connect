# Movendo Connect

A Slint and Rust Bluetooth Low Energy companion for Movendo Energia 1. Based on the [Slint Rust template](https://github.com/slint-ui/slint-rust-template/tree/e41e4a2258f58677c9dee2b06b3e7779a3def50d). The template license is preserved in [LICENSE.template](LICENSE.template).

![Connected screen with the supplied Energia artwork and mock battery level](docs/connected.png)

## Try it

Run the firmware on a Linux laptop with a powered, peripheral-capable BlueZ adapter. Open Movendo Connect on a separate phone and allow Bluetooth access. Keep the app in the foreground.

The app scans for four seconds. It connects to a single match automatically or lists several matches with a short identifier. The phone shows the device and a fixed 85% battery value after the firmware accepts the greeting. The firmware shows a Bluetooth icon by the compass.

If the connection drops, the app looks only for the previous platform device ID for up to 30 seconds. Tap **Scan again** after a timeout or when no device appears. A new scan can select a different device. No device ID is saved across launches.

## Android debug build

Use Linux x86_64, stable Rust, Python 3, JDK 17, Android SDK Platform 35, Build Tools 35.0.0 and NDK r27d. Set `JAVA_HOME`, `ANDROID_HOME` and `ANDROID_NDK_HOME` to the corresponding directories. Run from this directory.

```sh
rustup target add aarch64-linux-android
./android/build.sh
adb install -r target/apk/movendo-connect.apk
```

The script compiles the Java bindings shipped with the locked btleplug crate, builds the native library and signs a debug APK for arm64-v8a, Android 8 or later. The local debug key is under `target/apk`. Install Android platform tools for adb. Android 12 and later use Nearby devices permission. Older Android versions need location permission and Location enabled to scan.

## iPhone

On macOS install Xcode, XcodeGen and Rust. From this directory run

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
xcodegen generate
open MovendoConnect.xcodeproj
```

Select a development team and a unique bundle ID if needed, then run on an iPhone with iOS 15 or later. For an Intel simulator also install the x86_64-apple-ios target. Use a physical phone for Bluetooth verification.

## BLE contract

| Field | Value |
| --- | --- |
| Advertised service | `84a4c380-0a88-47ad-85a5-da02ce0b1c01` |
| Greeting characteristic | `84a4c380-0a88-47ad-85a5-da02ce0b1c02` |
| Request | Write ASCII `MOVENDO/1` with response at offset zero |
| Acknowledgment | Successful GATT write response |

The greeting confirms protocol compatibility only. The demo has no authentication and carries no ride data or battery telemetry.

## Verification

Run `cargo test --locked` on Linux with pkg-config and libdbus development headers. The tests cover discovery choices, device filtering, recovery timing and Slint screen state. For desktop development, `cargo run` uses the local Bluetooth adapter. Use a separate machine for the peripheral.

On each physical phone test denied permissions, disabled Bluetooth, zero, one and two advertising devices. Confirm the icon clears after a link loss. Restore the same peripheral within 30 seconds and check that both screens reconnect. Repeat with only the second device nearby and check that the app offers a new scan after the timeout.
