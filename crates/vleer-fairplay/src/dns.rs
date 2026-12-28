use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int};
use std::mem::{size_of, zeroed};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::ptr;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[repr(C)]
pub(crate) struct AddrInfo {
    ai_flags: c_int,
    ai_family: c_int,
    ai_socktype: c_int,
    ai_protocol: c_int,
    ai_addrlen: u32,
    ai_canonname: *mut c_char,
    ai_addr: *mut libc::sockaddr,
    ai_next: *mut AddrInfo,
}

const PROBE_WAIT: Duration = Duration::from_millis(1500);
const PROBE_GRACE: Duration = Duration::from_millis(150);
const VERDICT_TTL: Duration = Duration::from_secs(300);
const PUBLIC_RESOLVERS: [Ipv4Addr; 2] = [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)];

const FLAGS: [(c_int, c_int); 7] = [
    (0x1, libc::AI_PASSIVE),
    (0x2, libc::AI_CANONNAME),
    (0x4, libc::AI_NUMERICHOST),
    (0x8, libc::AI_NUMERICSERV),
    (0x100, libc::AI_ALL),
    (0x400, libc::AI_ADDRCONFIG),
    (0x800, libc::AI_V4MAPPED),
];
const BIONIC_EAI_AGAIN: c_int = 2;
const BIONIC_EAI_MEMORY: c_int = 6;
const BIONIC_EAI_NONAME: c_int = 8;
const BIONIC_EAI_SYSTEM: c_int = 11;

fn bionic_error(glibc: c_int) -> c_int {
    match glibc {
        -9 => 1,
        libc::EAI_AGAIN => BIONIC_EAI_AGAIN,
        libc::EAI_BADFLAGS => 3,
        libc::EAI_FAIL => 4,
        libc::EAI_FAMILY => 5,
        libc::EAI_MEMORY => BIONIC_EAI_MEMORY,
        libc::EAI_NODATA => 7,
        libc::EAI_NONAME => BIONIC_EAI_NONAME,
        libc::EAI_SERVICE => 9,
        libc::EAI_SOCKTYPE => 10,
        libc::EAI_OVERFLOW => 14,
        _ => BIONIC_EAI_SYSTEM,
    }
}

#[derive(Clone)]
struct Entry {
    family: c_int,
    socktype: c_int,
    protocol: c_int,
    addr: SocketAddr,
}

struct Verdict {
    at: Instant,
    good: Vec<IpAddr>,
    dead: Vec<IpAddr>,
}

static VERDICTS: Mutex<Option<HashMap<String, Verdict>>> = Mutex::new(None);

