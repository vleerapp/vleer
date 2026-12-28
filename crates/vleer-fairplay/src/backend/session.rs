mod stream;

use std::ffi::{CStr, CString, c_char, c_int, c_ulong};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::api::Api;
use super::{API, PRESENTATION, Ptr, guarded, lock, sign_in};
use crate::cxx::{self, ErrorCode, OwnedStr, SharedPtr, Str, Vector};
use crate::{Error, Tokens};

const SIGNED_IN: c_int = 6;

const DEVICE: &str = "Music/5.0.2/Android/10/Pixel 8/7663314/en-US/en-US/f0d0e8b0dfe8956f";
const APP_VERSION: &CStr = c"Music/5.0.2 Android/10 model/Pixel 8 build/7663314 (dt:66)";
const ANDROID_API: u32 = 29;
const TOKEN_FILES: [&str; 2] = ["STOREFRONT_ID", "MUSIC_TOKEN"];
const CACHE_FILES: [&str; 6] = [
    "kvs.sqlitedb",
    "kvs.sqlitedb-wal",
    "kvs.sqlitedb-shm",
    "kvs.db",
    "httpcache.sqlitedb",
    "httpcache.sqlitedb-wal",
];

pub struct Session {
    api: &'static Api,

    context: SharedPtr,
    guid: SharedPtr,

    lease: Ptr,

    foothill: Ptr,
    dir: PathBuf,

    downloads: bool,
}

unsafe impl Send for Session {}

impl Session {
    pub fn start(dir: PathBuf, account: Option<(&str, &[u8])>) -> Result<Session, Error> {
        let api = API.get().ok_or(Error::Crashed("startup"))?;
        fs::create_dir_all(dir.join("mpl_db"))
            .map_err(|e| Error::Setup(format!("could not create the Apple session folder: {e}")))?;
        for name in CACHE_FILES {
            let _ = fs::remove_file(dir.join("mpl_db").join(name));
        }
        let began = Instant::now();
        let (identity, android_id) = device(DEVICE)?;
        let blank = Str::borrowed(c"");

        unsafe {
            let android_id = Str::borrowed(&android_id);
            guarded("device setup", || {
                (api.foothill_configure)(android_id.as_ptr())
            })?;
            let mut guid = SharedPtr::NULL;
            guarded("device identity", || {
                guid = (api.device_guid_shared)().value;
                let yes = 1u8;
                (api.device_guid_setup)(
                    guid.object,
                    android_id.as_ptr(),
                    blank.as_ptr(),
                    &ANDROID_API,
                    &yes,
                );
            })?;
            let context = context(api, &dir, &identity)?;
            let screen = presentation(api, &context)?;
            PRESENTATION.store(screen.object, std::sync::atomic::Ordering::Release);

            let mut session = Session {
                api,
                context,
                guid,
                lease: ptr::null_mut(),
                foothill: ptr::null_mut(),
                dir,
                downloads: false,
            };
            tracing::debug!("apple timing: context ready {:?}", began.elapsed());
            if let Some((user, password)) = account {
                session.authenticate(user, password)?;
                tracing::debug!("apple timing: authenticated {:?}", began.elapsed());
            }
            session.lease = session.start_lease()?;
            tracing::debug!("apple timing: lease {:?}", began.elapsed());
            session.foothill = guarded("FairPlay session", || (api.foothill_shared)())?;
            tracing::debug!("apple timing: foothill {:?}", began.elapsed());
            session.downloads = session.subscription_downloads();
            tracing::debug!("apple timing: subscription {:?}", began.elapsed());
            tracing::debug!("apple subscription allows downloads: {}", session.downloads);

            if account.is_none() && session.has_tokens() {
                return Ok(session);
            }
            let fetched = session.fetch_tokens(true);
            tracing::debug!("apple timing: tokens {:?}", began.elapsed());
            match fetched {
                Ok(tokens) => session.store(&tokens)?,

                Err(error) if account.is_none() => match session.authenticate_saved() {
                    Ok(()) => session.store(&session.fetch_tokens(false)?)?,
                    Err(_) => return Err(error),
                },
                Err(error) => return Err(error),
            }
            Ok(session)
        }
    }

