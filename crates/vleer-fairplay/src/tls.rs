use std::ffi::{CString, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

const VERIFY_PEER: c_int = 64;
const VERIFY_HOST: c_int = 81;
const PROXY_VERIFY_PEER: c_int = 248;
const PROXY_VERIFY_HOST: c_int = 249;
const CA_FILE: c_int = 10065;

const IGNORED: [c_int; 5] = [10065, 10097, 40309, 20108, 10246];

static BUNDLE: OnceLock<CString> = OnceLock::new();
static REAL: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn configure(dir: &Path) -> Result<(), String> {
    let path: PathBuf = dir.join("ca-bundle.pem");
    let mut pem = String::new();
    for certificate in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
        pem.push_str("-----BEGIN CERTIFICATE-----\n");
        let text = base64(certificate.as_ref());
        for line in text.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(line).expect("base64 is ascii"));
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
    }
    if std::fs::read_to_string(&path).is_ok_and(|on_disk| on_disk == pem) {
    } else {
        let part = path.with_extension("part");
        std::fs::write(&part, &pem).map_err(|e| format!("{}: {e}", part.display()))?;
        std::fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let text = path
        .to_str()
        .and_then(|text| CString::new(text).ok())
        .ok_or("the certificate bundle's path is not usable")?;
    let _ = BUNDLE.set(text);
    Ok(())
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0u32, |word, (at, byte)| {
            word | u32::from(*byte) << (16 - 8 * at)
        });
        for at in 0..4 {
            if at <= chunk.len() {
                out.push(ALPHABET[(word >> (18 - 6 * at) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub(crate) fn wrap(real: usize) -> usize {
    REAL.store(real, Ordering::Release);
    setopt as *const () as usize
}

#[cfg(target_vendor = "apple")]
type Real = unsafe extern "C" fn(*mut c_void, c_int, usize) -> c_int;

#[cfg(not(target_vendor = "apple"))]
type Real = unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int;

unsafe extern "C" fn setopt(handle: *mut c_void, option: c_int, value: usize) -> c_int {
    let real = REAL.load(Ordering::Acquire);
    if real == 0 {
        return 48;
    }
    let real: Real = unsafe { std::mem::transmute(real) };
    if IGNORED.contains(&option) {
        return 0;
    }
    match option {
        VERIFY_PEER => unsafe {
            let status = real(
                handle,
                CA_FILE,
                BUNDLE.get().map_or(0, |path| path.as_ptr() as usize),
            );
            let first = real(handle, VERIFY_PEER, 1usize);
            if status == 0 { first } else { status }
        },
        VERIFY_HOST => unsafe { real(handle, VERIFY_HOST, 2usize) },
        PROXY_VERIFY_PEER => unsafe { real(handle, PROXY_VERIFY_PEER, 1usize) },
        PROXY_VERIFY_HOST => unsafe { real(handle, PROXY_VERIFY_HOST, 2usize) },
        _ => unsafe { real(handle, option, value) },
    }
}

#[cfg(test)]
mod tests {
    use super::base64;

    #[test]
    fn encodes_like_rfc_4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
