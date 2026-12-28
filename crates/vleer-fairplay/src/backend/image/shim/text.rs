use std::arch::aarch64::uint8x16_t;
use std::ffi::{CStr, c_char, c_int, c_void};

use super::format::double_to_quad;
use super::{android_errno, clear_host_errno, host_errno, host_errno_for, set_errno, table};

const INVALID: usize = usize::MAX;
const INCOMPLETE: usize = usize::MAX - 1;

fn decode(bytes: &[u8]) -> Result<(char, usize), usize> {
    let width = match bytes.first() {
        None => return Err(INCOMPLETE),
        Some(0x00..=0x7f) => 1,
        Some(0xc2..=0xdf) => 2,
        Some(0xe0..=0xef) => 3,
        Some(0xf0..=0xf4) => 4,
        Some(_) => return Err(INVALID),
    };
    let Some(part) = bytes.get(..width) else {
        return Err(INCOMPLETE);
    };
    std::str::from_utf8(part)
        .ok()
        .and_then(|text| text.chars().next())
        .map(|c| (c, width))
        .ok_or(INVALID)
}

unsafe extern "C" fn mbrtowc(
    out: *mut u32,
    input: *const u8,
    length: usize,
    _state: *mut c_void,
) -> usize {
    if input.is_null() {
        return 0;
    }
    let mut bytes = [0u8; 4];
    let mut count = 0;

    while count < length.min(4) {
        bytes[count] = unsafe { *input.add(count) };
        count += 1;
        if bytes[count - 1] == 0 || decode(&bytes[..count]) != Err(INCOMPLETE) {
            break;
        }
    }
    match decode(&bytes[..count]) {
        Ok((c, width)) => {
            if !out.is_null() {
                unsafe { *out = u32::from(c) };
            }
            if c == '\0' { 0 } else { width }
        }
        Err(error) => {
            if error == INVALID {
                set_errno(84);
            }
            error
        }
    }
}

unsafe extern "C" fn mbrlen(input: *const u8, length: usize, state: *mut c_void) -> usize {
    unsafe { mbrtowc(std::ptr::null_mut(), input, length, state) }
}

unsafe extern "C" fn mbtowc(out: *mut u32, input: *const u8, length: usize) -> c_int {
    if input.is_null() {
        return 0;
    }
    match unsafe { mbrtowc(out, input, length, std::ptr::null_mut()) } {
        INVALID | INCOMPLETE => -1,
        width => width as c_int,
    }
}

unsafe extern "C" fn wcrtomb(out: *mut u8, value: u32, _state: *mut c_void) -> usize {
    if out.is_null() {
        return 1;
    }
    let Some(c) = char::from_u32(value) else {
        set_errno(84);
        return INVALID;
    };
    let mut bytes = [0u8; 4];
    let text = c.encode_utf8(&mut bytes);
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out, text.len()) };
    text.len()
}

unsafe extern "C" fn mbsnrtowcs(
    out: *mut u32,
    input: *mut *const u8,
    mut available: usize,
    length: usize,
    state: *mut c_void,
) -> usize {
    let mut at = unsafe { *input };
    let mut written = 0;
    while (out.is_null() || written < length) && available > 0 {
        let mut value = 0;
        match unsafe { mbrtowc(&mut value, at, available, state) } {
            INVALID => return INVALID,
            INCOMPLETE => {
                at = unsafe { at.add(available) };
                break;
            }
            0 => {
                if !out.is_null() {
                    unsafe {
                        *out.add(written) = 0;
                        *input = std::ptr::null();
                    }
                }
                return written;
            }
            width => {
                if !out.is_null() {
                    unsafe { *out.add(written) = value };
                }
                at = unsafe { at.add(width) };
                available -= width;
                written += 1;
            }
        }
    }
    if !out.is_null() {
        unsafe { *input = at };
    }
    written
}

unsafe extern "C" fn mbsrtowcs(
    out: *mut u32,
    input: *mut *const u8,
    length: usize,
    state: *mut c_void,
) -> usize {
    unsafe { mbsnrtowcs(out, input, usize::MAX, length, state) }
}

unsafe extern "C" fn wcsnrtombs(
    out: *mut u8,
    input: *mut *const u32,
    mut available: usize,
    length: usize,
    _state: *mut c_void,
) -> usize {
    let mut at = unsafe { *input };
    let mut written = 0;
    while available > 0 {
        let Some(c) = char::from_u32(unsafe { *at }) else {
            set_errno(84);
            return INVALID;
        };
        let mut bytes = [0u8; 4];
        let text = c.encode_utf8(&mut bytes);
        if !out.is_null() {
            if written + text.len() > length {
                break;
            }
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), out.add(written), text.len()) };
        }
        if c == '\0' {
            if !out.is_null() {
                unsafe { *input = std::ptr::null() };
            }
            return written;
        }
        written += text.len();
        at = unsafe { at.add(1) };
        available -= 1;
    }
    if !out.is_null() {
        unsafe { *input = at };
    }
    written
}

unsafe extern "C" fn btowc(value: c_int) -> u32 {
    if (0..0x80).contains(&value) {
        value as u32
    } else {
        u32::MAX
    }
}

unsafe extern "C" fn wctob(value: u32) -> c_int {
    if value < 0x80 { value as c_int } else { -1 }
}

unsafe extern "C" fn longest_character() -> usize {
    4
}

unsafe extern "C" fn new_locale() -> *mut c_void {
    std::ptr::without_provenance_mut(1)
}

