//! UDisks2 backend for removable data volumes.
//!
//! This module deliberately uses the blocking D-Bus API. Callers run these
//! operations on their worker thread, so every action gets a fresh object
//! manager snapshot. No device node is opened directly: authorization,
//! mounting, unmounting and safe removal are delegated to UDisks2 and polkit.

use std::{collections::HashMap, ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf};

use super::Volume;
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const SERVICE: &str = "org.freedesktop.UDisks2";
const OBJECT_MANAGER: &str = "org.freedesktop.DBus.ObjectManager";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const PARTITION: &str = "org.freedesktop.UDisks2.Partition";

type Interfaces = HashMap<String, HashMap<String, OwnedValue>>;
type Objects = HashMap<OwnedObjectPath, Interfaces>;

fn bool_value(value: bool) -> OwnedValue {
    Value::from(value)
        .try_into()
        .expect("bool is always a valid D-Bus variant")
}

fn string_value(value: &str) -> OwnedValue {
    Value::from(value.to_owned())
        .try_into()
        .expect("string is always a valid D-Bus variant")
}

fn value<T>(value: &OwnedValue) -> Option<T>
where
    T: TryFrom<OwnedValue>,
{
    value.try_clone().ok()?.try_into().ok()
}

fn property<T>(interfaces: &Interfaces, interface: &str, name: &str) -> Option<T>
where
    T: TryFrom<OwnedValue>,
{
    value(interfaces.get(interface)?.get(name)?)
}

fn object_property<'a>(
    interfaces: &'a Interfaces,
    interface: &str,
    name: &str,
) -> Option<&'a OwnedValue> {
    interfaces.get(interface)?.get(name)
}

fn system_bus() -> Result<Connection, String> {
    Connection::system().map_err(|error| format!("UDisks2 system bus unavailable: {error}"))
}

fn managed_objects(connection: &Connection) -> Result<Objects, String> {
    let manager = Proxy::new(
        connection,
        SERVICE,
        "/org/freedesktop/UDisks2",
        OBJECT_MANAGER,
    )
    .map_err(|error| format!("cannot connect to UDisks2 object manager: {error}"))?;
    manager
        .call("GetManagedObjects", &())
        .map_err(|error| format!("cannot enumerate UDisks2 devices: {error}"))
}

fn find_object<'a>(objects: &'a Objects, path: &str) -> Option<&'a Interfaces> {
    objects
        .iter()
        .find(|(object_path, _)| object_path.as_str() == path)
        .map(|(_, interfaces)| interfaces)
}

fn drive_path(interfaces: &Interfaces) -> Option<String> {
    let path: OwnedObjectPath = property(interfaces, BLOCK, "Drive")?;
    (path.as_str() != "/").then(|| path.as_str().to_owned())
}

#[derive(Clone, Debug)]
struct DriveInfo {
    path: String,
    detected: u64,
    connection_bus: String,
    removable: bool,
    optical: bool,
    ejectable: bool,
    can_power_off: bool,
    sibling_id: String,
}

fn drive_info(objects: &Objects, path: &str) -> Option<DriveInfo> {
    let interfaces = find_object(objects, path)?;
    if !interfaces.contains_key(DRIVE) {
        return None;
    }
    Some(DriveInfo {
        path: path.to_owned(),
        detected: property(interfaces, DRIVE, "TimeDetected").unwrap_or(0),
        connection_bus: property(interfaces, DRIVE, "ConnectionBus").unwrap_or_default(),
        removable: property(interfaces, DRIVE, "Removable").unwrap_or(false),
        optical: property(interfaces, DRIVE, "Optical").unwrap_or(false),
        ejectable: property(interfaces, DRIVE, "Ejectable").unwrap_or(false),
        can_power_off: property(interfaces, DRIVE, "CanPowerOff").unwrap_or(false),
        sibling_id: property(interfaces, DRIVE, "SiblingId").unwrap_or_default(),
    })
}

fn is_external_removable_drive(drive: &DriveInfo) -> bool {
    // USB flash media and USB-attached SSDs normally report ConnectionBus=usb.
    // Keep Removable as an alternative for card readers whose bus is absent,
    // but do not expose optical media through this data-volume backend.
    !drive.optical && (drive.connection_bus.eq_ignore_ascii_case("usb") || drive.removable)
}