pub(crate) fn invalidate_reachability() {
    *VERDICTS.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

pub(crate) unsafe extern "C" fn getaddrinfo(
    node: *const c_char,
    service: *const c_char,
    hints: *const AddrInfo,
    res: *mut *mut AddrInfo,
) -> c_int {
    if res.is_null() {
        return BIONIC_EAI_SYSTEM;
    }
    let run = std::panic::AssertUnwindSafe(|| {
        let entries = match unsafe { resolve(node, service, hints) } {
            Ok(entries) => entries,
            Err(code) => return code,
        };
        let host = (!node.is_null()).then(|| {
            unsafe { CStr::from_ptr(node) }
                .to_string_lossy()
                .into_owned()
        });
        let entries = match host {
            Some(host) => reorder(&host, entries),
            None => entries,
        };
        if entries.is_empty() {
            return BIONIC_EAI_AGAIN;
        }
        let flags = if hints.is_null() {
            0
        } else {
            unsafe { (*hints).ai_flags }
        };
        let canon = flags & 0x2 != 0;
        unsafe { build(&entries, canon.then_some(node), res) }
    });
    std::panic::catch_unwind(run).unwrap_or(BIONIC_EAI_SYSTEM)
}

pub(crate) unsafe extern "C" fn freeaddrinfo(mut ai: *mut AddrInfo) {
    while !ai.is_null() {
        let next = unsafe { (*ai).ai_next };
        unsafe { libc::free(ai.cast()) };
        ai = next;
    }
}

unsafe fn resolve(
    node: *const c_char,
    service: *const c_char,
    hints: *const AddrInfo,
) -> Result<Vec<Entry>, c_int> {
    let mut want: libc::addrinfo = unsafe { zeroed() };
    if !hints.is_null() {
        let h = unsafe { &*hints };
        want.ai_flags = FLAGS
            .iter()
            .filter(|(bionic, _)| h.ai_flags & bionic != 0)
            .fold(0, |f, (_, glibc)| f | glibc);
        want.ai_family = h.ai_family;
        want.ai_socktype = h.ai_socktype;
        want.ai_protocol = h.ai_protocol;
    }
    let mut list: *mut libc::addrinfo = ptr::null_mut();
    let rc = unsafe {
        libc::getaddrinfo(
            node,
            service,
            if hints.is_null() { ptr::null() } else { &want },
            &mut list,
        )
    };
    if rc != 0 {
        return Err(bionic_error(rc));
    }
    let mut entries = Vec::new();
    let mut at = list;
    while !at.is_null() {
        let ai = unsafe { &*at };
        if let Some(addr) = unsafe { socket_addr(ai.ai_addr, ai.ai_addrlen) } {
            entries.push(Entry {
                family: ai.ai_family,
                socktype: ai.ai_socktype,
                protocol: ai.ai_protocol,
                addr,
            });
        }
        at = ai.ai_next;
    }
    unsafe { libc::freeaddrinfo(list) };
    if entries.is_empty() {
        return Err(BIONIC_EAI_NONAME);
    }
    Ok(entries)
}

unsafe fn socket_addr(sa: *const libc::sockaddr, len: libc::socklen_t) -> Option<SocketAddr> {
    if sa.is_null() {
        return None;
    }
    match c_int::from(unsafe { (*sa).sa_family }) {
        libc::AF_INET if len as usize >= size_of::<libc::sockaddr_in>() => {
            let v4 = unsafe { &*sa.cast::<libc::sockaddr_in>() };
            let ip = Ipv4Addr::from(u32::from_be(v4.sin_addr.s_addr));
            Some(SocketAddr::new(ip.into(), u16::from_be(v4.sin_port)))
        }
        libc::AF_INET6 if len as usize >= size_of::<libc::sockaddr_in6>() => {
            let v6 = unsafe { &*sa.cast::<libc::sockaddr_in6>() };
            let ip = std::net::Ipv6Addr::from(v6.sin6_addr.s6_addr);
            Some(SocketAddr::new(ip.into(), u16::from_be(v6.sin6_port)))
        }
        _ => None,
    }
}

fn reorder(host: &str, entries: Vec<Entry>) -> Vec<Entry> {
    let streams = entries
        .iter()
        .any(|e| e.socktype == libc::SOCK_STREAM || e.socktype == 0);
    if host.parse::<IpAddr>().is_ok() || !streams {
        return entries;
    }
    let port = entries
        .iter()
        .map(|e| e.addr.port())
        .find(|&p| p != 0)
        .unwrap_or(443);
    let playback = host
        .trim_end_matches('.')
        .eq_ignore_ascii_case("play.itunes.apple.com");
    let verdict = verdict(host, port, &entries, playback);
    let rank = |ip: &IpAddr| {
        if let Some(i) = verdict.0.iter().position(|g| g == ip) {
            i
        } else if verdict.1.contains(ip) {
            usize::MAX
        } else {
            usize::MAX - 1
        }
    };
    let mut out = entries.clone();
    for ip in &verdict.0 {
        if entries.iter().any(|e| e.addr.ip() == *ip) {
            continue;
        }
        if let Some(t) = entries.iter().find(|e| e.addr.is_ipv4() == ip.is_ipv4()) {
            out.push(Entry {
                addr: SocketAddr::new(*ip, t.addr.port()),
                ..t.clone()
            });
        }
    }
    if playback {
        out.retain(|e| verdict.0.contains(&e.addr.ip()));
    }
    out.sort_by_key(|e| rank(&e.addr.ip()));
    out
}

fn verdict(host: &str, port: u16, entries: &[Entry], playback: bool) -> (Vec<IpAddr>, Vec<IpAddr>) {
    let mut ips = Vec::new();
    {
        let cache = VERDICTS.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(v) = cache
            .as_ref()
            .and_then(|c| c.get(host))
            .filter(|v| v.at.elapsed() < VERDICT_TTL)
        {
            if !playback {
                return (v.good.clone(), v.dead.clone());
            }
            ips.extend(
                v.good
                    .iter()
                    .copied()
                    .filter(|ip| entries.iter().any(|e| e.addr.is_ipv4() == ip.is_ipv4())),
            );
        }
    }

    for e in entries {
        if !ips.contains(&e.addr.ip()) {
            ips.push(e.addr.ip());
        }
    }
    let (mut good, mut dead) = probe(&ips, port);
    if good.is_empty() && entries.iter().any(|e| e.family == libc::AF_INET) {
        let more: Vec<IpAddr> = public_lookup(host)
            .into_iter()
            .map(IpAddr::V4)
            .filter(|ip| !ips.contains(ip))
            .collect();
        if !more.is_empty() {
            let (g, d) = probe(&more, port);
            good = g;
            dead.extend(d);
        }
        if good.is_empty() {
            tracing::warn!("{host}: no address accepts connections on port {port}");
        } else {
            tracing::info!(
                "{host}: the system resolver's addresses are unreachable; using {} from a public resolver",
                good[0]
            );
        }
    } else if !dead.is_empty() && !good.is_empty() {
        tracing::info!("{host}: {dead:?} unreachable; using {}", good[0]);
    }
    let mut cache = VERDICTS.lock().unwrap_or_else(PoisonError::into_inner);
    cache.get_or_insert_with(HashMap::new).insert(
        host.to_owned(),
        Verdict {
            at: Instant::now(),
            good: good.clone(),
            dead: dead.clone(),
        },
    );
    (good, dead)
}

fn probe(ips: &[IpAddr], port: u16) -> (Vec<IpAddr>, Vec<IpAddr>) {
    let mut pending: Vec<(IpAddr, c_int)> = Vec::new();
    let mut good = Vec::new();
    let mut dead = Vec::new();
    for &ip in ips {
        match start_connect(SocketAddr::new(ip, port)) {
            Some(fd) => pending.push((ip, fd)),
            None => dead.push(ip),
        }
    }
    let started = Instant::now();
    let mut deadline = started + PROBE_WAIT;
    while !pending.is_empty() {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let mut fds: Vec<libc::pollfd> = pending
            .iter()
            .map(|&(_, fd)| libc::pollfd {
                fd,
                events: libc::POLLOUT,
                revents: 0,
            })
            .collect();
        let wait = (deadline - now).as_millis().min(c_int::MAX as u128) as c_int;
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, wait) };
        if n < 0 {
            break;
        }
        let mut still = Vec::new();
        for (p, &(ip, fd)) in fds.iter().zip(&pending) {
            if p.revents == 0 {
                still.push((ip, fd));
                continue;
            }
            let mut err: c_int = 0;
            let mut len = size_of::<c_int>() as libc::socklen_t;
            unsafe {
                libc::getsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    (&raw mut err).cast(),
                    &mut len,
                );
                libc::close(fd);
            }
            if err == 0 {
                if good.is_empty() {
                    deadline = deadline.min(Instant::now() + PROBE_GRACE);
                }
                good.push(ip);
            } else {
                dead.push(ip);
            }
        }
        pending = still;
    }
    for (ip, fd) in pending {
        unsafe { libc::close(fd) };
        dead.push(ip);
    }
    (good, dead)
}

