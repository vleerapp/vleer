use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::{size_of, zeroed};

use super::{android_errno, checked, refuse, set_errno, table};

const ANDROID_INET: u16 = 2;
const ANDROID_INET6: u16 = 10;
const ANDROID_UNIX: u16 = 1;

#[repr(C, align(4))]
#[derive(Clone, Copy)]
struct Address {
    family: u16,
    data: [u8; 108],
}

fn host_family(android: c_int) -> c_int {
    match android {
        10 => libc::AF_INET6,
        2 => libc::AF_INET,
        1 => libc::AF_UNIX,
        other => other,
    }
}

fn android_family(host: c_int) -> c_int {
    match host {
        libc::AF_INET6 => 10,
        libc::AF_INET => 2,
        libc::AF_UNIX => 1,
        other => other,
    }
}

struct HostAddress {
    storage: libc::sockaddr_storage,
    length: libc::socklen_t,
}

impl HostAddress {
    fn empty() -> HostAddress {
        HostAddress {
            storage: unsafe { zeroed() },
            length: size_of::<libc::sockaddr_storage>() as libc::socklen_t,
        }
    }

    fn as_ptr(&self) -> *const libc::sockaddr {
        (&raw const self.storage).cast()
    }

    fn as_mut_ptr(&mut self) -> *mut libc::sockaddr {
        (&raw mut self.storage).cast()
    }

    unsafe fn from_android(address: *const c_void, length: u32) -> HostAddress {
        let mut out = HostAddress::empty();
        let mut android = Address {
            family: 0,
            data: [0; 108],
        };
        let length = (length as usize).min(size_of::<Address>());
        unsafe {
            std::ptr::copy_nonoverlapping(
                address.cast::<u8>(),
                (&raw mut android).cast::<u8>(),
                length,
            )
        };
        let data = android.data;
        match android.family {
            ANDROID_INET => {
                let mut host: libc::sockaddr_in = unsafe { zeroed() };
                host.sin_family = libc::AF_INET as _;
                host.sin_port = u16::from_ne_bytes([data[0], data[1]]);
                host.sin_addr.s_addr = u32::from_ne_bytes([data[2], data[3], data[4], data[5]]);
                #[cfg(target_vendor = "apple")]
                {
                    host.sin_len = size_of::<libc::sockaddr_in>() as u8;
                }
                unsafe {
                    (&raw mut out.storage)
                        .cast::<libc::sockaddr_in>()
                        .write(host)
                };
                out.length = size_of::<libc::sockaddr_in>() as _;
            }
            ANDROID_INET6 => {
                let mut host: libc::sockaddr_in6 = unsafe { zeroed() };
                host.sin6_family = libc::AF_INET6 as _;
                host.sin6_port = u16::from_ne_bytes([data[0], data[1]]);
                host.sin6_flowinfo = u32::from_ne_bytes([data[2], data[3], data[4], data[5]]);
                host.sin6_addr.s6_addr.copy_from_slice(&data[6..22]);
                host.sin6_scope_id = u32::from_ne_bytes([data[22], data[23], data[24], data[25]]);
                #[cfg(target_vendor = "apple")]
                {
                    host.sin6_len = size_of::<libc::sockaddr_in6>() as u8;
                }
                unsafe {
                    (&raw mut out.storage)
                        .cast::<libc::sockaddr_in6>()
                        .write(host)
                };
                out.length = size_of::<libc::sockaddr_in6>() as _;
            }
            ANDROID_UNIX => {
                let mut host: libc::sockaddr_un = unsafe { zeroed() };
                host.sun_family = libc::AF_UNIX as _;
                let path = length.saturating_sub(2).min(host.sun_path.len() - 1);
                for (to, from) in host.sun_path.iter_mut().zip(&data[..path]) {
                    *to = *from as c_char;
                }
                out.length = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + path) as _;
                #[cfg(target_vendor = "apple")]
                {
                    host.sun_len = out.length as u8;
                }
                unsafe {
                    (&raw mut out.storage)
                        .cast::<libc::sockaddr_un>()
                        .write(host)
                };
            }
            _ => out.length = 0,
        }
        out
    }

    unsafe fn to_android(&self, address: *mut c_void, length: *mut u32) {
        if address.is_null() || length.is_null() {
            return;
        }
        let mut out = Address {
            family: 0,
            data: [0; 108],
        };
        let size = match c_int::from(self.storage.ss_family) {
            libc::AF_INET => {
                let host = unsafe { &*self.as_ptr().cast::<libc::sockaddr_in>() };
                out.family = ANDROID_INET;
                out.data[0..2].copy_from_slice(&host.sin_port.to_ne_bytes());
                out.data[2..6].copy_from_slice(&host.sin_addr.s_addr.to_ne_bytes());
                16
            }
            libc::AF_INET6 => {
                let host = unsafe { &*self.as_ptr().cast::<libc::sockaddr_in6>() };
                out.family = ANDROID_INET6;
                out.data[0..2].copy_from_slice(&host.sin6_port.to_ne_bytes());
                out.data[2..6].copy_from_slice(&host.sin6_flowinfo.to_ne_bytes());
                out.data[6..22].copy_from_slice(&host.sin6_addr.s6_addr);
                out.data[22..26].copy_from_slice(&host.sin6_scope_id.to_ne_bytes());
                28
            }
            _ => {
                out.family = android_family(c_int::from(self.storage.ss_family)) as u16;
                2
            }
        };
        unsafe {
            std::ptr::copy_nonoverlapping(
                (&raw const out).cast::<u8>(),
                address.cast::<u8>(),
                size.min(*length as usize),
            );
            *length = size as u32;
        }
    }
}

