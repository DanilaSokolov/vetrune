//! Shared Secret Service client for Settings and the Store. Run on a worker.
use secret_service::{EncryptionType, blocking::SecretService};
use std::{collections::HashMap, time::Duration};

pub fn connect() -> Result<SecretService<'static>, String> {
    let bus = zbus::blocking::connection::Builder::session()
        .map_err(|e| e.to_string())?
        .method_timeout(Duration::from_secs(4))
        .build()
        .map_err(|e| e.to_string())?;
    SecretService::connect_with_existing(EncryptionType::Dh, bus).map_err(|e| e.to_string())
}

pub struct StoreIdentity {
    machine: String,
    uid: String,
}

impl StoreIdentity {
    pub fn local() -> Result<Self, String> {
        let machine = std::fs::read_to_string("/etc/machine-id").map_err(|e| e.to_string())?;
        if machine.trim().is_empty() || machine.trim() == "uninitialized" {
            return Err("Missing machine ID".into());
        }
        Ok(Self {
            machine,
            uid: unsafe { libc::getuid() }.to_string(),
        })
    }

    pub fn attributes(&self) -> HashMap<&str, &str> {
        HashMap::from([
            ("application", "org.vetrune.Store"),
            ("purpose", "sudo-install"),
            ("machine", self.machine.trim()),
            ("uid", self.uid.as_str()),
        ])
    }
}