fn start_connect(addr: SocketAddr) -> Option<c_int> {
    let family = if addr.is_ipv4() {
        libc::AF_INET
    } else {
        libc::AF_INET6
    };
    let fd = unsafe {
        libc::socket(
            family,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return None;
    }
    let mut storage: libc::sockaddr_storage = unsafe { zeroed() };
    let len = match addr {
        SocketAddr::V4(a) => {
            let sin = unsafe { &mut *(&raw mut storage).cast::<libc::sockaddr_in>() };
            sin.sin_family = libc::AF_INET as libc::sa_family_t;
            sin.sin_port = a.port().to_be();
            sin.sin_addr.s_addr = u32::from(*a.ip()).to_be();
            size_of::<libc::sockaddr_in>()
        }
        SocketAddr::V6(a) => {
            let sin6 = unsafe { &mut *(&raw mut storage).cast::<libc::sockaddr_in6>() };
            sin6.sin6_family = libc::AF_INET6 as libc::sa_family_t;
            sin6.sin6_port = a.port().to_be();
            sin6.sin6_addr.s6_addr = a.ip().octets();
            size_of::<libc::sockaddr_in6>()
        }
    };
    let rc = unsafe { libc::connect(fd, (&raw const storage).cast(), len as libc::socklen_t) };
    let in_progress =
        rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EINPROGRESS);
    if in_progress {
        Some(fd)
    } else {
        unsafe { libc::close(fd) };
        None
    }
}