    pub fn sign_in(&mut self, user: &str, password: &[u8]) -> Result<Tokens, Error> {
        sign_in::begin(user, password)?;
        let outcome = self.authenticate_inner();
        sign_in::end();
        outcome?;
        let tokens = self.fetch_tokens(false)?;
        self.store(&tokens)?;
        self.downloads = unsafe { self.subscription_downloads() };
        self.reset_keys()?;
        Ok(tokens)
    }

    fn authenticate(&self, user: &str, password: &[u8]) -> Result<(), Error> {
        sign_in::begin(user, password)?;
        let outcome = self.authenticate_inner();
        sign_in::end();
        outcome
    }

    fn authenticate_saved(&self) -> Result<(), Error> {
        *lock(&sign_in::SIGN_IN) = None;
        self.authenticate_inner()
    }

    fn authenticate_inner(&self) -> Result<(), Error> {
        let api = self.api;
        let mut flow = SharedPtr::NULL;

        let response = unsafe {
            guarded("sign-in", || {
                flow = (api.authenticate_shared)(&self.context).value;
                (api.authenticate_run)(flow.object);
                (api.authenticate_response)(flow.object)
            })?
        };

        let response = unsafe { response.as_ref() }
            .filter(|r| !r.is_null())
            .map(|r| r.object);
        let Some(response) = response else {
            return Err(Error::Apple("Apple did not answer the sign-in".into()));
        };

        let kind = unsafe { guarded("sign-in answer", || (api.authenticate_type)(response)) }
            .unwrap_or(-1);
        if kind == SIGNED_IN {
            for name in TOKEN_FILES {
                let _ = fs::remove_file(self.dir.join(name));
            }
            return Ok(());
        }
        let cancelled = lock(&sign_in::SIGN_IN)
            .as_ref()
            .is_some_and(|s| s.cancelled);
        if cancelled {
            return Err(Error::Cancelled);
        }
        Err(Error::Apple(unsafe {
            self.sign_in_failure(response, kind)
        }))
    }

    unsafe fn sign_in_failure(&self, response: Ptr, kind: c_int) -> String {
        let api = self.api;
        let mut message = guarded("sign-in message", || unsafe {
            cxx::read_str((api.authenticate_message)(response))
        })
        .unwrap_or_default();
        let error = guarded("sign-in error", || unsafe {
            (api.authenticate_error)(response)
                .as_ref()
                .filter(|e| !e.is_null())
                .map(|e| e.object)
                .filter(|e| !e.is_null())
        })
        .ok()
        .flatten();
        if let Some(error) = error {
            tracing::warn!("apple refused the sign-in: {}", unsafe {
                self.error_text(error)
            });
        } else {
            tracing::warn!("apple refused the sign-in (answer {kind})");
        }
        if let Some(notice) = lock(&sign_in::SIGN_IN).as_ref().map(|s| s.notice.clone())
            && !notice.is_empty()
        {
            message = notice;
        }
        if message.is_empty() {
            message = "Apple refused the sign-in".into();
        }
        message
    }

    unsafe fn error_text(&self, error: Ptr) -> String {
        let api = self.api;
        let details = guarded("error details", || unsafe {
            let code = (api.error_code)(error);
            let code = if code.is_null() {
                -1
            } else {
                (*code.cast::<ErrorCode>()).value
            };
            let text = (api.error_text)(error);
            let text = if text.is_null() {
                "no message".to_owned()
            } else {
                CStr::from_ptr(text.cast::<c_char>())
                    .to_string_lossy()
                    .into_owned()
            };
            (code, text)
        });
        match details {
            Ok((code, text)) => format!("code {code}, {text}"),
            Err(_) => "no details".into(),
        }
    }

    pub fn has_tokens(&self) -> bool {
        TOKEN_FILES
            .iter()
            .all(|name| read_token(&self.dir.join(name)).is_some())
    }

