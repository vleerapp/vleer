use std::ffi::{CStr, c_char, c_int, c_long, c_void};

use super::{android_errno, checked, errno_location, host_errno, log, refuse, set_errno, table};

fn thread_id() -> c_int {
    #[cfg(target_vendor = "apple")]
    unsafe {
        let mut id = 0u64;
        libc::pthread_threadid_np(libc::pthread_self(), &mut id);
        id as c_int
    }
    #[cfg(not(target_vendor = "apple"))]
    unsafe {
        libc::gettid()
    }
}

unsafe extern "C" fn gettid() -> c_int {
    thread_id()
}

fn random(out: *mut u8, length: usize) -> bool {
    (0..length)
        .step_by(256)
        .all(|at| unsafe { libc::getentropy(out.add(at).cast(), (length - at).min(256)) == 0 })
}

unsafe extern "C" fn getentropy(out: *mut u8, length: usize) -> c_int {
    if length > 256 {
        set_errno(5);
        return -1;
    }
    checked(unsafe { libc::getentropy(out.cast(), length) })
}

unsafe extern "C" fn arc4random() -> u32 {
    let mut value = 0u32;
    if !random((&raw mut value).cast(), 4) {
        std::process::abort();
    }
    value
}

unsafe extern "C" fn syscall(number: c_long, first: usize, second: usize) -> c_long {
    match number {
        178 => c_long::from(thread_id()),
        278 if random(first as *mut u8, second) => second as c_long,
        _ => {
            log(format_args!("system call {number}"));
            set_errno(38);
            -1
        }
    }
}

pub(in super::super) unsafe extern "C" fn syscall_handler(
    number: u64,
    arguments: *const u64,
) -> i64 {
    match number {
        169 => {
            let time = unsafe { *arguments } as *mut libc::timeval;
            if unsafe { libc::gettimeofday(time, std::ptr::null_mut()) } == 0 {
                0
            } else {
                -i64::from(android_errno(host_errno()))
            }
        }
        _ => {
            log(format_args!("system call {number}"));
            -38
        }
    }
}

fn host_clock(android: c_int) -> libc::clockid_t {
    match android {
        0 | 5 => libc::CLOCK_REALTIME,
        2 => libc::CLOCK_PROCESS_CPUTIME_ID,
        3 => libc::CLOCK_THREAD_CPUTIME_ID,
        _ => libc::CLOCK_MONOTONIC,
    }
}

unsafe extern "C" fn clock_gettime(clock: c_int, out: *mut libc::timespec) -> c_int {
    checked(unsafe { libc::clock_gettime(host_clock(clock), out) })
}

unsafe extern "C" fn clock_getres(clock: c_int, out: *mut libc::timespec) -> c_int {
    checked(unsafe { libc::clock_getres(host_clock(clock), out) })
}

unsafe extern "C" fn nanosleep(wanted: *const libc::timespec, left: *mut libc::timespec) -> c_int {
    checked(unsafe { libc::nanosleep(wanted, left) })
}

unsafe extern "C" fn usleep(micros: u32) -> c_int {
    checked(unsafe { libc::usleep(micros) })
}

unsafe extern "C" fn gethostname(out: *mut c_char, length: usize) -> c_int {
    checked(unsafe { libc::gethostname(out, length as _) })
}

unsafe extern "C" fn sysconf(name: c_int) -> c_long {
    let host = match name {
        0x0 => libc::_SC_ARG_MAX,
        0x6 => libc::_SC_CLK_TCK,
        0xb => libc::_SC_OPEN_MAX,
        0x26 => libc::_SC_IOV_MAX,
        0x27 | 0x28 => libc::_SC_PAGESIZE,
        0x48 => libc::_SC_GETPW_R_SIZE_MAX,
        0x4c => libc::_SC_THREAD_STACK_MIN,
        0x60 => libc::_SC_NPROCESSORS_CONF,
        0x61 => libc::_SC_NPROCESSORS_ONLN,
        0x62 => libc::_SC_PHYS_PAGES,
        0x6f => libc::_SC_HOST_NAME_MAX,
        _ => {
            set_errno(22);
            return -1;
        }
    };
    unsafe { libc::sysconf(host) }
}

unsafe extern "C" fn system_property(_: *const c_char, value: *mut c_char) -> c_int {
    unsafe { *value = 0 };
    0
}

unsafe extern "C" fn no_op() -> c_int {
    0
}

unsafe extern "C" fn memrchr(haystack: *const u8, needle: c_int, length: usize) -> *const u8 {
    let bytes = unsafe { std::slice::from_raw_parts(haystack, length) };
    match bytes.iter().rposition(|&byte| byte == needle as u8) {
        Some(at) => unsafe { haystack.add(at) },
        None => std::ptr::null(),
    }
}

unsafe extern "C" fn memalign(alignment: usize, size: usize) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    match unsafe { libc::posix_memalign(&mut out, alignment.max(size_of::<usize>()), size) } {
        0 => out,
        error => {
            set_errno(android_errno(error));
            std::ptr::null_mut()
        }
    }
}

unsafe extern "C" fn posix_memalign(out: *mut *mut c_void, alignment: usize, size: usize) -> c_int {
    android_errno(unsafe { libc::posix_memalign(out, alignment, size) })
}

unsafe extern "C" fn usable_size(pointer: *mut c_void) -> usize {
    #[cfg(target_vendor = "apple")]
    unsafe {
        libc::malloc_size(pointer)
    }
    #[cfg(not(target_vendor = "apple"))]
    unsafe {
        libc::malloc_usable_size(pointer)
    }
}

