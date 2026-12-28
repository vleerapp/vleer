mod api;
#[cfg(not(fairplay_images))]
mod got;
#[cfg_attr(target_os = "android", path = "native.rs")]
#[cfg_attr(fairplay_images, path = "image/mod.rs")]
mod loader;
mod session;
mod sign_in;

use std::ffi::c_int;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicPtr;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};

use crate::{Error, Key, Prompt, Tokens};

pub(crate) type Ptr = *mut std::ffi::c_void;

unsafe extern "C" {
    fn vleer_fairplay_guard(
        body: unsafe extern "C" fn(*mut std::ffi::c_void),
        ctx: *mut std::ffi::c_void,
    ) -> c_int;
}

pub(crate) fn guarded<R, F: FnOnce() -> R>(what: &'static str, f: F) -> Result<R, Error> {
    struct Job<R, F: FnOnce() -> R>(Option<F>, Option<std::thread::Result<R>>);

    unsafe extern "C" fn body<R, F: FnOnce() -> R>(ctx: *mut std::ffi::c_void) {
        let job = unsafe { &mut *ctx.cast::<Job<R, F>>() };
        if let Some(f) = job.0.take() {
            job.1 = Some(catch_unwind(AssertUnwindSafe(f)));
        }
    }

    let mut job: Job<_, _> = Job(Some(f), None);

    let crashed =
        unsafe { vleer_fairplay_guard(body::<R, F>, (&raw mut job).cast::<std::ffi::c_void>()) }
            != 0;
    match job.1 {
        Some(Ok(value)) if !crashed => Ok(value),
        Some(Err(panic)) => resume_unwind(panic),
        _ => Err(Error::Crashed(what)),
    }
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

static API: OnceLock<&'static api::Api> = OnceLock::new();

static PRESENTATION: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
static PROMPT: Mutex<Option<Arc<dyn Prompt>>> = Mutex::new(None);

type Call = Box<dyn FnOnce(&mut WorkerState) + Send>;

struct WorkerState {
    dir: PathBuf,
    session: Option<session::Session>,
}

enum Request {
    Call(Call),

    Quit,
}

pub struct Engine {
    requests: mpsc::Sender<Request>,
}

impl Engine {
    pub fn open(fairplay_dir: &Path, prompt: Arc<dyn Prompt>) -> Result<Engine, Error> {
        *lock(&PROMPT) = Some(prompt);
        let (requests, incoming) = mpsc::channel::<Request>();
        let (ready, started) = mpsc::channel::<Result<(), Error>>();
        let dir = fairplay_dir.to_path_buf();
        std::thread::Builder::new()
            .name("vleer-fairplay".into())
            .stack_size(16 << 20)
            .spawn(move || worker(dir, incoming, ready))
            .map_err(|e| Error::Setup(format!("could not start the FairPlay worker: {e}")))?;
        let outcome = started
            .recv()
            .map_err(|_| Error::Setup("the FairPlay worker stopped before it started".into()))?;
        outcome?;
        Ok(Engine { requests })
    }

    pub fn signed_in(&self) -> bool {
        self.call("sign-in check", |s| Ok(s.has_tokens()))
            .unwrap_or(false)
    }

    pub fn tokens(&self) -> Result<Tokens, Error> {
        self.call("tokens", |s| s.saved_tokens())
    }

    pub fn sign_in(&self, user: &str, password: &str) -> Result<Tokens, Error> {
        let user = user.to_owned();
        let password = password.as_bytes().to_vec();
        self.call_opt("sign-in", move |state| {
            if let Some(session) = state.session.as_mut() {
                session.sign_in(&user, &password)?;
            } else {
                let session =
                    session::Session::start(state.dir.join("session"), Some((&user, &password)))?;
                state.session = Some(session);
            }
            state
                .session
                .as_ref()
                .expect("session after sign-in")
                .saved_tokens()
        })
    }

    pub fn renew_tokens(&self) -> Result<Tokens, Error> {
        self.call("token renewal", |s| s.renew_tokens())
    }

    pub fn sign_out(&self) -> Result<(), Error> {
        self.call("sign-out", |s| s.sign_out())
    }

    pub fn playlist(&self, adam_id: u64) -> Result<String, Error> {
        self.call("playlist", move |s| s.playlist(adam_id))
    }

    pub fn downloads_allowed(&self) -> bool {
        self.call("download check", |s| Ok(s.downloads_allowed()))
            .unwrap_or(false)
    }

    pub fn key(&self, adam_id: &str, key_uri: &str) -> Result<Key, Error> {
        let adam_id = adam_id.to_owned();
        let key_uri = key_uri.to_owned();
        self.call("key request", move |s| s.key(&adam_id, &key_uri))
    }

    pub fn decrypt(&self, key: &Key, data: &mut [u8]) -> Result<(), Error> {
        let (data, len) = (data.as_mut_ptr(), data.len());
        let buffer = unsafe { std::slice::from_raw_parts_mut(data, len) };
        let key = *key;
        self.call("decryption", move |s| s.decrypt(&key, buffer))
    }

    pub fn decrypt_segment(&self, key: &Key, segment: &mut [u8]) -> Result<(), Error> {
        let (data, len) = (segment.as_mut_ptr(), segment.len());
        let buffer = unsafe { std::slice::from_raw_parts_mut(data, len) };
        let key = *key;
        self.call("segment decryption", move |s| {
            s.decrypt_segment(&key, buffer)
        })
    }

    fn call<R: Send + 'static>(
        &self,
        what: &'static str,
        f: impl FnOnce(&session::Session) -> Result<R, Error> + Send + 'static,
    ) -> Result<R, Error> {
        self.call_opt(what, move |state| {
            let session = state
                .session
                .as_ref()
                .ok_or_else(|| Error::Apple("sign in to Apple Music playback first".into()))?;
            f(session)
        })
    }

    fn call_opt<R: Send + 'static>(
        &self,
        what: &'static str,
        f: impl FnOnce(&mut WorkerState) -> Result<R, Error> + Send + 'static,
    ) -> Result<R, Error> {
        let (reply, done) = mpsc::channel::<Result<R, Error>>();
        let request = Request::Call(Box::new(move |state| {
            let outcome = guarded(what, || f(state)).and_then(|inner| inner);
            let _ = reply.send(outcome);
        }));
        self.requests
            .send(request)
            .map_err(|_| Error::Crashed("the worker stopped"))?;
        match done.recv() {
            Ok(outcome) => outcome,
            Err(_) => Err(Error::Crashed(what)),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Quit);
    }
}