    pub fn saved_tokens(&self) -> Result<Tokens, Error> {
        match (
            read_token(&self.dir.join("STOREFRONT_ID")),
            read_token(&self.dir.join("MUSIC_TOKEN")),
        ) {
            (Some(storefront), Some(music_token)) => Ok(Tokens {
                storefront,
                music_token,
            }),
            _ => Err(Error::Apple("not signed in to Apple Music".into())),
        }
    }

    pub fn renew_tokens(&self) -> Result<Tokens, Error> {
        let tokens = self.fetch_tokens(false)?;
        self.store(&tokens)?;
        Ok(tokens)
    }

    pub fn sign_out(&self) -> Result<(), Error> {
        for name in TOKEN_FILES.iter().copied().chain(CACHE_FILES) {
            let _ = fs::remove_file(self.dir.join("mpl_db").join(name));
            let _ = fs::remove_file(self.dir.join(name));
        }
        PRESENTATION.store(ptr::null_mut(), std::sync::atomic::Ordering::Release);
        Ok(())
    }

    pub fn downloads_allowed(&self) -> bool {
        self.downloads
    }

    fn fetch_tokens(&self, allow_saved: bool) -> Result<Tokens, Error> {
        let api = self.api;
        let mut storefront = Str::empty();
        let no_bag = SharedPtr::NULL;

        unsafe {
            guarded("storefront", || {
                storefront = (api.context_storefront)(self.context.object, &no_bag).value;
            })?
        };

        let storefront = String::from_utf8_lossy(unsafe { storefront.bytes() }).into_owned();
        if storefront.is_empty() {
            return Err(Error::Apple("Apple returned no storefront".into()));
        }
        let saved = || {
            allow_saved
                .then(|| read_token(&self.dir.join("MUSIC_TOKEN")))
                .flatten()
        };
        let music_token = match self.developer_token() {
            Some(assertion) => self.music_token(&assertion).or_else(saved),
            None => saved(),
        }
        .ok_or_else(|| Error::Apple("Apple returned no music token; sign in again".into()))?;
        Ok(Tokens {
            storefront,
            music_token,
        })
    }

