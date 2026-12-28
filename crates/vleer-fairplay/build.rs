use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(fairplay_backend)");
    println!("cargo::rustc-check-cfg=cfg(fairplay_images)");
    let linux = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux");
    let android = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let apple =
        std::env::var("CARGO_CFG_TARGET_VENDOR").as_deref() == Ok("apple") && arch == "aarch64";
    let images =
        apple || (linux && arch == "aarch64" && std::env::var_os("CARGO_FEATURE_IMAGES").is_some());
    if !apple && (!(linux || android) || !matches!(arch.as_str(), "x86_64" | "aarch64")) {
        return;
    }
    println!("cargo::rustc-cfg=fairplay_backend");
    println!("cargo::rustc-env=FAIRPLAY_ARCH={arch}");
    println!("cargo::rerun-if-changed=src/shim.c");
    cc::Build::new()
        .file("src/shim.c")
        .compile("vleer_fairplay_shim");
    if images {
        println!("cargo::rustc-cfg=fairplay_images");
    }
    if android || images {
        return;
    }
    println!("cargo::rerun-if-changed=src/stub.c");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let compiler = cc::Build::new().get_compiler();
    for lib in ["libandroid.so", "libOpenSLES.so", "libdl.so"] {
        let status = Command::new(compiler.path())
            .args(["-shared", "-fPIC", "-nostdlib", "-Wl,--hash-style=both"])
            .arg(format!("-Wl,-soname,{lib}"))
            .arg("-o")
            .arg(out.join(lib))
            .arg("src/stub.c")
            .status()
            .expect("a C compiler for the Android stubs");
        assert!(status.success(), "building {lib} failed");
    }
}
