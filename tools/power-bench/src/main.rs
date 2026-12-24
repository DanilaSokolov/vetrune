//! Standalone, read-only discharge recorder. No daemon, network or elevated rights.
mod profile;
mod report;
mod trace;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;
#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    pub fn read() -> Result<super::Reading, String> {
        Err("Recording requires Linux or Windows 10/11. Comparison works on this host.".into())
    }
    pub fn os() -> Result<String, String> {
        Err("Unsupported recorder platform".into())
    }
}

use std::collections::BTreeMap;
use std::fs::File;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use trace::{Event, Header, Reading, Sample, Target};

const HELP: &str = "Vetrune Power Bench · read-only laptop discharge measurements

  vetrune-power-bench probe
  vetrune-power-bench run --device M16 --scenario idle --conditions 150nit-60Hz-wifi \
      --minutes 60 --out balanced-1.vpb
  vetrune-power-bench run --device M16 --scenario video --conditions 150nit-60Hz-wifi \
      --until 20 --out video-1.vpb
  vetrune-power-bench compare [--html results.html] first.vpb second.vpb ...

Run options
  --minutes N   fixed duration, 10..1440 (default 60)
  --until N     measure actual runtime down to N% instead, 10..90
  --interval N  seconds between samples, 10..60 (default 30)
  --label TEXT  separate variants of a profile, e.g. tuning-on
                required if automatic detection is unavailable

Use the same laptop alias, workload, screen and radio settings and starting charge
for every group. Start the workload yourself. Keep the system awake and unplugged.
The first file is the comparison baseline. Repeat at least three times per group.
Each .vpb file is a JSON Lines log. Existing files are never overwritten.";

fn clock_ms() -> Result<u64, String> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis() as u64)
}

fn probe() -> Result<(), String> {
    let battery = platform::read()?;
    println!("{}", platform::os()?);
    match profile::detect() {
        Ok(value) => println!("Detected profile: {value}"),
        Err(e) => println!("Profile unavailable ({e}). Use --label when recording."),
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&battery).map_err(|e| e.to_string())?
    );
    battery.validate()?;
    println!("Ready to record.");
    Ok(())
}

fn save(file: &mut File, event: &Event) -> Result<(), String> {
    use std::io::Write;
    serde_json::to_writer(&mut *file, event).map_err(|e| e.to_string())?;
    file.write_all(b"\n").map_err(|e| e.to_string())
}

fn measure(file: &mut File, header: &Header) -> Result<(), String> {
    let mut samples = Vec::new();
    let start = Instant::now();
    let mut next = Duration::ZERO;
    loop {
        std::thread::sleep(next.saturating_sub(start.elapsed()));
        let reading = platform::read()?;
        let sample = Sample {
            elapsed_ms: start.elapsed().as_millis() as u64,
            wall_ms: clock_ms()?,
            reading,
        };
        save(file, &Event::Sample(sample))?;
        let elapsed = sample.elapsed_ms;
        eprintln!(
            "{:>5} s   {:>5.1}%   {:.3} Wh",
            elapsed / 1000,
            reading.percent,
            reading.energy_wh
        );
        let done = header.check_sample(&samples, &sample)?;
        samples.push(sample);
        if done {
            break;
        }
        next = Duration::from_millis(samples[0].elapsed_ms)
            + Duration::from_secs(samples.len() as u64 * header.interval);
    }
    let final_profile = profile::detect().ok();
    let result = header.finish(&samples, &final_profile)?;
    save(file, &Event::Complete { final_profile })?;
    println!(
        "Measured {:.2} Wh in {:.2} min, mean {:.2} W ({:.1}% to {:.1}%).",
        result.wh,
        result.hours * 60.,
        result.watts(),
        result.start,
        result.end
    );
    Ok(())
}

fn record(args: Vec<String>) -> Result<(), String> {
    let mut opts = BTreeMap::new();
    for pair in args.chunks(2) {
        if pair.len() != 2
            || !pair[0].starts_with("--")
            || pair[1].starts_with("--")
            || opts.insert(pair[0].as_str(), pair[1].trim()).is_some()
        {
            return Err(format!(
                "Expected a unique --option value pair near {}",
                pair[0]
            ));
        }
    }
    let number = |value: &str| {
        value
            .parse::<u64>()
            .map_err(|_| format!("Expected a positive integer, got {value}"))
    };
    let target = match (opts.remove("--minutes"), opts.remove("--until")) {
        (Some(_), Some(_)) => return Err("Choose either --minutes or --until".into()),
        (None, Some(v)) => Target::Percent(number(v)?),
        (v, None) => Target::Minutes(number(v.unwrap_or("60"))?),
    };
    let interval = number(opts.remove("--interval").unwrap_or("30"))?;
    let label = opts.remove("--label").unwrap_or("").to_owned();
    let device = opts
        .remove("--device")
        .ok_or("Missing --device")?
        .to_owned();
    let scenario = opts
        .remove("--scenario")
        .ok_or("Missing --scenario")?
        .to_owned();
    let conditions = opts
        .remove("--conditions")
        .ok_or("Missing --conditions")?
        .to_owned();
    let path = opts
        .remove("--out")
        .filter(|p| !p.is_empty())
        .ok_or("Missing --out FILE")?;
    if let Some(k) = opts.keys().next() {
        return Err(format!("Unknown option {k}"));
    }
    let os = platform::os()?;
    let profile = match profile::detect() {
        Ok(p) => Some(p),
        Err(e) if !label.is_empty() => {
            eprintln!("Manual label only: {e}");
            None
        }
        Err(e) => {
            return Err(format!(
                "{e}. Specify --label with the profile you verified manually."
            ));
        }
    };
    let header = Header {
        format: 1,
        device,
        scenario,
        conditions,
        target,
        interval,
        os,
        profile,
        label,
    };
    header.validate()?;
    let initial = platform::read()?;
    initial.validate()?;
    header.check_start(initial.percent)?;
    let mut file = File::create_new(path).map_err(|e| format!("{path}: {e}"))?;
    println!(
        "Recording {} · {} → {path}",
        header.group(),
        header.scenario
    );
    save(&mut file, &Event::Start(header.clone()))?;
    if let Err(reason) = measure(&mut file, &header) {
        let _ = save(
            &mut file,
            &Event::Aborted {
                reason: reason.clone(),
            },
        );
        return Err(format!("{reason}. Incomplete run excluded. Log: {path}"));
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("probe") if args.next().is_none() => probe(),
        Some("run") => record(args.collect()),
        Some("compare") => report::compare(args.collect()),
        Some("--help" | "-h") | None => {
            println!("{HELP}");
            Ok(())
        }
        Some("--version") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => Err("Unknown command or arguments. See --help".into()),
    };
    if let Err(message) = result {
        eprintln!("Error: {message}");
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}