    fn store(&self, tokens: &Tokens) -> Result<(), Error> {
        for (name, value) in TOKEN_FILES
            .iter()
            .zip([&tokens.storefront, &tokens.music_token])
        {
            if value.is_empty() {
                continue;
            }
            let path = self.dir.join(name);
            let tmp = self.dir.join(format!(".{name}.tmp"));
            let written = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)
                .and_then(|mut file| {
                    file.write_all(value.as_bytes())?;
                    file.sync_all()
                })
                .and_then(|()| fs::rename(&tmp, &path));
            if let Err(error) = written {
                let _ = fs::remove_file(&tmp);
                return Err(Error::Setup(format!(
                    "could not save the Apple sign-in: {error}"
                )));
            }
        }
        Ok(())
    }

    fn developer_token(&self) -> Option<String> {
        let body = self
            .http(
                "https://sf-api-token-service.itunes.apple.com/apiToken",
                "GET",
                &[],
                &[(c"clientId", c"musicAndroid"), (c"version", c"1")],
                None,
            )
            .inspect_err(|error| tracing::warn!("apple developer token: {error}"))
            .ok()?;
        let token = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|json| json.get("token")?.as_str().map(str::to_owned));
        if token.is_none() {
            tracing::warn!(
                "apple developer token: no token in a reply of {} bytes",
                body.len()
            );
        }
        token
    }

    fn music_token(&self, assertion: &str) -> Option<String> {
        let guid = self.device_guid()?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let body = serde_json::json!({
            "guid": guid,
            "assertion": assertion,
            "tcc-acceptance-date": now.to_string(),
        })
        .to_string();
        let answer = self
            .http(
                "https://play.itunes.apple.com/WebObjects/MZPlay.woa/wa/createMusicToken",
                "POST",
                &[
                    (c"Content-Type", c"application/json; charset=UTF-8"),
                    (c"Expect", c""),
                    (c"X-Apple-Requesting-Bundle-Id", c"com.apple.android.music"),
                    (c"X-Apple-Requesting-Bundle-Version", APP_VERSION),
                ],
                &[],
                Some(body),
            )
            .inspect_err(|error| tracing::warn!("apple music token: {error}"))
            .ok()?;
        let json: serde_json::Value = serde_json::from_slice(&answer).ok()?;
        if let Some(token) = json.get("music_token").and_then(|t| t.as_str()) {
            return Some(token.to_owned());
        }
        let field = |key: &str| json.get(key).and_then(|v| v.as_str()).unwrap_or("?");
        tracing::warn!(
            "apple refused the music token: {} ({})",
            field("error_description"),
            field("error")
        );
        None
    }

    fn device_guid(&self) -> Option<String> {
        let api = self.api;
        let mut data = SharedPtr::NULL;

        let bytes = unsafe {
            guarded("device identifier", || {
                data = (api.device_guid_value)(self.guid.object).value;
                data_bytes(api, data.object)
            })
        }
        .ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn http(
        &self,
        url: &str,
        method: &str,
        headers: &[(&CStr, &CStr)],
        params: &[(&CStr, &CStr)],
        body: Option<String>,
    ) -> Result<Vec<u8>, Error> {
        let api = self.api;
        let began = Instant::now();
        let _timing = Timing(url.to_owned(), began);
        let mut url = OwnedStr::new(url);
        let mut method = OwnedStr::new(method);
        let headers: Vec<(Str, Str)> = headers
            .iter()
            .map(|(k, v)| (Str::borrowed(k), Str::borrowed(v)))
            .collect();
        let params: Vec<(Str, Str)> = params
            .iter()
            .map(|(k, v)| (Str::borrowed(k), Str::borrowed(v)))
            .collect();
        let body = body
            .map(|b| {
                CString::new(b).map_err(|_| Error::Apple("request body contains a NUL byte".into()))
            })
            .transpose()?;
        let body = body.map(|b| {
            let len = b.as_bytes().len() as c_ulong;
            (b.into_raw(), len)
        });

        let message = unsafe { cxx::emplace(api.http_message_vtable, 2048, 32) };

        let request = unsafe { libc::calloc(1, 2048) };
        if request.is_null() {
            return Err(Error::Apple("out of memory".into()));
        }

        let error = unsafe {
            guarded("request", || {
                (api.http_message_new)(message.object, url.as_mut_ptr(), method.as_mut_ptr());
                for (key, value) in &headers {
                    (api.http_message_header)(message.object, key.as_ptr(), value.as_ptr());
                }
                if let Some((body, len)) = body {
                    (api.http_message_body)(message.object, body.cast(), len);
                }
                (api.url_request_new)(request, &message, &self.context);
                for (key, value) in &params {
                    (api.url_request_parameter)(request, key.as_ptr(), value.as_ptr());
                }
                (api.url_request_run)(request);
                (api.url_request_error)(request)
                    .as_ref()
                    .filter(|e| !e.is_null())
                    .map(|e| e.object)
                    .unwrap_or(ptr::null_mut())
            })?
        };
        if !error.is_null() {
            return Err(Error::Apple(unsafe { self.error_text(error) }));
        }

        unsafe {
            guarded("response", || {
                let Some(response) = (api.url_request_response)(request)
                    .as_ref()
                    .filter(|r| !r.is_null())
                else {
                    return Vec::new();
                };
                let Some(inner) = (api.url_response_message)(response.object)
                    .as_ref()
                    .filter(|m| !m.is_null())
                else {
                    return Vec::new();
                };
                let data = inner.object.cast::<u8>().add(48).cast::<Ptr>().read();
                data_bytes(api, data)
            })
        }
    }

    unsafe fn subscription_downloads(&self) -> bool {
        let api = self.api;
        let mut fairplay = SharedPtr::NULL;

        let status = unsafe {
            guarded("subscription status", || {
                fairplay = (api.context_fairplay)(self.context.object).value;
                if fairplay.is_null() {
                    return None;
                }
                Some((api.subscription_status)(fairplay.object))
            })
        }
        .ok()
        .flatten();
        status.is_some_and(|status| unsafe { downloads_allowed(&status) })
    }
}

