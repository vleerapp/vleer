use std::arch::naked_asm;
use std::ffi::{CStr, c_char, c_int, c_void};

use super::{android_errno, host_errno_for, log, logging, set_errno, table};

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct VaList {
    stack: *const u8,
    general_top: *const u8,
    vector_top: *const u8,
    general_offset: i32,
    vector_offset: i32,
}

impl VaList {
    unsafe fn word(&mut self) -> u64 {
        unsafe {
            if self.general_offset < 0 {
                let at = self.general_top.offset(self.general_offset as isize);
                self.general_offset += 8;
                at.cast::<u64>().read_unaligned()
            } else {
                let value = self.stack.cast::<u64>().read_unaligned();
                self.stack = self.stack.add(8);
                value
            }
        }
    }

    unsafe fn double(&mut self) -> f64 {
        unsafe {
            if self.vector_offset < 0 {
                let at = self.vector_top.offset(self.vector_offset as isize);
                self.vector_offset += 16;
                at.cast::<f64>().read_unaligned()
            } else {
                f64::from_bits(self.word())
            }
        }
    }

    unsafe fn quad(&mut self) -> u128 {
        unsafe {
            if self.vector_offset < 0 {
                let at = self.vector_top.offset(self.vector_offset as isize);
                self.vector_offset += 16;
                at.cast::<u128>().read_unaligned()
            } else {
                self.stack = self.stack.add(self.stack.align_offset(16));
                let value = self.stack.cast::<u128>().read_unaligned();
                self.stack = self.stack.add(16);
                value
            }
        }
    }
}

pub(super) fn quad_to_double(bits: u128) -> f64 {
    let sign = ((bits >> 127) as u64) << 63;
    let exponent = (bits >> 112) as u32 & 0x7fff;
    let fraction = (bits >> 60) as u64 & 0x000f_ffff_ffff_ffff;
    let value = match exponent {
        0x7fff => 0x7ff0_0000_0000_0000 | u64::from(bits << 16 != 0) << 51,
        _ => match exponent as i64 - 16383 + 1023 {
            ..=0 => 0,
            narrowed @ 1..2047 => (narrowed as u64) << 52 | fraction,
            _ => 0x7ff0_0000_0000_0000,
        },
    };
    f64::from_bits(sign | value)
}

pub(super) fn double_to_quad(value: f64) -> u128 {
    let bits = value.to_bits();
    let sign = u128::from(bits >> 63) << 127;
    let exponent = bits >> 52 & 0x7ff;
    let fraction = u128::from(bits & 0x000f_ffff_ffff_ffff) << 60;
    let exponent = match exponent {
        0 => return sign,
        0x7ff => 0x7fff,
        other => u128::from(other) - 1023 + 16383,
    };
    sign | exponent << 112 | fraction
}

macro_rules! one {
    ($spec:expr, $value:expr) => {{
        let value = $value;
        let needed =
            unsafe { libc::snprintf(std::ptr::null_mut(), 0, $spec.as_ptr().cast(), value) };
        let mut out = vec![0u8; needed.max(0) as usize + 1];
        unsafe {
            libc::snprintf(
                out.as_mut_ptr().cast(),
                out.len(),
                $spec.as_ptr().cast(),
                value,
            )
        };
        out.pop();
        out
    }};
}

unsafe fn wide_to_utf8(mut text: *const u32, limit: usize) -> Vec<u8> {
    let mut out = String::new();
    while !text.is_null() {
        let code = unsafe { *text };
        let next = char::from_u32(code).unwrap_or('\u{fffd}');
        if code == 0 || out.len() + next.len_utf8() > limit {
            break;
        }
        out.push(next);
        text = unsafe { text.add(1) };
    }
    out.into_bytes()
}

