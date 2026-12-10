# Vleer for iOS

SwiftUI app on top of the shared Rust core. Needs Xcode (iOS 26.1 SDK), XcodeGen (`brew install xcodegen`) and the
Rust targets `aarch64-apple-ios` and `aarch64-apple-ios-sim`.

## Build and run

```sh
ios/scripts/build-xcframework.sh release
cd ios && xcodegen generate && open Vleer.xcodeproj
```

Pass `debug` to the script for faster Rust builds while developing. Rerun it after every change in
`crates/`, because it regenerates the Swift bindings and the XCFramework.

To run on your iPhone, pick your team under Signing & Capabilities for the Vleer target, or put its
id into `DEVELOPMENT_TEAM` in `project.yml`.

## Layout

- `VleerKit/` is a Swift package that wraps the XCFramework and the generated bindings.
- `Vleer/` holds the app: `Engine` owns the core, the views read from it, and `NowPlaying` connects
  the lock screen and headphone controls.
- Audio is native: `Vleer/Audio` plays with AVPlayer and ports the equalizer, loudness normalization and spectrum visualizer from the Rust core. The core keeps the library, queue, sync and settings.
- Icons and fonts come from the shared `assets/` folder. `scripts/sync-assets.sh` copies them into the project on every `xcodegen generate`.
- Generated files (`Vleer.xcodeproj`, `VleerKit/Frameworks`, `vleer_ffi.swift`, `Icons.xcassets`, `Fonts`) are git-ignored.

## Not done yet

Local file import, downloads, scrobbling, lyrics, and playlist editing. Regenerating the project with `xcodegen generate` clears the signing team, so select it again in Xcode.
