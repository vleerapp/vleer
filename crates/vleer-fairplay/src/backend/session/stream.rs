use std::ffi::{CStr, CString, c_int, c_void};
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use super::Session;
use crate::backend::{Ptr, guarded, lock};
use crate::cxx::{Callable, CallableVtable, Function, SharedPtr, Str, Vector};
use crate::{Error, Key};

const SAMPLE_SELECTOR: u32 = 5;
const FILE_HANDLE: usize = 1;
const FILE_KEY: &str = "sinf:";

const PREFETCH_ADAM: &CStr = c"0";
const PREFETCH_KEY: &CStr = c"skd://itunes.apple.com/P000000000/s1/e1";
const KEY_SERVER: &CStr = c"https://play.itunes.apple.com/WebObjects/MZPlay.woa/music/fps";
const KEY_FORMAT: &CStr = c"com.apple.streamingkeydelivery";
const KEY_VERSION: &CStr = c"1";
const KEY_PROTOCOL: &CStr = c"simplified";

fn certificate() -> &'static CStr {
    static CERTIFICATE: OnceLock<CString> = OnceLock::new();
    CERTIFICATE
        .get_or_init(|| CString::new(include_str!("certificate.b64").trim()).expect("no NUL"))
}

static EPOCH: AtomicU32 = AtomicU32::new(0);

static LEASE_LOST: AtomicBool = AtomicBool::new(false);

extern "C" fn lease_ended(_: *mut Callable, code: *const c_int) {
    let code = if code.is_null() { -1 } else { unsafe { *code } };
    tracing::debug!("apple playback lease ended ({code})");
    LEASE_LOST.store(true, Ordering::SeqCst);
}

extern "C" fn playback_failed(_: *mut Callable, _error: *const SharedPtr) {
    tracing::debug!("apple reported a playback error");
    LEASE_LOST.store(true, Ordering::SeqCst);
}

static ENDED: CallableVtable = CallableVtable::new(lease_ended as *const c_void);
static FAILED: CallableVtable = CallableVtable::new(playback_failed as *const c_void);

impl Session {
    pub(super) fn start_lease(&self) -> Result<crate::backend::Ptr, Error> {
        let api = self.api;
        let lease = (Box::leak(Box::new([0u64; 2])) as *mut [u64; 2]).cast::<c_void>();
        let yes = 1u8;

        unsafe {
            guarded("playback lease", || {
                (api.lease_new)(lease, Function::leak(&ENDED), Function::leak(&FAILED));
                (api.lease_automatic)(lease, &yes);
                (api.lease_request)(lease, &yes);
            })?;
        }
        Ok(lease)
    }

    pub fn playlist(&self, adam: u64) -> Result<String, Error> {
        if adam == 0 {
            return Err(Error::Apple("no track given".into()));
        }
        self.ready()?;

        let url = self.leased_playlist(adam)?;
        if url.is_empty() {
            return Err(Error::Apple("Apple gave no stream for this track".into()));
        }
        Ok(url)
    }

    pub fn key(&self, adam: &str, key_uri: &str) -> Result<Key, Error> {
        self.ready()?;
        if let Some(license) = key_uri.strip_prefix(FILE_KEY) {
            let handle = self.file_handle(license)?;
            return Ok(Key::new(handle, EPOCH.load(Ordering::SeqCst)));
        }
        let adam =
            CString::new(adam).map_err(|_| Error::Apple("track id contains a NUL byte".into()))?;
        let uri = CString::new(key_uri)
            .map_err(|_| Error::Apple("key address contains a NUL byte".into()))?;
        let handle = self.key_handle(&adam, &uri)?;
        Ok(Key::new(handle, EPOCH.load(Ordering::SeqCst)))
    }