pub(super) unsafe fn render(format: *const c_char, arguments: *const VaList) -> Vec<u8> {
    if format.is_null() {
        return Vec::new();
    }
    let format = unsafe { CStr::from_ptr(format) }.to_bytes();
    let mut args = unsafe { *arguments };
    let mut out = Vec::new();
    let mut at = 0;
    while at < format.len() {
        if format[at] != b'%' {
            out.push(format[at]);
            at += 1;
            continue;
        }
        at += 1;
        let mut spec = vec![b'%'];
        let peek = |at: usize| format.get(at).copied().unwrap_or(0);
        while b"-+ #0'".contains(&peek(at)) {
            spec.push(format[at]);
            at += 1;
        }
        let mut precision = None;
        for part in 0..2 {
            if part == 1 {
                if peek(at) != b'.' {
                    break;
                }
                spec.push(b'.');
                at += 1;
                precision = Some(0usize);
            }
            if peek(at) == b'*' {
                let value = unsafe { args.word() } as i32;
                at += 1;
                if part == 1 && value < 0 {
                    spec.pop();
                    precision = None;
                } else {
                    spec.extend(value.to_string().bytes());
                    if part == 1 {
                        precision = Some(value as usize);
                    }
                }
            } else {
                while peek(at).is_ascii_digit() {
                    spec.push(format[at]);
                    if part == 1 {
                        precision = precision.map(|p| p * 10 + usize::from(format[at] - b'0'));
                    }
                    at += 1;
                }
            }
        }
        let mut length = Vec::new();
        while b"hljztLq".contains(&peek(at)) {
            length.push(format[at]);
            at += 1;
        }
        let conversion = peek(at);
        at += 1;
        let finish = |spec: &mut Vec<u8>, suffix: &[u8]| {
            spec.extend_from_slice(suffix);
            spec.push(0);
        };
        let wide = length == b"l";
        match conversion {
            b'%' => out.push(b'%'),
            b'd' | b'i' => {
                let raw = unsafe { args.word() };
                let value = match length.as_slice() {
                    b"hh" => i64::from(raw as i8),
                    b"h" => i64::from(raw as i16),
                    b"" => i64::from(raw as i32),
                    _ => raw as i64,
                };
                finish(&mut spec, &[b'l', b'l', conversion]);
                out.extend(one!(spec, value));
            }
            b'u' | b'o' | b'x' | b'X' => {
                let raw = unsafe { args.word() };
                let value = match length.as_slice() {
                    b"hh" => u64::from(raw as u8),
                    b"h" => u64::from(raw as u16),
                    b"" => u64::from(raw as u32),
                    _ => raw,
                };
                finish(&mut spec, &[b'l', b'l', conversion]);
                out.extend(one!(spec, value));
            }
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => {
                let value = if length == b"L" {
                    quad_to_double(unsafe { args.quad() })
                } else {
                    unsafe { args.double() }
                };
                finish(&mut spec, &[conversion]);
                out.extend(one!(spec, value));
            }
            b'c' => {
                let raw = unsafe { args.word() };
                if wide {
                    let code = char::from_u32(raw as u32).unwrap_or('\u{fffd}');
                    out.extend(code.to_string().bytes());
                } else {
                    finish(&mut spec, b"c");
                    out.extend(one!(spec, raw as c_int));
                }
            }
            b's' => {
                let pointer = unsafe { args.word() } as *const c_char;
                finish(&mut spec, b"s");
                if pointer.is_null() {
                    out.extend(one!(spec, c"(null)".as_ptr()));
                } else if wide {
                    let limit = precision.unwrap_or(usize::MAX);
                    let mut text = unsafe { wide_to_utf8(pointer.cast(), limit) };
                    text.push(0);
                    out.extend(one!(spec, text.as_ptr().cast::<c_char>()));
                } else {
                    out.extend(one!(spec, pointer));
                }
            }
            b'p' => out.extend(format!("0x{:x}", unsafe { args.word() }).bytes()),
            b'm' => {
                let code = unsafe { *super::errno_location() };
                let text = unsafe { libc::strerror(host_errno_for(code)) };
                out.extend_from_slice(unsafe { CStr::from_ptr(text) }.to_bytes());
            }
            b'n' => {
                let target = unsafe { args.word() } as *mut c_int;
                if !target.is_null() {
                    unsafe { *target = out.len() as c_int };
                }
            }
            other => {
                out.push(b'%');
                out.push(other);
            }
        }
    }
    out
}

