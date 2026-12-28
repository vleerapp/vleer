fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(apple_playback)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let android_hosts =
        matches!(os.as_str(), "linux" | "android") && matches!(arch.as_str(), "x86_64" | "aarch64");

    if android_hosts || (matches!(os.as_str(), "ios" | "macos") && arch == "aarch64") {
        println!("cargo::rustc-cfg=apple_playback");
    }
}
