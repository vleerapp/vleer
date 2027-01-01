mod macho;
mod patch;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

include!("../../pins_aarch64.rs");

const FROM_THE_SYSTEM: [&str; 5] = ["libc.so", "liblog.so", "libm.so", "libstdc++.so", "libz.so"];

const KEEP_X18: [&str; 2] = ["libCoreFP.so", "libCoreLSKD.so"];

fn main() {
    if let Err(error) = run() {
        eprintln!("vleer-fairplay-convert: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut out = None;
    let mut platform = macho::Platform::Ios;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--platform" => {
                platform = match args.next().as_deref() {
                    Some("ios") => macho::Platform::Ios,
                    Some("ios-simulator") => macho::Platform::IosSimulator,
                    Some("macos") => macho::Platform::MacOs,
                    Some("linux-test") => macho::Platform::LinuxTest,
                    other => return Err(format!("unknown platform {other:?}")),
                }
            }
            _ => out = Some(PathBuf::from(arg)),
        }
    }
    let out = out.ok_or(
        "usage: vleer-fairplay-convert [--platform ios|ios-simulator|macos|linux-test] <out dir>",
    )?;

    let downloads = out.join(".downloads");
    create(&downloads)?;
    for (name, sum) in APPLE_LIBRARIES {
        if FROM_THE_SYSTEM.contains(&name) {
            continue;
        }
        let library = fetch(&downloads, name, sum)?;
        let patched = patch::patch(&library, platform, !KEEP_X18.contains(&name))
            .map_err(|e| format!("{name}: {e}"))?;

        let stem = name.trim_end_matches(".so").replace('+', "x");
        let framework = out.join(format!("{stem}.framework"));
        create(&framework)?;
        write_executable(
            &framework.join(&stem),
            &macho::dylib(&patched, &stem, platform),
        )?;
        write(
            &framework.join("Info.plist"),
            macho::info_plist(&stem, platform).as_bytes(),
        )?;
        println!("{stem:28} {}", patched.summary);
    }
    Ok(())
}

fn create(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_executable(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write(path, bytes)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn fetch(dir: &Path, name: &str, sum: &str) -> Result<Vec<u8>, String> {
    let path = dir.join(name);
    let matches = |bytes: &[u8]| {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            == sum
    };
    if let Ok(bytes) = std::fs::read(&path)
        && matches(&bytes)
    {
        return Ok(bytes);
    }
    let bytes = ureq::get(format!("{SOURCE}/{name}"))
        .call()
        .and_then(|mut response| {
            response
                .body_mut()
                .with_config()
                .limit(64 << 20)
                .read_to_vec()
        })
        .map_err(|e| format!("downloading {name}: {e}"))?;
    if !matches(&bytes) {
        return Err(format!("{name} did not match its checksum"));
    }
    write(&path, &bytes)?;
    Ok(bytes)
}