unsafe fn copy_into(text: &[u8], buffer: *mut u8, size: usize) -> c_int {
    if size > 0 && !buffer.is_null() {
        let length = text.len().min(size - 1);
        unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), buffer, length);
            *buffer.add(length) = 0;
        }
    }
    text.len() as c_int
}

unsafe extern "C" fn vsnprintf(
    buffer: *mut u8,
    size: usize,
    format: *const c_char,
    args: *const VaList,
) -> c_int {
    unsafe { copy_into(&render(format, args), buffer, size) }
}

unsafe extern "C" fn vsnprintf_chk(
    buffer: *mut u8,
    size: usize,
    _flags: c_int,
    _buffer_size: usize,
    format: *const c_char,
    args: *const VaList,
) -> c_int {
    unsafe { vsnprintf(buffer, size, format, args) }
}

unsafe extern "C" fn vsprintf(
    buffer: *mut u8,
    format: *const c_char,
    args: *const VaList,
) -> c_int {
    unsafe { copy_into(&render(format, args), buffer, usize::MAX) }
}

unsafe extern "C" fn vsprintf_chk(
    buffer: *mut u8,
    _flags: c_int,
    _buffer_size: usize,
    format: *const c_char,
    args: *const VaList,
) -> c_int {
    unsafe { vsprintf(buffer, format, args) }
}

unsafe extern "C" fn vasprintf(
    result: *mut *mut u8,
    format: *const c_char,
    args: *const VaList,
) -> c_int {
    let text = unsafe { render(format, args) };
    let buffer = unsafe { libc::malloc(text.len() + 1) }.cast::<u8>();
    unsafe { *result = buffer };
    if buffer.is_null() {
        set_errno(android_errno(libc::ENOMEM));
        return -1;
    }
    unsafe { copy_into(&text, buffer, text.len() + 1) }
}

unsafe extern "C" fn vdprintf(fd: c_int, format: *const c_char, args: *const VaList) -> c_int {
    let text = unsafe { render(format, args) };
    super::checked(unsafe { libc::write(fd, text.as_ptr().cast(), text.len()) }) as c_int
}

unsafe extern "C" fn vfprintf(
    file: *mut c_void,
    format: *const c_char,
    args: *const VaList,
) -> c_int {
    let text = unsafe { render(format, args) };
    let file = super::files::host_file(file);
    unsafe { libc::fwrite(text.as_ptr().cast(), 1, text.len(), file) as c_int }
}

unsafe extern "C" fn vprintf(format: *const c_char, args: *const VaList) -> c_int {
    let text = unsafe { render(format, args) };
    log(format_args!("{}", String::from_utf8_lossy(&text)));
    text.len() as c_int
}

unsafe fn android_log(tag: *const c_char, text: &[u8]) {
    if logging() {
        let tag = if tag.is_null() {
            c""
        } else {
            unsafe { CStr::from_ptr(tag) }
        };
        log(format_args!(
            "{}: {}",
            tag.to_string_lossy(),
            String::from_utf8_lossy(text)
        ));
    }
}

unsafe extern "C" fn log_write(_priority: c_int, tag: *const c_char, text: *const c_char) -> c_int {
    if !text.is_null() {
        unsafe { android_log(tag, CStr::from_ptr(text).to_bytes()) };
    }
    0
}

unsafe extern "C" fn log_vprint(
    _priority: c_int,
    tag: *const c_char,
    format: *const c_char,
    args: *const VaList,
) -> c_int {
    if logging() {
        unsafe { android_log(tag, &render(format, args)) };
    }
    0
}

unsafe extern "C" fn vsyslog(_priority: c_int, format: *const c_char, args: *const VaList) {
    if logging() {
        unsafe { android_log(c"syslog".as_ptr(), &render(format, args)) };
    }
}

