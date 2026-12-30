#!/usr/bin/env bash
# Linux x86_64 host, ARM64 debug APK. No Gradle or vendored JNI sources.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${ANDROID_HOME:?Set ANDROID_HOME}" "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME}" "${JAVA_HOME:?Set JAVA_HOME}"
export PATH="$JAVA_HOME/bin:$ANDROID_HOME/build-tools/35.0.0:$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin:$PATH"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=aarch64-linux-android26-clang
export CC_aarch64_linux_android=aarch64-linux-android26-clang
export CARGO_TARGET_DIR="$PWD/target"
export CARGO_PROFILE_DEV_DEBUG=0
jarfile="$ANDROID_HOME/platforms/android-35/android.jar"
out="$CARGO_TARGET_DIR/apk"
mkdir -p "$out"
work=$(mktemp -d "$out/build.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/classes" "$work/lib/arm64-v8a"
# Use exactly the Java bindings shipped with the locked Rust dependency.
bindings=$(cargo metadata --locked --format-version 1 --filter-platform aarch64-linux-android |
    python3 -c 'import json,sys,pathlib
p = next(p for p in json.load(sys.stdin)["packages"] if p["name"]=="btleplug")
print(pathlib.Path(p["manifest_path"]).parent / "src/droidplug/java/src/main/java")')
find "$bindings" -name '*.java' -print0 | xargs -0 javac -source 8 -target 8 -classpath "$jarfile" -d "$work/classes" android/Launcher.java
jar cf "$work/classes.jar" -C "$work/classes" .
d8 --min-api 26 --lib "$jarfile" --output "$work" "$work/classes.jar"
aapt2 link -I "$jarfile" --manifest android/AndroidManifest.xml -o "$work/base.apk"
cargo build --locked --lib --target aarch64-linux-android
cp target/aarch64-linux-android/debug/libmovendo_connect.so "$work/lib/arm64-v8a/"
(cd "$work"; jar uf base.apk classes.dex lib/arm64-v8a/libmovendo_connect.so)
zipalign -f 4 "$work/base.apk" "$work/aligned.apk"
if [[ ! -f "$out/debug.keystore" ]]; then
    keytool -genkeypair -keystore "$out/debug.keystore" -alias androiddebugkey -keyalg RSA \
        -storepass android -keypass android -validity 3650 -dname "CN=Android Debug"
fi
apk="$out/movendo-connect.apk"
apksigner sign --ks "$out/debug.keystore" --ks-pass pass:android --out "$apk" "$work/aligned.apk"
apksigner verify "$apk"
echo "$apk"
