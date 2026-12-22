//! fprintd owns the sensor and templates. One system bus connection per
//! operation binds Claim, action, status signals and Release to the same peer.
use super::{Action, Event, FINGERS};
use async_io::Timer;
use eframe::egui::Context;
use futures_lite::{StreamExt, future};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::Duration,
};
use zbus::{Proxy, proxy::MethodFlags, zvariant::OwnedObjectPath};

const SERVICE: &str = "net.reactivated.Fprint";
const FAILED: &str = "fp_failed";
const MISSING: &str = "fp_unavailable";
const UNPLUGGED: &str = "fp_disconnected";
type Result<T> = std::result::Result<T, &'static str>;

fn reason(err: zbus::Error) -> &'static str {
    if let zbus::Error::MethodError(name, _, _) = err {
        return match name.as_str().rsplit('.').next().unwrap_or_default() {
            "NoSuchDevice" | "UnknownObject" => UNPLUGGED,
            "ServiceUnknown" | "NameHasNoOwner" => MISSING,
            "AlreadyInUse" | "ClaimDevice" => "fp_busy",
            "PermissionDenied" | "AccessDenied" | "InteractiveAuthorizationRequired" => "fp_denied",
            "NoEnrolledPrints" => "fp_empty",
            "UnknownMethod" => "fp_version",
            _ => FAILED,
        };
    }
    FAILED
}

pub(super) fn run(action: Action, tx: Sender<Event>, cancel: Arc<AtomicBool>, ctx: Context) {
    let send = |event| {
        if !cancel.load(Ordering::Acquire) && tx.send(event).is_ok() {
            ctx.request_repaint();
        }
    };
    let result = future::block_on(async {
        future::race(operate(action, &send), async {
            // Cancelling drops the dedicated connection even while waiting on
            // a policy prompt. fprintd releases claims on client disconnect.
            let until = std::time::Instant::now() + Duration::from_secs(120);
            loop {
                Timer::after(Duration::from_millis(100)).await;
                if cancel.load(Ordering::Acquire) {
                    return Err("fp_cancelled");
                }
                if std::time::Instant::now() >= until {
                    return Err("fp_timeout");
                }
            }
        })
        .await
    });
    send(result.unwrap_or_else(Event::Error));
}

async fn list(device: &Proxy<'_>) -> Result<Vec<String>> {
    // Empty username explicitly requests the calling user's prints.
    match device
        .call::<_, _, Vec<String>>("ListEnrolledFingers", &("",))
        .await
    {
        Ok(mut fingers) => {
            fingers.retain(|name| FINGERS.contains(&name.as_str()));
            fingers.sort_by_key(|name| FINGERS.iter().position(|f| *f == name));
            fingers.dedup();
            Ok(fingers)
        }
        Err(e) => match reason(e) {
            "fp_empty" => Ok(vec![]),
            key => Err(key),
        },
    }
}

async fn operate(action: Action, send: &impl Fn(Event)) -> Result<Event> {
    let connection = zbus::connection::Builder::system()
        .map_err(|_| MISSING)?
        .method_timeout(Duration::from_secs(60))
        .build()
        .await
        .map_err(|_| MISSING)?;
    let manager = Proxy::new(
        &connection,
        SERVICE,
        "/net/reactivated/Fprint/Manager",
        "net.reactivated.Fprint.Manager",
    )
    .await
    .map_err(reason)?;
    let path: OwnedObjectPath = manager
        .call("GetDefaultDevice", &())
        .await
        .map_err(reason)?;
    let device = Proxy::new(&connection, SERVICE, path, "net.reactivated.Fprint.Device")
        .await
        .map_err(reason)?;
    if matches!(action, Action::List) {
        let fingers = list(&device).await?;
        let reader = device
            .get_property::<String>("name")
            .await
            .map_err(reason)?;
        let swipe = device.get_property::<String>("scan-type").await.as_deref() == Ok("swipe");
        return Ok(Event::Ready {
            reader,
            fingers,
            swipe,
        });
    }
    interactive(&device, "Claim", "").await?;
    let result = async {
        let fingers = list(&device).await?;
        let (enroll, finger) = match action {
            Action::Enroll(finger) if FINGERS.contains(&finger.as_str()) => {
                if fingers.contains(&finger) {
                    return Err("fp_duplicate");
                }
                (true, finger)
            }
            Action::Verify(finger)
                if !fingers.is_empty() && (finger == "any" || fingers.contains(&finger)) =>
            {
                (false, finger)
            }
            Action::Delete(finger) if fingers.contains(&finger) => {
                interactive(&device, "DeleteEnrolledFinger", &finger).await?;
                return Ok(Event::Done("deleted"));
            }
            _ => return Err("fp_empty"),
        };
        scan(&device, enroll, &finger, send).await
    }
    .await;
    if !matches!(result, Err(UNPLUGGED)) {
        let _ = device.call::<_, _, ()>("Release", &()).await;
    }
    result
}
async fn interactive(device: &Proxy<'_>, method: &str, argument: &str) -> Result<()> {
    device
        .call_with_flags::<_, _, ()>(
            method,
            MethodFlags::AllowInteractiveAuth.into(),
            &(argument,),
        )
        .await
        .map_err(reason)?
        .ok_or(FAILED)
}

async fn scan(
    device: &Proxy<'_>,
    enroll: bool,
    finger: &str,
    send: &impl Fn(Event),
) -> Result<Event> {
    let (start, status, stop) = if enroll {
        ("EnrollStart", "EnrollStatus", "EnrollStop")
    } else {
        ("VerifyStart", "VerifyStatus", "VerifyStop")
    };
    let total = if enroll {
        device
            .get_property::<i32>("num-enroll-stages")
            .await
            .unwrap_or(1)
            .max(1) as u32
    } else {
        1
    };
    let swipe = device.get_property::<String>("scan-type").await.as_deref() == Ok("swipe");
    let mut signals = device.receive_signal(status).await.map_err(reason)?;
    interactive(device, start, finger).await?;
    let mut step = 0;
    send(Event::Progress {
        key: if swipe { "fp_swipe" } else { "fp_touch" },
        step,
        total,
    });
    let outcome = loop {
        let Some(message) = signals.next().await else {
            break Err(UNPLUGGED);
        };
        let Ok((state, done)) = message.body().deserialize::<(String, bool)>() else {
            break Err(FAILED);
        };
        let key = match state.as_str() {
            "verify-match" if !enroll && done => break Ok(Event::Done("verified")),
            "enroll-completed" if enroll && done => break Ok(Event::Done("enrolled")),
            "verify-no-match" => break Err("fp_mismatch"),
            "enroll-duplicate" => break Err("fp_duplicate"),
            "enroll-data-full" => break Err("fp_full"),
            "enroll-disconnected" | "verify-disconnected" => break Err(UNPLUGGED),
            _ if done => break Err(FAILED),
            "enroll-stage-passed" => {
                step = (step + 1).min(total.saturating_sub(1));
                if swipe { "fp_swipe_again" } else { "fp_again" }
            }
            "verify-swipe-too-short" | "enroll-swipe-too-short" => "fp_longer",
            "verify-too-fast" | "enroll-too-fast" => "fp_slower",
            "verify-finger-not-centered" | "enroll-finger-not-centered" => "fp_center",
            "verify-remove-and-retry" | "enroll-remove-and-retry" => "fp_again",
            _ => "fp_retry",
        };
        send(Event::Progress { key, step, total });
    };
    drop(signals);
    if !matches!(outcome, Err(UNPLUGGED)) {
        let _ = device.call::<_, _, ()>(stop, &()).await;
    }
    outcome
}