fn bytes_to_device(raw: &OwnedValue) -> Option<String> {
    let mut bytes: Vec<u8> = value(raw)?;
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    String::from_utf8(bytes).ok().filter(|path| {
        path.starts_with("/dev/") && !path.starts_with("/dev/loop") && !path.is_empty()
    })
}

fn mount_points(interfaces: &Interfaces) -> Option<Vec<PathBuf>> {
    let raw: Vec<Vec<u8>> = value(object_property(interfaces, FILESYSTEM, "MountPoints")?)?;
    raw.into_iter()
        .map(|mut bytes| {
            while bytes.last() == Some(&0) {
                bytes.pop();
            }
            (!bytes.is_empty()).then(|| PathBuf::from(OsString::from_vec(bytes)))
        })
        .collect()
}

fn is_system_mount(path: &std::path::Path) -> bool {
    path == std::path::Path::new("/")
        || [
            "/boot", "/efi", "/usr", "/var", "/etc", "/home", "/root", "/opt", "/sys", "/proc",
            "/dev",
        ]
        .iter()
        .any(|root| path.starts_with(root))
        || path == std::path::Path::new("/run")
}

fn has_system_mount(interfaces: &Interfaces) -> bool {
    mount_points(interfaces).is_some_and(|points| points.iter().any(|point| is_system_mount(point)))
}

fn filesystem_usage(interfaces: &Interfaces) -> Option<String> {
    property(interfaces, BLOCK, "IdUsage")
}

fn is_efi_or_boot_partition(interfaces: &Interfaces) -> bool {
    if !interfaces.contains_key(PARTITION) {
        return false;
    }
    let partition_type: String = property(interfaces, PARTITION, "Type").unwrap_or_default();
    let partition_name: String = property(interfaces, PARTITION, "Name").unwrap_or_default();
    let partition_type = partition_type.to_ascii_lowercase();
    let partition_name = partition_name.to_ascii_lowercase();
    partition_type == "0xef"
        || partition_type == "c12a7328-f81f-11d2-ba4b-00a0c93ec93b"
        || matches!(
            partition_name.as_str(),
            "efi" | "esp" | "efi system partition"
        )
        || partition_name == "boot"
        || property::<bool>(interfaces, PARTITION, "IsContainer").unwrap_or(false)
}

fn has_unsafe_crypto_link(interfaces: &Interfaces) -> bool {
    property::<OwnedObjectPath>(interfaces, BLOCK, "CryptoBackingDevice")
        .is_some_and(|path| path.as_str() != "/")
}

fn has_dangerous_non_filesystem_identity(interfaces: &Interfaces) -> bool {
    let usage = filesystem_usage(interfaces)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let id_type = property::<String>(interfaces, BLOCK, "IdType")
        .unwrap_or_default()
        .to_ascii_lowercase();
    has_unsafe_crypto_link(interfaces)
        || usage == "crypto"
        || usage == "raid"
        || usage == "other"
        || matches!(
            id_type.as_str(),
            "swap" | "crypto_luks" | "lvm2_member" | "linux_raid_member"
        )
        || property::<OwnedObjectPath>(interfaces, BLOCK, "MDRaid")
            .is_some_and(|path| path.as_str() != "/")
        || property::<OwnedObjectPath>(interfaces, BLOCK, "MDRaidMember")
            .is_some_and(|path| path.as_str() != "/")
}

fn is_data_volume(interfaces: &Interfaces, drive: &DriveInfo) -> bool {
    if !interfaces.contains_key(FILESYSTEM) {
        return false;
    }
    let usage = filesystem_usage(interfaces).unwrap_or_default();
    if !usage.eq_ignore_ascii_case("filesystem")
        || property::<bool>(interfaces, BLOCK, "HintIgnore") != Some(false)
        || property::<bool>(interfaces, BLOCK, "HintSystem") != Some(false)
        || has_system_mount(interfaces)
        || is_efi_or_boot_partition(interfaces)
        || has_dangerous_non_filesystem_identity(interfaces)
        || !is_external_removable_drive(drive)
    {
        return false;
    }
    if property::<String>(interfaces, BLOCK, "IdType")
        .unwrap_or_default()
        .trim()
        .is_empty()
    {
        return false;
    }
    let Some(device) = object_property(interfaces, BLOCK, "PreferredDevice")
        .or_else(|| object_property(interfaces, BLOCK, "Device"))
    else {
        return false;
    };
    bytes_to_device(device).is_some()
}

