//! Minimal PAM authentication via FFI to `libpam`.
//!
//! Uses the `login` service so the lock screen authenticates exactly like a
//! TTY login. The conversation callback answers the single `PAM_PROMPT_ECHO_OFF`
//! prompt with the password typed by the user.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};

#[repr(C)]
struct PamMessage {
    msg_style: c_int,
    msg: *const c_char,
}

#[repr(C)]
struct PamResponse {
    resp: *mut c_char,
    resp_retcode: c_int,
}

#[repr(C)]
struct PamConv {
    conv: Option<
        unsafe extern "C" fn(
            num_msg: c_int,
            msg: *mut *const PamMessage,
            resp: *mut *mut PamResponse,
            appdata_ptr: *mut c_void,
        ) -> c_int,
    >,
    appdata_ptr: *mut c_void,
}

const PAM_SUCCESS: c_int = 0;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;
const PAM_CONV_ERR: c_int = 19;

#[link(name = "pam")]
extern "C" {
    fn pam_start(
        service_name: *const c_char,
        user: *const c_char,
        pam_conversation: *const PamConv,
        pamh: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_acct_mgmt(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut c_void, pam_status: c_int) -> c_int;
}

/// Conversation callback: hands the password to PAM.
unsafe extern "C" fn conversation(
    num_msg: c_int,
    msg: *mut *const PamMessage,
    resp: *mut *mut PamResponse,
    appdata_ptr: *mut c_void,
) -> c_int {
    if num_msg <= 0 || msg.is_null() || resp.is_null() {
        return PAM_CONV_ERR;
    }
    // appdata_ptr carries the password as a C string.
    let password = appdata_ptr as *const c_char;

    let n = num_msg as usize;
    let responses = libc::calloc(n, std::mem::size_of::<PamResponse>()) as *mut PamResponse;
    if responses.is_null() {
        return PAM_CONV_ERR;
    }

    for i in 0..n {
        let m = *msg.add(i);
        if m.is_null() {
            continue;
        }
        let style = (*m).msg_style;
        let answer: *mut c_char = match style {
            PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON => {
                if password.is_null() {
                    libc::strdup(b"\0".as_ptr() as *const c_char)
                } else {
                    libc::strdup(password)
                }
            }
            PAM_ERROR_MSG | PAM_TEXT_INFO => libc::strdup(b"\0".as_ptr() as *const c_char),
            _ => libc::strdup(b"\0".as_ptr() as *const c_char),
        };
        (*responses.add(i)).resp = answer;
        (*responses.add(i)).resp_retcode = 0;
    }

    *resp = responses;
    PAM_SUCCESS
}

/// Authenticate `user` with `password` against the `login` PAM service.
/// Returns `true` when PAM accepts the credentials.
pub fn authenticate(user: &str, password: &str) -> bool {
    let Ok(service) = CString::new("login") else { return false };
    let Ok(user_c) = CString::new(user) else { return false };
    let Ok(pass_c) = CString::new(password) else { return false };

    let conv = PamConv {
        conv: Some(conversation),
        appdata_ptr: pass_c.as_ptr() as *mut c_void,
    };

    let mut pamh: *mut c_void = std::ptr::null_mut();
    let rc = unsafe { pam_start(service.as_ptr(), user_c.as_ptr(), &conv, &mut pamh) };
    if rc != PAM_SUCCESS || pamh.is_null() {
        return false;
    }

    let auth = unsafe { pam_authenticate(pamh, 0) };
    let ok = if auth == PAM_SUCCESS {
        unsafe { pam_acct_mgmt(pamh, 0) == PAM_SUCCESS }
    } else {
        false
    };

    unsafe { pam_end(pamh, auth) };
    ok
}

/// Current username from the environment.
pub fn current_user() -> String {
    std::env::var("USER").unwrap_or_else(|_| "maple".into())
}

/// Keep CStr imported for future error-message decoding.
#[allow(dead_code)]
fn _keep(p: *const c_char) -> String {
    unsafe { CStr::from_ptr(p).to_string_lossy().to_string() }
}
