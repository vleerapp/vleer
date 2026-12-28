use std::ffi::{CStr, c_int, c_void};
use std::marker::PhantomData;
use std::ptr;
use std::ptr::NonNull;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharedPtr {
    pub object: *mut c_void,
    pub control: *mut c_void,
}

impl SharedPtr {
    pub const NULL: SharedPtr = SharedPtr {
        object: ptr_null(),
        control: ptr_null(),
    };

    pub fn is_null(&self) -> bool {
        self.object.is_null()
    }
}

const fn ptr_null() -> *mut c_void {
    std::ptr::null_mut()
}

#[repr(C)]
pub struct Returned<T> {
    pub value: T,
    _spill: [usize; 3],
}

pub type Unused = Returned<[u64; 32]>;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Vector {
    pub begin: *mut c_void,
    pub end: *mut c_void,
    pub capacity: *mut c_void,
}

impl Vector {
    pub fn borrowed<T>(items: &[T]) -> Vector {
        let begin = items.as_ptr().cast_mut().cast();
        let end = unsafe { items.as_ptr().add(items.len()) }.cast_mut().cast();
        Vector {
            begin,
            end,
            capacity: end,
        }
    }

    pub unsafe fn items<T>(&self) -> &[T] {
        let (begin, end) = (self.begin as usize, self.end as usize);
        if begin == 0 || end <= begin {
            return &[];
        }
        unsafe {
            std::slice::from_raw_parts(self.begin.cast::<T>(), (end - begin) / size_of::<T>())
        }
    }
}

const INLINE_MAX: usize = 22;

#[repr(C, align(8))]
pub struct Str<'a> {
    raw: [u8; 24],
    _borrowed: PhantomData<&'a [u8]>,
}

impl<'a> Str<'a> {
    pub fn empty() -> Str<'a> {
        Str {
            raw: [0; 24],
            _borrowed: PhantomData,
        }
    }

    pub fn borrowed(text: &'a CStr) -> Str<'a> {
        Self::from_bytes(text.to_bytes())
    }

    fn from_bytes(bytes: &'a [u8]) -> Str<'a> {
        let mut raw = [0u8; 24];
        if bytes.len() <= INLINE_MAX {
            return Str::inline(bytes);
        } else {
            put_word(&mut raw, 0, (bytes.len() + 1) | 1);
            put_word(&mut raw, 1, bytes.len());
            put_word(&mut raw, 2, bytes.as_ptr() as usize);
        }
        Str {
            raw,
            _borrowed: PhantomData,
        }
    }

    fn inline(bytes: &[u8]) -> Str<'static> {
        debug_assert!(bytes.len() <= INLINE_MAX);
        let mut raw = [0u8; 24];
        raw[0] = (bytes.len() as u8) << 1;
        raw[1..1 + bytes.len()].copy_from_slice(bytes);
        Str {
            raw,
            _borrowed: PhantomData,
        }
    }

    pub fn as_ptr(&self) -> *const Str<'a> {
        self
    }

    #[allow(dead_code)]
    pub fn as_mut_ptr(&mut self) -> *mut Str<'a> {
        self
    }

    pub unsafe fn bytes(&self) -> &[u8] {
        if self.raw[0] & 1 == 0 {
            let len = usize::from(self.raw[0] >> 1).min(INLINE_MAX);
            return &self.raw[1..1 + len];
        }
        let (len, data) = (word(&self.raw, 1), word(&self.raw, 2));
        if len == 0 || data == 0 {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(data as *const u8, len) }
    }
}

pub struct OwnedStr {
    value: Str<'static>,
    heap: Option<NonNull<u8>>,
}

impl OwnedStr {
    pub fn new(text: &str) -> OwnedStr {
        let bytes = text.as_bytes();
        if bytes.len() <= INLINE_MAX {
            return OwnedStr {
                value: Str::inline(bytes),
                heap: None,
            };
        }

        let buffer = unsafe { libc::malloc(bytes.len() + 1) }.cast::<u8>();
        let heap = Some(NonNull::new(buffer).expect("out of memory"));

        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, bytes.len());
            *buffer.add(bytes.len()) = 0;
        }
        let mut raw = [0u8; 24];
        put_word(&mut raw, 0, (bytes.len() + 1) | 1);
        put_word(&mut raw, 1, bytes.len());
        put_word(&mut raw, 2, buffer as usize);
        OwnedStr {
            value: Str {
                raw,
                _borrowed: PhantomData,
            },
            heap,
        }
    }

    #[allow(dead_code)]
    pub fn as_ptr(&self) -> *const Str<'static> {
        &self.value
    }

    pub fn as_mut_ptr(&mut self) -> *mut Str<'static> {
        &mut self.value
    }
}