fn prepare(fd: c_int, kind: c_int) {
    if fd < 0 {
        return;
    }
    unsafe {
        #[cfg(target_vendor = "apple")]
        {
            let on: c_int = 1;
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&raw const on).cast(),
                size_of::<c_int>() as _,
            );
        }
        if kind & 0o4000 != 0 {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        if kind & 0o2000000 != 0 {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
}

unsafe extern "C" fn socket(family: c_int, kind: c_int, protocol: c_int) -> c_int {
    let fd = checked(unsafe { libc::socket(host_family(family), kind & 0xf, protocol) });
    prepare(fd, kind);
    fd
}

unsafe extern "C" fn socketpair(
    family: c_int,
    kind: c_int,
    protocol: c_int,
    ends: *mut c_int,
) -> c_int {
    let status =
        checked(unsafe { libc::socketpair(host_family(family), kind & 0xf, protocol, ends) });
    if status == 0 {
        unsafe {
            prepare(*ends, kind);
            prepare(*ends.add(1), kind);
        }
    }
    status
}

unsafe extern "C" fn connect(fd: c_int, address: *const c_void, length: u32) -> c_int {
    let host = unsafe { HostAddress::from_android(address, length) };
    checked(unsafe { libc::connect(fd, host.as_ptr(), host.length) })
}

unsafe extern "C" fn bind(fd: c_int, address: *const c_void, length: u32) -> c_int {
    let host = unsafe { HostAddress::from_android(address, length) };
    checked(unsafe { libc::bind(fd, host.as_ptr(), host.length) })
}

unsafe extern "C" fn listen(fd: c_int, backlog: c_int) -> c_int {
    checked(unsafe { libc::listen(fd, backlog) })
}

unsafe extern "C" fn shutdown(fd: c_int, how: c_int) -> c_int {
    checked(unsafe { libc::shutdown(fd, how) })
}

macro_rules! addressed {
    ($($name:ident = $host:ident;)*) => {
        $(unsafe extern "C" fn $name(fd: c_int, address: *mut c_void, length: *mut u32) -> c_int {
            let mut host = HostAddress::empty();
            let pointer = host.as_mut_ptr();
            let status = checked(unsafe { libc::$host(fd, pointer, &mut host.length) });
            if status >= 0 {
                unsafe { host.to_android(address, length) };
            }
            status
        })*
    };
}

addressed! {
    accept = accept;
    getsockname = getsockname;
    getpeername = getpeername;
}

fn host_message_flags(android: c_int) -> c_int {
    let mut host = android & 0x3;
    if android & 0x40 != 0 {
        host |= libc::MSG_DONTWAIT;
    }
    if android & 0x100 != 0 {
        host |= libc::MSG_WAITALL;
    }
    #[cfg(not(target_vendor = "apple"))]
    if android & 0x4000 != 0 {
        host |= libc::MSG_NOSIGNAL;
    }
    host
}

unsafe extern "C" fn send(fd: c_int, buffer: *const c_void, length: usize, flags: c_int) -> isize {
    checked(unsafe { libc::send(fd, buffer, length, host_message_flags(flags)) })
}

unsafe extern "C" fn recv(fd: c_int, buffer: *mut c_void, length: usize, flags: c_int) -> isize {
    checked(unsafe { libc::recv(fd, buffer, length, host_message_flags(flags)) })
}

unsafe extern "C" fn sendto(
    fd: c_int,
    buffer: *const c_void,
    length: usize,
    flags: c_int,
    address: *const c_void,
    address_length: u32,
) -> isize {
    if address.is_null() {
        return unsafe { send(fd, buffer, length, flags) };
    }
    let host = unsafe { HostAddress::from_android(address, address_length) };
    checked(unsafe {
        libc::sendto(
            fd,
            buffer,
            length,
            host_message_flags(flags),
            host.as_ptr(),
            host.length,
        )
    })
}

unsafe extern "C" fn recvfrom(
    fd: c_int,
    buffer: *mut c_void,
    length: usize,
    flags: c_int,
    address: *mut c_void,
    address_length: *mut u32,
) -> isize {
    let mut host = HostAddress::empty();
    let pointer = host.as_mut_ptr();
    let status = checked(unsafe {
        libc::recvfrom(
            fd,
            buffer,
            length,
            host_message_flags(flags),
            pointer,
            &mut host.length,
        )
    });
    if status >= 0 {
        unsafe { host.to_android(address, address_length) };
    }
    status
}

fn host_option(level: c_int, name: c_int) -> Option<(c_int, c_int)> {
    Some(match (level, name) {
        (1, 2) => (libc::SOL_SOCKET, libc::SO_REUSEADDR),
        (1, 3) => (libc::SOL_SOCKET, libc::SO_TYPE),
        (1, 4) => (libc::SOL_SOCKET, libc::SO_ERROR),
        (1, 6) => (libc::SOL_SOCKET, libc::SO_BROADCAST),
        (1, 7) => (libc::SOL_SOCKET, libc::SO_SNDBUF),
        (1, 8) => (libc::SOL_SOCKET, libc::SO_RCVBUF),
        (1, 9) => (libc::SOL_SOCKET, libc::SO_KEEPALIVE),
        (1, 13) => (libc::SOL_SOCKET, libc::SO_LINGER),
        (1, 15) => (libc::SOL_SOCKET, libc::SO_REUSEPORT),
        (1, 20) => (libc::SOL_SOCKET, libc::SO_RCVTIMEO),
        (1, 21) => (libc::SOL_SOCKET, libc::SO_SNDTIMEO),
        (6, 1) => (libc::IPPROTO_TCP, libc::TCP_NODELAY),
        #[cfg(target_vendor = "apple")]
        (6, 4) => (libc::IPPROTO_TCP, libc::TCP_KEEPALIVE),
        #[cfg(not(target_vendor = "apple"))]
        (6, 4) => (libc::IPPROTO_TCP, libc::TCP_KEEPIDLE),
        (6, 5) => (libc::IPPROTO_TCP, libc::TCP_KEEPINTVL),
        (6, 6) => (libc::IPPROTO_TCP, libc::TCP_KEEPCNT),
        (41, 26) => (libc::IPPROTO_IPV6, libc::IPV6_V6ONLY),
        _ => return None,
    })
}

unsafe extern "C" fn setsockopt(
    fd: c_int,
    level: c_int,
    name: c_int,
    value: *const c_void,
    length: u32,
) -> c_int {
    let Some((level, name)) = host_option(level, name) else {
        return 0;
    };
    checked(unsafe { libc::setsockopt(fd, level, name, value, length) })
}

unsafe extern "C" fn getsockopt(
    fd: c_int,
    level: c_int,
    name: c_int,
    value: *mut c_void,
    length: *mut u32,
) -> c_int {
    let pending_error = (level, name) == (1, 4);
    let Some((level, name)) = host_option(level, name) else {
        return refuse("this socket option");
    };
    let status = checked(unsafe { libc::getsockopt(fd, level, name, value, length) });
    if status == 0 && pending_error {
        let value = value.cast::<c_int>();
        unsafe { *value = android_errno(*value) };
    }
    status
}

unsafe extern "C" fn poll(list: *mut libc::pollfd, count: u32, timeout: c_int) -> c_int {
    checked(unsafe { libc::poll(list, count as libc::nfds_t, timeout) })
}

unsafe extern "C" fn ppoll(
    list: *mut libc::pollfd,
    count: u32,
    timeout: *const libc::timespec,
    _signals: *const c_void,
) -> c_int {
    let millis = match unsafe { timeout.as_ref() } {
        None => -1,
        Some(time) => (time.tv_sec * 1000 + time.tv_nsec / 1_000_000) as c_int,
    };
    unsafe { poll(list, count, millis) }
}

unsafe extern "C" fn select(
    count: c_int,
    read: *mut libc::fd_set,
    write: *mut libc::fd_set,
    except: *mut libc::fd_set,
    timeout: *mut libc::timeval,
) -> c_int {
    checked(unsafe { libc::select(count, read, write, except, timeout) })
}

unsafe fn bit(fd: c_int, set: *mut u64) -> Option<(*mut u64, u64)> {
    (0..1024)
        .contains(&fd)
        .then(|| (unsafe { set.add(fd as usize / 64) }, 1u64 << (fd % 64)))
}

unsafe extern "C" fn fd_set_bit(fd: c_int, set: *mut u64, _: usize) {
    if let Some((word, mask)) = unsafe { bit(fd, set) } {
        unsafe { *word |= mask };
    }
}

unsafe extern "C" fn fd_clear_bit(fd: c_int, set: *mut u64, _: usize) {
    if let Some((word, mask)) = unsafe { bit(fd, set) } {
        unsafe { *word &= !mask };
    }
}

unsafe extern "C" fn fd_test_bit(fd: c_int, set: *mut u64, _: usize) -> c_int {
    unsafe { bit(fd, set) }.is_some_and(|(word, mask)| unsafe { *word & mask != 0 }) as c_int
}

#[repr(C)]
struct AddressInfo {
    flags: c_int,
    family: c_int,
    kind: c_int,
    protocol: c_int,
    address_length: u32,
    canonical_name: *mut c_char,
    address: *mut Address,
    next: *mut AddressInfo,
}

const INFO_FLAGS: [(c_int, c_int); 7] = [
    (0x1, libc::AI_PASSIVE),
    (0x2, libc::AI_CANONNAME),
    (0x4, libc::AI_NUMERICHOST),
    (0x8, libc::AI_NUMERICSERV),
    (0x100, libc::AI_ALL),
    (0x400, libc::AI_ADDRCONFIG),
    (0x800, libc::AI_V4MAPPED),
];

fn android_lookup_error(host: c_int) -> c_int {
    match host {
        0 => 0,
        libc::EAI_AGAIN => 2,
        libc::EAI_BADFLAGS => 3,
        libc::EAI_FAIL => 4,
        libc::EAI_FAMILY => 5,
        libc::EAI_MEMORY => 6,
        libc::EAI_NONAME => 8,
        libc::EAI_SERVICE => 9,
        libc::EAI_SOCKTYPE => 10,
        libc::EAI_OVERFLOW => 14,
        _ => 11,
    }
}

unsafe extern "C" fn getaddrinfo(
    node: *const c_char,
    service: *const c_char,
    hints: *const AddressInfo,
    out: *mut *mut AddressInfo,
) -> c_int {
    let mut wanted: libc::addrinfo = unsafe { zeroed() };
    if let Some(hints) = unsafe { hints.as_ref() } {
        wanted.ai_family = host_family(hints.family);
        wanted.ai_socktype = hints.kind;
        wanted.ai_protocol = hints.protocol;
        wanted.ai_flags = INFO_FLAGS
            .iter()
            .filter(|(android, _)| hints.flags & android != 0)
            .fold(0, |flags, (_, host)| flags | host);
    }
    let mut found = std::ptr::null_mut();
    let status = unsafe { libc::getaddrinfo(node, service, &wanted, &mut found) };
    if status != 0 {
        return android_lookup_error(status);
    }
    let mut list = Vec::new();
    let mut next = found;
    while let Some(info) = unsafe { next.as_ref() } {
        next = info.ai_next;
        let mut host = HostAddress::empty();
        unsafe {
            std::ptr::copy_nonoverlapping(
                info.ai_addr.cast::<u8>(),
                host.as_mut_ptr().cast::<u8>(),
                info.ai_addrlen as usize,
            )
        };
        let address = Box::into_raw(Box::new(Address {
            family: 0,
            data: [0; 108],
        }));
        let mut length = size_of::<Address>() as u32;
        unsafe { host.to_android(address.cast(), &mut length) };
        let canonical_name = if info.ai_canonname.is_null() {
            std::ptr::null_mut()
        } else {
            unsafe { CStr::from_ptr(info.ai_canonname) }
                .to_owned()
                .into_raw()
        };
        list.push(Box::new(AddressInfo {
            flags: 0,
            family: android_family(info.ai_family),
            kind: info.ai_socktype,
            protocol: info.ai_protocol,
            address_length: length,
            canonical_name,
            address,
            next: std::ptr::null_mut(),
        }));
    }
    unsafe { libc::freeaddrinfo(found) };
    let mut head = std::ptr::null_mut();
    for mut info in list.into_iter().rev() {
        info.next = head;
        head = Box::into_raw(info);
    }
    unsafe { *out = head };
    0
}

unsafe extern "C" fn freeaddrinfo(mut list: *mut AddressInfo) {
    while !list.is_null() {
        let info = unsafe { Box::from_raw(list) };
        unsafe {
            drop(Box::from_raw(info.address));
            if !info.canonical_name.is_null() {
                drop(CString::from_raw(info.canonical_name));
            }
        }
        list = info.next;
    }
}

unsafe extern "C" fn gai_strerror(code: c_int) -> *const c_char {
    match code {
        2 => c"Temporary failure in name resolution",
        8 => c"Name or service not known",
        _ => c"Name lookup failed",
    }
    .as_ptr()
}

unsafe extern "C" fn getnameinfo(
    address: *const c_void,
    length: u32,
    host: *mut c_char,
    host_length: u32,
    service: *mut c_char,
    service_length: u32,
    flags: c_int,
) -> c_int {
    let address = unsafe { HostAddress::from_android(address, length) };
    let wanted = [
        (1, libc::NI_NOFQDN),
        (2, libc::NI_NUMERICHOST),
        (4, libc::NI_NAMEREQD),
        (8, libc::NI_NUMERICSERV),
        (16, libc::NI_DGRAM),
    ]
    .iter()
    .filter(|(android, _)| flags & android != 0)
    .fold(0, |flags, (_, host)| flags | host);
    android_lookup_error(unsafe {
        libc::getnameinfo(
            address.as_ptr(),
            address.length,
            host,
            host_length,
            service,
            service_length,
            wanted,
        )
    })
}

unsafe extern "C" {
    #[link_name = "inet_pton"]
    fn host_inet_pton(family: c_int, text: *const c_char, out: *mut c_void) -> c_int;
    #[link_name = "inet_ntop"]
    fn host_inet_ntop(
        family: c_int,
        address: *const c_void,
        out: *mut c_char,
        length: u32,
    ) -> *const c_char;
}

unsafe extern "C" fn inet_pton(family: c_int, text: *const c_char, out: *mut c_void) -> c_int {
    checked(unsafe { host_inet_pton(host_family(family), text, out) })
}

unsafe extern "C" fn inet_ntop(
    family: c_int,
    address: *const c_void,
    out: *mut c_char,
    length: u32,
) -> *const c_char {
    let text = unsafe { host_inet_ntop(host_family(family), address, out, length) };
    if text.is_null() {
        set_errno(android_errno(super::host_errno()));
    }
    text
}

unsafe extern "C" fn if_nametoindex(name: *const c_char) -> u32 {
    unsafe { libc::if_nametoindex(name) }
}

unsafe extern "C" fn nothing() -> *mut c_void {
    set_errno(2);
    std::ptr::null_mut()
}

unsafe extern "C" fn no_user(
    _: u32,
    _: *mut c_void,
    _: *mut c_char,
    _: usize,
    result: *mut *mut c_void,
) -> c_int {
    unsafe { *result = std::ptr::null_mut() };
    2
}

unsafe extern "C" fn host_error() -> *mut c_int {
    thread_local! {
        static ERROR: std::cell::Cell<c_int> = const { std::cell::Cell::new(1) };
    }
    ERROR.with(std::cell::Cell::as_ptr)
}

pub(super) fn lookup(name: &str) -> Option<*const c_void> {
    table!(name, {
        "socket" => socket,
        "socketpair" => socketpair,
        "connect" => connect,
        "bind" => bind,
        "listen" => listen,
        "shutdown" => shutdown,
        "accept" => accept,
        "getsockname" => getsockname,
        "getpeername" => getpeername,
        "send" => send,
        "recv" => recv,
        "sendto" => sendto,
        "recvfrom" => recvfrom,
        "setsockopt" => setsockopt,
        "getsockopt" => getsockopt,
        "poll" => poll,
        "ppoll" => ppoll,
        "select" => select,
        "__FD_SET_chk" => fd_set_bit,
        "__FD_CLR_chk" => fd_clear_bit,
        "__FD_ISSET_chk" => fd_test_bit,
        "getaddrinfo" => getaddrinfo,
        "freeaddrinfo" => freeaddrinfo,
        "gai_strerror" => gai_strerror,
        "getnameinfo" => getnameinfo,
        "inet_pton" => inet_pton,
        "inet_ntop" => inet_ntop,
        "if_nametoindex" => if_nametoindex,
        "gethostbyname" => nothing,
        "getpwnam" => nothing,
        "getpwuid" => nothing,
        "getpwuid_r" => no_user,
        "__get_h_errno" => host_error,
    })
}
