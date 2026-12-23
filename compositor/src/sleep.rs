//! logind owns lid policy. Hold a delay inhibitor before PrepareForSleep
//! and release it after the compositor has submitted a locked frame.
use crate::CalloopData;
use smithay::reexports::calloop::{EventLoop, channel};
use std::{sync::mpsc, time::Duration};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::OwnedFd,
};

enum Transition {
    Sleep(mpsc::Sender<()>),
    Resume,
}

pub(crate) fn install(
    event_loop: &EventLoop<CalloopData>,
) -> Result<(), Box<dyn std::error::Error>> {
    let (tx, rx) = channel::channel();
    event_loop.handle().insert_source(rx, |event, _, data| {
        let state = &mut data.state;
        match event {
            channel::Event::Msg(Transition::Sleep(ack)) => {
                if !state.lock_session() {
                    eprintln!("Could not secure the session before sleep");
                    return;
                }
                state.capture.fail();
                if state.screens.sleeping() && state.lock.is_some() {
                    let _ = ack.send(());
                } else {
                    state.screens.sleep_ack = Some(ack);
                    state.pending_frame = true;
                    state.force_redraw = true;
                }
            }
            channel::Event::Msg(Transition::Resume) => {
                state.screens.sleep_ack = None;
                state.lock_session();
                state.screens.wake_dpms();
                state.screens.rescan(Duration::ZERO);
                state.pending_frame = true;
                state.force_redraw = true;
            }
            channel::Event::Closed => {}
        }
    })?;
    std::thread::Builder::new()
        .name("logind-sleep".into())
        .spawn(move || {
            loop {
                if let Err(e) = monitor(&tx) {
                    eprintln!("logind sleep monitor unavailable: {e}");
                }
                std::thread::sleep(Duration::from_secs(15));
            }
        })?;
    Ok(())
}

fn monitor(tx: &channel::Sender<Transition>) -> zbus::Result<()> {
    let bus = Connection::system()?;
    let proxy = Proxy::new(
        &bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )?;
    let mut signals = proxy.receive_signal("PrepareForSleep")?;
    let inhibit = || {
        proxy.call::<_, _, OwnedFd>(
            "Inhibit",
            &(
                "sleep",
                "Vetrune",
                "Lock all displays before sleep",
                "delay",
            ),
        )
    };
    let mut guard = Some(inhibit()?);
    for signal in &mut signals {
        let (sleeping,): (bool,) = signal.body().deserialize()?;
        if sleeping {
            let (ack, ready) = mpsc::channel();
            if tx.send(Transition::Sleep(ack)).is_err() {
                break;
            }
            if ready.recv_timeout(Duration::from_secs(4)).is_err() {
                eprintln!("No confirmed lock frame before sleep deadline");
            }
            drop(guard.take());
        } else {
            if tx.send(Transition::Resume).is_err() {
                break;
            }
            guard = Some(inhibit()?);
        }
    }
    Ok(())
}
