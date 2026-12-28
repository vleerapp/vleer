use std::ffi::{c_char, c_int, c_long, c_void};

use super::{android_errno, checked, host_errno, refuse, set_errno, table};

const OPEN_FLAGS: [(c_int, c_int); 10] = [
    (0o100, libc::O_CREAT),
    (0o200, libc::O_EXCL),
    (0o400, libc::O_NOCTTY),
    (0o1000, libc::O_TRUNC),
    (0o2000, libc::O_APPEND),
    (0o4000, libc::O_NONBLOCK),
    (0o10000, libc::O_DSYNC),
    (0o40000, libc::O_DIRECTORY),
    (0o100000, libc::O_NOFOLLOW),
    (0o2000000, libc::O_CLOEXEC),
];

pub(super) fn host_open_flags(android: c_int) -> c_int {
    OPEN_FLAGS
        .iter()
        .filter(|(bit, _)| android & bit != 0)
        .fold(android & 3, |flags, (_, host)| flags | host)
}

fn android_open_flags(host: c_int) -> c_int {
    OPEN_FLAGS
        .iter()
        .filter(|(_, bit)| host & bit == *bit)
        .fold(host & 3, |flags, (android, _)| flags | android)
}

unsafe extern "C" fn open(path: *const c_char, flags: c_int, mode: u32) -> c_int {
    checked(unsafe { libc::open(path, host_open_flags(flags), mode as libc::c_uint) })
}

unsafe extern "C" fn open_checked(path: *const c_char, flags: c_int) -> c_int {
    unsafe { open(path, flags, 0) }
}

macro_rules! passed {
    ($($name:ident = $host:ident($($arg:ident: $type:ty),*) -> $result:ty;)*) => {
        $(unsafe extern "C" fn $name($($arg: $type),*) -> $result {
            checked(unsafe { libc::$host($($arg as _),*) } as $result)
        })*
    };
}

passed! {
    close = close(fd: c_int) -> c_int;
    dup = dup(fd: c_int) -> c_int;
    dup2 = dup2(fd: c_int, to: c_int) -> c_int;
    fsync = fsync(fd: c_int) -> c_int;
    ftruncate = ftruncate(fd: c_int, length: i64) -> c_int;
    truncate = truncate(path: *const c_char, length: i64) -> c_int;
    lseek = lseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    read = read(fd: c_int, buffer: *mut c_void, length: usize) -> isize;
    write = write(fd: c_int, buffer: *const c_void, length: usize) -> isize;
    pread = pread(fd: c_int, buffer: *mut c_void, length: usize, offset: i64) -> isize;
    pwrite = pwrite(fd: c_int, buffer: *const c_void, length: usize, offset: i64) -> isize;
    unlink = unlink(path: *const c_char) -> c_int;
    rmdir = rmdir(path: *const c_char) -> c_int;
    rename = rename(from: *const c_char, to: *const c_char) -> c_int;
    link = link(from: *const c_char, to: *const c_char) -> c_int;
    symlink = symlink(from: *const c_char, to: *const c_char) -> c_int;
    readlink = readlink(path: *const c_char, buffer: *mut c_char, length: usize) -> isize;
    getcwd = getcwd(buffer: *mut c_char, length: usize) -> *mut c_char;
    chmod = chmod(path: *const c_char, mode: u32) -> c_int;
    fchmod = fchmod(fd: c_int, mode: u32) -> c_int;
    fchown = fchown(fd: c_int, owner: u32, group: u32) -> c_int;
    access = access(path: *const c_char, mode: c_int) -> c_int;
    mkdir = mkdir(path: *const c_char, mode: u32) -> c_int;
    utimes = utimes(path: *const c_char, times: *const libc::timeval) -> c_int;
    flock = flock(fd: c_int, operation: c_int) -> c_int;
    mkdtemp = mkdtemp(template: *mut c_char) -> *mut c_char;
    mprotect = mprotect(address: *mut c_void, length: usize, protection: c_int) -> c_int;
    munmap = munmap(address: *mut c_void, length: usize) -> c_int;
    mlock = mlock(address: *const c_void, length: usize) -> c_int;
}

