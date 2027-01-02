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
| Window data (optional) | `84a4c380-0a88-47ad-85a5-da02ce0b1c06` |
| Map status | `84a4c380-0a88-47ad-85a5-da02ce0b1c05` |

Map access requires OS-authenticated, encrypted pairing and local Energia confirmation, enforced by firmware. Connect requests protected status to invoke OS pairing. Existing unconfirmed OS bonds may need to be removed on the phone before pairing again. Standard OS dialogs own the number comparison; the app does not implement custom encryption or tokens.

Connect sends compact JSON plus LF using writes with response. When Energia advertises a window in the begin status and Connect discovers the protected window characteristic, it starts with up to 16 frames and adapts to the receiver limit (at most 64). Connect reduces the window after a slow checkpoint or a gap and falls back to acknowledged writes after repeated loss. The transfer phase displays “(windowed)” while this mode is active. Older devices use acknowledged writes throughout. Each write fits the negotiated ATT MTU minus 3 bytes, capped at 512 bytes. The four-byte offset leaves 16 package bytes at MTU 23 or 508 at MTU 517. Android requests high connection priority during transfer, rechecks the observed interval and latency once after three seconds when available, and restores balanced priority afterwards. Connect checks status after each command, every eight individually acknowledged data frames and the final frame. Without the receiver’s optional `data_ack` flag it checks every frame. Resume uses the durable offset returned by `begin`. After commit, Connect verifies the installed identity against the device inventory.

## Verification

Run `cargo test --locked --features simulation` on Linux with pkg-config and libdbus development headers. Tests cover saved-peer filtering, safe re-pairing, durable device-bound multi-map queues, catalog validation, actual TLS interruption/range resume, ignored-range fallback and checksum rejection. Simulation is never evidence for Bluetooth security.

Two ignored tests execute the app's production framing against the firmware's actual host `map-receiver` binary. Set `MOVENDO_RECEIVER` to that binary and `MOVENDO_LOW_SPACE_ROOT` to a dedicated filesystem with less than 1 MiB free, then run:

```sh copy Copy Interoperability Tests
cargo test --locked --features simulation -- --include-ignored --nocapture
```

The receiver test checks restart/resume from byte 3,072, wrong peer/device, unauthorized access, two byte-identical installed packages, corrupt replacement protection and cancellation/restart persistence. The low-space test preserves an installed West map while the East transfer reports `no_space`. The host injects peer authorization flags; this validates application behavior, not radio encryption.

Android debug APK and arm64 iOS simulator builds were produced during development. Native Slint desktop states and iPhone SE simulator setup were rendered. **Physical Android, iPhone and Energia Bluetooth tests remain required:** denied permissions, disabled Bluetooth, zero/one/two advertisements, local number confirmation/rejection/timeout, encrypted long status reads, foreground link loss, app kill/relaunch, cancel/resume, another nearby device, low SD/phone space and measured throughput. Verify region-boundary rendering and restart without the phone in the firmware test suite and on Energia hardware.


### Wi-Fi preferred with automatic Bluetooth fallback

Connect checks the receiver’s Wi-Fi offer on every map install. Linux firmware automatically detects a private Wi-Fi IPv4 address and listens on TCP 47281 for a paired upload. Keep Bluetooth connected throughout. If no Wi-Fi endpoint is offered, map data goes directly over Bluetooth. If the endpoint is unreachable or a transfer breaks, Connect checks the durable offset and switches to Bluetooth without restarting the map. The final summary shows which transports carried data. The protected control exchange supplies the certificate fingerprint and authorizes one upload. Map bytes then travel in 64 KiB blocks. The phase reads “Transferring over Wi-Fi”. Connect uses a fresh Bluetooth begin to check the saved offset after the LAN attempt and resumes over Bluetooth if needed. Commit, checksum verification and inventory remain unchanged. The phone needs no additional setting.

