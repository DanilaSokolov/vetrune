//! Conservative CPU and suspend-policy discovery for Vetrune Power.
//!
//! This module only reports controls that the kernel exposes explicitly. It
//! does not infer a boost switch from a vendor name and it never offers a
//! suspend mode when the kernel does not advertise both `s2idle` and `deep`.

use super::{Kind, Knob, read, writable};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn words(value: &str) -> Vec<&str> {
    value
        .split_whitespace()
        .map(|word| word.trim_matches(['[', ']']))
        .filter(|word| !word.is_empty())
        .collect()
}

fn binary(value: &str) -> bool {
    matches!(value.trim(), "0" | "1")
}

fn policy_dirs(root: &Path) -> Vec<(String, PathBuf)> {
    let base = root.join("devices/system/cpu/cpufreq");
    let mut policies = fs::read_dir(base)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let suffix = name.strip_prefix("policy")?;
            (!suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()))
                .then_some((suffix.parse::<u32>().ok()?, (name, entry.path())))
        })
        .collect::<Vec<_>>();
    policies.sort_by_key(|(index, _)| *index);
    policies.into_iter().map(|(_, value)| value).collect()
}

fn epp(root: &Path, out: &mut Vec<Knob>) {
    let dynamic = read(&root.join("devices/system/cpu/amd_pstate/dynamic_epp"))
        .is_some_and(|value| matches!(value.as_str(), "1" | "Y" | "enabled"));
    for (id, policy) in policy_dirs(root) {
        let preference = policy.join("energy_performance_preference");
        let available_path = policy.join("energy_performance_available_preferences");
        let driver = read(&policy.join("scaling_driver")).unwrap_or_default();
        let governor = read(&policy.join("scaling_governor")).unwrap_or_default();
        // The performance governor already requests the driver's highest
        // policy. Do not present a second, contradictory EPP action. AMD's
        // dynamic pstate policy owns its EPP selection and is left untouched.
        if governor == "performance" || (driver.starts_with("amd-pstate") && dynamic) {
            continue;
        }
        let Some(current) = read(&preference) else {
            continue;
        };
        let Some(available) = read(&available_path) else {
            continue;
        };
        if !writable(&preference) {
            continue;
        }
        let choices = words(&available);
        if choices.is_empty()
            || !choices.iter().any(|choice| *choice == current)
            || !matches!(
                current.as_str(),
                "default" | "performance" | "balance_performance" | "balance_power" | "power"
            )
        {
            continue;
        }
        let saving = ["power", "balance_power"]
            .into_iter()
            .find(|choice| choices.contains(choice))
            .unwrap_or("");
        if saving.is_empty() {
            continue;
        }
        out.push(Knob {
            kind: Kind::Epp,
            id: id.clone(),
            path: preference,
            current,
            saving: saving.to_owned(),
            identity: format!(
                "{}:{id}",
                if driver.is_empty() {
                    "cpufreq"
                } else {
                    &driver
                }
            ),
            status: Some(choices.join(" ")),
        });
    }
}

fn boost_knob(path: PathBuf, id: &str, identity: String, saving: &str, out: &mut Vec<Knob>) {
    let Some(current) = read(&path) else { return };
    if !binary(&current) || !writable(&path) {
        return;
    }
    out.push(Knob {
        kind: Kind::Boost,
        id: id.to_owned(),
        path,
        current,
        saving: saving.to_owned(),
        identity,
        status: None,
    });
}

fn boost(root: &Path, out: &mut Vec<Knob>) {
    // Intel P-state's no_turbo switch is the most specific control. It is
    // deliberately preferred over a generic boost switch when both exist.
    let intel = root.join("devices/system/cpu/intel_pstate/no_turbo");
    if read(&intel).is_some_and(|value| binary(&value)) && writable(&intel) {
        boost_knob(
            intel,
            "intel_pstate",
            "intel_pstate:no_turbo".into(),
            "1",
            out,
        );
        return;
    }

    let global = root.join("devices/system/cpu/cpufreq/boost");
    if read(&global).is_some_and(|value| binary(&value)) && writable(&global) {
        boost_knob(global, "cpufreq", "cpufreq:boost".into(), "0", out);
        return;
    }

    // Some vendor drivers expose boost below each policy. Use this fallback
    // only when no global switch exists, preserving the driver's granularity.
    for (id, policy) in policy_dirs(root) {
        let switch = policy.join("boost");
        if !read(&switch).is_some_and(|value| binary(&value)) {
            continue;
        }
        boost_knob(switch, &id, format!("{id}:boost"), "0", out);
    }
}

fn sleep(root: &Path, out: &mut Vec<Knob>) {
    let switch = root.join("power/mem_sleep");
    let Some(current_raw) = read(&switch) else {
        return;
    };
    if !writable(&switch) {
        return;
    }
    let choices = words(&current_raw);
    if !choices.contains(&"s2idle") || !choices.contains(&"deep") {
        return;
    }
    let selected: Vec<_> = current_raw
        .split_whitespace()
        .filter_map(|word| {
            word.strip_prefix('[')
                .and_then(|word| word.strip_suffix(']'))
        })
        .collect();
    if selected.len() != 1 || !matches!(selected[0], "s2idle" | "deep") {
        return;
    }
    let current = selected[0].to_owned();
    out.push(Knob {
        kind: Kind::Sleep,
        id: "mem_sleep".into(),
        path: switch,
        current,
        saving: "deep".into(),
        identity: "kernel:mem_sleep".into(),
        status: Some("s2idle deep".into()),
    });
}

pub(super) fn scan(root: &Path, out: &mut Vec<Knob>) {
    epp(root, out);
    boost(root, out);
    sleep(root, out);
}