unsafe extern "C" fn vsscanf(
    input: *const c_char,
    format: *const c_char,
    args: *const VaList,
) -> c_int {
    let text = unsafe { CStr::from_ptr(format) }.to_bytes();
    let (mut wanted, mut at) = (0, 0);
    while at < text.len() {
        if text[at] == b'%' {
            match text.get(at + 1) {
                Some(b'%') => at += 1,
                Some(b'*') => {}
                _ => wanted += 1,
            }
        }
        at += 1;
    }
    let mut args = unsafe { *args };
    let mut p = [std::ptr::null_mut::<c_void>(); 16];
    if wanted > p.len() {
        return -1;
    }
    for slot in p.iter_mut().take(wanted) {
        *slot = unsafe { args.word() } as *mut c_void;
    }
    unsafe {
        libc::sscanf(
            input, format, p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7], p[8], p[9], p[10],
            p[11], p[12], p[13], p[14], p[15],
        )
    }
}

unsafe extern "C" fn vswprintf(
    buffer: *mut u32,
    size: usize,
    format: *const u32,
    args: *const VaList,
) -> c_int {
    let mut narrow = unsafe { wide_to_utf8(format, usize::MAX) };
    narrow.push(0);
    let text = unsafe { render(narrow.as_ptr().cast(), args) };
    let text = String::from_utf8_lossy(&text);
    let mut written = 0;
    for code in text.chars() {
        if written + 1 >= size {
            return -1;
        }
        unsafe { *buffer.add(written) = u32::from(code) };
        written += 1;
    }
    if size > 0 {
        unsafe { *buffer.add(written) = 0 };
    }
    written as c_int
}

macro_rules! variadic {
    ($name:ident => $target:ident, $named:literal) => {
        #[unsafe(naked)]
        unsafe extern "C" fn $name() {
            naked_asm!(
                "stp x29, x30, [sp, #-256]!",
                "mov x29, sp",
                "stp q0, q1, [sp, #16]",
                "stp q2, q3, [sp, #48]",
                "stp q4, q5, [sp, #80]",
                "stp q6, q7, [sp, #112]",
                "stp x0, x1, [sp, #144]",
                "stp x2, x3, [sp, #160]",
                "stp x4, x5, [sp, #176]",
                "stp x6, x7, [sp, #192]",
                "add x9, sp, #256",
                "add x10, sp, #208",
                "stp x9, x10, [sp, #208]",
                "add x9, sp, #144",
                "str x9, [sp, #224]",
                "mov w9, #{general}",
                "str w9, [sp, #232]",
                "mov w9, #-128",
                "str w9, [sp, #236]",
                "add x{named}, sp, #208",
                "bl {target}",
                "ldp x29, x30, [sp], #256",
                "ret",
                general = const -(8 - $named) * 8,
                named = const $named,
                target = sym $target,
            )
        }
    };
}

variadic!(printf => vprintf, 1);
variadic!(fprintf => vfprintf, 2);
variadic!(dprintf => vdprintf, 2);
variadic!(sprintf => vsprintf, 2);
variadic!(asprintf => vasprintf, 2);
variadic!(syslog => vsyslog, 2);
variadic!(sscanf => vsscanf, 2);
variadic!(snprintf => vsnprintf, 3);
variadic!(swprintf => vswprintf, 3);
variadic!(log_print => log_vprint, 3);

pub(super) fn lookup(name: &str) -> Option<*const c_void> {
    table!(name, {
        "printf" => printf,
        "fprintf" => fprintf,
        "dprintf" => dprintf,
        "sprintf" => sprintf,
        "asprintf" => asprintf,
        "snprintf" => snprintf,
        "swprintf" => swprintf,
        "sscanf" => sscanf,
        "syslog" => syslog,
        "vfprintf" => vfprintf,
        "vsnprintf" => vsnprintf,
        "vsprintf" => vsprintf,
        "vasprintf" => vasprintf,
        "vsscanf" => vsscanf,
        "vsyslog" => vsyslog,
        "__vsnprintf_chk" => vsnprintf_chk,
        "__vsprintf_chk" => vsprintf_chk,
        "__android_log_print" => log_print,
        "__android_log_vprint" => log_vprint,
        "__android_log_write" => log_write,
    })
}
