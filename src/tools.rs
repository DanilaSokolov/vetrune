//! Linux-only helper modes use the same executable as the session.
mod relay;
use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    process::Command,
    thread,
    time::{Duration, Instant},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn dispatch() {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    let run = match first.as_ref().and_then(|s| s.to_str()) {
        Some("--relay") => relay::run(),
        Some("--measure") => measure(
            args.next()
                .and_then(|s| s.into_string().ok())
                .as_deref()
                .unwrap_or("20"),
        ),
        Some("--frames") => frames(),
        _ => return,
    };
    if let Err(e) = run {
        eprintln!("Vetrune: {e}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

type Key = (u32, String, u64);
struct Sample {
    at: Instant,
    cpu: f64,
    ram: f64,
    active: f64,
    processes: HashMap<Key, (f64, f64)>,
}

fn process(pid: u32, ticks: f64) -> Option<(Key, (f64, f64))> {
    let root = format!("/proc/{pid}");
    let read = |f: &str| fs::read_to_string(format!("{root}/{f}")).ok();
    let stat = read("stat")?;
    let fields: Vec<_> = stat.rsplit_once(") ")?.1.split_whitespace().collect();
    let number = |i: usize| fields.get(i)?.parse::<u64>().ok();
    let pss = read("smaps_rollup")?
        .lines()
        .find_map(|l| l.strip_prefix("Pss:"))?
        .split_whitespace()
        .next()?
        .parse::<f64>()
        .ok()?;
    Some((
        (pid, read("comm")?.trim().to_string(), number(19)?),
        ((number(11)? + number(12)?) as f64 / ticks, pss / 1024.),
    ))
}
fn cgroup(name: &str) -> io::Result<String> {
    fs::read_to_string(format!("/sys/fs/cgroup/{name}"))
}
fn stat(name: &str, key: &str) -> Result<f64> {
    for line in cgroup(name)?.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() == Some(key) {
            return Ok(parts.next().ok_or("missing field")?.parse()?);
        }
    }
    Err(format!("missing {key} in {name}").into())
}
fn sample(ticks: f64) -> Result<Sample> {
    let at = Instant::now();
    let cpu = stat("cpu.stat", "usage_usec")? / 1e6;
    let ram = cgroup("memory.current")?.trim().parse::<f64>()? / 1048576.;
    let active = ram - stat("memory.stat", "inactive_file")? / 1048576.;
    let processes = fs::read_dir("/proc")?
        .flatten()
        .filter_map(|p| p.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| *pid != std::process::id())
        .filter_map(|pid| process(pid, ticks))
        .collect();
    Ok(Sample {
        at,
        cpu,
        ram,
        active,
        processes,
    })
}
fn measure(seconds: &str) -> Result {
    let seconds = seconds.parse::<u32>()?;
    if !(1..=3600).contains(&seconds) {
        return Err("Use --measure 1..3600".into());
    }
    // SAFETY: sysconf takes constant selectors and does not access caller memory.
    let (ticks, cpus) = unsafe {
        (
            libc::sysconf(libc::_SC_CLK_TCK),
            libc::sysconf(libc::_SC_NPROCESSORS_ONLN),
        )
    };
    if ticks <= 0 {
        return Err("invalid clock frequency".into());
    }
    println!(
        "CPU quota {} online CPUs {cpus} RAM limit {}",
        cgroup("cpu.max")?.trim(),
        cgroup("memory.max")?.trim()
    );
    let mut samples = vec![sample(ticks as f64)?];
    for _ in 0..seconds {
        thread::sleep(Duration::from_secs(1));
        samples.push(sample(ticks as f64)?);
    }
    let first = &samples[0];
    let last = samples.last().unwrap();
    let elapsed = (last.at - first.at).as_secs_f64();
    println!("{elapsed:.2}s, 100% = 1 vCPU, memory MiB\n                mean      min      max");
    let stats = |label: &str, v: Vec<f64>| {
        println!(
            "{label:15} {:6.2} {:8.2} {:8.2}",
            v.iter().sum::<f64>() / v.len() as f64,
            v.iter().copied().fold(f64::INFINITY, f64::min),
            v.iter().copied().fold(0., f64::max)
        )
    };
    stats(
        "CPU %",
        samples
            .windows(2)
            .map(|p| 100. * (p[1].cpu - p[0].cpu) / (p[1].at - p[0].at).as_secs_f64())
            .collect(),
    );
    stats("memory.current", samples.iter().map(|s| s.ram).collect());
    stats("minus inactive", samples.iter().map(|s| s.active).collect());
    println!(
        "stable processes with readable PSS (probe excluded)\n  PID  name                 CPU %   avg PSS"
    );
    let mut rows = first.processes.iter().collect::<Vec<_>>();
    rows.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
    for (k, start) in rows {
        if let Some(sum) = samples
            .iter()
            .map(|s| s.processes.get(k).map(|v| v.1))
            .sum::<Option<f64>>()
        {
            println!(
                "{:5}  {:18} {:7.2} {:9.2}",
                k.0,
                k.1,
                100. * (last.processes[k].0 - start.0) / elapsed,
                sum / samples.len() as f64
            );
        }
    }
    Ok(())
}
fn count() -> Result<u64> {
    let mut stream = UnixStream::connect(
        std::env::var_os("VETRUNE_SOCKET").ok_or("VETRUNE_SOCKET is not set")?,
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(b"frames\n")?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut data = String::new();
    stream.take(128).read_to_string(&mut data)?;
    Ok(data.trim().parse()?)
}
fn frames() -> Result {
    let probe = |name: &str, action: Option<&mut Command>| -> Result<(u64, f64)> {
        let before = count()?;
        let start = Instant::now();
        if let Some(cmd) = action {
            if !cmd.status()?.success() {
                return Err("xdotool failed".into());
            }
        } else {
            thread::sleep(Duration::from_secs(4));
        }
        let delta = count()?.checked_sub(before).ok_or("compositor restarted")?;
        let elapsed = start.elapsed().as_secs_f64();
        println!(
            "{name}: {delta} frames in {elapsed:.3}s, {:.2} fps",
            delta as f64 / elapsed
        );
        Ok((delta, elapsed))
    };
    thread::sleep(Duration::from_secs(2));
    probe("idle", None)?;
    let mut sweep = Command::new("xdotool");
    for _ in 0..3 {
        for x in (505..935).step_by(5).chain((506..=935).rev().step_by(5)) {
            sweep.args(["mousemove", &x.to_string(), "845", "sleep", "0.008"]);
        }
    }
    let (delta, elapsed) = probe("Dock", Some(&mut sweep))?;
    if !Command::new("xdotool")
        .args(["mousemove", "1402", "520"])
        .status()?
        .success()
    {
        return Err("xdotool failed".into());
    }
    if delta == 0 || delta as f64 > 180. * elapsed + 1. {
        return Err("unexpected frame count".into());
    }
    thread::sleep(Duration::from_secs(2));
    probe("settled", None)?;
    Ok(())
}
