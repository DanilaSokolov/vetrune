//! System bus only. Fallback to the older name is allowed before any writes.
use async_io::Timer;
use futures_lite::future;
use std::{collections::HashMap, time::Duration};
use zbus::zvariant::{OwnedValue, Value};

const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const SERVICES: [(&str, &str); 2] = [
    (
        "org.freedesktop.UPower.PowerProfiles",
        "/org/freedesktop/UPower/PowerProfiles",
    ),
    ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    ManagedExternally,
    Held,
    Unavailable,
    Unsupported,
    Denied,
    Timeout,
    Failed,
}

fn classify(e: zbus::Error) -> Failure {
    let zbus::Error::MethodError(name, _, _) = e else {
        return Failure::Failed;
    };
    match name.as_str().rsplit('.').next().unwrap_or_default() {
        "ServiceUnknown" | "NameHasNoOwner" => Failure::Unavailable,
        "AccessDenied"
        | "PermissionDenied"
        | "InteractiveAuthorizationRequired"
        | "NotAuthorized" => Failure::Denied,
        "UnknownMethod" | "UnknownProperty" | "InvalidArgs" | "NotSupported" => {
            Failure::Unsupported
        }
        _ => Failure::Failed,
    }
}

// GetUnit only looks up loaded units. Avoid activating a second CPU
// policy daemon by probing its D-Bus API when another one is running.
async fn active(bus: &zbus::Connection, unit: &str) -> Result<bool, Failure> {
    let service = Some("org.freedesktop.systemd1");
    let reply = match bus
        .call_method(
            service,
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "GetUnit",
            &(unit,),
        )
        .await
    {
        Ok(reply) => reply,
        Err(zbus::Error::MethodError(name, _, _))
            if matches!(
                name.as_str(),
                "org.freedesktop.systemd1.NoSuchUnit"
                    | "org.freedesktop.DBus.Error.ServiceUnknown"
                    | "org.freedesktop.DBus.Error.NameHasNoOwner"
            ) =>
        {
            return Ok(false);
        }
        Err(e) => return Err(classify(e)),
    };
    let path: zbus::zvariant::OwnedObjectPath =
        reply.body().deserialize().map_err(|_| Failure::Failed)?;
    let response = bus
        .call_method(
            service,
            path.as_str(),
            Some(PROPERTIES),
            "Get",
            &("org.freedesktop.systemd1.Unit", "ActiveState"),
        )
        .await
        .map_err(classify)?;
    let value: OwnedValue = response.body().deserialize().map_err(|_| Failure::Failed)?;
    Ok(matches!(
        <&str>::try_from(&value),
        Ok("active" | "activating" | "reloading")
    ))
}

async fn run(target: Option<&str>) -> Result<String, Failure> {
    let bus = zbus::Connection::system()
        .await
        .map_err(|_| Failure::Unavailable)?;
    if active(&bus, "auto-cpufreq.service").await?
        || (active(&bus, "tlp.service").await? && !active(&bus, "tlp-pd.service").await?)
    {
        return Err(Failure::ManagedExternally);
    }
    for (name, path) in SERVICES {
        let reply = match bus
            .call_method(Some(name), path, Some(PROPERTIES), "GetAll", &(name,))
            .await
        {
            Ok(message) => message,
            Err(e) => match classify(e) {
                Failure::Unavailable => continue,
                other => return Err(other),
            },
        };
        let mut entries: HashMap<String, OwnedValue> =
            reply.body().deserialize().map_err(|_| Failure::Failed)?;
        let active = entries
            .remove("ActiveProfile")
            .and_then(|v| String::try_from(v).ok())
            .ok_or(Failure::Failed)?;
        // Setting ActiveProfile cancels application holds. Defer the change
        // and let the controller retry on its next normal service check.
        if let Some(holds) = entries.remove("ActiveProfileHolds") {
            let holds =
                Vec::<HashMap<String, OwnedValue>>::try_from(holds).map_err(|_| Failure::Failed)?;
            if !holds.is_empty() {
                return Err(Failure::Held);
            }
        }
        let Some(target) = target else {
            return Ok(active);
        };
        if target == active {
            return Ok(active);
        }
        let supported = entries
            .remove("Profiles")
            .and_then(|v| Vec::<HashMap<String, OwnedValue>>::try_from(v).ok())
            .ok_or(Failure::Failed)?;
        if !supported.iter().any(|profile| {
            profile
                .get("Profile")
                .and_then(|v| <&str>::try_from(v).ok())
                == Some(target)
        }) {
            return Err(Failure::Unsupported);
        }
        bus.call_method(
            Some(name),
            path,
            Some(PROPERTIES),
            "Set",
            &(name, "ActiveProfile", Value::from(target)),
        )
        .await
        .map_err(classify)?;
        // Verify against the daemon, not a property cache.
        let response = bus
            .call_method(
                Some(name),
                path,
                Some(PROPERTIES),
                "Get",
                &(name, "ActiveProfile"),
            )
            .await
            .map_err(classify)?;
        let value: OwnedValue = response.body().deserialize().map_err(|_| Failure::Failed)?;
        return String::try_from(value).map_err(|_| Failure::Failed);
    }
    Err(Failure::Unavailable)
}
pub(super) fn sync(target: Option<&str>) -> Result<String, Failure> {
    if !matches!(
        target,
        None | Some("power-saver" | "balanced" | "performance")
    ) {
        return Err(Failure::Unsupported);
    }
    future::block_on(future::race(run(target), async {
        Timer::after(Duration::from_millis(1500)).await;
        Err(Failure::Timeout)
    }))
}
