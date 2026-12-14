# vleer-ffi

Swift and Kotlin bindings for `vleer-core`, generated with [UniFFI](https://mozilla.github.io/uniffi-rs/).
The host app creates one `VleerCore`, gives it a `CoreListener`, and calls its methods.

## Generate Swift bindings

```sh
cargo build -p vleer-ffi
cargo run -p vleer-ffi --features cli --bin uniffi-bindgen -- \
  generate --library target/debug/libvleer_ffi.dylib --language swift --out-dir out/swift
```

Use `--language kotlin` for Kotlin.

## Build the iOS library

iOS needs the static library only, so build that crate type explicitly:

```sh
IPHONEOS_DEPLOYMENT_TARGET=26.1 cargo rustc -p vleer-ffi --lib --crate-type staticlib \
  --release --target aarch64-apple-ios
```

Do the same for `aarch64-apple-ios-sim`, then combine both into an XCFramework with
`xcodebuild -create-xcframework`.

## Host app duties

- Pass app-sandbox folders to `VleerCore.new`. The core has no way to look them up on iOS.
- Configure `AVAudioSession` (category `.playback`) and enable the background audio capability.
- Implement `PlatformMediaControls` to feed `MPNowPlayingInfoCenter`, and call the matching
  `VleerCore` methods from `MPRemoteCommandCenter` handlers.
- Server passwords are kept in a private file inside the data folder on iOS until a Keychain
  hook exists.