struct Timing(String, Instant);

impl Drop for Timing {
    fn drop(&mut self) {
        tracing::debug!("apple timing: {} took {:?}", self.0, self.1.elapsed());
    }
}

unsafe fn downloads_allowed(status: &Vector) -> bool {
    let Some(first) = unsafe { status.items::<u8>() }.get(..32) else {
        return false;
    };

    matches!(
        unsafe { first[24..28].as_ptr().cast::<i32>().read_unaligned() },
        2 | 3
    )
}

unsafe fn data_bytes(api: &Api, data: Ptr) -> Vec<u8> {
    if data.is_null() {
        return Vec::new();
    }

    let (bytes, len) = unsafe { ((api.data_bytes)(data).cast::<u8>(), (api.data_len)(data)) };
    if bytes.is_null() || len == 0 {
        return Vec::new();
    }

    unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec()
}

fn read_token(path: &Path) -> Option<String> {
    const MAX: u64 = 64 * 1024;
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MAX {
        return None;
    }
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn device(description: &str) -> Result<(Vec<CString>, CString), Error> {
    let parts: Vec<&str> = description.split('/').collect();
    let parts = if parts.len() >= 9 && parts.iter().take(9).all(|part| !part.is_empty()) {
        parts
    } else {
        return Err(Error::Setup("the device description is incomplete".into()));
    };
    let parts = parts
        .into_iter()
        .take(9)
        .map(|part| {
            CString::new(part)
                .map_err(|_| Error::Setup("the device description contains a NUL byte".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let android_id = parts[8].clone();
    Ok((parts, android_id))
}

fn context(api: &Api, dir: &Path, identity: &[CString]) -> Result<SharedPtr, Error> {
    let text = |path: &Path| {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| Error::Setup("the Apple session folder contains a NUL byte".into()))
    };
    let cache = text(&dir.join("mpl_db"))?;
    let base = text(dir)?;
    let cache = Str::borrowed(&cache);
    let base = Str::borrowed(&base);
    let identity: Vec<Str> = identity.iter().map(|part| Str::borrowed(part)).collect();

    let config = unsafe { cxx::emplace(api.config_vtable, 480, 32) };
    let mut context = SharedPtr::NULL;

    unsafe {
        guarded("request context", || {
            context = (api.context_shared)(cache.as_ptr()).value;
            (api.config_new)(config.object);
            (api.config_base_dir)(config.object, cache.as_ptr());
            (api.config_client)(config.object, identity[0].as_ptr());
            (api.config_version)(config.object, identity[1].as_ptr());
            (api.config_platform)(config.object, identity[2].as_ptr());
            (api.config_product)(config.object, identity[3].as_ptr());
            (api.config_model)(config.object, identity[4].as_ptr());
            (api.config_build)(config.object, identity[5].as_ptr());
            (api.config_locale)(config.object, identity[6].as_ptr());
            (api.config_language)(config.object, identity[7].as_ptr());
            (api.context_configure)(&context);
            (api.context_init)(context.object, &config);
            (api.context_fairplay_dir)(context.object, base.as_ptr());
        })?;
    }
    if context.is_null() {
        return Err(Error::Apple(
            "Apple's libraries gave no request context".into(),
        ));
    }
    Ok(context)
}

fn presentation(api: &Api, context: &SharedPtr) -> Result<SharedPtr, Error> {
    let mut screen = SharedPtr::NULL;

    unsafe {
        guarded("sign-in handlers", || {
            screen = (api.presentation_shared)().value;
            (api.presentation_dialog)(screen.object, sign_in::on_dialog);
            (api.presentation_credentials)(screen.object, sign_in::on_credentials);
            (api.context_presentation)(context.object, &screen);
        })?;
    }
    Ok(screen)
}