fn worker(
    dir: PathBuf,
    incoming: mpsc::Receiver<Request>,
    started: mpsc::Sender<Result<(), Error>>,
) {
    if let Err(error) = load(&dir) {
        let _ = started.send(Err(error));
        return;
    }
    let session_dir = dir.join("session");
    let mut state = WorkerState {
        session: match session::Session::start(session_dir, None) {
            Ok(session) => Some(session),
            Err(error) => {
                tracing::info!("apple music playback is not signed in yet: {error}");
                None
            }
        },
        dir,
    };
    if state.session.is_some() {
        tracing::debug!("apple fairplay session restored");
    }
    let _ = started.send(Ok(()));
    while let Ok(request) = incoming.recv() {
        match request {
            Request::Call(call) => call(&mut state),
            Request::Quit => break,
        }
    }
}

fn load(dir: &Path) -> Result<(), Error> {
    let layout = loader::Layout {
        runtime: dir.join("runtime"),
    };
    crate::tls::configure(&dir.join("data")).map_err(Error::Setup)?;
    let android = loader::Android::load(&layout).map_err(Error::Setup)?;
    #[cfg(not(fairplay_images))]
    turn_on_certificate_checks(&android, &layout.runtime)?;

    let api = unsafe { api::Api::resolve(&android) }.map_err(Error::Setup)?;
    let _ = API.set(Box::leak(Box::new(api)));
    Ok(())
}

#[cfg(not(fairplay_images))]
fn turn_on_certificate_checks(android: &loader::Android, runtime: &Path) -> Result<(), Error> {
    const SYMBOL: &str = "curl_easy_setopt";
    let real = unsafe { android.symbol(c"curl_easy_setopt") }.map_err(Error::Setup)?;
    let replacement = crate::tls::wrap(real as usize);
    let changed =
        unsafe { got::redirect(&runtime.join("lib64"), "libcurl.so", SYMBOL, replacement) }
            .map_err(Error::Setup)?;
    if changed == 0 {
        return Err(Error::Setup(
            "could not turn on certificate checks in Apple's libraries".into(),
        ));
    }
    tracing::debug!("certificate checks are on for {changed} imports");
    Ok(())
}