unsafe extern "C" fn read_checked(
    fd: c_int,
    buffer: *mut c_void,
    length: usize,
    _buffer_length: usize,
) -> isize {
    unsafe { read(fd, buffer, length) }
}

unsafe extern "C" fn umask(mode: u32) -> u32 {
    u32::from(unsafe { libc::umask(mode as libc::mode_t) })
}

unsafe extern "C" fn mktemp(template: *mut c_char) -> *mut c_char {
    let fd = unsafe { libc::mkstemp(template) };
    if fd >= 0 {
        unsafe {
            libc::close(fd);
            libc::unlink(template);
        }
    } else {
        unsafe { *template = 0 };
    }
    template
}

unsafe extern "C" fn mmap(
    address: *mut c_void,
    length: usize,
    protection: c_int,
    flags: c_int,
    fd: c_int,
    offset: i64,
) -> *mut c_void {
    let mut host = flags & 0x13;
    if flags & 0x20 != 0 {
        host |= libc::MAP_ANON;
    }
    let mapped =
        unsafe { libc::mmap(address, length, protection, host, fd, offset as libc::off_t) };
    if mapped == libc::MAP_FAILED {
        set_errno(android_errno(host_errno()));
    }
    mapped
}

unsafe extern "C" fn mremap() -> *mut c_void {
    set_errno(12);
    libc::MAP_FAILED
}

unsafe extern "C" fn madvise(address: *mut c_void, length: usize, advice: c_int) -> c_int {
    if !(0..=4).contains(&advice) {
        return 0;
    }
    checked(unsafe { libc::madvise(address, length, advice) })
}

unsafe extern "C" fn advise_file(_: c_int, _: i64, _: i64, _: c_int) -> c_int {
    0
}

#[repr(C)]
struct Stat {
    dev: u64,
    ino: u64,
    mode: u32,
    nlink: u32,
    uid: u32,
    gid: u32,
    rdev: u64,
    pad1: u64,
    size: i64,
    blksize: i32,
    pad2: i32,
    blocks: i64,
    atime: [i64; 2],
    mtime: [i64; 2],
    ctime: [i64; 2],
    unused: [u32; 2],
}

unsafe fn fill(out: *mut Stat, host: &libc::stat) {
    unsafe {
        out.write(Stat {
            dev: host.st_dev as u64,
            ino: host.st_ino as u64,
            mode: host.st_mode as u32,
            nlink: host.st_nlink as u32,
            uid: host.st_uid,
            gid: host.st_gid,
            rdev: host.st_rdev as u64,
            pad1: 0,
            size: host.st_size as i64,
            blksize: host.st_blksize as i32,
            pad2: 0,
            blocks: host.st_blocks as i64,
            atime: [host.st_atime as i64, host.st_atime_nsec as i64],
            mtime: [host.st_mtime as i64, host.st_mtime_nsec as i64],
            ctime: [host.st_ctime as i64, host.st_ctime_nsec as i64],
            unused: [0; 2],
        });
    }
}

macro_rules! stats {
    ($($name:ident = $host:ident($from:ident: $type:ty);)*) => {
        $(unsafe extern "C" fn $name($from: $type, out: *mut Stat) -> c_int {
            let mut host: libc::stat = unsafe { std::mem::zeroed() };
            let status = checked(unsafe { libc::$host($from, &mut host) });
            if status == 0 {
                unsafe { fill(out, &host) };
            }
            status
        })*
    };
}

stats! {
    stat = stat(path: *const c_char);
    lstat = lstat(path: *const c_char);
    fstat = fstat(fd: c_int);
}

#[repr(C)]
struct Flock {
    kind: i16,
    whence: i16,
    start: i64,
    length: i64,
    pid: i32,
}

const LOCK_KINDS: [(i16, i16); 3] = [
    (0, libc::F_RDLCK as i16),
    (1, libc::F_WRLCK as i16),
    (2, libc::F_UNLCK as i16),
];