impl Drop for OwnedStr {
    fn drop(&mut self) {
        if let Some(heap) = self.heap.take() {
            unsafe { libc::free(heap.as_ptr().cast()) };
        }
    }
}

pub unsafe fn read_str(text: *const c_void) -> String {
    if text.is_null() {
        return String::new();
    }
    String::from_utf8_lossy(unsafe { (*text.cast::<Str<'_>>()).bytes() }).into_owned()
}

fn word(raw: &[u8; 24], index: usize) -> usize {
    usize::from_ne_bytes(
        raw[index * 8..index * 8 + 8]
            .try_into()
            .expect("eight bytes"),
    )
}

fn put_word(raw: &mut [u8; 24], index: usize, value: usize) {
    raw[index * 8..index * 8 + 8].copy_from_slice(&value.to_ne_bytes());
}

#[repr(C)]
pub struct CallableVtable {
    pub dispose: unsafe extern "C" fn(*mut Callable),
    pub dispose_delete: unsafe extern "C" fn(*mut Callable),
    pub clone: unsafe extern "C" fn(*const Callable) -> *mut Callable,
    pub clone_into: unsafe extern "C" fn(*const Callable, *mut Callable),
    pub destroy: unsafe extern "C" fn(*mut Callable),
    pub destroy_delete: unsafe extern "C" fn(*mut Callable),

    pub invoke: *const c_void,
    pub target: unsafe extern "C" fn(*const Callable, *const c_void) -> *const c_void,
    pub target_type: unsafe extern "C" fn(*const Callable) -> *const c_void,
}

unsafe impl Sync for CallableVtable {}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Callable {
    pub vtable: &'static CallableVtable,
}

#[repr(C)]
pub struct Function {
    storage: [usize; 4],
    callable: *mut Callable,
}

extern "C" fn ignore(_: *mut Callable) {}
extern "C" fn erase(this: *mut Callable) {
    unsafe { drop(Box::from_raw(this)) };
}
extern "C" fn duplicate(this: *const Callable) -> *mut Callable {
    Box::into_raw(Box::new(unsafe { *this }))
}
extern "C" fn duplicate_into(this: *const Callable, into: *mut Callable) {
    unsafe { into.write(*this) };
}
extern "C" fn no_target(_: *const Callable, _: *const c_void) -> *const c_void {
    std::ptr::null()
}
extern "C" fn no_type(_: *const Callable) -> *const c_void {
    std::ptr::null()
}

impl CallableVtable {
    pub const fn new(invoke: *const c_void) -> CallableVtable {
        CallableVtable {
            dispose: ignore,
            dispose_delete: erase,
            clone: duplicate,
            clone_into: duplicate_into,
            destroy: ignore,
            destroy_delete: erase,
            invoke,
            target: no_target,
            target_type: no_type,
        }
    }
}

impl Function {
    pub fn leak(vtable: &'static CallableVtable) -> &'static Function {
        let callable = Box::leak(Box::new(Callable { vtable }));
        Box::leak(Box::new(Function {
            storage: [0; 4],
            callable,
        }))
    }
}

#[repr(C)]
pub struct ErrorCode {
    pub value: c_int,
    _padding: c_int,
    _category: *const c_void,
}

pub unsafe fn emplace(vtable: *const c_void, size: usize, offset: usize) -> SharedPtr {
    let block = unsafe { libc::calloc(1, size) }.cast::<*const c_void>();
    assert!(!block.is_null(), "out of memory");

    unsafe { block.write(vtable.cast::<u8>().add(16).cast()) };
    SharedPtr {
        object: unsafe { block.cast::<u8>().add(offset) }.cast(),
        control: block.cast(),
    }
}
