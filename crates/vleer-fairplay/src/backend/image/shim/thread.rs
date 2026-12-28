use std::cell::{RefCell, UnsafeCell};
use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{android_errno, set_errno, table};

const FIRST: u32 = 0x1_0000;

struct Objects<T> {
    slots: RwLock<Vec<Option<Box<T>>>>,
}

impl<T> Objects<T> {
    const fn new() -> Objects<T> {
        Objects {
            slots: RwLock::new(Vec::new()),
        }
    }

    fn find(&self, number: u32) -> Option<*const T> {
        let slots = self.slots.read().unwrap_or_else(PoisonError::into_inner);
        let slot = slots.get((number - FIRST) as usize)?;
        slot.as_deref().map(std::ptr::from_ref)
    }

    unsafe fn get(&self, word: *mut c_void, make: impl Fn(u32) -> Box<T>) -> *const T {
        let word = unsafe { AtomicU32::from_ptr(word.cast()) };
        loop {
            let current = word.load(Ordering::Acquire);
            if current >= FIRST
                && let Some(found) = self.find(current)
            {
                return found;
            }
            let mut slots = self.slots.write().unwrap_or_else(PoisonError::into_inner);
            if word.load(Ordering::Acquire) != current {
                continue;
            }
            let initialiser = if current >= FIRST { 0 } else { current };
            let index = slots
                .iter()
                .position(Option::is_none)
                .unwrap_or(slots.len());
            if index == slots.len() {
                slots.push(None);
            }
            let object = slots[index].insert(make(initialiser));
            let found = std::ptr::from_ref::<T>(object);
            word.store(FIRST + index as u32, Ordering::Release);
            return found;
        }
    }

    unsafe fn remove(&self, word: *mut c_void) -> Option<Box<T>> {
        let word = unsafe { AtomicU32::from_ptr(word.cast()) };
        let number = word.swap(0, Ordering::AcqRel);
        let index = number.checked_sub(FIRST)? as usize;
        let mut slots = self.slots.write().unwrap_or_else(PoisonError::into_inner);
        slots.get_mut(index)?.take()
    }
}

struct Lock(UnsafeCell<libc::pthread_mutex_t>);
struct Signal(UnsafeCell<libc::pthread_cond_t>);
struct Shared(UnsafeCell<libc::pthread_rwlock_t>);
struct Semaphore {
    count: Mutex<u32>,
    changed: Condvar,
}

unsafe impl Sync for Lock {}
unsafe impl Send for Lock {}
unsafe impl Sync for Signal {}
unsafe impl Send for Signal {}
unsafe impl Sync for Shared {}
unsafe impl Send for Shared {}

static LOCKS: Objects<Lock> = Objects::new();
static SIGNALS: Objects<Signal> = Objects::new();
static SHARED: Objects<Shared> = Objects::new();
static SEMAPHORES: Objects<Semaphore> = Objects::new();

fn result(host: c_int) -> c_int {
    android_errno(host)
}

fn new_lock(kind: u32) -> Box<Lock> {
    let kind = match kind {
        1 | 0x4000 => libc::PTHREAD_MUTEX_RECURSIVE,
        2 | 0x8000 => libc::PTHREAD_MUTEX_ERRORCHECK,
        _ => libc::PTHREAD_MUTEX_NORMAL,
    };
    let lock = Box::new(Lock(UnsafeCell::new(libc::PTHREAD_MUTEX_INITIALIZER)));
    unsafe {
        let mut attributes: libc::pthread_mutexattr_t = std::mem::zeroed();
        libc::pthread_mutexattr_init(&mut attributes);
        libc::pthread_mutexattr_settype(&mut attributes, kind);
        libc::pthread_mutex_init(lock.0.get(), &attributes);
        libc::pthread_mutexattr_destroy(&mut attributes);
    }
    lock
}

unsafe fn lock_of(mutex: *mut c_void) -> *mut libc::pthread_mutex_t {
    unsafe { (*LOCKS.get(mutex, new_lock)).0.get() }
}

