use std::path::Path;

pub(super) struct Mapped {
    pub elf: usize,

    pub glue: usize,
}

#[cfg(target_vendor = "apple")]
pub(super) use apple::{map, register_slot};
#[cfg(not(target_vendor = "apple"))]
pub(super) use linux::{map, register_slot};

#[cfg(target_vendor = "apple")]
mod apple {
    use std::ffi::{CStr, CString, c_char, c_ulong, c_void};
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    unsafe extern "C" {
        fn _dyld_image_count() -> u32;
        fn _dyld_get_image_name(index: u32) -> *const c_char;
        fn _dyld_get_image_header(index: u32) -> *const c_void;
        fn getsectiondata(
            header: *const c_void,
            segment: *const c_char,
            section: *const c_char,
            size: *mut c_ulong,
        ) -> *mut u8;
    }

    pub(in super::super) fn map(path: &Path) -> Result<Mapped, String> {
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        if unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW) }.is_null() {
            let error = unsafe { libc::dlerror() };
            return Err(if error.is_null() {
                "dyld refused it".to_owned()
            } else {
                unsafe { CStr::from_ptr(error) }
                    .to_string_lossy()
                    .into_owned()
            });
        }

        let wanted: Vec<_> = path.iter().rev().take(2).collect();
        let header = (0..unsafe { _dyld_image_count() })
            .find(|&index| {
                let name = unsafe { CStr::from_ptr(_dyld_get_image_name(index)) };
                let name = Path::new(std::ffi::OsStr::from_bytes(name.to_bytes()));
                name.iter().rev().take(2).eq(wanted.iter().copied())
            })
            .map(|index| unsafe { _dyld_get_image_header(index) })
            .ok_or("dyld loaded it under another name")?;
        let section = |segment: &CStr, section: &CStr| {
            let mut size = 0;
            let found =
                unsafe { getsectiondata(header, segment.as_ptr(), section.as_ptr(), &mut size) };
            (!found.is_null())
                .then_some(found as usize)
                .ok_or_else(|| format!("it has no {} section", section.to_string_lossy()))
        };
        Ok(Mapped {
            elf: section(c"__TEXT", c"__elf")?,
            glue: section(c"__DATA", c"__glue")?,
        })
    }

    pub(in super::super) fn register_slot() -> Result<usize, String> {
        let mut key: libc::pthread_key_t = 0;
        if unsafe { libc::pthread_key_create(&mut key, None) } != 0 {
            return Err("no thread-specific slot left".into());
        }
        Ok(key as usize * 8)
    }
}

#[cfg(not(target_vendor = "apple"))]
mod linux {
    use std::os::fd::AsRawFd;

    use super::*;

    unsafe extern "C" {
        fn vleer_fp_x18_offset() -> isize;
    }

    pub(in super::super) fn register_slot() -> Result<usize, String> {
        Ok(unsafe { vleer_fp_x18_offset() } as usize)
    }

    pub(in super::super) fn map(path: &Path) -> Result<Mapped, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four"));
        let long = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight"));

        let mut segments = Vec::new();
        let (mut elf, mut glue, mut end) = (0, 0, 0);
        let mut command = 32;
        for _ in 0..word(16) {
            if word(command) == 0x19 {
                let (address, size) = (long(command + 24) as usize, long(command + 32) as usize);
                let (offset, length) = (long(command + 40), long(command + 48) as usize);
                segments.push((address, offset, length, word(command + 60) as i32));
                end = end.max(address + size);
                for index in 0..word(command + 64) as usize {
                    let section = command + 72 + index * 80;
                    match &bytes[section..section + 16] {
                        b"__elf\0\0\0\0\0\0\0\0\0\0\0" => elf = long(section + 32) as usize,
                        b"__glue\0\0\0\0\0\0\0\0\0\0" => glue = long(section + 32) as usize,
                        _ => {}
                    }
                }
            }
            command += word(command + 4) as usize;
        }

        let start = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                end,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        if start == libc::MAP_FAILED {
            return Err("no room to map it".into());
        }
        for (address, offset, length, protection) in segments {
            let mapped = unsafe {
                libc::mmap(
                    start.byte_add(address),
                    length,
                    protection,
                    libc::MAP_PRIVATE | libc::MAP_FIXED,
                    file.as_raw_fd(),
                    offset as libc::off_t,
                )
            };
            if mapped == libc::MAP_FAILED {
                return Err("a segment could not be mapped".into());
            }
        }
        Ok(Mapped {
            elf: start as usize + elf,
            glue: start as usize + glue,
        })
    }
}