fn die(what: &str) -> ! {
    eprintln!("Apple's libraries stopped: {what}");
    unsafe { libc::abort() }
}

unsafe extern "C" fn stack_smashed() {
    die("the stack was overwritten")
}

unsafe extern "C" fn assertion(file: *const c_char, line: c_int, message: *const c_char) {
    let text = |pointer: *const c_char| unsafe { CStr::from_ptr(pointer) }.to_string_lossy();
    die(&format!("{}:{line}: {}", text(file), text(message)))
}

unsafe extern "C" fn checked_strlen(text: *const c_char, _size: usize) -> usize {
    unsafe { libc::strlen(text) }
}

unsafe extern "C" fn checked_memmove(
    to: *mut c_void,
    from: *const c_void,
    length: usize,
    size: usize,
) -> *mut c_void {
    if length > size {
        die("a copy ran past its buffer");
    }
    unsafe { libc::memmove(to, from, length) }
}

unsafe extern "C" fn program_name() -> *const c_char {
    c"vleer".as_ptr()
}

unsafe extern "C" fn eventfd(_initial: u32, flags: c_int) -> c_int {
    let mut ends = [0; 2];
    if checked(unsafe { libc::pipe(ends.as_mut_ptr()) }) != 0 {
        return -1;
    }
    for end in ends {
        unsafe {
            if flags & 0o4000 != 0 {
                libc::fcntl(end, libc::F_SETFL, libc::O_NONBLOCK);
            }
            libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    unsafe { libc::close(ends[1]) };
    ends[0]
}

macro_rules! unsupported {
    ($($name:ident)*) => {
        $(unsafe extern "C" fn $name() -> c_int {
            refuse(stringify!($name))
        })*
    };
}

unsupported! {
    epoll_create epoll_ctl epoll_wait eventfd_read eventfd_write timerfd_create timerfd_settime
    signalfd sigsuspend fork execl waitpid kill tcgetattr tcsetattr sysinfo getopt_long
}

unsafe extern "C" fn signal(number: c_int, handler: usize) -> usize {
    if number == 13 && handler == libc::SIG_IGN {
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    }
    0
}

unsafe extern "C" fn set_empty(set: *mut u64) -> c_int {
    unsafe { *set = 0 };
    0
}

unsafe extern "C" fn set_full(set: *mut u64) -> c_int {
    unsafe { *set = u64::MAX };
    0
}

unsafe extern "C" fn set_add(set: *mut u64, number: c_int) -> c_int {
    unsafe { *set |= 1u64.wrapping_shl(number as u32 - 1) };
    0
}

unsafe extern "C" fn set_remove(set: *mut u64, number: c_int) -> c_int {
    unsafe { *set &= !1u64.wrapping_shl(number as u32 - 1) };
    0
}

unsafe extern "C" fn set_contains(set: *const u64, number: c_int) -> c_int {
    unsafe { (*set & 1u64.wrapping_shl(number as u32 - 1) != 0) as c_int }
}

static mut OPTION_ARGUMENT: *mut c_char = std::ptr::null_mut();
static mut ZONE_OFFSET: c_long = 0;

struct Names(#[allow(dead_code)] [*const c_char; 2]);
unsafe impl Sync for Names {}
static ZONE_NAMES: Names = Names([c"UTC".as_ptr(), c"UTC".as_ptr()]);

pub(super) fn lookup(name: &str) -> Option<*const c_void> {
    match name {
        "optarg" => return Some((&raw const OPTION_ARGUMENT).cast()),
        "timezone" => return Some((&raw const ZONE_OFFSET).cast()),
        "tzname" => return Some((&raw const ZONE_NAMES).cast()),
        _ => {}
    }
    table!(name, {
        "__errno" => errno_location,
        "gettid" => gettid,
        "getentropy" => getentropy,
        "arc4random" => arc4random,
        "syscall" => syscall,
        "clock_gettime" => clock_gettime,
        "clock_getres" => clock_getres,
        "nanosleep" => nanosleep,
        "usleep" => usleep,
        "gethostname" => gethostname,
        "sysconf" => sysconf,
        "__system_property_get" => system_property,
        "__cxa_atexit" => no_op,
        "__cxa_finalize" => no_op,
        "android_set_abort_message" => no_op,
        "openlog" => no_op,
        "closelog" => no_op,
        "memrchr" => memrchr,
        "memalign" => memalign,
        "posix_memalign" => posix_memalign,
        "malloc_usable_size" => usable_size,
        "__stack_chk_fail" => stack_smashed,
        "__assert2" => assertion,
        "__strlen_chk" => checked_strlen,
        "__memmove_chk" => checked_memmove,
        "getprogname" => program_name,
        "eventfd" => eventfd,
        "epoll_create" => epoll_create,
        "epoll_ctl" => epoll_ctl,
        "epoll_wait" => epoll_wait,
        "eventfd_read" => eventfd_read,
        "eventfd_write" => eventfd_write,
        "timerfd_create" => timerfd_create,
        "timerfd_settime" => timerfd_settime,
        "signalfd" => signalfd,
        "sigsuspend" => sigsuspend,
        "fork" => fork,
        "execl" => execl,
        "waitpid" => waitpid,
        "kill" => kill,
        "tcgetattr" => tcgetattr,
        "tcsetattr" => tcsetattr,
        "sysinfo" => sysinfo,
        "getopt_long" => getopt_long,
        "signal" => signal,
        "sigaction" => no_op,
        "sigemptyset" => set_empty,
        "sigfillset" => set_full,
        "sigaddset" => set_add,
        "sigdelset" => set_remove,
        "sigismember" => set_contains,
    })
}
