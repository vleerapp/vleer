#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APP="$ROOT/android/app"
OUT="$APP/src/generated"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}"
cd "$ROOT"

rm -rf "$OUT"
mkdir -p "$OUT/jniLibs" "$OUT/kotlin" "$OUT/res/drawable" "$OUT/res/font"

cargo ndk -t arm64-v8a -t x86_64 -P 28 -o "$OUT/jniLibs" build -p vleer-ffi --release
cargo run -q -p vleer-ffi --features cli --bin uniffi-bindgen -- \
  generate --library "$ROOT/target/x86_64-linux-android/release/libvleer_ffi.so" \
  --language kotlin --no-format --out-dir "$OUT/kotlin"

python3 "$ROOT/android/scripts/convert-icons.py" "$ROOT/assets/icons" "$OUT/res/drawable"
for weight in Regular Medium Bold; do
  cp "$ROOT/assets/fonts/FeatureMono-$weight.ttf" "$OUT/res/font/feature_mono_${weight,,}.ttf"
done
cp "$ROOT/assets/images/icon-512.png" "$OUT/res/drawable/logo.png"
