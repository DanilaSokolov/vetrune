//! Run with cargo run --locked --example portal in a Linux desktop session.
//! Keep the connection open until the portal returns its asynchronous result.
#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::collections::HashMap;
    use zbus::{
        blocking::{Connection, Proxy},
        zvariant::{OwnedObjectPath, OwnedValue, Value},
    };

    let bus = Connection::session()?;
    let service = "org.freedesktop.portal.Desktop";
    let root = "/org/freedesktop/portal/desktop";
    let chooser = Proxy::new(&bus, service, root, "org.freedesktop.portal.FileChooser")?;
    let sender = bus.unique_name().ok_or("Missing bus name")?.as_str();
    let sender = sender.trim_start_matches(':').replace('.', "_");
    let token = format!("vetrune_{}", std::process::id());
    let path = format!("{root}/request/{sender}/{token}");
    let request = Proxy::new(
        &bus,
        service,
        path.as_str(),
        "org.freedesktop.portal.Request",
    )?;
    let mut responses = request.receive_signal("Response")?;
    let options = HashMap::from([("handle_token", Value::from(token.as_str()))]);
    let handle: OwnedObjectPath = chooser.call("OpenFile", &("", "Vetrune SDK", options))?;
    if handle.as_str() != path {
        return Err("Unexpected portal request path".into());
    }
    let signal = responses.next().ok_or("Portal disconnected")?;
    let (code, mut results): (u32, HashMap<String, OwnedValue>) = signal.body().deserialize()?;
    match code {
        0 => {
            let uris = Vec::<String>::try_from(results.remove("uris").ok_or("Missing URIs")?)?;
            for uri in uris {
                println!("{uri}");
            }
        }
        1 => println!("Cancelled"),
        _ => return Err("Portal request failed".into()),
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Run this example in a Linux desktop session with xdg-desktop-portal.");
}