fn clean_label(label: String) -> String {
    label
        .chars()
        .filter(|character| !character.is_control())
        .take(256)
        .collect()
}

fn volume_from(
    objects: &Objects,
    object_path: &OwnedObjectPath,
    interfaces: &Interfaces,
) -> Option<Volume> {
    let drive = drive_path(interfaces).and_then(|path| drive_info(objects, &path))?;
    if !is_data_volume(interfaces, &drive) {
        return None;
    }
    let device = bytes_to_device(
        object_property(interfaces, BLOCK, "PreferredDevice")
            .or_else(|| object_property(interfaces, BLOCK, "Device"))?,
    )?;
    let filesystem = property::<String>(interfaces, BLOCK, "IdType")
        .unwrap_or_default()
        .trim()
        .to_owned();
    let mount = mount_points(interfaces)?.into_iter().next();
    Some(Volume {
        id: object_path.as_str().to_owned(),
        drive: drive.path,
        detected: drive.detected,
        uuid: property(interfaces, BLOCK, "IdUUID").unwrap_or_default(),
        label: clean_label(property(interfaces, BLOCK, "IdLabel").unwrap_or_default()),
        device,
        filesystem,
        size: property(interfaces, BLOCK, "Size").unwrap_or(0),
        mount,
        can_power_off: drive.can_power_off,
        can_eject: drive.ejectable,
        auto: property(interfaces, BLOCK, "HintAuto").unwrap_or(false)
            && configured_block(interfaces) == Some(false),
    })
}

fn configured_block(interfaces: &Interfaces) -> Option<bool> {
    // UDisks ignores Mount()'s option string for fstab entries. Automatic
    // mounts therefore fail closed when Configuration is non-empty, because
    // noexec/nosuid cannot otherwise be guaranteed.
    let Some(configuration) = object_property(interfaces, BLOCK, "Configuration") else {
        return None;
    };
    let entries: Vec<(String, HashMap<String, OwnedValue>)> = value(configuration)?;
    Some(!entries.is_empty())
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || !id.starts_with("/org/freedesktop/UDisks2/block_devices/")
        || id.contains("..")
        || id.contains('\0')
    {
        return Err("invalid UDisks2 block object path".to_owned());
    }
    Ok(())
}

fn volumes(objects: &Objects) -> Vec<Volume> {
    let mut volumes = objects
        .iter()
        .filter_map(|(path, interfaces)| volume_from(objects, path, interfaces))
        .collect::<Vec<_>>();
    volumes.sort_by(|left, right| left.id.cmp(&right.id));
    volumes
}

pub(super) fn list() -> Result<Vec<Volume>, String> {
    Ok(volumes(&managed_objects(&system_bus()?)?))
}

pub(super) fn mount(expected: &Volume, automatic: bool) -> Result<PathBuf, String> {
    let id = expected.id.as_str();
    validate_id(id)?;
    let connection = system_bus()?;
    let objects = managed_objects(&connection)?;
    if !volumes(&objects).contains(expected) || (automatic && !expected.auto) {
        return Err("volume changed".into());
    }
    if let Some(path) = &expected.mount {
        return Ok(path.clone());
    }

    let filesystem = Proxy::new(&connection, SERVICE, id, FILESYSTEM)
        .map_err(|error| format!("cannot access filesystem {id}: {error}"))?;
    let mut options = HashMap::new();
    if automatic {
        // If a daemon does not permit these options, this fails instead of
        // silently creating an executable or setuid-capable automatic mount.
        options.insert("options".to_owned(), string_value("nodev,nosuid,noexec"));
        options.insert("auth.no_user_interaction".to_owned(), bool_value(true));
    }
    let mounted: String = filesystem
        .call("Mount", &(options,))
        .map_err(|error| format!("cannot mount {id} through UDisks2: {error}"))?;
    if mounted.is_empty() || !mounted.starts_with('/') || mounted.contains('\0') {
        return Err("UDisks2 returned an invalid mount path".to_owned());
    }
    Ok(PathBuf::from(mounted))
}

