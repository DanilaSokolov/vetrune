//! Read absolute mWh values from the battery class driver. A percentage
//! alone cannot tell us how much energy the workload actually consumed.
use super::Reading;
use std::{
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Devices::DeviceAndDriverInstallation::*,
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, GENERIC_READ, INVALID_HANDLE_VALUE,
        },
        Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
        System::{IO::DeviceIoControl, Power::*, SystemInformation::OSVERSIONINFOW},
    },
};

struct Devices(HDEVINFO);
impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: the set has one owner and was opened by SetupDiGetClassDevsW.
        unsafe {
            SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

fn open(set: &Devices, index: u32) -> Result<Option<OwnedHandle>, String> {
    let mut interface = SP_DEVICE_INTERFACE_DATA {
        cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
        ..Default::default()
    };
    // SAFETY: set remains open for both queries. The first detail call requests
    // a byte count. Aligned storage includes the trailing UTF-16 path.
    unsafe {
        if SetupDiEnumDeviceInterfaces(set.0, null(), &GUID_DEVICE_BATTERY, index, &mut interface)
            == 0
        {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NO_MORE_ITEMS as i32) {
                return Ok(None);
            }
            return Err(format!("Battery enumeration: {err}"));
        }
        let mut bytes = 0;
        SetupDiGetDeviceInterfaceDetailW(set.0, &interface, null_mut(), 0, &mut bytes, null_mut());
        let header = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        if !(header..=131072).contains(&(bytes as usize)) {
            return Err("Invalid battery device path size".into());
        }
        let mut buffer = vec![0u32; (bytes as usize).div_ceil(4) + 1];
        let detail = buffer
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        (*detail).cbSize = header as u32;
        if SetupDiGetDeviceInterfaceDetailW(
            set.0,
            &interface,
            detail,
            bytes,
            null_mut(),
            null_mut(),
        ) == 0
        {
            return Err(format!("Battery path: {}", io::Error::last_os_error()));
        }
        let path = std::ptr::addr_of!((*detail).DevicePath).cast::<u16>();
        let handle = CreateFileW(
            path,
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE {
            return Err(format!("Opening battery: {}", io::Error::last_os_error()));
        }
        Ok(Some(OwnedHandle::from_raw_handle(handle)))
    }
}

// SAFETY: callers use the matching plain C input and output structures from
// the SDK for each read-only request. No overlapped I/O outlives a buffer.
unsafe fn query<I, O: Default>(device: &OwnedHandle, code: u32, input: &I) -> Result<O, String> {
    let mut output = O::default();
    let mut len = 0;
    if unsafe {
        DeviceIoControl(
            device.as_raw_handle(),
            code,
            std::ptr::from_ref(input).cast(),
            size_of::<I>() as u32,
            std::ptr::from_mut(&mut output).cast(),
            size_of::<O>() as u32,
            &mut len,
            null_mut(),
        )
    } == 0
    {
        let err = io::Error::last_os_error();
        // An empty removable bay has an interface, but no current tag.
        if code == IOCTL_BATTERY_QUERY_TAG
            && err.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32)
        {
            return Ok(O::default());
        }
        return Err(format!("Battery request {code:#x}: {err}"));
    }
    if len as usize != size_of::<O>() {
        return Err("Truncated battery driver response".into());
    }
    Ok(output)
}

pub fn read() -> Result<Reading, String> {
    // SAFETY: the class GUID and flags request present battery interfaces only.
    let raw = unsafe {
        SetupDiGetClassDevsW(
            &GUID_DEVICE_BATTERY,
            null(),
            null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };
    if raw == INVALID_HANDLE_VALUE as isize {
        return Err(format!("SetupAPI: {}", io::Error::last_os_error()));
    }
    let set = Devices(raw);
    let mut reading = Reading::default();
    for index in 0.. {
        let Some(device) = open(&set, index)? else {
            break;
        };
        // SAFETY: pass a ULONG timeout of zero and query the returned tag.
        let tag: u32 = unsafe { query(&device, IOCTL_BATTERY_QUERY_TAG, &0u32)? };
        if tag == BATTERY_TAG_INVALID {
            continue;
        }
        let info: BATTERY_INFORMATION = unsafe {
            query(
                &device,
                IOCTL_BATTERY_QUERY_INFORMATION,
                &BATTERY_QUERY_INFORMATION {
                    BatteryTag: tag,
                    InformationLevel: BatteryInformation,
                    AtRate: 0,
                },
            )?
        };
        if info.Capabilities & BATTERY_SYSTEM_BATTERY == 0 {
            continue;
        }
        if info.Capabilities & BATTERY_CAPACITY_RELATIVE != 0
            || matches!(info.FullChargedCapacity, 0 | BATTERY_UNKNOWN_CAPACITY)
        {
            return Err("System battery does not expose absolute full capacity in mWh".into());
        }
        // SAFETY: matching BATTERY_WAIT_STATUS and BATTERY_STATUS, timeout 0.
        let status: BATTERY_STATUS = unsafe {
            query(
                &device,
                IOCTL_BATTERY_QUERY_STATUS,
                &BATTERY_WAIT_STATUS {
                    BatteryTag: tag,
                    ..Default::default()
                },
            )?
        };
        if status.Capacity == BATTERY_UNKNOWN_CAPACITY {
            return Err("Battery charge unknown".into());
        }
        reading.energy_wh += f64::from(status.Capacity) / 1000.;
        reading.full_wh += f64::from(info.FullChargedCapacity) / 1000.;
        reading.packs += 1;
        reading.on_ac |= status.PowerState & (BATTERY_POWER_ON_LINE | BATTERY_CHARGING) != 0;
        reading.discharging |= status.PowerState & BATTERY_DISCHARGING != 0;
    }
    if reading.packs == 0 {
        return Err("No system battery found".into());
    }
    let mut system = SYSTEM_POWER_STATUS::default();
    // SAFETY: writable SDK structure. An adapter can be online even during discharge.
    if unsafe { GetSystemPowerStatus(&mut system) } == 0 || system.ACLineStatus > 1 {
        return Err("Cannot confirm AC line state".into());
    }
    reading.on_ac |= system.ACLineStatus == 1;
    reading.percent = 100. * reading.energy_wh / reading.full_wh;
    Ok(reading)
}

pub fn os() -> Result<String, String> {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: size is set for the OSVERSIONINFOW structure passed here.
    if unsafe { RtlGetVersion(&mut info) } < 0 || info.dwMajorVersion != 10 {
        return Err("Expected Windows 10 or 11".into());
    }
    let generation = if info.dwBuildNumber >= 22000 { 11 } else { 10 };
    Ok(format!(
        "Windows {generation} (build {})",
        info.dwBuildNumber
    ))
}