unsafe extern "C" fn fcntl(fd: c_int, command: c_int, argument: usize) -> c_int {
    let value = argument as c_int;
    let host = match command {
        0 => libc::F_DUPFD,
        1 => libc::F_GETFD,
        2 => libc::F_SETFD,
        3 => libc::F_GETFL,
        4 => libc::F_SETFL,
        5 => libc::F_GETLK,
        6 => libc::F_SETLK,
        7 => libc::F_SETLKW,
        1030 => libc::F_DUPFD_CLOEXEC,
        _ => return refuse("this fcntl command"),
    };
    match command {
        3 => {
            let flags = checked(unsafe { libc::fcntl(fd, host) });
            if flags < 0 {
                flags
            } else {
                android_open_flags(flags)
            }
        }
        4 => checked(unsafe { libc::fcntl(fd, host, host_open_flags(value)) }),
        5..=7 => {
            let lock = unsafe { &mut *(argument as *mut Flock) };
            let mut ours: libc::flock = unsafe { std::mem::zeroed() };
            ours.l_type = LOCK_KINDS
                .iter()
                .find(|(android, _)| *android == lock.kind)
                .map_or(lock.kind, |(_, host)| *host);
            ours.l_whence = lock.whence;
            ours.l_start = lock.start as _;
            ours.l_len = lock.length as _;
            ours.l_pid = lock.pid;
            let status = checked(unsafe { libc::fcntl(fd, host, &mut ours) });
            if status == 0 && command == 5 {
                lock.kind = LOCK_KINDS
                    .iter()
                    .find(|(_, host)| *host == ours.l_type)
                    .map_or(ours.l_type, |(android, _)| *android);
                lock.whence = ours.l_whence;
                lock.start = ours.l_start as i64;
                lock.length = ours.l_len as i64;
                lock.pid = ours.l_pid;
            }
            status
        }
        _ => checked(unsafe { libc::fcntl(fd, host, value) }),
    }
}

unsafe extern "C" fn ioctl(fd: c_int, request: c_int, argument: *mut c_void) -> c_int {
    let host = match request {
        0x5421 => libc::FIONBIO,
        0x541b => libc::FIONREAD,
        _ => {
            super::log(format_args!("ioctl {request:#x}"));
            return refuse("this ioctl request");
        }
    };
    checked(unsafe { libc::ioctl(fd, host as _, argument) })
}

const STREAM_SIZE: usize = 152;

static mut STANDARD_STREAMS: [u8; 3 * STREAM_SIZE] = [0; 3 * STREAM_SIZE];

#[cfg(target_vendor = "apple")]
unsafe extern "C" {
    #[link_name = "__stdinp"]
    static HOST_STDIN: *mut libc::FILE;
    #[link_name = "__stdoutp"]
    static HOST_STDOUT: *mut libc::FILE;
    #[link_name = "__stderrp"]
    static HOST_STDERR: *mut libc::FILE;
}

#[cfg(not(target_vendor = "apple"))]
unsafe extern "C" {
    #[link_name = "stdin"]
    static HOST_STDIN: *mut libc::FILE;
    #[link_name = "stdout"]
    static HOST_STDOUT: *mut libc::FILE;
    #[link_name = "stderr"]
    static HOST_STDERR: *mut libc::FILE;
}

pub(super) fn host_file(file: *mut c_void) -> *mut libc::FILE {
    let offset = (file as usize).wrapping_sub(&raw const STANDARD_STREAMS as usize);
    if offset >= 3 * STREAM_SIZE {
        return file.cast();
    }
    unsafe {
        match offset / STREAM_SIZE {
            0 => HOST_STDIN,
            1 => HOST_STDOUT,
            _ => HOST_STDERR,
        }
    }
}

macro_rules! streams {
    ($($name:ident = $host:ident($($arg:ident: $type:ty),*) -> $result:ty;)*) => {
        $(unsafe extern "C" fn $name(file: *mut c_void $(, $arg: $type)*) -> $result {
            unsafe { libc::$host(host_file(file) $(, $arg as _)*) as $result }
        })*
    };
}

