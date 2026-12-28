mod map;
mod shim;

use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

const IN_DEPENDENCY_ORDER: [&str; 17] = [
    "libcxx_shared",
    "libBlocksRuntime",
    "libdispatch",
    "libicudata_sv_apple",
    "libicuuc_sv_apple",
    "libicui18n_sv_apple",
    "libcurl",
    "libxml2",
    "libCoreFoundation",
    "libCoreADI",
    "libCoreFP",
    "libCoreLSKD",
    "libmediaplatform",
    "libstoreservicescore",
    "libdaapkit",
    "libmedialibrarycore",
    "libandroidappmusic",
];

const GLUE_GUARD: usize = 0x28;
const GLUE_SLOT: usize = 0x30;
const GLUE_SYSCALL: usize = 0x38;

#[derive(Debug, Clone)]
pub struct Layout {
    #[allow(dead_code)]
    pub runtime: PathBuf,
}

fn images() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("VLEER_FAIRPLAY_IMAGES") {
        return Ok(dir.into());
    }
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let bundle = executable.parent().ok_or("the app has no directory")?;

    Ok(if cfg!(target_os = "macos") {
        bundle.join("../Frameworks")
    } else {
        bundle.join("Frameworks")
    })
}

struct Image {
    name: &'static CStr,
    base: usize,
    headers: usize,
    header_count: u16,
    end: usize,
}

struct Loaded {
    images: Vec<Image>,
    symbols: HashMap<&'static str, usize>,
}

static LOADED: OnceLock<Loaded> = OnceLock::new();

static REWIRED: AtomicUsize = AtomicUsize::new(0);

pub struct Android {
    loaded: &'static Loaded,
}

impl Android {
    pub fn load(_: &Layout) -> Result<Android, String> {
        if let Some(loaded) = LOADED.get() {
            return Ok(Android { loaded });
        }
        let dir = images()?;
        let mut libraries = Vec::new();
        for name in IN_DEPENDENCY_ORDER {
            let mapped = map::map(&dir.join(format!("{name}.framework")).join(name))
                .map_err(|e| format!("could not load {name}: {e}"))?;
            libraries.push(unsafe { Elf::read(name, mapped) }?);
        }

        let mut symbols = HashMap::new();
        for library in &libraries {
            for symbol in unsafe { library.symbols() } {
                if symbol.defined() {
                    symbols
                        .entry(symbol.name)
                        .or_insert(library.base + symbol.value);
                }
            }
        }

        let mut images = Vec::new();
        for (library, name) in libraries.iter().zip(IN_DEPENDENCY_ORDER) {
            images.push(Image {
                name: Box::leak(
                    std::ffi::CString::new(format!("{name}.so"))
                        .expect("fixed name")
                        .into_boxed_c_str(),
                ),
                base: library.base,
                headers: library.headers,
                header_count: library.header_count,
                end: library.base + library.size,
            });
        }
        let loaded = LOADED.get_or_init(|| Loaded { images, symbols });

        let slot = map::register_slot()?;
        let mut guard = 0u64;
        if unsafe { libc::getentropy((&raw mut guard).cast(), 8) } != 0 {
            return Err("no randomness for the stack guard".into());
        }
        let mut missing = Vec::new();
        for library in &libraries {
            unsafe {
                let glue = library.glue as *mut u8;

                glue.add(GLUE_GUARD).cast::<u64>().write(guard & !0xff);
                glue.add(GLUE_SLOT).cast::<usize>().write(slot);
                glue.add(GLUE_SYSCALL)
                    .cast::<usize>()
                    .write(shim::syscall_handler as *const () as usize);
                library.relocate(loaded, &mut missing)?;
            }
        }
        if REWIRED.load(Ordering::Relaxed) == 0 {
            return Err("could not turn on certificate checks in Apple's libraries".into());
        }
        if !missing.is_empty() {
            missing.sort_unstable();
            missing.dedup();
            return Err(format!("nothing provides {}", missing.join(", ")));
        }
        for library in &libraries {
            unsafe { library.initialise() };
        }
        Ok(Android { loaded })
    }

    pub unsafe fn symbol(&self, name: &CStr) -> Result<*mut c_void, String> {
        name.to_str()
            .ok()
            .and_then(|name| self.loaded.symbols.get(name))
            .map(|&address| address as *mut c_void)
            .ok_or_else(|| {
                format!(
                    "Apple's libraries have no {}; build the app again",
                    name.to_string_lossy()
                )
            })
    }
}

struct Symbol {
    name: &'static str,
    value: usize,
    bind: u8,
    section: u16,
}

impl Symbol {
    fn defined(&self) -> bool {
        matches!(self.bind, 1 | 2) && self.section != 0 && !self.name.is_empty()
    }
}

