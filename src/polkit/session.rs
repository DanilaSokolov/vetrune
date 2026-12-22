//! Narrow binding to the distribution's PolkitAgentSession. PAM and the
//! privileged helper protocol stay inside the system library.
use super::{Answer, Prompt};
use libloading::Library;
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr::null_mut,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    time::Duration,
};

type Ptr = *mut c_void;
struct Signals<'a> {
    tx: &'a Sender<Prompt>,
    result: Option<bool>,
}
fn text(s: *const c_char) -> String {
    if s.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }
}
extern "C" fn request(_: Ptr, s: *const c_char, echo: c_int, data: Ptr) {
    let _ = unsafe { &*data.cast::<Signals>() }
        .tx
        .send(Prompt::Request(text(s), echo != 0));
}
extern "C" fn info(_: Ptr, s: *const c_char, data: Ptr) {
    let _ = unsafe { &*data.cast::<Signals>() }
        .tx
        .send(Prompt::Message(text(s)));
}
extern "C" fn error(_: Ptr, s: *const c_char, data: Ptr) {
    let _ = unsafe { &*data.cast::<Signals>() }
        .tx
        .send(Prompt::Error(text(s)));
}
extern "C" fn completed(_: Ptr, ok: c_int, data: Ptr) {
    unsafe { &mut *data.cast::<Signals>() }.result = Some(ok != 0);
}

pub(super) fn authenticate(
    uid: u32,
    cookie: String,
    tx: &Sender<Prompt>,
    rx: &Receiver<Answer>,
) -> Result<bool, Box<dyn std::error::Error>> {
    let cookie = CString::new(cookie)?;
    let mut signals = Signals { tx, result: None };
    // All callbacks run on this dialog's GLib context. Disconnect them before
    // freeing their data, including when a pending session is cancelled.
    unsafe {
        // GLib registers process-wide types whose vtables must remain valid.
        static LIB: std::sync::OnceLock<Library> = std::sync::OnceLock::new();
        if LIB.get().is_none() {
            let _ = LIB.set(Library::new("libpolkit-agent-1.so.0")?);
        }
        let lib = LIB.get().ok_or("Missing Polkit agent library")?;
        let user = lib.get::<unsafe extern "C" fn(c_int) -> Ptr>(b"polkit_unix_user_new")?;
        let new = lib
            .get::<unsafe extern "C" fn(Ptr, *const c_char) -> Ptr>(b"polkit_agent_session_new")?;
        let connect = lib.get::<unsafe extern "C" fn(
            Ptr,
            *const c_char,
            *const (),
            Ptr,
            Ptr,
            u32,
        ) -> libc::c_ulong>(b"g_signal_connect_data")?;
        let disconnect =
            lib.get::<unsafe extern "C" fn(Ptr, libc::c_ulong)>(b"g_signal_handler_disconnect")?;
        let initiate = lib.get::<unsafe extern "C" fn(Ptr)>(b"polkit_agent_session_initiate")?;
        let cancel = lib.get::<unsafe extern "C" fn(Ptr)>(b"polkit_agent_session_cancel")?;
        let response =
            lib.get::<unsafe extern "C" fn(Ptr, *const c_char)>(b"polkit_agent_session_response")?;
        let iterate =
            lib.get::<unsafe extern "C" fn(Ptr, c_int) -> c_int>(b"g_main_context_iteration")?;
        let unref = lib.get::<unsafe extern "C" fn(Ptr)>(b"g_object_unref")?;
        let identity = user(uid.try_into()?);
        if identity.is_null() {
            return Err("Invalid identity".into());
        }
        let session = new(identity, cookie.as_ptr());
        unref(identity);
        if session.is_null() {
            return Err("No session".into());
        }
        let data = (&raw mut signals).cast();
        let handlers = [
            (c"request", request as *const ()),
            (c"show-info", info as *const ()),
            (c"show-error", error as *const ()),
            (c"completed", completed as *const ()),
        ]
        .map(|(name, callback)| connect(session, name.as_ptr(), callback, data, null_mut(), 0));
        if !handlers.contains(&0) {
            initiate(session);
            while signals.result.is_none() {
                iterate(null_mut(), 0);
                if signals.result.is_some() {
                    break;
                }
                match rx.recv_timeout(Duration::from_millis(16)) {
                    Ok(Answer::Response(mut answer)) if !answer.contains(['\0', '\n', '\r']) => {
                        answer.push('\0');
                        response(session, answer.as_ptr().cast());
                    }
                    Err(RecvTimeoutError::Timeout) => continue,
                    _ => {
                        cancel(session);
                        break;
                    }
                }
            }
        }
        for id in handlers {
            if id != 0 {
                disconnect(session, id)
            }
        }
        unref(session);
    }
    match signals.result {
        Some(ok) => {
            let _ = tx.send(Prompt::Done(ok));
            Ok(ok)
        }
        None => {
            let _ = tx.send(Prompt::Cancelled);
            Ok(false)
        }
    }
}
