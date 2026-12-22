//! One non-setuid process per unlock attempt. The account is always the UID
//! running this process. Secrets travel through an anonymous pipe, never argv.
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    io::Read,
    process::{Command, ExitCode},
    ptr,
};

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}
#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}
#[repr(C)]
struct Conversation {
    reply: unsafe extern "C" fn(
        c_int,
        *const *const Message,
        *mut *mut Response,
        *mut c_void,
    ) -> c_int,
    data: *mut c_void,
}
#[link(name = "libpam.so.0", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn pam_start(
        service: *const c_char,
        user: *const c_char,
        conversation: *const Conversation,
        handle: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_acct_mgmt(handle: *mut c_void, flags: c_int) -> c_int;
    fn pam_get_item(handle: *const c_void, item: c_int, value: *mut *const c_void) -> c_int;
    fn pam_end(handle: *mut c_void, status: c_int) -> c_int;
    fn calloc(count: usize, size: usize) -> *mut c_void;
    fn strdup(src: *const c_char) -> *mut c_char;
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn explicit_bzero(p: *mut c_void, size: usize);
}
struct Input {
    bytes: [u8; 513],
    supplied: bool,
}
impl Drop for Input {
    fn drop(&mut self) {
        unsafe { explicit_bzero(self.bytes.as_mut_ptr().cast(), self.bytes.len()) }
    }
}

const CONV_ERR: c_int = 19;
unsafe extern "C" fn reply(
    n: c_int,
    msg: *const *const Message,
    out: *mut *mut Response,
    data: *mut c_void,
) -> c_int {
    // Linux-PAM supplies n pointers and takes ownership of calloc/strdup
    // allocations on success. Reject extra challenges instead of replaying a password.
    unsafe {
        if !(1..=32).contains(&n) || msg.is_null() || out.is_null() || data.is_null() {
            return CONV_ERR;
        }
        *out = ptr::null_mut();
        let input = &mut *data.cast::<Input>();
        let mut secret = None;
        for i in 0..n as usize {
            let Some(m) = (*msg.add(i)).as_ref() else {
                return CONV_ERR;
            };
            match m.style {
                1 if !input.supplied && input.bytes[0] != 0 && secret.is_none() => secret = Some(i),
                3 | 4 => (),
                _ => return CONV_ERR,
            }
        }
        let answers = calloc(n as usize, size_of::<Response>()).cast::<Response>();
        if answers.is_null() {
            return CONV_ERR;
        }
        if let Some(i) = secret {
            let text = strdup(input.bytes.as_ptr().cast());
            if text.is_null() {
                unsafe extern "C" {
                    fn free(p: *mut c_void);
                }
                free(answers.cast());
                return CONV_ERR;
            }
            (*answers.add(i)).text = text;
            input.supplied = true;
        }
        *out = answers;
        0
    }
}

fn check() -> Option<bool> {
    let uid = unsafe { getuid() };
    if uid == 0 || uid != unsafe { geteuid() } {
        return None;
    }
    let fingerprint = match std::env::args().nth(1)?.as_str() {
        "fingerprint" => true,
        "password" => false,
        _ => return None,
    };
    let service = if fingerprint {
        c"vetrune-fingerprint"
    } else {
        c"vetrune-lock"
    };
    let path = format!("/etc/pam.d/{}", service.to_str().ok()?);
    if !std::path::Path::new(&path).is_file() {
        return None;
    }
    let id = Command::new("/usr/bin/id").arg("-un").output().ok()?;
    if !id.status.success() {
        return None;
    }
    let user = CString::new(id.stdout.strip_suffix(b"\n")?).ok()?;
    let mut input = Input {
        bytes: [0; 513],
        supplied: false,
    };
    if !fingerprint {
        // Consume the inherited pipe directly. Reopening /dev/stdin can
        // fail when the pipe was created by a different UID.
        use std::os::fd::FromRawFd;
        let mut stream = unsafe { std::fs::File::from_raw_fd(0) };
        let mut len = 0;
        loop {
            let n = stream.read(&mut input.bytes[len..]).ok()?;
            if n == 0 {
                break;
            }
            len += n;
            if len >= input.bytes.len() {
                return None;
            }
        }
        if len == 0 || input.bytes[..len].contains(&0) {
            return None;
        }
    }
    let conversation = Conversation {
        reply,
        data: ptr::from_mut(&mut input).cast(),
    };
    let mut handle = ptr::null_mut();
    // Keep the conversation and secret alive until pam_end. Only the exit
    // code of a completed authentication *and* account check signals success.
    unsafe {
        if pam_start(service.as_ptr(), user.as_ptr(), &conversation, &mut handle) != 0 {
            return None;
        }
        let mut rc = pam_authenticate(handle, 0x0001); // PAM_DISALLOW_NULL_AUTHTOK
        if rc == 0 {
            rc = pam_acct_mgmt(handle, 0)
        }
        let mut actual = ptr::null();
        let ok = rc == 0
            && (fingerprint || input.supplied)
            && pam_get_item(handle, 2, &mut actual) == 0
            && !actual.is_null()
            && CStr::from_ptr(actual.cast()) == user.as_c_str();
        Some(pam_end(handle, rc) == 0 && ok)
    }
}
fn main() -> ExitCode {
    if check() == Some(true) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
