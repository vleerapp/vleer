use std::ffi::CString;
use std::ptr;
use std::sync::atomic::Ordering;

use super::api::Api;
use super::{API, PRESENTATION, PROMPT, Ptr, guarded, lock};
use crate::Error;
use crate::cxx::{self, SharedPtr, Str, Vector, read_str};

const RESPONSE_CANCEL: i32 = 0;
const RESPONSE_SUBMIT: i32 = 2;

pub struct Secret(Vec<u8>);

impl Secret {
    pub fn new(bytes: &[u8]) -> Secret {
        Secret(bytes.to_vec())
    }

    fn extend(&mut self, extra: &[u8]) {
        self.0.extend_from_slice(extra);
    }

    fn wipe(&mut self) {
        for byte in self.0.iter_mut() {
            unsafe { ptr::write_volatile(byte, 0) };
        }
        self.0.clear();
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.wipe();
    }
}

pub struct SignIn {
    pub user: CString,
    pub password: Secret,

    pub cancelled: bool,

    pub notice: String,
}

pub static SIGN_IN: std::sync::Mutex<Option<SignIn>> = std::sync::Mutex::new(None);

pub(super) fn begin(user: &str, password: &[u8]) -> Result<(), Error> {
    let user = CString::new(user)
        .map_err(|_| Error::Apple("the Apple Account name contains a NUL byte".into()))?;
    *lock(&SIGN_IN) = Some(SignIn {
        user,
        password: Secret::new(password),
        cancelled: false,
        notice: String::new(),
    });
    Ok(())
}

pub(super) fn end() {
    *lock(&SIGN_IN) = None;
}

fn api_and_screen() -> Option<(&'static Api, Ptr)> {
    let screen = PRESENTATION.load(Ordering::Acquire);
    if screen.is_null() {
        return None;
    }
    API.get().map(|api| (*api, screen))
}

pub unsafe extern "C" fn on_credentials(request: *mut SharedPtr, _handler: *mut SharedPtr) {
    let Some((api, screen)) = api_and_screen() else {
        return;
    };
    let request = unsafe { (*request).object };
    let asked = guarded("credentials request", || unsafe {
        (
            (api.credentials_needs_code)(request) != 0,
            read_str((api.credentials_title)(request)),
            read_str((api.credentials_message)(request)),
        )
    });
    let Ok((needs_code, title, message)) = asked else {
        return;
    };
    tracing::debug!("apple asks for credentials: {title}: {message}");

    let pending = lock(&SIGN_IN);
    let Some(sign_in) = pending.as_ref().filter(|s| !s.cancelled) else {
        drop(pending);

        unsafe { answer(api, screen, None) };
        return;
    };
    let user = sign_in.user.clone();
    let mut password = Secret::new(&sign_in.password.0);
    let mut cancelled = false;
    drop(pending);
    if needs_code {
        let code = lock(&PROMPT)
            .as_ref()
            .and_then(|prompt| prompt.verification_code(&title, &message))
            .map(|code| {
                code.into_bytes()
                    .into_iter()
                    .filter(u8::is_ascii_digit)
                    .take(6)
                    .collect::<Vec<u8>>()
            })
            .filter(|code| !code.is_empty());
        match code {
            Some(code) => password.extend(&code),
            None => {
                cancelled = true;
                if let Some(sign_in) = lock(&SIGN_IN).as_mut() {
                    sign_in.cancelled = true;
                }
            }
        }
    }
    let account = (!cancelled).then_some((user, password));

    unsafe { answer(api, screen, account) };
}

pub unsafe extern "C" fn on_dialog(id: i64, dialog: *mut SharedPtr, _handler: *mut SharedPtr) {
    let Some((api, screen)) = api_and_screen() else {
        return;
    };
    let dialog = unsafe { (*dialog).object };
    let read = guarded("dialog", || unsafe {
        let title = read_str((api.dialog_title)(dialog));
        let message = read_str((api.dialog_message)(dialog));
        let buttons = (api.dialog_buttons)(dialog);
        let buttons = if buttons.is_null() {
            Vec::new()
        } else {
            (*buttons.cast::<Vector>())
                .items::<SharedPtr>()
                .iter()
                .map(|button| (*button, read_str((api.button_title)(button.object))))
                .collect()
        };
        (title, message, buttons)
    });
    let Ok((title, message, buttons)) = read else {
        return;
    };
    tracing::debug!("apple dialog: {title}: {message}");
    if !title.is_empty()
        && title != "Sign In"
        && let Some(sign_in) = lock(&SIGN_IN).as_mut()
    {
        sign_in.notice = if message.is_empty() {
            title.clone()
        } else {
            format!("{title}: {message}")
        };
    }
    let chosen = if title == "Sign In" {
        buttons
            .iter()
            .find(|(_, label)| label == "Use Existing Apple ID")
    } else {
        let pick = lock(&PROMPT)
            .as_ref()
            .and_then(|prompt| {
                prompt.dialog(
                    &title,
                    &message,
                    &buttons
                        .iter()
                        .map(|(_, label)| label.clone())
                        .collect::<Vec<_>>(),
                )
            })
            .unwrap_or(0);
        buttons.get(pick).or_else(|| buttons.first())
    };

    let response = unsafe { cxx::emplace(api.dialog_response_vtable, 72, 24) };
    let _ = guarded("dialog response", || unsafe {
        (api.dialog_response_new)(response.object);
        if let Some((button, _)) = chosen {
            (api.dialog_response_select)(response.object, button);
        }
        (api.presentation_dialog_response)(screen, &id, &response);
    });
}

unsafe fn answer(api: &Api, screen: Ptr, account: Option<(CString, Secret)>) {
    let response = unsafe { cxx::emplace(api.credentials_response_vtable, 80, 24) };
    let _ = guarded("credentials response", || unsafe {
        (api.credentials_response_new)(response.object);
        if let Some((user, password)) = &account {
            let password = CString::new(password.0.as_slice()).unwrap_or_default();
            let user = Str::borrowed(user);
            let password = Str::borrowed(&password);
            (api.credentials_response_user)(response.object, user.as_ptr());
            (api.credentials_response_password)(response.object, password.as_ptr());
        }
        let kind = if account.is_some() {
            RESPONSE_SUBMIT
        } else {
            RESPONSE_CANCEL
        };
        (api.credentials_response_type)(response.object, kind);
        (api.presentation_credentials_response)(screen, &response);
    });
}
