# Movendo Connect

A Slint and Rust Bluetooth Low Energy companion for Movendo Energia 1. Based on the [Slint Rust template](https://github.com/slint-ui/slint-rust-template/tree/e41e4a2258f58677c9dee2b06b3e7779a3def50d). The template license is preserved in [LICENSE.template](LICENSE.template).

![Saved Energia with two installed fixture maps, desktop simulation](docs/connected.png)

## Try it

Run current Energia firmware on a device with a powered, peripheral-capable Bluetooth adapter and authenticated pairing support. Open Connect on a separate phone, allow Bluetooth access and keep the app in the foreground.

On first launch, choose your Energia from the nearby devices. Check that the same six-digit number appears on the phone and Energia and confirm on both. Connect saves the platform peer ID and Energia's persistent receiver UUID only after the protected status read succeeds. The greeting alone does not authorize map access. No battery value is shown because the firmware does not provide battery telemetry.

Later launches and link-loss recovery reconnect only to the saved device, with a 30-second search window. **Settings → Pair another device** replaces the default only after successful pairing. Cancelling or rejecting pairing keeps the previous default.

## Offline maps

After pairing, choose **Choose offline maps** or **Skip for now**. The same picker is available in **Settings → Offline maps**. Browse the catalog hierarchy, select multiple regions, and see package sizes, installed versions and free space on Energia. Downloads and Bluetooth transfers have separate progress bars and speed-based time estimates. **Pause** preserves progress; **Resume** checks Energia's durable offset. **Cancel this transfer** discards the staged transfer and remaining queue without removing installed maps. All unfinished maps stay tied to the original device and exact package identity, including across app restarts and default-device changes.

Production hosting is intentionally not configured. Enter Movendo's HTTPS catalog URL in the empty picker, or set `MOVENDO_MAP_CATALOG` when compiling. The endpoint must serve the v1 catalog, its `.mvmap` files, OSM attribution and corresponding derived databases under ODbL. Relative package and optional `database_url` links resolve against the catalog URL. The app rejects HTTP downloads and HTTPS-to-HTTP redirects, verifies size and SHA-256 before sending, and resumes interrupted downloads with HTTP Range. It safely restarts the download when the host ignores Range.

The included [Utrecht fixtures](tests/fixtures/utrecht) are synthetic test data, not navigable maps. No Thunderforest service or third-party tiles are used. Map data © OpenStreetMap contributors, [ODbL 1.0](https://www.openstreetmap.org/copyright). This release transfers maps for display only; it does not calculate routes.

## Desktop simulation

The simulation uses the actual shared Utrecht package bytes and isolated on-disk device state. It does not exercise HTTPS, Bluetooth, pairing security or physical-device performance. Both the Cargo feature and environment flag are required, and every screen labels the simulation.

```sh copy Copy Simulation Command
MOVENDO_SIMULATION=1 MOVENDO_SIMULATION_DATA="$PWD/../.amp/in/orb-backup/connect-demo" \
  cargo run --locked --features simulation
```

Choose **Energia · Utrecht** for success, **Energia · Reject pairing** for rejection, or **Energia · Veluwe** to test a different default. Keep the simulation directory to test restart/resume. Without these options the app uses the local Bluetooth adapter.

## Android debug build

Use Linux x86_64, stable Rust, Python 3, JDK 17, Android SDK Platform 35, Build Tools 35.0.0 and NDK r30. Set `JAVA_HOME`, `ANDROID_HOME` and `ANDROID_NDK_HOME` to the corresponding directories. Run from this directory.

```sh copy Copy Android Build
rustup target add aarch64-linux-android
./android/build.sh
adb install -r target/apk/movendo-connect.apk
```

The script compiles the Java bindings shipped with the locked btleplug crate, builds the native library and signs a debug APK for arm64-v8a, Android 8 or later. The local debug key is under `target/apk`. Install Android platform tools for adb. Android 12 and later use Nearby devices permission. Older Android versions need location permission and Location enabled to scan.

## iPhone

On macOS install Xcode, XcodeGen and Rust. From this directory run

```sh copy Copy iOS Setup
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
| Greeting | Write ASCII `MOVENDO/1` with response at offset zero |
| Map control | `84a4c380-0a88-47ad-85a5-da02ce0b1c03` |
| Map data | `84a4c380-0a88-47ad-85a5-da02ce0b1c04` |
| Map status | `84a4c380-0a88-47ad-85a5-da02ce0b1c05` |

Map access requires OS-authenticated, encrypted pairing and local Energia confirmation, enforced by firmware. Connect requests protected status to invoke OS pairing. Existing unconfirmed OS bonds may need to be removed on the phone before pairing again. Standard OS dialogs own the number comparison; the app does not implement custom encryption or tokens.

Connect sends compact JSON plus LF in sequential 20-byte write-with-response control fragments. Data frames contain a little-endian u32 offset and at most 16 package bytes, followed by a status read. This fits the baseline ATT MTU of 23. Normal OS long reads retrieve the bounded 512-byte status. `status`, indexed `list`, `begin`, `commit` and `cancel` follow the firmware's **Offline maps v1** contract. An interrupted transfer disconnects before retrying so an incomplete command cannot leak into the next one. Successful activation is checked against the installed list. This conservative framing prioritizes recovery and compatibility; physical throughput has not been measured.

## Verification

Run `cargo test --locked --features simulation` on Linux with pkg-config and libdbus development headers. Tests cover saved-peer filtering, safe re-pairing, durable device-bound multi-map queues, catalog validation, actual TLS interruption/range resume, ignored-range fallback and checksum rejection. Simulation is never evidence for Bluetooth security.

Two ignored tests execute the app's production framing against the firmware's actual host `map-receiver` binary. Set `MOVENDO_RECEIVER` to that binary and `MOVENDO_LOW_SPACE_ROOT` to a dedicated filesystem with less than 1 MiB free, then run:

```sh copy Copy Interoperability Tests
cargo test --locked --features simulation -- --include-ignored --nocapture
```

The receiver test checks restart/resume from byte 3,072, wrong peer/device, unauthorized access, two byte-identical installed packages, corrupt replacement protection and cancellation/restart persistence. The low-space test preserves an installed West map while the East transfer reports `no_space`. The host injects peer authorization flags; this validates application behavior, not radio encryption.

Android debug APK and arm64 iOS simulator builds were produced during development. Native Slint desktop states and iPhone SE simulator setup were rendered. **Physical Android, iPhone and Energia Bluetooth tests remain required:** denied permissions, disabled Bluetooth, zero/one/two advertisements, local number confirmation/rejection/timeout, encrypted long status reads, foreground link loss, app kill/relaunch, cancel/resume, another nearby device, low SD/phone space and measured throughput. Verify region-boundary rendering and restart without the phone in the firmware test suite and on Energia hardware.