For the host comparison test, set `MOVENDO_RECEIVER` to the firmware map-receiver executable and `MOVENDO_UTRECHT_DIR` to the firmware maps/utrecht-osm directory. Run `cargo test --lib full_utrecht_transport_comparison -- --ignored --nocapture`. This verifies frame counts and file contents over simulated BLE, real loopback TLS and an interrupted TLS transfer that resumes over BLE.


### Wi-Fi-only diagnostic APK

Build with `MOVENDO_WIFI_ONLY=1 ./android/build.sh` to prevent Bluetooth payload fallback even with older firmware. A normal build also honors the firmware’s `wifi_only` status. Bluetooth still handles pairing, inventory, endpoint authorization, resume and activation. Strict transfers stop on missing Wi-Fi, failed TLS, or a short saved offset. Resume retries from the durable offset.

Filter Android logcat for `[maps]` to follow endpoint negotiation, TCP connection, certificate verification, TLS, transport byte counts and installation. The last map’s result shows the transport and average KiB/s from the initial begin response through final payload confirmation, including connection setup. The log also shows Wi-Fi payload time excluding setup. The ticket is never logged.

### Optional recent coverage hint

Linux Energia retains one missing rider tile location in RAM for up to 24 hours or until restart. Only locally confirmed, authenticated paired phones may read it. On a successful terminal list page with `installed:null`, protected BLE status may include `gap_e2:[512,5209]` (longitude then latitude rounded to hundredths of a degree). No timestamp, trail or device log is transmitted. Older peers omit or ignore this field. Connect treats it as approximate, clears it on disconnect and compares it against regions locally. It never initiates a download.

## Find maps

**Near me** requests a foreground fix on demand (Android approximate network location, iOS When In Use). Denied, unavailable and older-than-two-minute fixes leave browsing available. No background permission is needed. Results include containing regions first and nearby bounds within roughly 100 km using local planar distances. **Ride gap** uses the last protected inventory hint, which may be offset by rounding.

**GPX route** accepts pasted GPX XML up to 4 MiB. Track segments and routes are separate, with linear interpolation between consecutive points, including sparse crossings. Matches mean intersection with catalogue bounds only. They cannot guarantee continuous road coverage. All matching happens locally. No position or track is appended to network requests or saved in settings. Downloads require selection and confirmation.

In desktop simulation try **GPX route → Try sample route** for the [sparse crossing](tests/fixtures/sparse.gpx) and **Ride gap** for East. Set `MOVENDO_LOCATION="5.12 52.09 0"` (longitude latitude age-seconds), `MOVENDO_LOCATION=denied` or age 300 before launching to exercise location fallback.

## Catalogue refresh and updates

**Refresh** checks Energia inventory and reloads the configured HTTPS catalogue on demand. **Source** lets you change the endpoint in a regular build. If the initial fetch fails, the last validated catalogue for that exact URL can still be browsed. A failed refresh preserves the current list. Successful reloads clear selection. Paused downloads retain their original identities and URLs.

**Updates** lists different package identities for installed regions. Versions are opaque, so a replacement can also be a rollback. Check the installed version and offered version before choosing **Install and replace selected maps**. The app never starts an update on its own.

To reproduce the update screen, copy `tests/fixtures/simulated-energia.json` into an empty simulation data directory before launching. The simulated West installation is an older inventory record. Select it, install, and reopen Maps to verify that the update disappears.

To exercise the real HTTPS download path against a staged Utrecht origin without changing trust settings:

```sh
MOVENDO_TEST_ORIGIN=/tmp/movendo-origin cargo test --locked --features simulation catalog_to_verified_package_over_local_https
```

The test serves the local catalogue and first package through a loopback TLS listener with a temporary test certificate. For the release workflow see firmware's docs/static-maps.md.

| Nearby regions | GPX route | Recent coverage gap | Confirm a replacement |
| --- | --- | --- | --- |
| ![Near me](docs/near.png) | ![GPX matches](docs/gpx.png) | ![Ride gap](docs/gap.png) | ![Update selected](docs/update.png) |
