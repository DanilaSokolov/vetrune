//! Optional UPower backend for the Vetrune power sampler.
//!
//! The display device is queried in one `GetAll` call.  This keeps the
//! sampler cheap and avoids a separate D-Bus round trip for every property.
//! A short method timeout is deliberate: a missing or unhealthy system bus
//! must never hold up the power-sampling worker.

use std::{collections::HashMap, time::Duration};

use super::supply::{Status, Supply};
use async_io::Timer;
use futures_lite::future;
use zbus::zvariant::OwnedValue;

const DEVICE_INTERFACE: &str = "org.freedesktop.UPower.Device";
const UPOWER_INTERFACE: &str = "org.freedesktop.UPower";

fn f64_property(properties: &HashMap<String, OwnedValue>, name: &str) -> Option<f64> {
    let value = properties.get(name)?;
    let value = f64::try_from(value).ok()?;
    value.is_finite().then_some(value)
}

fn u32_property(properties: &HashMap<String, OwnedValue>, name: &str) -> Option<u32> {
    u32::try_from(properties.get(name)?).ok()
}

fn i64_property(properties: &HashMap<String, OwnedValue>, name: &str) -> Option<i64> {
    let value = properties.get(name)?;
    i64::try_from(value)
        .ok()
        .or_else(|| i32::try_from(value).ok().map(i64::from))
}

fn status(state: Option<u32>) -> Status {
    match state {
        Some(1) => Status::Charging,
        Some(2) => Status::Discharging,
        Some(4) => Status::Full,
        Some(3 | 5 | 6) => Status::Idle,
        _ => Status::Unknown,
    }
}

fn read_properties(properties: HashMap<String, OwnedValue>) -> Option<Supply> {
    // UPower's DisplayDevice may represent a UPS or another power source.
    // Keep this backend restricted to the system battery.
    if u32_property(&properties, "Type") != Some(2)
        || properties
            .get("IsPresent")
            .and_then(|value| bool::try_from(value).ok())
            == Some(false)
    {
        return None;
    }

    let status = status(u32_property(&properties, "State"));
    let percent =
        f64_property(&properties, "Percentage").filter(|value| (0.0..=100.0).contains(value));
    let energy_wh = f64_property(&properties, "Energy").filter(|value| *value >= 0.0);
    let full_wh = f64_property(&properties, "EnergyFull").filter(|value| *value > 0.0);
    let design_wh = f64_property(&properties, "EnergyFullDesign").filter(|value| *value > 0.0);
    let health = match (full_wh, design_wh) {
        (Some(full), Some(design)) => Some((full / design * 100.0).clamp(0.0, 100.0)),
        _ => None,
    };

    let watts = f64_property(&properties, "EnergyRate")
        .filter(|value| *value != 0.0 && matches!(status, Status::Charging | Status::Discharging))
        .map(f64::abs);
    let seconds = match status {
        Status::Charging => i64_property(&properties, "TimeToFull"),
        Status::Discharging => i64_property(&properties, "TimeToEmpty"),
        _ => None,
    };
    let remaining_minutes = seconds
        .filter(|value| *value > 0)
        .and_then(|value| u64::try_from(value).ok())
        .map(|value| value.saturating_add(59) / 60);
    let cycles = i64_property(&properties, "ChargeCycles").and_then(|v| u64::try_from(v).ok());
    Some(Supply {
        // DisplayDevice is an aggregate. The sysfs backend may report the
        // exact count when more than one physical battery is present.
        batteries: 1,
        online: None,
        lid_closed: None,
        status,
        percent,
        watts,
        energy_wh,
        full_wh,
        health,
        cycles,
        remaining_minutes,
    })
}

fn root_properties(properties: HashMap<String, OwnedValue>) -> Option<bool> {
    let present = properties
        .get("LidIsPresent")
        .and_then(|value| bool::try_from(value).ok());
    if present == Some(false) {
        return None;
    }
    properties
        .get("LidIsClosed")
        .and_then(|value| bool::try_from(value).ok())
}

// Each sampling worker reuses its bus connection. Drop it after transport
// errors and timeouts to recover after suspend or a system bus restart.
thread_local! {
    static CONNECTION: std::cell::RefCell<Option<zbus::Connection>> = const { std::cell::RefCell::new(None) };
}
async fn read_async() -> Option<Supply> {
    let cached = CONNECTION.with_borrow_mut(|c| c.take());
    let connection = match cached {
        Some(c) => c,
        None => zbus::Connection::system().await.ok()?,
    };
    let root = connection
        .call_method(
            Some("org.freedesktop.UPower"),
            "/org/freedesktop/UPower",
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(UPOWER_INTERFACE,),
        )
        .await
        .ok()
        .and_then(|reply| {
            reply
                .body()
                .deserialize::<HashMap<String, OwnedValue>>()
                .ok()
        });
    let reply = connection
        .call_method(
            Some("org.freedesktop.UPower"),
            "/org/freedesktop/UPower/devices/DisplayDevice",
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &(DEVICE_INTERFACE,),
        )
        .await
        .ok()?;
    CONNECTION.with_borrow_mut(|c| *c = Some(connection));
    let mut supply = read_properties(reply.body().deserialize().ok()?)?;
    if let Some(root) = root {
        supply.online = root
            .get("OnBattery")
            .and_then(|v| bool::try_from(v).ok())
            .map(|b| !b);
        supply.lid_closed = root_properties(root);
    }
    Some(supply)
}

pub(super) fn read() -> Option<Supply> {
    future::block_on(future::race(read_async(), async {
        Timer::after(Duration::from_millis(1_500)).await;
        None
    }))
}

// Wake the shell's existing sampler on cable changes. Never change a profile
// directly from the signal payload. If the bus is absent, polling still works.
pub(super) fn listen(
    wake: std::sync::Weak<std::sync::mpsc::SyncSender<()>>,
    subscribed: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    std::thread::spawn(move || {
        let Ok(bus) = zbus::blocking::Connection::system() else {
            return;
        };
        let Ok(proxy) = zbus::blocking::Proxy::new(
            &bus,
            UPOWER_INTERFACE,
            "/org/freedesktop/UPower",
            "org.freedesktop.DBus.Properties",
        ) else {
            return;
        };
        let Ok(changes) = proxy.receive_signal("PropertiesChanged") else {
            return;
        };
        // A match rule can be installed even when UPower is absent.
        let available = proxy
            .call::<_, _, OwnedValue>("Get", &(UPOWER_INTERFACE, "OnBattery"))
            .is_ok();
        subscribed.store(available, Ordering::Relaxed);
        for message in changes {
            let body = message.body();
            let Ok((interface, properties, invalidated)) =
                body.deserialize::<(&str, HashMap<&str, OwnedValue>, Vec<&str>)>()
            else {
                continue;
            };
            if interface == UPOWER_INTERFACE
                && ["OnBattery", "LidIsClosed", "LidIsPresent"]
                    .iter()
                    .any(|key| properties.contains_key(key) || invalidated.contains(key))
            {
                subscribed.store(true, Ordering::Relaxed);
                let Some(tx) = wake.upgrade() else { break };
                let _ = tx.try_send(());
            }
        }
        subscribed.store(false, Ordering::Relaxed);
        if let Some(tx) = wake.upgrade() {
            let _ = tx.try_send(());
        }
    });
}
