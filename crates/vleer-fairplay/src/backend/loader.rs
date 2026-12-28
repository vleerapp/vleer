use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use libloading::os::unix::{Library, RTLD_GLOBAL, RTLD_NOW};

type AndroidDlOpen = unsafe extern "C" fn(*const c_char, c_int) -> *mut c_void;
type AndroidDlSym = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type AndroidDlError = unsafe extern "C" fn() -> *const c_char;
type Hook = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void;
type SetHook = unsafe extern "C" fn(Hook);

#[derive(Debug, Clone)]
pub struct Layout {
    pub runtime: PathBuf,
}

impl Layout {
    pub fn core(&self) -> PathBuf {
        self.runtime.join("libhybris-core.so")
    }

    fn linker(&self) -> PathBuf {
        self.runtime.join("linker")
    }

    fn lib64(&self) -> PathBuf {
        self.runtime.join("lib64")
    }
}

pub struct Android {
    dlsym: AndroidDlSym,
    dlerror: AndroidDlError,

    libraries: Vec<*mut c_void>,

    _hybris: Library,
}

unsafe impl Send for Android {}
unsafe impl Sync for Android {}

impl Android {
    pub fn load(layout: &Layout) -> Result<Android, String> {
        unsafe { point_android_at(layout) };

        let hybris = unsafe { Library::open(Some(&layout.core()), RTLD_NOW | RTLD_GLOBAL) }
            .map_err(|e| format!("could not load the FairPlay loader: {e}"))?;

        let (dlopen, dlsym, dlerror, set_hook) = unsafe {
            (
                export::<AndroidDlOpen>(&hybris, b"android_dlopen")?,
                export::<AndroidDlSym>(&hybris, b"android_dlsym")?,
                export::<AndroidDlError>(&hybris, b"android_dlerror")?,
                export::<SetHook>(&hybris, b"hybris_set_hook_callback")?,
            )
        };

        unsafe { set_hook(hook) };

        let mut loader = Android {
            dlsym,
            dlerror,
            libraries: Vec::new(),
            _hybris: hybris,
        };
        let open = |name: &CStr, flags| unsafe { dlopen(name.as_ptr(), flags) };

        let corefp = open(c"libCoreFP.so", RTLD_NOW);
        if !corefp.is_null() {
            loader.libraries.push(corefp);
        }
        for name in ["libstoreservicescore.so", "libandroidappmusic.so"] {
            open(
                &CString::new(name).expect("fixed name"),
                RTLD_NOW | RTLD_GLOBAL,
            );
        }
        for name in ["libdl.so", "libc.so", "libm.so"] {
            let _ = open(&path(&layout.lib64(), name)?, RTLD_NOW | RTLD_GLOBAL);
        }
        for name in ["libstoreservicescore.so", "libandroidappmusic.so"] {
            let handle = open(&path(&layout.lib64(), name)?, RTLD_NOW | RTLD_GLOBAL);
            if handle.is_null() {
                return Err(format!("could not load {name}: {}", loader.last_error()));
            }
            loader.libraries.push(handle);
        }
        Ok(loader)
    }

    fn last_error(&self) -> String {
        unsafe {
            let text = (self.dlerror)();
            if text.is_null() {
                "unknown error".to_owned()
            } else {
                CStr::from_ptr(text).to_string_lossy().into_owned()
            }
        }
    }

    pub unsafe fn symbol(&self, name: &CStr) -> Result<*mut c_void, String> {
        self.libraries
            .iter()
            .map(|handle| unsafe { (self.dlsym)(*handle, name.as_ptr()) })
            .find(|address| !address.is_null())
            .ok_or_else(|| {
                format!(
                    "Apple's libraries have no {}; set up Apple Music playback again",
                    name.to_string_lossy()
                )
            })
    }
}

unsafe extern "C" {
    fn vleer_fp_log_write();
    fn vleer_fp_log_print();
    fn vleer_fp_log_vprint();
    fn vleer_fp_log_buf_write();
    fn vleer_fp_log_buf_print();
    fn vleer_fp_log_loggable();
}

unsafe extern "C" fn hook(symbol: *const c_char, _requester: *const c_char) -> *mut c_void {
    if symbol.is_null() {
        return std::ptr::null_mut();
    }

    match unsafe { CStr::from_ptr(symbol) }.to_bytes() {
        b"__register_atfork" => skip_atfork as *mut c_void,
        b"__memchr_chk" => memchr_checked as *mut c_void,
        b"__android_log_write" => vleer_fp_log_write as *mut c_void,
        b"__android_log_print" => vleer_fp_log_print as *mut c_void,
        b"__android_log_vprint" => vleer_fp_log_vprint as *mut c_void,
        b"__android_log_buf_write" => vleer_fp_log_buf_write as *mut c_void,
        b"__android_log_buf_print" => vleer_fp_log_buf_print as *mut c_void,
        b"__android_log_is_loggable" => vleer_fp_log_loggable as *mut c_void,
        b"getaddrinfo" => crate::dns::getaddrinfo as *mut c_void,
        b"freeaddrinfo" => crate::dns::freeaddrinfo as *mut c_void,
        _ => std::ptr::null_mut(),
    }
}

unsafe extern "C" fn skip_atfork(
    _prepare: *const c_void,
    _parent: *const c_void,
    _child: *const c_void,
    _owner: *const c_void,
) -> c_int {
    0
}

unsafe extern "C" fn memchr_checked(
    haystack: *const c_void,
    needle: c_int,
    len: usize,
    _buffer_len: usize,
) -> *mut c_void {
    unsafe { libc::memchr(haystack, needle, len) }
}

unsafe fn point_android_at(layout: &Layout) {
    let set = |key: &str, value: PathBuf, force: bool| {
        if force || std::env::var_os(key).is_none() {
            unsafe { std::env::set_var(key, value) };
        }
    };
    set("HYBRIS_LINKER_DIR", layout.linker(), true);
    set("HYBRIS_LD_LIBRARY_PATH", layout.lib64(), true);
    set("HYBRIS_ANDROID_LIB64", layout.lib64(), true);
    set("ANDROID_ROOT", layout.runtime.clone(), false);
    set(
        "ANDROID_DATA",
        layout
            .runtime
            .parent()
            .unwrap_or(Path::new(""))
            .join("data"),
        false,
    );
    set("ANDROID_DNS_MODE", PathBuf::from("local"), true);
}

fn path(dir: &Path, name: &str) -> Result<CString, String> {
    CString::new(dir.join(name).as_os_str().as_bytes())
        .map_err(|_| "the FairPlay directory contains a NUL byte".to_owned())
}

unsafe fn export<T: Copy>(library: &Library, name: &[u8]) -> Result<T, String> {
    let mut name = name.to_vec();
    name.push(0);

    unsafe { library.get::<T>(name.as_slice()) }
        .map(|symbol| *symbol)
        .map_err(|e| format!("libhybris: {e}"))
}