struct Elf {
    name: &'static str,
    base: usize,
    glue: usize,
    size: usize,
    headers: usize,
    header_count: u16,
    symbols: usize,
    symbol_count: usize,
    strings: usize,
    relocations: [(usize, usize); 2],
    init: usize,
    init_array: (usize, usize),
}

unsafe fn read<T: Copy>(at: usize) -> T {
    unsafe { std::ptr::read_unaligned(at as *const T) }
}

impl Elf {
    unsafe fn read(name: &'static str, mapped: map::Mapped) -> Result<Elf, String> {
        let base = mapped.elf;
        if unsafe { read::<[u8; 4]>(base) } != *b"\x7fELF" {
            return Err(format!("{name} holds no library"));
        }
        let headers = base + unsafe { read::<u64>(base + 32) } as usize;
        let header_count = unsafe { read::<u16>(base + 56) };
        let mut dynamic = 0;
        let mut size = 0;
        for index in 0..usize::from(header_count) {
            let header = headers + index * 56;
            let (kind, address, length) = unsafe {
                (
                    read::<u32>(header),
                    read::<u64>(header + 16) as usize,
                    read::<u64>(header + 40) as usize,
                )
            };
            match kind {
                1 => size = size.max(address + length),
                2 => dynamic = base + address,
                _ => {}
            }
        }
        if dynamic == 0 {
            return Err(format!("{name} has no dynamic section"));
        }
        let mut elf = Elf {
            name,
            base,
            glue: mapped.glue,
            size,
            headers,
            header_count,
            symbols: 0,
            symbol_count: 0,
            strings: 0,
            relocations: [(0, 0); 2],
            init: 0,
            init_array: (0, 0),
        };
        let (mut hash, mut gnu_hash) = (0, 0);
        loop {
            let (tag, value) = unsafe { (read::<u64>(dynamic), read::<u64>(dynamic + 8) as usize) };
            dynamic += 16;
            match tag {
                0 => break,
                2 => elf.relocations[1].1 = value,
                4 => hash = base + value,
                5 => elf.strings = base + value,
                6 => elf.symbols = base + value,
                7 => elf.relocations[0].0 = base + value,
                8 => elf.relocations[0].1 = value,
                12 => elf.init = base + value,
                23 => elf.relocations[1].0 = base + value,
                25 => elf.init_array.0 = base + value,
                27 => elf.init_array.1 = value,
                0x6fff_fef5 => gnu_hash = base + value,
                _ => {}
            }
        }
        elf.symbol_count = if hash != 0 {
            unsafe { read::<u32>(hash + 4) as usize }
        } else if gnu_hash != 0 {
            unsafe { count_gnu_hash(gnu_hash) }
        } else {
            return Err(format!("{name} has no symbol hash"));
        };
        Ok(elf)
    }

    unsafe fn symbol(&self, index: usize) -> Symbol {
        let at = self.symbols + index * 24;
        unsafe {
            let name = CStr::from_ptr((self.strings + read::<u32>(at) as usize) as *const c_char);
            Symbol {
                name: name.to_str().unwrap_or_default(),
                bind: read::<u8>(at + 4) >> 4,
                section: read::<u16>(at + 6),
                value: read::<u64>(at + 8) as usize,
            }
        }
    }

    unsafe fn symbols(&self) -> impl Iterator<Item = Symbol> + '_ {
        (0..self.symbol_count).map(|index| unsafe { self.symbol(index) })
    }

    unsafe fn relocate(
        &self,
        loaded: &Loaded,
        missing: &mut Vec<&'static str>,
    ) -> Result<(), String> {
        for (table, length) in self.relocations {
            for entry in (table..table + length).step_by(24) {
                let (place, info, addend) = unsafe {
                    (
                        self.base + read::<u64>(entry) as usize,
                        read::<u64>(entry + 8),
                        read::<i64>(entry + 16) as isize,
                    )
                };
                let (kind, index) = (info as u32, (info >> 32) as usize);
                let value = match kind {
                    1027 => self.base.wrapping_add_signed(addend),
                    257 | 1025 | 1026 => {
                        let symbol = unsafe { self.symbol(index) };
                        let found =
                            if symbol.bind == 0 {
                                Some(self.base + symbol.value)
                            } else {
                                loaded.symbols.get(symbol.name).copied().or_else(|| {
                                    provided(symbol.name).map(|address| address as usize)
                                })
                            };
                        let found = match (symbol.name, found) {
                            ("curl_easy_setopt", Some(real)) if self.name != "libcurl" => {
                                REWIRED.fetch_add(1, Ordering::Relaxed);
                                Some(crate::tls::wrap(real))
                            }
                            (_, found) => found,
                        };
                        match found {
                            Some(address) => address.wrapping_add_signed(addend),

                            None if symbol.bind == 2 => 0,
                            None => {
                                missing.push(symbol.name);
                                continue;
                            }
                        }
                    }
                    0 => continue,
                    other => return Err(format!("{}: relocation type {other}", self.name)),
                };
                unsafe { (place as *mut usize).write_unaligned(value) };
            }
        }
        Ok(())
    }

    unsafe fn initialise(&self) {
        type Initialiser = unsafe extern "C" fn(c_int, *const usize, *const usize);
        let none = [0usize; 2];
        let run = |address: usize| {
            if address != 0 && address != usize::MAX {
                let function = unsafe { std::mem::transmute::<usize, Initialiser>(address) };
                unsafe { function(0, none.as_ptr(), none.as_ptr()) };
            }
        };
        if self.init != 0 {
            run(self.init);
        }
        let (array, length) = self.init_array;
        for entry in (array..array + length).step_by(8) {
            run(unsafe { read::<usize>(entry) });
        }
    }
}