streams! {
    clearerr = clearerr() -> ();
    fclose = fclose() -> c_int;
    feof = feof() -> c_int;
    ferror = ferror() -> c_int;
    fileno = fileno() -> c_int;
    fseek = fseek(offset: c_long, whence: c_int) -> c_int;
    fseeko = fseeko(offset: i64, whence: c_int) -> c_int;
    ftell = ftell() -> c_long;
    ftello = ftello() -> i64;
    rewind = rewind() -> ();
    setbuf = setbuf(buffer: *mut c_char) -> ();
    setvbuf = setvbuf(buffer: *mut c_char, mode: c_int, size: usize) -> c_int;
}

unsafe extern "C" fn fflush(file: *mut c_void) -> c_int {
    unsafe { libc::fflush(host_file(file)) }
}

unsafe extern "C" fn fgets(buffer: *mut c_char, size: c_int, file: *mut c_void) -> *mut c_char {
    unsafe { libc::fgets(buffer, size, host_file(file)) }
}

unsafe extern "C" fn fputc(value: c_int, file: *mut c_void) -> c_int {
    unsafe { libc::fputc(value, host_file(file)) }
}

unsafe extern "C" fn fputs(text: *const c_char, file: *mut c_void) -> c_int {
    unsafe { libc::fputs(text, host_file(file)) }
}

unsafe extern "C" fn getc(file: *mut c_void) -> c_int {
    unsafe { libc::fgetc(host_file(file)) }
}

unsafe extern "C" fn ungetc(value: c_int, file: *mut c_void) -> c_int {
    unsafe { libc::ungetc(value, host_file(file)) }
}

unsafe extern "C" fn fread(
    buffer: *mut c_void,
    size: usize,
    count: usize,
    file: *mut c_void,
) -> usize {
    unsafe { libc::fread(buffer, size, count, host_file(file)) }
}

unsafe extern "C" fn fwrite(
    buffer: *const c_void,
    size: usize,
    count: usize,
    file: *mut c_void,
) -> usize {
    unsafe { libc::fwrite(buffer, size, count, host_file(file)) }
}

unsafe extern "C" fn fopen(path: *const c_char, mode: *const c_char) -> *mut libc::FILE {
    checked(unsafe { libc::fopen(path, mode) })
}

unsafe extern "C" fn fdopen(fd: c_int, mode: *const c_char) -> *mut libc::FILE {
    checked(unsafe { libc::fdopen(fd, mode) })
}

#[repr(C)]
struct Entry {
    ino: u64,
    offset: i64,
    length: u16,
    kind: u8,
    name: [u8; 256],
}

struct Directory {
    host: *mut libc::DIR,
    entry: Entry,
}

unsafe fn convert(host: &libc::dirent, entry: &mut Entry) {
    entry.ino = host.d_ino as u64;
    entry.offset = 0;
    entry.length = size_of::<Entry>() as u16;
    entry.kind = host.d_type;
    let name = unsafe { std::ffi::CStr::from_ptr(host.d_name.as_ptr()) }.to_bytes();
    let length = name.len().min(255);
    entry.name[..length].copy_from_slice(&name[..length]);
    entry.name[length] = 0;
}

unsafe extern "C" fn opendir(path: *const c_char) -> *mut Directory {
    let host = checked(unsafe { libc::opendir(path) });
    if host.is_null() {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(Directory {
        host,
        entry: unsafe { std::mem::zeroed() },
    }))
}

unsafe extern "C" fn readdir(directory: *mut Directory) -> *mut Entry {
    let directory = unsafe { &mut *directory };
    match unsafe { libc::readdir(directory.host).as_ref() } {
        Some(host) => {
            unsafe { convert(host, &mut directory.entry) };
            &mut directory.entry
        }
        None => std::ptr::null_mut(),
    }
}

unsafe extern "C" fn readdir_r(
    directory: *mut Directory,
    entry: *mut Entry,
    result: *mut *mut Entry,
) -> c_int {
    let directory = unsafe { &mut *directory };
    unsafe {
        match libc::readdir(directory.host).as_ref() {
            Some(host) => {
                convert(host, &mut *entry);
                *result = entry;
            }
            None => *result = std::ptr::null_mut(),
        }
    }
    0
}