fn same_drive_block(interfaces: &Interfaces, drive: &str) -> bool {
    drive_path(interfaces).as_deref() == Some(drive)
}

fn sibling_drive_risk(objects: &Objects, target: &DriveInfo) -> Option<String> {
    if target.sibling_id.is_empty() {
        return None;
    }
    objects.iter().find_map(|(path, interfaces)| {
        if path.as_str() == target.path {
            return None;
        }
        if !interfaces.contains_key(DRIVE) {
            return None;
        }
        let sibling_id: String = property(interfaces, DRIVE, "SiblingId").unwrap_or_default();
        (sibling_id == target.sibling_id).then(|| path.as_str().to_owned())
    })
}

fn check_drive_siblings(objects: &Objects, drive: &DriveInfo) -> Result<Vec<String>, String> {
    if let Some(sibling) = sibling_drive_risk(objects, drive) {
        return Err(format!(
            "refusing safe removal: drive has a physical sibling ({sibling})"
        ));
    }

    let mut mounted = Vec::new();
    for (path, interfaces) in objects {
        if !same_drive_block(interfaces, &drive.path) {
            continue;
        }
        let has_filesystem = interfaces.contains_key(FILESYSTEM);
        if has_filesystem {
            let points = mount_points(interfaces).ok_or_else(|| {
                format!("cannot verify mount state for sibling {}", path.as_str())
            })?;
            // An inactive EFI partition on a portable SSD needs no action.
            if points.is_empty() && is_efi_or_boot_partition(interfaces) {
                continue;
            }
            if !is_data_volume(interfaces, drive) {
                return Err(format!(
                    "refusing safe removal: sibling volume {} is not a safe removable data volume",
                    path.as_str()
                ));
            }
            if !points.is_empty() {
                mounted.push(path.as_str().to_owned());
            }
        } else if has_dangerous_non_filesystem_identity(interfaces) {
            return Err(format!(
                "refusing safe removal: non-filesystem sibling {} is swap, crypto, RAID, or otherwise unsafe",
                path.as_str()
            ));
        }
    }
    Ok(mounted)
}

// Each successful unmount changes exactly one expected mount point. Recheck
// all partitions before the next method, including before powering down.
fn validate_drive(
    objects: &Objects,
    expected: &[Volume],
) -> Result<(DriveInfo, Vec<String>), String> {
    let first = expected.first().ok_or("volume changed")?;
    if !volumes(objects)
        .iter()
        .filter(|v| v.drive == first.drive)
        .eq(expected)
    {
        return Err("volume changed".into());
    }
    let drive = drive_info(objects, &first.drive).ok_or("volume changed")?;
    let mounted = check_drive_siblings(objects, &drive)?;
    Ok((drive, mounted))
}

pub(super) fn eject(mut expected: Vec<Volume>) -> Result<(), String> {
    let connection = system_bus()?;
    let options = HashMap::<String, OwnedValue>::new();
    for volume in &expected {
        validate_id(&volume.id)?;
    }
    loop {
        let objects = managed_objects(&connection)?;
        let (drive, mounted) = validate_drive(&objects, &expected)?;
        if let Some(id) = mounted.first() {
            let volume = expected
                .iter_mut()
                .find(|v| v.id == *id && v.mount.is_some())
                .ok_or("volume changed")?;
            // Never force an unmount, even if another partition was already detached.
            let fs = Proxy::new(&connection, SERVICE, id.as_str(), FILESYSTEM)
                .map_err(|err| err.to_string())?;
            fs.call::<_, _, ()>("Unmount", &(&options,))
                .map_err(|err| format!("cannot unmount {}: {err}", volume.device))?;
            volume.mount = None;
            continue;
        }
        let method = if drive.can_power_off {
            "PowerOff"
        } else if drive.ejectable {
            "Eject"
        } else {
            // All filesystems are confirmed unmounted.
            return Ok(());
        };
        let proxy = Proxy::new(&connection, SERVICE, drive.path.as_str(), DRIVE)
            .map_err(|err| err.to_string())?;
        return proxy
            .call::<_, _, ()>(method, &(&options,))
            .map_err(|err| format!("UDisks2 {method} failed: {err}"));
    }
}