unsafe fn count_gnu_hash(table: usize) -> usize {
    unsafe {
        let buckets = read::<u32>(table) as usize;
        let first = read::<u32>(table + 4) as usize;
        let filters = read::<u32>(table + 8) as usize;
        let bucket_table = table + 16 + filters * 8;
        let chains = bucket_table + buckets * 4;
        let mut last = (0..buckets)
            .map(|at| read::<u32>(bucket_table + at * 4) as usize)
            .max()
            .unwrap_or(0);
        if last < first {
            return first;
        }
        while read::<u32>(chains + (last - first) * 4) & 1 == 0 {
            last += 1;
        }
        last + 1
    }
}

fn provided(name: &str) -> Option<*const c_void> {
    let own: Option<*const c_void> = match name {
        "dlopen" => Some(open as *const () as _),
        "dlsym" => Some(find as *const () as _),
        "dlclose" => Some(close as *const () as _),
        "dlerror" => Some(last_error as *const () as _),
        "dladdr" => Some(address_info as *const () as _),
        "dl_iterate_phdr" => Some(iterate as *const () as _),
        _ => None,
    };
    own.or_else(|| shim::lookup(name))
}

unsafe extern "C" fn open(name: *const c_char, _: c_int) -> usize {
    if name.is_null() {
        return 1;
    }
    let name = unsafe { CStr::from_ptr(name) }.to_bytes();
    let file = name.rsplit(|&byte| byte == b'/').next().unwrap_or(name);
    shim::log(format_args!("dlopen {}", String::from_utf8_lossy(name)));
    LOADED
        .get()
        .and_then(|loaded| {
            loaded
                .images
                .iter()
                .position(|image| image.name.to_bytes() == file)
        })
        .map_or(1, |index| index + 2)
}

unsafe extern "C" fn find(_: usize, name: *const c_char) -> *const c_void {
    let Ok(name) = unsafe { CStr::from_ptr(name) }.to_str() else {
        return std::ptr::null();
    };
    let found = LOADED
        .get()
        .and_then(|loaded| loaded.symbols.get(name))
        .map(|&address| address as *const c_void)
        .or_else(|| provided(name));
    shim::log(format_args!(
        "dlsym {name}{}",
        if found.is_some() { "" } else { " (none)" }
    ));
    found.unwrap_or(std::ptr::null())
}

unsafe extern "C" fn close(_: usize) -> c_int {
    0
}

unsafe extern "C" fn last_error() -> *const c_char {
    std::ptr::null()
}

#[repr(C)]
struct AddressInfo {
    file: *const c_char,
    base: usize,
    symbol: *const c_char,
    address: usize,
}

unsafe extern "C" fn address_info(address: usize, out: *mut AddressInfo) -> c_int {
    let found = LOADED.get().and_then(|loaded| {
        loaded
            .images
            .iter()
            .find(|image| (image.base..image.end).contains(&address))
    });
    let Some(image) = found else {
        return 0;
    };
    unsafe {
        out.write(AddressInfo {
            file: image.name.as_ptr(),
            base: image.base,
            symbol: std::ptr::null(),
            address: 0,
        })
    };
    1
}

#[repr(C)]
struct HeaderInfo {
    base: usize,
    name: *const c_char,
    headers: usize,
    header_count: u16,
    added: u64,
    removed: u64,
    tls_module: usize,
    tls_data: usize,
}

type Visitor = unsafe extern "C" fn(*const HeaderInfo, usize, *mut c_void) -> c_int;

unsafe extern "C" fn iterate(visit: Visitor, data: *mut c_void) -> c_int {
    let Some(loaded) = LOADED.get() else {
        return 0;
    };
    for image in &loaded.images {
        let info = HeaderInfo {
            base: image.base,
            name: image.name.as_ptr(),
            headers: image.headers,
            header_count: image.header_count,
            added: loaded.images.len() as u64,
            removed: 0,
            tls_module: 0,
            tls_data: 0,
        };
        let status = unsafe { visit(&info, size_of::<HeaderInfo>(), data) };
        if status != 0 {
            return status;
        }
    }
    0
}