    pub fn decrypt(&self, key: &Key, data: &mut [u8]) -> Result<(), Error> {
        let whole = data.len() & !0xf;
        if whole == 0 {
            return Ok(());
        }
        if key.epoch != EPOCH.load(Ordering::SeqCst) {
            return Err(Error::Apple("the track key expired; open it again".into()));
        }

        if key.handle & FILE_HANDLE != 0 {
            let (len, mut done) = (whole as std::ffi::c_uint, 0);
            unsafe {
                guarded("file decryption", || {
                    (self.api.file_decrypt_sample)(
                        (key.handle & !FILE_HANDLE) as Ptr,
                        data.as_mut_ptr(),
                        &len,
                        &mut done,
                    );
                })
            }?;
            return if done == len {
                Ok(())
            } else {
                Err(Error::Apple("Apple did not decrypt this track".into()))
            };
        }

        let ctx = unsafe { *(key.handle as *const Ptr) };
        if ctx.is_null() {
            return Err(Error::Apple("the track key is no longer valid".into()));
        }
        let rc = unsafe {
            guarded("decryption", || {
                (self.api.decrypt_sample)(
                    ctx,
                    SAMPLE_SELECTOR,
                    data.as_mut_ptr(),
                    data.as_mut_ptr(),
                    whole,
                )
            })
        }?;
        if rc != 0 {
            return Err(Error::Apple(format!(
                "FairPlay could not decrypt audio (code {rc})"
            )));
        }
        Ok(())
    }

    pub fn decrypt_segment(&self, key: &Key, segment: &mut [u8]) -> Result<(), Error> {
        let ranges = crate::fps::sample_ranges(segment).map_err(Error::Apple)?;
        for (start, len) in ranges {
            let end = start + len;
            if end > segment.len() {
                return Err(Error::Apple("sample past the segment".into()));
            }
            self.decrypt(key, &mut segment[start..end])?;
        }
        Ok(())
    }

    pub fn reset_keys(&self) -> Result<(), Error> {
        self.ready()?;
        self.refresh()
    }

    fn ready(&self) -> Result<(), Error> {
        if LEASE_LOST.swap(false, Ordering::SeqCst) {
            tracing::debug!("renewing the apple playback lease");
            if self.refresh().is_err() {
                LEASE_LOST.store(true, Ordering::SeqCst);
                return Err(Error::Apple(
                    "Apple did not renew the playback lease; check your connection".into(),
                ));
            }
        }
        Ok(())
    }

    fn refresh(&self) -> Result<(), Error> {
        let api = self.api;
        let yes = 1u8;
        EPOCH.fetch_add(1, Ordering::SeqCst);

        unsafe {
            guarded("lease renewal", || {
                (api.lease_automatic)(self.lease, &yes);
                (api.lease_request)(self.lease, &yes);
                (api.foothill_reset)(self.foothill);
            })?;
        }
        *lock(&PREFETCH) = None;
        self.key_handle(PREFETCH_ADAM, PREFETCH_KEY)?;
        Ok(())
    }

    fn file_handle(&self, license: &str) -> Result<usize, Error> {
        let (sinf, sinf2) = license
            .split_once(':')
            .ok_or_else(|| Error::Apple("the track license is malformed".into()))?;
        let sinf = from_hex(sinf).ok_or_else(|| Error::Apple("bad sinf license".into()))?;
        let sinf2 = from_hex(sinf2).ok_or_else(|| Error::Apple("bad sinf2 license".into()))?;
        let handle = unsafe {
            guarded("file license", || {
                let (kind, audio, no) = (3 as c_int, 0 as c_int, 0u8);
                let (len, len2) = (
                    sinf.len() as std::ffi::c_uint,
                    sinf2.len() as std::ffi::c_uint,
                );
                let decryptor = (self.api.file_decryptor_create)(
                    &kind,
                    sinf.as_ptr(),
                    &len,
                    sinf2.as_ptr(),
                    &len2,
                    &audio,
                    &no,
                    &no,
                )
                .value;
                if decryptor.is_null() {
                    None
                } else {
                    Some(decryptor.object as usize | FILE_HANDLE)
                }
            })
        }?;
        handle.ok_or_else(|| Error::Apple("Apple did not open this track's license".into()))
    }

