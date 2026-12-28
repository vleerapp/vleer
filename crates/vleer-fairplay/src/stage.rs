use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

#[cfg(target_arch = "x86_64")]
const SOURCE: &str = "https://raw.githubusercontent.com/WorldObservationLog/wrapper/2fd7e0eaef081f93cf687428b965674937832ba4/rootfs/system/lib64";

#[cfg(target_arch = "x86_64")]
const APPLE_LIBRARIES: [(&str, &str); 22] = [
    (
        "libandroidappmusic.so",
        "0a575431868e40ddb29e9e0bac7a4993d6e05971b45403cabe358c081b54a36e",
    ),
    (
        "libBlocksRuntime.so",
        "9814b756ae173a546eb12bf1019746f14b17a6546806445ff67f75b0aba8856a",
    ),
    (
        "libc++_shared.so",
        "82ffc20ba230bbdd031b27853d6cfaaa27079aabe6dd478cafd9b6fa866a35c2",
    ),
    (
        "libc.so",
        "421be2eaae5cd2c730048b4b8ea176d4287e21b126ead4075a52a9b9cc41e51e",
    ),
    (
        "libCoreADI.so",
        "b5b971cea0bbe828bdcfaf219fd91fc1e37cf8daee84001ef917d0b1c2b985ed",
    ),
    (
        "libCoreFoundation.so",
        "c5727cecfa18833a6828caf2072aa6a4edf39b73752597e4de35854ea9a71ce0",
    ),
    (
        "libCoreFP.so",
        "cc75fb416f3f03b283d16a22d2ffb130a03c830a6a66f291389472bae524b175",
    ),
    (
        "libCoreLSKD.so",
        "1c8e1b64f7e966c2f78ba2582a1ec30a0aff8ad7ef8221117853f34d9b7faa3b",
    ),
    (
        "libcurl.so",
        "922d6c70ab8a86a761046c70902d3d6c56b136fb2a3b21dbc5a4e3fe5f6130ae",
    ),
    (
        "libdaapkit.so",
        "74b0ffb8964c33017daf4b9a8f22fbcc398a4a49f1e81ee9541d4e909cf7278a",
    ),
    (
        "libdispatch.so",
        "7d360c1e81c6982b70b32bdc4e343fd586d727722fd6562df211aaf1955b0e2c",
    ),
    (
        "libicudata_sv_apple.so",
        "afe9021fd9fee67f1f2909f3bb603f0362e93be5ef761d4dee9812249b2aa0f0",
    ),
    (
        "libicui18n_sv_apple.so",
        "7ae2e3c0e78e54e94a2ce2d7f3efbb4375e2505769f4ebeb43f05ac7d344ff76",
    ),
    (
        "libicuuc_sv_apple.so",
        "cac055936358d0ea35021240a7a36a2110994f3c8883a47bb28fd2c634e6f069",
    ),
    (
        "liblog.so",
        "f312d563748c1e15cdc3ec3469b16331f7fdaa6ad9b922c7ccbbf1ad38840d02",
    ),
    (
        "libm.so",
        "0aa4a18dcc9ae8091de4e6636e143ff62e04c800bffafe2f1315427a33a62e84",
    ),
    (
        "libmedialibrarycore.so",
        "04888c3ee00b90b8af88c836c9b5e531bb1b52f56696ae7a0d6b6285f958f204",
    ),
    (
        "libmediaplatform.so",
        "96ec8f0a9bdd597534fb876d1945f153077d688826dcc7673807e113280d5203",
    ),
    (
        "libstdc++.so",
        "4d65dd2fe51ac841cb734ce198c6709d5dd2e76393964ac7a6ebc99306ff38d3",
    ),
    (
        "libstoreservicescore.so",
        "6238261363d7943f1a0a27116b52544831f3e295e8533a634641fe5b09d92c7e",
    ),
    (
        "libxml2.so",
        "41422a7384114f4a98fa7a09e019c9f2aec07c429d6d2ae4b63022b111325109",
    ),
    (
        "libz.so",
        "e953e12985e0d756445e49ace84bd7c0e25c48616d3a572b0037a4c920b38e22",
    ),
];

#[cfg(target_arch = "aarch64")]
include!("pins_aarch64.rs");

#[cfg(any(target_os = "android", fairplay_images))]
const OWN_FILES: [(&str, &[u8]); 0] = [];

#[cfg(target_os = "android")]
const FROM_THE_SYSTEM: [&str; 5] = ["libc.so", "liblog.so", "libm.so", "libstdc++.so", "libz.so"];

#[cfg(not(any(target_os = "android", fairplay_images)))]
const OWN_FILES: [(&str, &[u8]); 5] = [
    (
        "libhybris-core.so",
        include_bytes!(concat!(
            "../vendor/",
            env!("FAIRPLAY_ARCH"),
            "/libhybris-core.so"
        )),
    ),
    (
        "linker/q.so",
        include_bytes!(concat!("../vendor/", env!("FAIRPLAY_ARCH"), "/q.so")),
    ),
    (
        "lib64/libandroid.so",
        include_bytes!(concat!(env!("OUT_DIR"), "/libandroid.so")),
    ),
    (
        "lib64/libOpenSLES.so",
        include_bytes!(concat!(env!("OUT_DIR"), "/libOpenSLES.so")),
    ),
    (
        "lib64/libdl.so",
        include_bytes!(concat!(env!("OUT_DIR"), "/libdl.so")),
    ),
];

pub fn stage(data_dir: &Path) -> Result<PathBuf, String> {
    let root = data_dir.join("fairplay");
    for dir in ["runtime/linker", "runtime/lib64", "data", "session/mpl_db"] {
        std::fs::create_dir_all(root.join(dir))
            .map_err(|e| format!("{}: {e}", root.join(dir).display()))?;
    }
    for (name, bytes) in OWN_FILES {
        let path = root.join("runtime").join(name);
        if std::fs::read(&path).is_ok_and(|on_disk| on_disk == bytes) {
            continue;
        }
        write(&path, bytes)?;
    }

    if cfg!(fairplay_images) {
        return Ok(root);
    }
    let http: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .into();
    let lib64 = root.join("runtime/lib64");
    let mut missing = Vec::new();
    for (name, sum) in APPLE_LIBRARIES {
        #[cfg(target_os = "android")]
        if FROM_THE_SYSTEM.contains(&name) {
            continue;
        }
        if !verified(&lib64.join(name), sum) {
            missing.push((name, sum));
        }
    }
    for (name, sum) in missing {
        let url = format!("{SOURCE}/{name}");
        let bytes = http
            .get(&url)
            .call()
            .and_then(|mut response| {
                response
                    .body_mut()
                    .with_config()
                    .limit(64 << 20)
                    .read_to_vec()
            })
            .map_err(|e| format!("downloading {name}: {e}"))?;
        if digest(&bytes) != sum {
            return Err(format!(
                "{name} did not match its checksum; nothing was installed"
            ));
        }
        write(&lib64.join(name), &bytes)?;
    }
    Ok(root)
}

fn verified(path: &Path, sum: &str) -> bool {
    std::fs::read(path).is_ok_and(|bytes| digest(&bytes) == sum)
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_well_formed() {
        for (name, sum) in APPLE_LIBRARIES {
            assert!(name.ends_with(".so"), "{name}");
            assert_eq!(sum.len(), 64, "{name}");
            assert!(sum.bytes().all(|b| b.is_ascii_hexdigit()), "{name}");
        }
    }

    #[test]
    fn digest_matches_sha256sum() {
        assert_eq!(
            digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
