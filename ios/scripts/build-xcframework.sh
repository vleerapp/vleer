#!/usr/bin/env bash
set -euo pipefail

CONFIG="${1:-release}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
KIT="$ROOT/ios/VleerKit"
OUT="$ROOT/target/ios-build"
CARGO_FLAGS=()
PROFILE_DIR="debug"
if [ "$CONFIG" = "release" ]; then
  CARGO_FLAGS=(--release)
  PROFILE_DIR="release"
fi

export IPHONEOS_DEPLOYMENT_TARGET=26.1
export CMAKE_OSX_DEPLOYMENT_TARGET=26.1
export CFLAGS_aarch64_apple_ios="-miphoneos-version-min=26.1"
export CXXFLAGS_aarch64_apple_ios="-miphoneos-version-min=26.1"
export CFLAGS_aarch64_apple_ios_sim="-mios-simulator-version-min=26.1"
export CXXFLAGS_aarch64_apple_ios_sim="-mios-simulator-version-min=26.1"
cd "$ROOT"

for target in aarch64-apple-ios aarch64-apple-ios-sim; do
  cargo rustc -p vleer-ffi --lib --crate-type staticlib --target "$target" ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"}
done

cargo build -p vleer-ffi ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"}
case "$(uname -s)" in
  Darwin) HOST_EXT=dylib ;;
  *) HOST_EXT=so ;;
esac
HOST_LIB="$ROOT/target/$PROFILE_DIR/libvleer_ffi.$HOST_EXT"

rm -rf "$OUT"
mkdir -p "$OUT/bindings" "$OUT/headers"
cargo run -q -p vleer-ffi --features cli --bin uniffi-bindgen -- \
  generate --library "$HOST_LIB" --language swift --out-dir "$OUT/bindings"

cp "$OUT/bindings/vleer_ffiFFI.h" "$OUT/headers/"
cp "$OUT/bindings/vleer_ffiFFI.modulemap" "$OUT/headers/module.modulemap"

rm -rf "$KIT/Frameworks/VleerFFI.xcframework"
mkdir -p "$KIT/Frameworks"
xcodebuild -create-xcframework \
  -library "$ROOT/target/aarch64-apple-ios/$PROFILE_DIR/libvleer_ffi.a" -headers "$OUT/headers" \
  -library "$ROOT/target/aarch64-apple-ios-sim/$PROFILE_DIR/libvleer_ffi.a" -headers "$OUT/headers" \
  -output "$KIT/Frameworks/VleerFFI.xcframework"

cp "$OUT/bindings/vleer_ffi.swift" "$KIT/Sources/VleerKit/vleer_ffi.swift"
echo "built $KIT/Frameworks/VleerFFI.xcframework"

for platform in ios ios-simulator; do
  cargo run -q -p vleer-fairplay --features convert --bin vleer-fairplay-convert --release -- --platform "$platform" "$ROOT/ios/FairPlay/$platform"
done
echo "converted Apple's libraries into $ROOT/ios/FairPlay"
