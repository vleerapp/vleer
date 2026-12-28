use std::path::Path;

#[cfg(target_arch = "aarch64")]
const KINDS: [u32; 3] = [257, 1025, 1026];
#[cfg(target_arch = "x86_64")]
const KINDS: [u32; 3] = [1, 6, 7];

struct Region {
    start: usize,
    end: usize,
    protection: libc::c_int,
    offset: u64,
    path: String,
}

fn regions() -> Result<Vec<Region>, String> {
    let maps = std::fs::read_to_string("/proc/self/maps").map_err(|e| format!("maps: {e}"))?;
    Ok(maps
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(6, ' ');
            let (range, perms, offset) = (parts.next()?, parts.next()?, parts.next()?);
            let path = parts.nth(2)?.trim().to_owned();
            let (start, end) = range.split_once('-')?;
            let perms = perms.as_bytes();
            let mut protection = 0;
            for (at, bit) in [libc::PROT_READ, libc::PROT_WRITE, libc::PROT_EXEC]
                .into_iter()
                .enumerate()
            {
                if perms.get(at) != Some(&b'-') {
                    protection |= bit;
                }
            }
            Some(Region {
                start: usize::from_str_radix(start, 16).ok()?,
                end: usize::from_str_radix(end, 16).ok()?,
                protection,
                offset: u64::from_str_radix(offset, 16).ok()?,
                path,
            })
        })
        .collect())
}

unsafe fn read<T: Copy>(at: usize) -> T {
    unsafe { std::ptr::read_unaligned(at as *const T) }
}

struct Image {
    bias: usize,
    dynamic: usize,
}

#[cfg(target_os = "android")]
fn images(dir: &Path, skip: &str) -> Vec<Image> {
    struct Search {
        roots: Vec<String>,
        skip: String,
        found: Vec<Image>,
    }
    unsafe extern "C" fn visit(
        info: *mut libc::dl_phdr_info,
        _: libc::size_t,
        data: *mut libc::c_void,
    ) -> libc::c_int {
        let (search, info) = unsafe { (&mut *(data as *mut Search), &*info) };
        if info.dlpi_name.is_null() {
            return 0;
        }
        let name = unsafe { std::ffi::CStr::from_ptr(info.dlpi_name) }.to_string_lossy();
        if !name.ends_with(".so")
            || name.ends_with(search.skip.as_str())
            || !search
                .roots
                .iter()
                .any(|root| name.starts_with(root.as_str()))
        {
            return 0;
        }
        for index in 0..usize::from(info.dlpi_phnum) {
            let header = unsafe { &*info.dlpi_phdr.add(index) };
            if header.p_type == libc::PT_DYNAMIC {
                search.found.push(Image {
                    bias: info.dlpi_addr as usize,
                    dynamic: header.p_vaddr as usize,
                });
            }
        }
        0
    }
    let mut search = Search {
        roots: roots(dir),
        skip: skip.to_owned(),
        found: Vec::new(),
    };
    unsafe { libc::dl_iterate_phdr(Some(visit), &mut search as *mut Search as *mut _) };
    search.found
}

#[cfg(not(target_os = "android"))]
fn images(dir: &Path, skip: &str) -> Vec<Image> {
    let Ok(all) = regions() else {
        return Vec::new();
    };
    let roots = roots(dir);
    all.iter()
        .filter(|r| {
            r.offset == 0
                && r.path.ends_with(".so")
                && roots.iter().any(|root| r.path.starts_with(root.as_str()))
                && !r.path.ends_with(skip)
        })
        .filter_map(|first| unsafe { header(first.start) })
        .collect()
}

fn roots(dir: &Path) -> Vec<String> {
    [Some(dir.to_path_buf()), dir.canonicalize().ok()]
        .into_iter()
        .flatten()
        .filter_map(|path| path.to_str().map(str::to_owned))
        .collect()
}

#[cfg(not(target_os = "android"))]
unsafe fn header(base: usize) -> Option<Image> {
    if unsafe { read::<[u8; 4]>(base) } != *b"\x7fELF" {
        return None;
    }
    let (headers, size, count) = unsafe {
        (
            base + read::<u64>(base + 32) as usize,
            usize::from(read::<u16>(base + 54)),
            usize::from(read::<u16>(base + 56)),
        )
    };
    let (mut lowest, mut dynamic) = (usize::MAX, 0);
    for index in 0..count {
        let at = headers + index * size;
        let (kind, address) = unsafe { (read::<u32>(at), read::<u64>(at + 16) as usize) };
        match kind {
            1 => lowest = lowest.min(address),
            2 => dynamic = address,
            _ => {}
        }
    }
    (dynamic != 0 && lowest != usize::MAX).then(|| Image {
        bias: base - lowest,
        dynamic,
    })
}

pub unsafe fn redirect(dir: &Path, skip: &str, symbol: &str, to: usize) -> Result<usize, String> {
    let all = regions()?;
    let mut changed = 0;
    for image in images(dir, skip) {
        changed += unsafe { patch(&image, &all, symbol, to)? };
    }
    Ok(changed)
}

unsafe fn patch(image: &Image, all: &[Region], symbol: &str, to: usize) -> Result<usize, String> {
    let (bias, dynamic) = (image.bias, image.dynamic);
    let (mut symbols, mut strings) = (0, 0);
    let mut tables = [(0usize, 0usize); 2];
    let mut at = bias + dynamic;
    loop {
        let (tag, value) = unsafe { (read::<u64>(at), read::<u64>(at + 8) as usize) };
        at += 16;
        match tag {
            0 => break,
            2 => tables[1].1 = value,
            5 => strings = bias + value,
            6 => symbols = bias + value,
            7 => tables[0].0 = bias + value,
            8 => tables[0].1 = value,
            23 => tables[1].0 = bias + value,
            _ => {}
        }
    }
    if symbols == 0 || strings == 0 {
        return Ok(0);
    }
    let mut changed = 0;
    for (table, length) in tables {
        if table == 0 {
            continue;
        }
        for entry in (table..table + length).step_by(24) {
            let (offset, info, addend) = unsafe {
                (
                    read::<u64>(entry) as usize,
                    read::<u64>(entry + 8),
                    read::<i64>(entry + 16),
                )
            };
            let (kind, index) = (info as u32, (info >> 32) as usize);
            if index == 0 || !KINDS.contains(&kind) {
                continue;
            }
            let name = unsafe {
                let at = symbols + index * 24;
                std::ffi::CStr::from_ptr((strings + read::<u32>(at) as usize) as *const _)
            };
            if name.to_bytes() != symbol.as_bytes() {
                continue;
            }
            let value = if kind == KINDS[0] {
                to.wrapping_add_signed(addend as isize)
            } else {
                to
            };
            unsafe { write(bias + offset, value, all)? };
            changed += 1;
        }
    }
    Ok(changed)
}

unsafe fn write(place: usize, value: usize, all: &[Region]) -> Result<(), String> {
    let region = all
        .iter()
        .find(|r| (r.start..r.end).contains(&place))
        .ok_or("an import table is not in memory")?;
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(0x1000) as usize;
    let page = place & !(size - 1);
    let long = (place + 8).next_multiple_of(size) - page;
    let writable = region.protection & libc::PROT_WRITE != 0;
    if !writable
        && unsafe { libc::mprotect(page as *mut _, long, region.protection | libc::PROT_WRITE) }
            != 0
    {
        return Err("could not unlock an import table".into());
    }
    unsafe { (place as *mut usize).write_unaligned(value) };
    if !writable {
        unsafe { libc::mprotect(page as *mut _, long, region.protection) };
    }
    Ok(())
}