fn public_lookup(host: &str) -> Vec<Ipv4Addr> {
    let Some(query) = dns_query(host) else {
        return Vec::new();
    };
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return Vec::new();
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(800)));
    let mut out = Vec::new();
    for server in PUBLIC_RESOLVERS {
        if socket.send_to(&query, (server, 53)).is_err() {
            continue;
        }
        let mut buf = [0u8; 1500];
        if let Ok((n, _)) = socket.recv_from(&mut buf) {
            for ip in dns_answers(&buf[..n], &query[..2]) {
                if !out.contains(&ip) {
                    out.push(ip);
                }
            }
        }
    }
    out
}

fn dns_query(host: &str) -> Option<Vec<u8>> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let id = (nanos as u16) ^ (std::process::id() as u16);
    let mut q = Vec::with_capacity(32 + host.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in host.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&[0, 1, 0, 1]);
    Some(q)
}

fn dns_answers(msg: &[u8], id: &[u8]) -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    if msg.len() < 12 || &msg[..2] != id {
        return out;
    }
    let questions = u16::from_be_bytes([msg[4], msg[5]]) as usize;
    let answers = u16::from_be_bytes([msg[6], msg[7]]) as usize;
    let mut at = 12;
    let skip_name = |mut at: usize| -> Option<usize> {
        loop {
            let len = *msg.get(at)? as usize;
            if len == 0 {
                return Some(at + 1);
            }
            if len & 0xC0 == 0xC0 {
                return Some(at + 2);
            }
            at += 1 + len;
        }
    };
    for _ in 0..questions {
        match skip_name(at) {
            Some(next) => at = next + 4,
            None => return out,
        }
    }
    for _ in 0..answers {
        let Some(next) = skip_name(at) else {
            return out;
        };
        let Some(fixed) = msg.get(next..next + 10) else {
            return out;
        };
        let kind = u16::from_be_bytes([fixed[0], fixed[1]]);
        let len = u16::from_be_bytes([fixed[8], fixed[9]]) as usize;
        let data = next + 10;
        if let Some(ip) = msg.get(data..data + 4).filter(|_| kind == 1 && len == 4) {
            out.push(Ipv4Addr::new(ip[0], ip[1], ip[2], ip[3]));
        }
        at = data + len;
    }
    out
}