unsafe extern "C" fn mutex_init(mutex: *mut c_void, attributes: *const i64) -> c_int {
    unsafe {
        let kind = if attributes.is_null() {
            0
        } else {
            *attributes as u32
        };
        mutex.cast::<u32>().write(match kind {
            1 => 0x4000,
            2 => 0x8000,
            _ => 0,
        });
        lock_of(mutex);
    }
    0
}

unsafe extern "C" fn mutex_lock(mutex: *mut c_void) -> c_int {
    result(unsafe { libc::pthread_mutex_lock(lock_of(mutex)) })
}

unsafe extern "C" fn mutex_trylock(mutex: *mut c_void) -> c_int {
    result(unsafe { libc::pthread_mutex_trylock(lock_of(mutex)) })
}

unsafe extern "C" fn mutex_unlock(mutex: *mut c_void) -> c_int {
    result(unsafe { libc::pthread_mutex_unlock(lock_of(mutex)) })
}

unsafe extern "C" fn mutex_destroy(mutex: *mut c_void) -> c_int {
    if let Some(lock) = unsafe { LOCKS.remove(mutex) } {
        unsafe { libc::pthread_mutex_destroy(lock.0.get()) };
    }
    0
}

unsafe extern "C" fn mutexattr_init(attributes: *mut i64) -> c_int {
    unsafe { *attributes = 0 };
    0
}

unsafe extern "C" fn mutexattr_settype(attributes: *mut i64, kind: c_int) -> c_int {
    unsafe { *attributes = i64::from(kind) };
    0
}

unsafe extern "C" fn no_op_attribute(_: *mut c_void) -> c_int {
    0
}

fn new_signal(_: u32) -> Box<Signal> {
    Box::new(Signal(UnsafeCell::new(libc::PTHREAD_COND_INITIALIZER)))
}

unsafe fn signal_of(cond: *mut c_void) -> *mut libc::pthread_cond_t {
    unsafe { (*SIGNALS.get(cond, new_signal)).0.get() }
}

unsafe extern "C" fn cond_init(cond: *mut c_void, _: *const c_void) -> c_int {
    unsafe {
        cond.cast::<u32>().write(0);
        signal_of(cond);
    }
    0
}

unsafe extern "C" fn cond_wait(cond: *mut c_void, mutex: *mut c_void) -> c_int {
    result(unsafe { libc::pthread_cond_wait(signal_of(cond), lock_of(mutex)) })
}

unsafe extern "C" fn cond_timedwait(
    cond: *mut c_void,
    mutex: *mut c_void,
    until: *const libc::timespec,
) -> c_int {
    result(unsafe { libc::pthread_cond_timedwait(signal_of(cond), lock_of(mutex), until) })
}

unsafe extern "C" fn cond_signal(cond: *mut c_void) -> c_int {
    result(unsafe { libc::pthread_cond_signal(signal_of(cond)) })
}

unsafe extern "C" fn cond_broadcast(cond: *mut c_void) -> c_int {
    result(unsafe { libc::pthread_cond_broadcast(signal_of(cond)) })
}

unsafe extern "C" fn cond_destroy(cond: *mut c_void) -> c_int {
    if let Some(signal) = unsafe { SIGNALS.remove(cond) } {
        unsafe { libc::pthread_cond_destroy(signal.0.get()) };
    }
    0
}

fn new_shared(_: u32) -> Box<Shared> {
    Box::new(Shared(UnsafeCell::new(libc::PTHREAD_RWLOCK_INITIALIZER)))
}

unsafe fn shared_of(lock: *mut c_void) -> *mut libc::pthread_rwlock_t {
    unsafe { (*SHARED.get(lock, new_shared)).0.get() }
}

unsafe extern "C" fn rwlock_init(lock: *mut c_void, _: *const c_void) -> c_int {
    unsafe {
        lock.cast::<u32>().write(0);
        shared_of(lock);
    }
    0
}

