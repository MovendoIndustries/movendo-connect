#!/usr/bin/env bash
set -euo pipefail
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
export CARGO_TARGET_DIR="$DERIVED_FILE_DIR/cargo"
cd "$SRCROOT"
profile=debug
cargo_profile=dev
if [[ "$CONFIGURATION" != Debug ]]; then
    profile=release
    cargo_profile=release
fi
binaries=()
for arch in $ARCHS; do
    case "$PLATFORM_NAME-$arch" in
        iphoneos-arm64) target=aarch64-apple-ios ;;
        iphonesimulator-arm64) target=aarch64-apple-ios-sim ;;
        iphonesimulator-x86_64) target=x86_64-apple-ios ;;
        *) echo "Unsupported iOS architecture: $arch"; exit 1 ;;
    esac
    cargo build --locked --target "$target" --bin movendo-connect --profile "$cargo_profile"
    binaries+=("$CARGO_TARGET_DIR/$target/$profile/movendo-connect")
done
mkdir -p "$(dirname "$TARGET_BUILD_DIR/$EXECUTABLE_PATH")"
xcrun lipo -create "${binaries[@]}" -output "$TARGET_BUILD_DIR/$EXECUTABLE_PATH"