unsafe fn build(entries: &[Entry], canon: Option<*const c_char>, res: *mut *mut AddrInfo) -> c_int {
    let mut head: *mut AddrInfo = ptr::null_mut();
    let mut tail: *mut AddrInfo = ptr::null_mut();
    for (i, e) in entries.iter().enumerate() {
        let name = match canon {
            Some(n) if i == 0 && !n.is_null() => unsafe { CStr::from_ptr(n) }.to_bytes_with_nul(),
            _ => &[],
        };
        let addr_len = if e.addr.is_ipv4() {
            size_of::<libc::sockaddr_in>()
        } else {
            size_of::<libc::sockaddr_in6>()
        };
        let node_len = size_of::<AddrInfo>();
        let block = unsafe { libc::calloc(1, node_len + addr_len + name.len()) }.cast::<u8>();
        if block.is_null() {
            unsafe { freeaddrinfo(head) };
            return BIONIC_EAI_MEMORY;
        }
        let node = block.cast::<AddrInfo>();
        unsafe {
            let sa = block.add(node_len);
            match e.addr {
                SocketAddr::V4(a) => {
                    let sin = &mut *sa.cast::<libc::sockaddr_in>();
                    sin.sin_family = libc::AF_INET as libc::sa_family_t;
                    sin.sin_port = a.port().to_be();
                    sin.sin_addr.s_addr = u32::from(*a.ip()).to_be();
                }
                SocketAddr::V6(a) => {
                    let sin6 = &mut *sa.cast::<libc::sockaddr_in6>();
                    sin6.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                    sin6.sin6_port = a.port().to_be();
                    sin6.sin6_addr.s6_addr = a.ip().octets();
                    sin6.sin6_scope_id = a.scope_id();
                }
            }
            let canonname = if name.is_empty() {
                ptr::null_mut()
            } else {
                let at = sa.add(addr_len);
                ptr::copy_nonoverlapping(name.as_ptr(), at, name.len());
                at.cast()
            };
            node.write(AddrInfo {
                ai_flags: 0,
                ai_family: e.family,
                ai_socktype: e.socktype,
                ai_protocol: e.protocol,
                ai_addrlen: addr_len as u32,
                ai_canonname: canonname,
                ai_addr: sa.cast(),
                ai_next: ptr::null_mut(),
            });
            if tail.is_null() {
                head = node;
            } else {
                (*tail).ai_next = node;
            }
        }
        tail = node;
    }
    unsafe { *res = head };
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn playback_drops_dead_edges_even_with_a_fresh_verdict() {
        use std::net::TcpListener;

        let first = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = first.local_addr().unwrap();
        let b = SocketAddr::new(Ipv4Addr::new(127, 0, 0, 2).into(), a.port());
        let lookup = || {
            let entries = [a, b].map(|addr| Entry {
                family: libc::AF_INET,
                socktype: libc::SOCK_STREAM,
                protocol: libc::IPPROTO_TCP,
                addr,
            });
            reorder("play.itunes.apple.com", entries.to_vec())
                .into_iter()
                .map(|e| e.addr)
                .collect::<Vec<_>>()
        };
        assert_eq!(lookup()[0], a);
        let _second = TcpListener::bind(b).unwrap();
        drop(first);
        assert_eq!(lookup(), vec![b]);
    }

    #[test]
    fn playback_never_returns_a_dead_only_list() {
        let Ok(socket) = std::net::TcpListener::bind("[::1]:0") else {
            return;
        };
        let addr = socket.local_addr().unwrap();
        drop(socket);
        let entry = Entry {
            family: libc::AF_INET6,
            socktype: libc::SOCK_STREAM,
            protocol: libc::IPPROTO_TCP,
            addr,
        };
        assert!(reorder("PLAY.ITUNES.APPLE.COM.", vec![entry]).is_empty());
    }

    #[test]
    fn retry_reprobes_when_the_working_address_changes() {
        use std::net::TcpListener;

        let first = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = first.local_addr().unwrap();
        let b = SocketAddr::new(Ipv4Addr::new(127, 0, 0, 2).into(), a.port());
        let entries = [a, b].map(|addr| Entry {
            family: libc::AF_INET,
            socktype: libc::SOCK_STREAM,
            protocol: libc::IPPROTO_TCP,
            addr,
        });
        let preferred = || reorder("edge.test", entries.to_vec())[0].addr;
        assert_eq!(preferred(), a);
        let _second = TcpListener::bind(b).unwrap();
        drop(first);
        assert_eq!(preferred(), a, "the old verdict is still cached");
        invalidate_reachability();
        assert_eq!(preferred(), b);
    }

    #[test]
    fn addrinfo_matches_bionic() {
        assert_eq!(offset_of!(AddrInfo, ai_addrlen), 16);
        assert_eq!(offset_of!(AddrInfo, ai_canonname), 24);
        assert_eq!(offset_of!(AddrInfo, ai_addr), 32);
        assert_eq!(offset_of!(AddrInfo, ai_next), 40);
        assert_eq!(size_of::<AddrInfo>(), 48);
    }

    #[test]
    fn parses_a_records_after_a_cname() {
        let query = dns_query("play.example.com").unwrap();
        let mut msg = query.clone();
        msg[2] = 0x81;
        msg[3] = 0x80;
        msg[7] = 2;
        msg.extend_from_slice(&[0xC0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 2, 0xC0, 12]);
        msg.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 23, 212, 5, 153]);
        assert_eq!(
            dns_answers(&msg, &query[..2]),
            vec![Ipv4Addr::new(23, 212, 5, 153)]
        );
    }

    #[test]
    fn numeric_lookups_round_trip_through_the_bionic_list() {
        let mut list: *mut AddrInfo = ptr::null_mut();
        let hints = AddrInfo {
            ai_flags: 0x4,
            ai_family: libc::AF_INET,
            ai_socktype: libc::SOCK_STREAM,
            ai_protocol: 0,
            ai_addrlen: 0,
            ai_canonname: ptr::null_mut(),
            ai_addr: ptr::null_mut(),
            ai_next: ptr::null_mut(),
        };
        let rc = unsafe { getaddrinfo(c"127.0.0.1".as_ptr(), c"443".as_ptr(), &hints, &mut list) };
        assert_eq!(rc, 0);
        assert!(!list.is_null());
        let addr = unsafe { socket_addr((*list).ai_addr, (*list).ai_addrlen) }.unwrap();
        assert_eq!(addr, "127.0.0.1:443".parse().unwrap());
        unsafe { freeaddrinfo(list) };
    }
}