unsafe extern "C" fn free_locale(_: *mut c_void) {}

unsafe extern "C" fn set_locale(_: c_int, _: *const c_char) -> *const c_char {
    c"C.UTF-8".as_ptr()
}

#[repr(C)]
struct Conventions {
    text: [*const c_char; 10],
    numbers: [c_char; 14],
}

unsafe impl Sync for Conventions {}

static CONVENTIONS: Conventions = Conventions {
    text: [
        c".".as_ptr(),
        c"".as_ptr(),
        c"".as_ptr(),
        c"".as_ptr(),
        c"".as_ptr(),
        c"".as_ptr(),
        c"".as_ptr(),
        c"".as_ptr(),
        c"".as_ptr(),
        c"".as_ptr(),
    ],
    numbers: [127; 14],
};

unsafe extern "C" fn conventions() -> *const c_void {
    (&raw const CONVENTIONS).cast()
}

fn parsed<T>(parse: impl FnOnce() -> T) -> T {
    clear_host_errno();
    let value = parse();
    let error = host_errno();
    if error != 0 {
        set_errno(android_errno(error));
    }
    value
}

macro_rules! integers {
    ($($name:ident = $host:ident($text:ty) -> $result:ty;)*) => {
        $(unsafe extern "C" fn $name(text: $text, end: *mut $text, base: c_int) -> $result {
            parsed(|| unsafe { $host(text, end, base) })
        })*
    };
}

unsafe extern "C" {
    #[link_name = "strtol"]
    fn host_strtol(text: *const c_char, end: *mut *const c_char, base: c_int) -> i64;
    #[link_name = "strtoul"]
    fn host_strtoul(text: *const c_char, end: *mut *const c_char, base: c_int) -> u64;
    #[link_name = "wcstol"]
    fn host_wcstol(text: *const u32, end: *mut *const u32, base: c_int) -> i64;
    #[link_name = "wcstoul"]
    fn host_wcstoul(text: *const u32, end: *mut *const u32, base: c_int) -> u64;
    #[link_name = "strtod"]
    fn host_strtod(text: *const c_char, end: *mut *const c_char) -> f64;
    #[link_name = "strtof"]
    fn host_strtof(text: *const c_char, end: *mut *const c_char) -> f32;
    #[link_name = "wcstod"]
    fn host_wcstod(text: *const u32, end: *mut *const u32) -> f64;
}

integers! {
    strtol = host_strtol(*const c_char) -> i64;
    strtoul = host_strtoul(*const c_char) -> u64;
    wcstol = host_wcstol(*const u32) -> i64;
    wcstoul = host_wcstoul(*const u32) -> u64;
}

unsafe extern "C" fn strtod(text: *const c_char, end: *mut *const c_char) -> f64 {
    parsed(|| unsafe { host_strtod(text, end) })
}

unsafe extern "C" fn strtof(text: *const c_char, end: *mut *const c_char) -> f32 {
    parsed(|| unsafe { host_strtof(text, end) })
}

fn quad(value: f64) -> uint8x16_t {
    unsafe { std::mem::transmute::<u128, uint8x16_t>(double_to_quad(value)) }
}

#[allow(improper_ctypes_definitions)]
unsafe extern "C" fn strtold(text: *const c_char, end: *mut *const c_char) -> uint8x16_t {
    quad(parsed(|| unsafe { host_strtod(text, end) }))
}

#[allow(improper_ctypes_definitions)]
unsafe extern "C" fn wcstold(text: *const u32, end: *mut *const u32) -> uint8x16_t {
    quad(parsed(|| unsafe { host_wcstod(text, end) }))
}

unsafe extern "C" fn strerror(code: c_int) -> *const c_char {
    unsafe { libc::strerror(host_errno_for(code)) }
}

unsafe extern "C" fn strerror_r(code: c_int, out: *mut c_char, length: usize) -> c_int {
    let text = unsafe { CStr::from_ptr(strerror(code)) }.to_bytes();
    if length == 0 {
        return 34;
    }
    let count = text.len().min(length - 1);
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr().cast(), out, count);
        *out.add(count) = 0;
    }
    if count < text.len() { 34 } else { 0 }
}

pub(super) fn lookup(name: &str) -> Option<*const c_void> {
    table!(name, {
        "mbrtowc" => mbrtowc,
        "mbrlen" => mbrlen,
        "mbtowc" => mbtowc,
        "wcrtomb" => wcrtomb,
        "mbsrtowcs" => mbsrtowcs,
        "mbsnrtowcs" => mbsnrtowcs,
        "wcsnrtombs" => wcsnrtombs,
        "btowc" => btowc,
        "wctob" => wctob,
        "__ctype_get_mb_cur_max" => longest_character,
        "newlocale" => new_locale,
        "uselocale" => new_locale,
        "freelocale" => free_locale,
        "setlocale" => set_locale,
        "localeconv" => conventions,
        "strtol" => strtol,
        "strtoll" => strtol,
        "strtoll_l" => strtol,
        "strtoul" => strtoul,
        "strtoull" => strtoul,
        "strtoull_l" => strtoul,
        "wcstol" => wcstol,
        "wcstoll" => wcstol,
        "wcstoul" => wcstoul,
        "wcstoull" => wcstoul,
        "strtod" => strtod,
        "strtof" => strtof,
        "strtold" => strtold,
        "strtold_l" => strtold,
        "wcstold" => wcstold,
        "strerror" => strerror,
        "strerror_r" => strerror_r,
    })
}