unsafe extern "C" fn closedir(directory: *mut Directory) -> c_int {
    let directory = unsafe { Box::from_raw(directory) };
    checked(unsafe { libc::closedir(directory.host) })
}

unsafe extern "C" fn basename(path: *const c_char) -> *const c_char {
    thread_local! {
        static NAME: std::cell::RefCell<std::ffi::CString> = std::cell::RefCell::default();
    }
    let path = if path.is_null() {
        &[][..]
    } else {
        unsafe { std::ffi::CStr::from_ptr(path) }.to_bytes()
    };
    let trimmed = match path.iter().rposition(|&byte| byte != b'/') {
        Some(end) => &path[..=end],
        None if path.is_empty() => b".",
        None => b"/",
    };
    let name = match trimmed.iter().rposition(|&byte| byte == b'/') {
        Some(slash) if trimmed.len() > 1 => &trimmed[slash + 1..],
        _ => trimmed,
    };
    NAME.with(|slot| {
        let mut slot = slot.borrow_mut();
        *slot = std::ffi::CString::new(name).unwrap_or_default();
        slot.as_ptr()
    })
}

unsafe extern "C" fn fnmatch(pattern: *const c_char, text: *const c_char, flags: c_int) -> c_int {
    let host = [
        (0x1, libc::FNM_NOESCAPE),
        (0x2, libc::FNM_PATHNAME),
        (0x4, libc::FNM_PERIOD),
    ]
    .iter()
    .filter(|(android, _)| flags & android != 0)
    .fold(0, |all, (_, host)| all | host);

    unsafe { libc::fnmatch(pattern, text, host) }
}

pub(super) fn lookup(name: &str) -> Option<*const c_void> {
    if name == "__sF" {
        return Some((&raw const STANDARD_STREAMS).cast());
    }
    table!(name, {
        "basename" => basename,
        "fnmatch" => fnmatch,
        "open" => open,
        "__open_2" => open_checked,
        "close" => close,
        "dup" => dup,
        "dup2" => dup2,
        "fsync" => fsync,
        "ftruncate" => ftruncate,
        "truncate" => truncate,
        "lseek" => lseek,
        "lseek64" => lseek,
        "read" => read,
        "__read_chk" => read_checked,
        "write" => write,
        "pread" => pread,
        "pwrite" => pwrite,
        "unlink" => unlink,
        "rmdir" => rmdir,
        "rename" => rename,
        "link" => link,
        "symlink" => symlink,
        "readlink" => readlink,
        "getcwd" => getcwd,
        "chmod" => chmod,
        "fchmod" => fchmod,
        "fchown" => fchown,
        "access" => access,
        "mkdir" => mkdir,
        "umask" => umask,
        "utimes" => utimes,
        "flock" => flock,
        "mkdtemp" => mkdtemp,
        "mktemp" => mktemp,
        "mmap" => mmap,
        "mremap" => mremap,
        "madvise" => madvise,
        "mprotect" => mprotect,
        "munmap" => munmap,
        "mlock" => mlock,
        "posix_fadvise" => advise_file,
        "stat" => stat,
        "lstat" => lstat,
        "fstat" => fstat,
        "fcntl" => fcntl,
        "ioctl" => ioctl,
        "clearerr" => clearerr,
        "fclose" => fclose,
        "feof" => feof,
        "ferror" => ferror,
        "fileno" => fileno,
        "fseek" => fseek,
        "fseeko" => fseeko,
        "ftell" => ftell,
        "ftello" => ftello,
        "rewind" => rewind,
        "setbuf" => setbuf,
        "setvbuf" => setvbuf,
        "fflush" => fflush,
        "fgets" => fgets,
        "fputc" => fputc,
        "fputs" => fputs,
        "getc" => getc,
        "ungetc" => ungetc,
        "fread" => fread,
        "fwrite" => fwrite,
        "fopen" => fopen,
        "fdopen" => fdopen,
        "opendir" => opendir,
        "readdir" => readdir,
        "readdir_r" => readdir_r,
        "closedir" => closedir,
    })
}