unsafe extern "C" fn rwlock_rdlock(lock: *mut c_void) -> c_int {
    result(unsafe { libc::pthread_rwlock_rdlock(shared_of(lock)) })
}

unsafe extern "C" fn rwlock_wrlock(lock: *mut c_void) -> c_int {
    result(unsafe { libc::pthread_rwlock_wrlock(shared_of(lock)) })
}

unsafe extern "C" fn rwlock_unlock(lock: *mut c_void) -> c_int {
    result(unsafe { libc::pthread_rwlock_unlock(shared_of(lock)) })
}

unsafe extern "C" fn rwlock_destroy(lock: *mut c_void) -> c_int {
    if let Some(shared) = unsafe { SHARED.remove(lock) } {
        unsafe { libc::pthread_rwlock_destroy(shared.0.get()) };
    }
    0
}

static ONCE: Mutex<()> = Mutex::new(());
static ONCE_DONE: Condvar = Condvar::new();

unsafe extern "C" fn once(control: *mut c_void, run: unsafe extern "C" fn()) -> c_int {
    let state = unsafe { AtomicU32::from_ptr(control.cast()) };
    if state.load(Ordering::Acquire) == 2 {
        return 0;
    }
    if state
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        unsafe { run() };
        let _held = ONCE.lock().unwrap_or_else(PoisonError::into_inner);
        state.store(2, Ordering::Release);
        ONCE_DONE.notify_all();
    } else {
        let mut held = ONCE.lock().unwrap_or_else(PoisonError::into_inner);
        while state.load(Ordering::Acquire) != 2 {
            held = ONCE_DONE.wait(held).unwrap_or_else(PoisonError::into_inner);
        }
    }
    0
}

#[repr(C)]
struct Attributes {
    flags: u32,
    stack_base: *mut c_void,
    stack_size: usize,
    guard_size: usize,
    policy: i32,
    priority: i32,
}

const DETACHED: u32 = 1;

unsafe extern "C" fn attr_init(attributes: *mut Attributes) -> c_int {
    unsafe {
        attributes.write(Attributes {
            flags: 0,
            stack_base: std::ptr::null_mut(),
            stack_size: 1 << 20,
            guard_size: 0x4000,
            policy: 0,
            priority: 0,
        })
    };
    0
}

unsafe extern "C" fn attr_setdetachstate(attributes: *mut Attributes, state: c_int) -> c_int {
    unsafe {
        (*attributes).flags = (*attributes).flags & !DETACHED | (state as u32 & DETACHED);
    }
    0
}

unsafe extern "C" fn attr_setstacksize(attributes: *mut Attributes, size: usize) -> c_int {
    unsafe { (*attributes).stack_size = size };
    0
}

unsafe extern "C" fn attr_setschedparam(attributes: *mut Attributes, value: *const i32) -> c_int {
    unsafe { (*attributes).priority = *value };
    0
}

unsafe extern "C" fn attr_getschedparam(attributes: *const Attributes, value: *mut i32) -> c_int {
    unsafe { *value = (*attributes).priority };
    0
}

unsafe extern "C" fn attr_getschedpolicy(attributes: *const Attributes, value: *mut i32) -> c_int {
    unsafe { *value = (*attributes).policy };
    0
}

unsafe extern "C" fn attr_setscope(_: *mut Attributes, _: c_int) -> c_int {
    0
}

unsafe extern "C" fn create(
    thread: *mut libc::pthread_t,
    attributes: *const Attributes,
    start: extern "C" fn(*mut c_void) -> *mut c_void,
    argument: *mut c_void,
) -> c_int {
    unsafe {
        let mut host: libc::pthread_attr_t = std::mem::zeroed();
        libc::pthread_attr_init(&mut host);
        let mut stack = 1 << 20;
        if let Some(attributes) = attributes.as_ref() {
            stack = attributes.stack_size;
            if attributes.flags & DETACHED != 0 {
                libc::pthread_attr_setdetachstate(&mut host, libc::PTHREAD_CREATE_DETACHED);
            }
        }

        libc::pthread_attr_setstacksize(&mut host, stack.max(2 << 20).next_multiple_of(0x4000));
        let status = libc::pthread_create(thread, &host, start, argument);
        libc::pthread_attr_destroy(&mut host);
        result(status)
    }
}

