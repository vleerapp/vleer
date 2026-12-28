mod files;
mod format;
mod net;
mod system;
mod text;
mod thread;

use std::cell::Cell;
use std::ffi::{c_int, c_void};

pub(super) use system::syscall_handler;

pub(super) fn lookup(name: &str) -> Option<*const c_void> {
    files::lookup(name)
        .or_else(|| net::lookup(name))
        .or_else(|| thread::lookup(name))
        .or_else(|| text::lookup(name))
        .or_else(|| format::lookup(name))
        .or_else(|| system::lookup(name))
        .or_else(|| host(name))
}

macro_rules! table {
    ($name:expr, { $($symbol:literal => $function:path,)* }) => {
        match $name {
            $($symbol => Some($function as *const () as *const std::ffi::c_void),)*
            _ => None,
        }
    };
}
pub(super) use table;

macro_rules! host {
    ($($name:ident)*) => {
        #[allow(clashing_extern_declarations, invalid_runtime_symbol_definitions, suspicious_runtime_symbol_definitions, unknown_lints)]
        mod symbols {
            unsafe extern "C" {
                $(pub fn $name();)*
            }
        }

        fn host(name: &str) -> Option<*const c_void> {
            $(if name == stringify!($name) {
                return Some(symbols::$name as *const () as *const c_void);
            })*
            None
        }
    };
}

host! {
    memchr memcmp memcpy memmem memmove memset
    strcasecmp strcat strchr strcmp strcoll strcpy strcspn strdup strlen strncasecmp strncat
    strncmp strncpy strnlen strpbrk strrchr strspn strstr strtok strtok_r strxfrm strlcat strlcpy
    abs labs llabs acos asin atan atan2 atan2f cos exp fmod log log10 log10f lroundf modf pow powf
    scalbn sin sqrt sqrtf tan
    atof atoi atol atoll bsearch qsort rand rand_r calloc free malloc realloc abort exit getenv
    isalnum isalpha isdigit isgraph islower isprint isspace isupper isxdigit tolower toupper
    iswalpha iswblank iswcntrl iswdigit iswlower iswprint iswpunct iswspace iswupper iswxdigit
    towlower towupper
    wcscoll wcslen wcstod wcstof wcsxfrm wmemchr wmemcmp wmemcpy wmemmove wmemset
    gmtime gmtime_r localtime localtime_r mktime ctime strftime tzset time gettimeofday
    getpid getuid geteuid getgid getegid getpagesize sched_yield sleep
    crc32 deflate deflateEnd deflateInit2_ inflate inflateEnd inflateInit2_ inflateInit_ gzclose
    gzdirect gzdopen gzopen gzread gzwrite zlibVersion
}

use libz_sys as _;

thread_local! {
    static ERRNO: Cell<c_int> = const { Cell::new(0) };
}

pub(super) unsafe extern "C" fn errno_location() -> *mut c_int {
    ERRNO.with(Cell::as_ptr)
}

pub(super) fn set_errno(android: c_int) {
    ERRNO.with(|errno| errno.set(android));
}

fn host_errno_location() -> *mut c_int {
    #[cfg(target_vendor = "apple")]
    unsafe {
        libc::__error()
    }
    #[cfg(not(target_vendor = "apple"))]
    unsafe {
        libc::__errno_location()
    }
}

pub(super) fn host_errno() -> c_int {
    unsafe { *host_errno_location() }
}

pub(super) fn clear_host_errno() {
    unsafe { *host_errno_location() = 0 };
}

macro_rules! errnos {
    ($($name:ident = $android:literal,)*) => {
        pub(super) fn android_errno(host: c_int) -> c_int {
            $(if host == libc::$name {
                return $android;
            })*
            host
        }

        pub(super) fn host_errno_for(android: c_int) -> c_int {
            match android {
                $($android => libc::$name,)*
                other => other,
            }
        }
    };
}

errnos! {
    EPERM = 1, ENOENT = 2, ESRCH = 3, EINTR = 4, EIO = 5, ENXIO = 6, E2BIG = 7, ENOEXEC = 8,
    EBADF = 9, ECHILD = 10, EAGAIN = 11, ENOMEM = 12, EACCES = 13, EFAULT = 14, ENOTBLK = 15,
    EBUSY = 16, EEXIST = 17, EXDEV = 18, ENODEV = 19, ENOTDIR = 20, EISDIR = 21, EINVAL = 22,
    ENFILE = 23, EMFILE = 24, ENOTTY = 25, ETXTBSY = 26, EFBIG = 27, ENOSPC = 28, ESPIPE = 29,
    EROFS = 30, EMLINK = 31, EPIPE = 32, EDOM = 33, ERANGE = 34, EDEADLK = 35, ENAMETOOLONG = 36,
    ENOLCK = 37, ENOSYS = 38, ENOTEMPTY = 39, ELOOP = 40, ENOMSG = 42, EIDRM = 43, ENOSTR = 60,
    ENODATA = 61, ETIME = 62, EOVERFLOW = 75, EILSEQ = 84, ENOTSOCK = 88, EDESTADDRREQ = 89,
    EMSGSIZE = 90, EPROTOTYPE = 91, ENOPROTOOPT = 92, EPROTONOSUPPORT = 93,
    ESOCKTNOSUPPORT = 94, EOPNOTSUPP = 95, EPFNOSUPPORT = 96, EAFNOSUPPORT = 97, EADDRINUSE = 98,
    EADDRNOTAVAIL = 99, ENETDOWN = 100, ENETUNREACH = 101, ENETRESET = 102, ECONNABORTED = 103,
    ECONNRESET = 104, ENOBUFS = 105, EISCONN = 106, ENOTCONN = 107, ESHUTDOWN = 108,
    ETOOMANYREFS = 109, ETIMEDOUT = 110, ECONNREFUSED = 111, EHOSTDOWN = 112, EHOSTUNREACH = 113,
    EALREADY = 114, EINPROGRESS = 115, ESTALE = 116, EDQUOT = 122, ECANCELED = 125,
}

pub(super) fn checked<T: Failure>(result: T) -> T {
    if result.failed() {
        set_errno(android_errno(host_errno()));
    }
    result
}

pub(super) trait Failure {
    fn failed(&self) -> bool;
}

impl Failure for i32 {
    fn failed(&self) -> bool {
        *self == -1
    }
}

impl Failure for i64 {
    fn failed(&self) -> bool {
        *self == -1
    }
}

impl Failure for isize {
    fn failed(&self) -> bool {
        *self == -1
    }
}

impl<T> Failure for *mut T {
    fn failed(&self) -> bool {
        self.is_null()
    }
}

pub(super) fn refuse(what: &str) -> c_int {
    log(format_args!("{what} is not supported here"));
    set_errno(38);
    -1
}

pub(super) fn logging() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("VLEER_FAIRPLAY_LOG")
            .is_some_and(|value| value != "0" && !value.is_empty())
    })
}

pub(super) fn log(message: std::fmt::Arguments<'_>) {
    if logging() {
        eprintln!("[fairplay] {message}");
    }
}
