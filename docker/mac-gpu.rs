//! Read two aggregate counters only when the private preview requests them.
//! The input protocol is a single byte, never a command or a file path.
use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn sample() -> Option<(u64, u64)> {
    let out = Command::new("/usr/sbin/ioreg")
        .args(["-r", "-c", "IOAccelerator", "-d", "1", "-w", "0"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut devices = text.lines().filter(|s| {
        s.contains("\"PerformanceStatistics\"") && s.contains("\"Device Utilization %\"=")
    });
    let device = devices.next()?;
    if devices.next().is_some() {
        return None;
    }
    let counter = |key: &str| {
        device
            .split_once(key)?
            .1
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse::<u64>()
            .ok()
    };
    Some((
        counter("\"Device Utilization %\"=")?,
        counter("\"In use system memory\"=").unwrap_or(u64::MAX),
    ))
}

fn main() -> io::Result<()> {
    let container = std::env::args().nth(1).expect("container name");
    let mut child = Command::new("docker")
        .args([
            "exec",
            "-i",
            &container,
            "/usr/local/bin/desktop",
            "--gpu-relay",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut requests = child.stdout.take().unwrap();
    let mut replies = child.stdin.take().unwrap();
    let mut last = None;
    let mut values = (u64::MAX, u64::MAX);
    let mut byte = [0];
    while requests.read_exact(&mut byte).is_ok() && byte == [1] {
        if last.is_none_or(|when: Instant| when.elapsed() >= Duration::from_millis(800)) {
            values = sample().unwrap_or((u64::MAX, u64::MAX));
            last = Some(Instant::now());
        }
        if replies
            .write_all(&values.0.to_le_bytes())
            .and_then(|_| replies.write_all(&values.1.to_le_bytes()))
            .is_err()
        {
            break;
        }
    }
    drop(replies);
    child.wait()?;
    Ok(())
}