unsafe extern "C" fn join(thread: libc::pthread_t, value: *mut *mut c_void) -> c_int {
    result(unsafe { libc::pthread_join(thread, value) })
}

unsafe extern "C" fn detach(thread: libc::pthread_t) -> c_int {
    result(unsafe { libc::pthread_detach(thread) })
}

unsafe extern "C" fn current() -> libc::pthread_t {
    unsafe { libc::pthread_self() }
}

unsafe extern "C" fn equal(left: libc::pthread_t, right: libc::pthread_t) -> c_int {
    unsafe { libc::pthread_equal(left, right) }
}

unsafe extern "C" fn exit(value: *mut c_void) {
    unsafe { libc::pthread_exit(value) }
}

unsafe extern "C" fn key_create(
    key: *mut u32,
    destructor: Option<unsafe extern "C" fn(*mut c_void)>,
) -> c_int {
    let mut host: libc::pthread_key_t = 0;
    let status = unsafe { libc::pthread_key_create(&mut host, destructor) };
    unsafe { *key = host as u32 };
    result(status)
}

unsafe extern "C" fn key_delete(key: u32) -> c_int {
    result(unsafe { libc::pthread_key_delete(key as libc::pthread_key_t) })
}

unsafe extern "C" fn get_specific(key: u32) -> *mut c_void {
    unsafe { libc::pthread_getspecific(key as libc::pthread_key_t) }
}

unsafe extern "C" fn set_specific(key: u32, value: *const c_void) -> c_int {
    result(unsafe { libc::pthread_setspecific(key as libc::pthread_key_t, value) })
}

unsafe extern "C" fn ignored() -> c_int {
    0
}

unsafe extern "C" fn set_name(thread: libc::pthread_t, name: *const c_char) -> c_int {
    if unsafe { libc::pthread_equal(thread, libc::pthread_self()) } != 0 {
        #[cfg(target_vendor = "apple")]
        unsafe {
            libc::pthread_setname_np(name)
        };
        #[cfg(not(target_vendor = "apple"))]
        unsafe {
            libc::pthread_setname_np(thread, name)
        };
    }
    0
}

fn new_semaphore(_: u32) -> Box<Semaphore> {
    Box::new(Semaphore {
        count: Mutex::new(0),
        changed: Condvar::new(),
    })
}

unsafe fn semaphore_of<'a>(semaphore: *mut c_void) -> &'a Semaphore {
    unsafe { &*SEMAPHORES.get(semaphore, new_semaphore) }
}

unsafe extern "C" fn sem_init(semaphore: *mut c_void, _: c_int, value: u32) -> c_int {
    unsafe {
        semaphore.cast::<u32>().write(0);
        *semaphore_of(semaphore)
            .count
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = value;
    }
    0
}

unsafe extern "C" fn sem_post(semaphore: *mut c_void) -> c_int {
    let semaphore = unsafe { semaphore_of(semaphore) };
    *semaphore
        .count
        .lock()
        .unwrap_or_else(PoisonError::into_inner) += 1;
    semaphore.changed.notify_one();
    0
}

unsafe extern "C" fn sem_wait(semaphore: *mut c_void) -> c_int {
    let semaphore = unsafe { semaphore_of(semaphore) };
    let count = semaphore
        .count
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut count = semaphore
        .changed
        .wait_while(count, |count| *count == 0)
        .unwrap_or_else(PoisonError::into_inner);
    *count -= 1;
    0
}