    fn key_handle(&self, adam: &CStr, uri: &CStr) -> Result<usize, Error> {
        let prefetch = adam == PREFETCH_ADAM;
        if prefetch && let Some(cached) = *lock(&PREFETCH) {
            return Ok(cached);
        }
        let (adam, uri) = (Str::borrowed(adam), Str::borrowed(uri));

        const RETRY_DELAYS: [std::time::Duration; 3] = [
            std::time::Duration::from_millis(350),
            std::time::Duration::from_millis(1000),
            std::time::Duration::from_millis(2500),
        ];
        let begun = std::time::Instant::now();
        let mut delay = RETRY_DELAYS.iter();
        let opened = loop {
            let attempt = unsafe { self.open_key_once(&adam, &uri) };
            if matches!(attempt, Ok(Some(_))) {
                break attempt;
            }
            let Some(&wait) = delay.next() else {
                break attempt;
            };
            if begun.elapsed() + wait >= std::time::Duration::from_secs(25) {
                break attempt;
            }
            tracing::warn!("fairplay key request failed, retrying");
            #[cfg(all(target_os = "linux", not(fairplay_images)))]
            crate::dns::invalidate_reachability();
            std::thread::sleep(wait);
        };
        let handle = opened
            .ok()
            .flatten()
            .ok_or_else(|| Error::Apple("Apple did not hand out a key for this track".into()))?;
        if prefetch {
            *lock(&PREFETCH) = Some(handle);
        }
        Ok(handle)
    }

    unsafe fn open_key_once(&self, adam: &Str<'_>, uri: &Str<'_>) -> Result<Option<usize>, Error> {
        let api = self.api;
        let (format, version) = (Str::borrowed(KEY_FORMAT), Str::borrowed(KEY_VERSION));
        let (server, protocol, certificate) = (
            Str::borrowed(KEY_SERVER),
            Str::borrowed(KEY_PROTOCOL),
            Str::borrowed(certificate()),
        );
        unsafe {
            guarded("key request", || {
                let key = (api.foothill_key)(
                    self.foothill,
                    adam.as_ptr(),
                    adam.as_ptr(),
                    uri.as_ptr(),
                    format.as_ptr(),
                    version.as_ptr(),
                    server.as_ptr(),
                    protocol.as_ptr(),
                    certificate.as_ptr(),
                )
                .value;
                if key.is_null() {
                    return None;
                }
                let context =
                    (api.foothill_context)(self.foothill, key.object, ptr::null(), ptr::null())
                        .value;
                if context.is_null() {
                    return None;
                }
                let kd = (api.foothill_kd)(context.object);
                if kd.is_null() || (*kd).is_null() {
                    return None;
                }

                Some(*kd as usize)
            })
        }
    }

    fn with_license(&self, url: String, sinfs: impl FnOnce() -> Vector) -> Option<String> {
        if is_playlist(&url) {
            return Some(url);
        }
        let api = self.api;
        unsafe {
            guarded("track license", || {
                let sinfs = sinfs();
                let first = sinfs.items::<SharedPtr>().first()?.object;
                let (d1, d2) = ((api.sinf_data)(first), (api.sinf2_data)(first));
                let (d1, d2) = (d1.as_ref()?.object, d2.as_ref()?.object);
                let (s1, s2) = (data_bytes(api, d1), data_bytes(api, d2));
                if s1.is_empty() || s2.is_empty() {
                    None
                } else {
                    Some(format!("{url}#{FILE_KEY}{}:{}", to_hex(&s1), to_hex(&s2)))
                }
            })
            .ok()
            .flatten()
        }
    }

    fn leased_playlist(&self, adam: u64) -> Result<String, Error> {
        let api = self.api;

        let hls = [Str::borrowed(c"HLS")];
        let flavors = Vector::borrowed(&hls);
        let offline = 0u8;
        let mut response = SharedPtr::NULL;

        let found = unsafe {
            guarded("playlist request", || {
                response = (api.lease_asset)(self.lease, &adam, &flavors, &offline).value;
                if response.is_null() {
                    tracing::debug!(
                        "requestAsset returned no response (lease lost={})",
                        LEASE_LOST.load(Ordering::SeqCst)
                    );
                    return None;
                }
                let valid = (api.asset_valid)(response.object);
                if valid == 0 {
                    let code = (api.asset_error_code)(response.object);
                    let code = if code.is_null() {
                        -1
                    } else {
                        *(code as *const c_int)
                    };
                    let message = (api.asset_error_message)(response.object);
                    let message = if message.is_null() {
                        String::new()
                    } else {
                        let text = &*(message as *const Str);
                        String::from_utf8_lossy(text.bytes()).into_owned()
                    };
                    tracing::debug!("lease asset invalid: code={code} message={message}");
                    return None;
                }
                let asset = (api.asset_shared)(response.object);
                let asset = asset.as_ref().filter(|a| !a.is_null()).map(|a| a.object)?;
                let url = (api.asset_url)(asset).value;
                Some((asset, String::from_utf8_lossy(url.bytes()).into_owned()))
            })?
        };
        let Some((asset, url)) = found else {
            tracing::debug!("lease gave no valid asset for {adam}");
            return Err(Error::Apple(
                "Apple did not offer this track for playing".into(),
            ));
        };
        self.with_license(url, || unsafe { (api.playback_asset_sinfs)(asset) })
            .ok_or_else(|| {
                Error::Apple("Apple did not give a license for this track's file".into())
            })
    }

