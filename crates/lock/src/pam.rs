//! Tiny hand-written PAM binding (avoids bindgen/clang as a build dependency).
//! Does what i3lock does: pam_start → pam_authenticate → pam_setcred(REFRESH) → pam_end.

use libc::{c_char, c_int, c_void};
use std::ffi::CString;

const PAM_SUCCESS: c_int = 0;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_REFRESH_CRED: c_int = 0x0010;
const PAM_BUF_ERR: c_int = 5;
const PAM_CONV_ERR: c_int = 19;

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
    conv: extern "C" fn(c_int, *mut *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int,
    appdata: *mut c_void,
}

#[link(name = "pam")]
extern "C" {
    fn pam_start(service: *const c_char, user: *const c_char, conv: *const PamConv, pamh: *mut *mut c_void) -> c_int;
    fn pam_authenticate(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_setcred(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut c_void, status: c_int) -> c_int;
}

extern "C" fn conversation(n: c_int, msgs: *mut *const PamMessage, out: *mut *mut PamResponse, appdata: *mut c_void) -> c_int {
    if n <= 0 || msgs.is_null() || out.is_null() {
        return PAM_CONV_ERR;
    }
    // SAFETY: PAM hands us `n` message pointers and expects a calloc'd array of `n`
    // responses that it will free (including each `resp` string) itself.
    unsafe {
        let resp = libc::calloc(n as usize, std::mem::size_of::<PamResponse>()) as *mut PamResponse;
        if resp.is_null() {
            return PAM_BUF_ERR;
        }
        let password = appdata as *const c_char;
        for i in 0..n as usize {
            let m = *msgs.add(i);
            if m.is_null() {
                continue;
            }
            match (*m).msg_style {
                PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON => {
                    (*resp.add(i)).resp = libc::strdup(password);
                }
                _ => {} // info / error text: nothing to answer
            }
        }
        *out = resp;
    }
    PAM_SUCCESS
}

/// True if `password` is correct for `user` under PAM `service`.
pub fn authenticate(service: &str, user: &str, password: &str) -> bool {
    let (Ok(svc), Ok(usr), Ok(pw)) = (CString::new(service), CString::new(user), CString::new(password)) else {
        return false;
    };
    let conv = PamConv { conv: conversation, appdata: pw.as_ptr() as *mut c_void };
    let mut h: *mut c_void = std::ptr::null_mut();
    // SAFETY: all pointers outlive the PAM transaction, which ends with pam_end below.
    let ok = unsafe {
        if pam_start(svc.as_ptr(), usr.as_ptr(), &conv, &mut h) != PAM_SUCCESS {
            return false;
        }
        let mut st = pam_authenticate(h, 0);
        if st == PAM_SUCCESS {
            // Refresh Kerberos tickets etc. like i3lock; failure here doesn't block unlock.
            let _ = pam_setcred(h, PAM_REFRESH_CRED);
        }
        let ok = st == PAM_SUCCESS;
        if !ok && st == 0 {
            st = 1;
        }
        pam_end(h, st);
        ok
    };
    // Scrub our copy of the password.
    let mut bytes = pw.into_bytes();
    bytes.iter_mut().for_each(|b| *b = 0);
    ok
}