unsafe extern "C" fn sem_timedwait(semaphore: *mut c_void, until: *const libc::timespec) -> c_int {
    let semaphore = unsafe { semaphore_of(semaphore) };
    let until = unsafe { &*until };
    let deadline = Duration::new(until.tv_sec.max(0) as u64, until.tv_nsec as u32);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let count = semaphore
        .count
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (mut count, _) = semaphore
        .changed
        .wait_timeout_while(count, deadline.saturating_sub(now), |count| *count == 0)
        .unwrap_or_else(PoisonError::into_inner);
    if *count == 0 {
        set_errno(110);
        return -1;
    }
    *count -= 1;
    0
}

unsafe extern "C" fn sem_destroy(semaphore: *mut c_void) -> c_int {
    drop(unsafe { SEMAPHORES.remove(semaphore) });
    0
}

type Destructor = unsafe extern "C" fn(*mut c_void);

struct AtThreadExit(Vec<(Destructor, *mut c_void)>);

impl Drop for AtThreadExit {
    fn drop(&mut self) {
        while let Some((destructor, object)) = self.0.pop() {
            unsafe { destructor(object) };
        }
    }
}

thread_local! {
    static AT_EXIT: RefCell<AtThreadExit> = const { RefCell::new(AtThreadExit(Vec::new())) };
}

unsafe extern "C" fn thread_atexit(
    destructor: Destructor,
    object: *mut c_void,
    _: *mut c_void,
) -> c_int {
    let _ = AT_EXIT.try_with(|list| list.borrow_mut().0.push((destructor, object)));
    0
}

pub(super) fn lookup(name: &str) -> Option<*const c_void> {
    table!(name, {
        "pthread_mutex_init" => mutex_init,
        "pthread_mutex_lock" => mutex_lock,
        "pthread_mutex_trylock" => mutex_trylock,
        "pthread_mutex_unlock" => mutex_unlock,
        "pthread_mutex_destroy" => mutex_destroy,
        "pthread_mutexattr_init" => mutexattr_init,
        "pthread_mutexattr_settype" => mutexattr_settype,
        "pthread_mutexattr_destroy" => no_op_attribute,
        "pthread_cond_init" => cond_init,
        "pthread_cond_wait" => cond_wait,
        "pthread_cond_timedwait" => cond_timedwait,
        "pthread_cond_signal" => cond_signal,
        "pthread_cond_broadcast" => cond_broadcast,
        "pthread_cond_destroy" => cond_destroy,
        "pthread_rwlock_init" => rwlock_init,
        "pthread_rwlock_rdlock" => rwlock_rdlock,
        "pthread_rwlock_wrlock" => rwlock_wrlock,
        "pthread_rwlock_unlock" => rwlock_unlock,
        "pthread_rwlock_destroy" => rwlock_destroy,
        "pthread_once" => once,
        "pthread_attr_init" => attr_init,
        "pthread_attr_destroy" => no_op_attribute,
        "pthread_attr_setdetachstate" => attr_setdetachstate,
        "pthread_attr_setstacksize" => attr_setstacksize,
        "pthread_attr_setschedparam" => attr_setschedparam,
        "pthread_attr_getschedparam" => attr_getschedparam,
        "pthread_attr_getschedpolicy" => attr_getschedpolicy,
        "pthread_attr_setscope" => attr_setscope,
        "pthread_create" => create,
        "pthread_join" => join,
        "pthread_detach" => detach,
        "pthread_self" => current,
        "pthread_equal" => equal,
        "pthread_exit" => exit,
        "pthread_key_create" => key_create,
        "pthread_key_delete" => key_delete,
        "pthread_getspecific" => get_specific,
        "pthread_setspecific" => set_specific,
        "pthread_kill" => ignored,
        "pthread_sigmask" => ignored,
        "pthread_atfork" => ignored,
        "pthread_setschedparam" => ignored,
        "pthread_setname_np" => set_name,
        "sem_init" => sem_init,
        "sem_post" => sem_post,
        "sem_wait" => sem_wait,
        "sem_timedwait" => sem_timedwait,
        "sem_destroy" => sem_destroy,
        "__cxa_thread_atexit_impl" => thread_atexit,
    })
}