    #[allow(dead_code)]
    fn purchased_playlist(&self, adam: u64) -> Result<String, Error> {
        let api = self.api;
        let bag_key = Str::borrowed(c"subDownload");
        let parameters = CString::new(format!(
            "salableAdamId={adam}&price=0&pricingParameters=SUBS&productType=S"
        ))
        .map_err(|_| Error::Apple("track id is too long".into()))?;
        let parameters = Str::borrowed(&parameters);

        let request = unsafe { libc::calloc(1, 1024) };
        if request.is_null() {
            return Err(Error::Apple("out of memory".into()));
        }

        let found = unsafe {
            guarded("download request", || {
                (api.purchase_new)(request, &self.context);
                (api.purchase_dialogs)(request, 1);
                (api.purchase_bag_key)(request, bag_key.as_ptr());
                (api.purchase_parameters)(request, parameters.as_ptr());
                (api.purchase_run)(request);
                let response = (api.purchase_response)(request);
                let response = response
                    .as_ref()
                    .filter(|r| !r.is_null())
                    .map(|r| r.object)?;
                let error = (api.purchase_error)(response);
                if error
                    .as_ref()
                    .is_some_and(|e| !e.is_null() && !e.object.is_null())
                {
                    let object = error.as_ref().expect("checked").object;
                    let code = (api.error_code)(object);
                    let code = if code.is_null() {
                        -1
                    } else {
                        *(code as *const c_int)
                    };
                    let text = (api.error_text)(object);
                    let text = if text.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(text.cast()).to_string_lossy().into_owned()
                    };
                    tracing::debug!("purchase error: code={code} message={text}");
                    return None;
                }
                let items = (api.purchase_items)(response);
                let item = items.items::<SharedPtr>().first()?;
                let assets = (api.purchase_assets)(item.object);
                let list = assets.items::<SharedPtr>();
                let mut urls: Vec<(Ptr, String)> = list
                    .iter()
                    .filter(|a| !a.object.is_null())
                    .map(|a| {
                        let u = (api.purchase_asset_url)(a.object).value;
                        (a.object, String::from_utf8_lossy(u.bytes()).into_owned())
                    })
                    .collect();
                let last_is_playlist = urls.last().is_some_and(|(_, u)| is_playlist(u));
                let picked = urls
                    .iter()
                    .position(|(_, u)| u.contains(".plus."))
                    .filter(|_| !last_is_playlist)
                    .map(|i| urls.swap_remove(i))
                    .or_else(|| urls.pop())?;
                Some((picked.0, picked.1))
            })?
        };
        let Some((asset, url)) = found else {
            return Err(Error::Apple(
                "Apple did not offer this track for downloading".into(),
            ));
        };
        self.with_license(url, || unsafe { (api.purchase_asset_sinfs)(asset) })
            .ok_or_else(|| Error::Apple("Apple gave no license for this track".into()))
    }
}

unsafe fn data_bytes(api: &crate::backend::api::Api, data: Ptr) -> Vec<u8> {
    if data.is_null() {
        return Vec::new();
    }
    let (bytes, len) = unsafe { ((api.data_bytes)(data).cast::<u8>(), (api.data_len)(data)) };
    if bytes.is_null() || len == 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec()
}

fn is_playlist(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    path.ends_with(".m3u8")
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let hi = (pair[0] as char).to_digit(16)?;
            let lo = (pair[1] as char).to_digit(16)?;
            Some(((hi << 4) | lo) as u8)
        })
        .collect()
}

static PREFETCH: std::sync::Mutex<Option<usize>> = std::sync::Mutex::new(None);
