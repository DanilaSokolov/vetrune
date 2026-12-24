//! One operation or one scoped battery session per Polkit authorization.
//! Never accept paths, environment overrides, configuration or shell commands.
#[cfg(target_os = "linux")]
#[path = "../power/hardware.rs"]
mod hardware;
#[cfg(target_os = "linux")]
#[path = "../power/tuning/lease.rs"]
mod lease;
#[cfg(target_os = "linux")]
#[path = "../power/supply.rs"]
mod supply;
#[cfg(target_os = "linux")]
#[path = "../power/tuning/mod.rs"]
#[allow(dead_code)] // The UI also compiles this inventory for display.
mod tuning;

#[cfg(not(target_os = "linux"))]
fn main() {
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    if let Err(code) = linux::run() {
        eprintln!("Vetrune Power: {code:?}");
        std::process::exit(code as i32);
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::hardware;
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        os::unix::fs::OpenOptionsExt,
        path::Path,
    };

    #[derive(Debug)]
    pub(super) enum Error {
        Unsupported = 2,
        Stale,
        Invalid,
        Failed,
        RestoreFailed,
        Busy,
    }
    use Error::*;
    type Result<T = ()> = std::result::Result<T, Error>;

    fn read(path: &Path) -> Result<String> {
        fs::read_to_string(path)
            .map(|s| s.trim().to_owned())
            .map_err(|_| Failed)
    }

    fn write(path: &Path, value: &str) -> Result {
        let mut file = OpenOptions::new()
            .write(true)
            .truncate(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)
            .map_err(|_| Failed)?;
        let line = format!("{value}\n");
        if file.write(line.as_bytes()).ok() != Some(line.len()) {
            return Err(Failed);
        }
        Ok(())
    }

    fn set(path: &Path, value: &str) -> Result {
        write(path, value)?;
        if read(path)? != value {
            return Err(Failed);
        }
        Ok(())
    }

    fn number(s: &str) -> Result<Option<u64>> {
        if s == "-" {
            return Ok(None);
        }
        s.parse().map(Some).map_err(|_| Invalid)
    }

    // Keep the interval valid even when old and new ranges are disjoint.
    // A driver may reject, round, or change a sibling attribute. Verify the
    // complete interval and attempt rollback in reverse order on failure.
    fn pair(dir: &Path, names: [&str; 2], old: [Option<u64>; 2], new: [Option<u64>; 2]) -> Result {
        if old == new || (0..2).any(|i| old[i].is_some() != new[i].is_some()) {
            return Err(Invalid);
        }
        let paths = names.map(|name| dir.join(name));
        let matches = |i: usize, value: Option<u64>| match value {
            Some(v) => read(&paths[i]).is_ok_and(|s| s == v.to_string()),
            None => !paths[i].exists(),
        };
        let order = if new[0].zip(old[1]).is_some_and(|(a, b)| a >= b) {
            [1, 0]
        } else {
            [0, 1]
        };
        let mut expected = old;
        let mut attempted = [false; 2];
        let outcome = (|| {
            for i in order {
                if old[i] == new[i] {
                    continue;
                }
                if !(0..2).all(|j| matches(j, expected[j])) {
                    return Err(Stale);
                }
                attempted[i] = true;
                set(&paths[i], &new[i].ok_or(Invalid)?.to_string())?;
                expected[i] = new[i];
            }
            if !(0..2).all(|i| matches(i, new[i])) {
                return Err(Failed);
            }
            Ok(())
        })();
        if outcome.is_err() && attempted.contains(&true) {
            for i in order.into_iter().rev() {
                if attempted[i] && !matches(i, old[i]) {
                    let _ = set(&paths[i], &old[i].ok_or(Invalid)?.to_string());
                }
            }
            if !(0..2).all(|i| matches(i, old[i])) {
                return Err(RestoreFailed);
            }
        }
        outcome
    }

    // thinkpad_acpi permits an atomic level command. Switching to manual PWM
    // before setting the duty cycle could briefly reuse an unsafe old speed.
    fn fan(root: &Path, action: &str, mode: Option<u64>) -> Result {
        let path = Path::new(hardware::FAN);
        let level = || {
            read(path)
                .ok()?
                .lines()
                .find_map(|line| line.strip_prefix("level:").map(|s| s.trim().to_owned()))
        };
        let auto = || {
            write(path, "level auto")?;
            if level().as_deref() != Some("auto") {
                return Err(RestoreFailed);
            }
            Ok(())
        };
        match action {
            "auto" if mode == Some(1) => return auto(),
            "boost" if mode == Some(2) && level().as_deref() == Some("auto") => (),
            _ => return Err(Stale),
        }
        let timer = root.join(hardware::WATCHDOG);
        if read(&timer)? != "0" {
            return Err(Busy);
        }
        if set(&timer, "45").is_err() {
            if read(&timer).as_deref().ok() != Some("0") && set(&timer, "0").is_err() {
                return Err(RestoreFailed);
            }
            return Err(Failed);
        }
        let boosted = write(path, "level 7").is_ok() && level().as_deref() == Some("7");
        if boosted {
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
        // Keep the driver's safety timer armed if restoration failed.
        if auto().is_err()
            || read(&timer).as_deref().ok() != Some("45")
            || set(&timer, "0").is_err()
        {
            return Err(RestoreFailed);
        }
        if !boosted {
            return Err(Failed);
        }
        Ok(())
    }

    pub(super) fn run() -> Result {
        if unsafe { libc::geteuid() } != 0 {
            return Err(Unsupported);
        }
        let args: Vec<_> = std::env::args_os().skip(1).take(7).collect();
        let args: Vec<_> = args
            .iter()
            .map(|s| s.to_str().filter(|s| s.len() <= 64).ok_or(Invalid))
            .collect::<Result<_>>()?;
        if let ["battery-session", mask] = args.as_slice() {
            let mask = mask.parse::<u8>().ok().filter(|m| *m != 0).ok_or(Invalid)?;
            return super::lease::run(mask);
        }
        // Root-owned runtime directory. Never use a per-user lock or /tmp.
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open("/run/vetrune-power-helper.lock")
            .map_err(|_| Failed)?;
        lock.try_lock().map_err(|_| Busy)?;
        let root = Path::new("/sys");
        let hw = hardware::scan(root);
        match args.as_slice() {
            ["cpu", id, a, b, c, d] => {
                let cpu = hw
                    .cpus
                    .iter()
                    .find(|p| p.id == *id && p.writable)
                    .ok_or(Unsupported)?;
                let old = [Some(cpu.min), Some(cpu.max)];
                if [number(a)?, number(b)?] != old {
                    return Err(Stale);
                }
                let new = [number(c)?, number(d)?];
                let [Some(min), Some(max)] = new else {
                    return Err(Invalid);
                };
                if min < cpu.low
                    || min > max
                    || max > cpu.high
                    || (!cpu.frequencies.is_empty()
                        && (0..2)
                            .any(|i| old[i] != new[i] && !cpu.frequencies.contains(&[min, max][i])))
                {
                    return Err(Invalid);
                }
                pair(
                    &root.join("devices/system/cpu/cpufreq").join(&cpu.id),
                    ["scaling_min_freq", "scaling_max_freq"],
                    old,
                    new,
                )
            }
            ["charge", id, a, b, c, d] => {
                let bat = hw
                    .batteries
                    .iter()
                    .find(|p| p.id == *id)
                    .ok_or(Unsupported)?;
                let old = [bat.start, bat.end];
                if [number(a)?, number(b)?] != old {
                    return Err(Stale);
                }
                let new = [number(c)?, number(d)?];
                if new[0].unwrap_or(0) >= new[1].unwrap_or(100) || new[1].unwrap_or(100) > 100 {
                    return Err(Invalid);
                }
                if (old[0] != new[0] && !bat.start_writable)
                    || (old[1] != new[1] && !bat.end_writable)
                {
                    return Err(Unsupported);
                }
                pair(
                    &root.join("class/power_supply").join(&bat.id),
                    [
                        "charge_control_start_threshold",
                        "charge_control_end_threshold",
                    ],
                    old,
                    new,
                )
            }
            ["platform", old, new] => {
                if !hw.platform_writable
                    || !hw.platform_profile_available.iter().any(|p| p == new)
                    || old == new
                {
                    return Err(Unsupported);
                }
                let path = root.join("firmware/acpi/platform_profile");
                if hw.platform_profile.as_deref() != Some(*old) || read(&path)? != *old {
                    return Err(Stale);
                }
                if set(&path, new).is_err() {
                    if read(&path).as_deref().ok() != Some(*old) && set(&path, old).is_err() {
                        return Err(RestoreFailed);
                    }
                    return Err(Failed);
                }
                Ok(())
            }
            ["fan", id, action @ ("boost" | "auto")] => {
                let device = hw
                    .fans
                    .iter()
                    .find(|f| f.id == *id && f.writable)
                    .ok_or(Unsupported)?;
                fan(root, action, device.mode)
            }
            _ => Err(Invalid),
        }
    }
}
