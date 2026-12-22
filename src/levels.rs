//! Read and change the current user's display brightness or default audio sink.
//!
//! The public entry point is blocking and should be called from a worker
//! thread. Every external command is invoked directly, with a fixed timeout;
//! no shell, privilege escalation, installation, or update operation is used.

use std::{
    io::{self, Read},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const DEFAULT_AUDIO_SINK: &str = "@DEFAULT_AUDIO_SINK@";
const DEFAULT_PACTL_SINK: &str = "@DEFAULT_SINK@";

const E_BRIGHTNESS_UNAVAILABLE: &str = "Brightness control is unavailable";
const E_BRIGHTNESS_FAILED: &str = "Brightness control command failed";
const E_BRIGHTNESS_PARSE: &str = "Could not read brightness level";
const E_AUDIO_UNAVAILABLE: &str = "Audio control is unavailable";
const E_AUDIO_FAILED: &str = "Audio control command failed";
const E_TIMEOUT: &str = "Level control command timed out";
const E_INVALID_LEVEL: &str = "Level must be between 0 and 100 percent";
const E_MUTE_BRIGHTNESS: &str = "Mute is available only for audio";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    pub percent: u8,
    pub muted: bool,
    pub device: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Read,
    Set(u8),
    Mute(bool),
}

/// Read or change one level. Call this blocking function from a worker thread.
pub fn run(audio: bool, action: Action) -> Result<Level, String> {
    if audio {
        audio_run(action)
    } else {
        brightness_run(action)
    }
}

#[derive(Debug, Clone, Copy)]
enum CommandFailure {
    Unavailable,
    Failed,
    Timeout,
}

#[derive(Debug)]
struct CommandOutput {
    status: Option<ExitStatus>,
    stdout: Vec<u8>,
}

fn run_command(program: &str, args: &[String]) -> Result<String, CommandFailure> {
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| CommandFailure::Unavailable)?;
    let stdout = child.stdout.take().expect("piped stdout");
    let reader = thread::spawn(move || read_limited(stdout));
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let output = reader
        .join()
        .map_err(|_| CommandFailure::Failed)?
        .map_err(|_| CommandFailure::Failed)?;
    let output = CommandOutput {
        status,
        stdout: output,
    };
    if timed_out {
        return Err(CommandFailure::Timeout);
    }
    if !output.status.is_some_and(|status| status.success()) {
        return Err(CommandFailure::Failed);
    }
    String::from_utf8(output.stdout).map_err(|_| CommandFailure::Failed)
}

fn read_limited(mut reader: impl Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let count = reader.read(&mut chunk)?;
        if count == 0 {
            return Ok(bytes);
        }
        if bytes.len().saturating_add(count) > MAX_OUTPUT_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "command output too large",
            ));
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
}

fn brightness_run(action: Action) -> Result<Level, String> {
    match action {
        Action::Read => brightness_read(),
        Action::Set(percent) => {
            if percent > 100 {
                return Err(E_INVALID_LEVEL.to_owned());
            }
            let args = vec![
                "-c".to_owned(),
                "backlight".to_owned(),
                "set".to_owned(),
                format!("{percent}%"),
            ];
            run_command("brightnessctl", &args).map_err(brightness_error)?;
            brightness_read()
        }
        Action::Mute(_) => Err(E_MUTE_BRIGHTNESS.to_owned()),
    }
}

fn brightness_read() -> Result<Level, String> {
    let args = vec!["-c".to_owned(), "backlight".to_owned(), "-m".to_owned()];
    let text = run_command("brightnessctl", &args).map_err(brightness_error)?;
    parse_brightness(&text).ok_or_else(|| E_BRIGHTNESS_PARSE.to_owned())
}

fn parse_brightness(text: &str) -> Option<Level> {
    for line in text.lines() {
        let fields = line.trim().split(',').map(str::trim).collect::<Vec<_>>();
        if fields.len() < 5 {
            continue;
        }
        let Some(percent) = fields
            .iter()
            .rev()
            .find_map(|field| field.strip_suffix('%'))
            .and_then(|value| value.parse::<u16>().ok())
        else {
            continue;
        };
        return Some(Level {
            percent: percent.min(100) as u8,
            muted: false,
            device: if fields[0].is_empty() {
                "backlight".to_owned()
            } else {
                fields[0].to_owned()
            },
        });
    }
    None
}

fn audio_run(action: Action) -> Result<Level, String> {
    if let Action::Set(percent) = action {
        if percent > 100 {
            return Err(E_INVALID_LEVEL.to_owned());
        }
    }
    match wpctl_run(action) {
        Ok(level) => Ok(level),
        Err(_) => pactl_run(action).map_err(|error| match error {
            CommandFailure::Unavailable => E_AUDIO_UNAVAILABLE.to_owned(),
            CommandFailure::Timeout => E_TIMEOUT.to_owned(),
            CommandFailure::Failed => E_AUDIO_FAILED.to_owned(),
        }),
    }
}

fn wpctl_run(action: Action) -> Result<Level, CommandFailure> {
    match action {
        Action::Read => wpctl_read(),
        Action::Set(percent) if percent <= 100 => {
            let args = vec![
                "set-volume".to_owned(),
                DEFAULT_AUDIO_SINK.to_owned(),
                format!("{percent}%"),
            ];
            run_command("wpctl", &args)?;
            wpctl_read()
        }
        Action::Mute(muted) => {
            let args = vec![
                "set-mute".to_owned(),
                DEFAULT_AUDIO_SINK.to_owned(),
                if muted { "1" } else { "0" }.to_owned(),
            ];
            run_command("wpctl", &args)?;
            wpctl_read()
        }
        Action::Set(_) => Err(CommandFailure::Failed),
    }
}

fn wpctl_read() -> Result<Level, CommandFailure> {
    let args = vec!["get-volume".to_owned(), DEFAULT_AUDIO_SINK.to_owned()];
    let text = run_command("wpctl", &args)?;
    parse_wpctl(&text).ok_or(CommandFailure::Failed)
}

fn parse_wpctl(text: &str) -> Option<Level> {
    let muted = text.to_ascii_uppercase().contains("[MUTED]");
    let percent = text
        .split_whitespace()
        .skip_while(|token| *token != "Volume:")
        .nth(1)
        .and_then(|token| token.parse::<f64>().ok())
        .filter(|volume| volume.is_finite() && *volume >= 0.0)
        .map(|volume| (volume * 100.0).round().min(100.0) as u8)?;
    Some(Level {
        percent,
        muted,
        device: "default-sink".to_owned(),
    })
}

fn pactl_run(action: Action) -> Result<Level, CommandFailure> {
    match action {
        Action::Read => pactl_read(),
        Action::Set(percent) if percent <= 100 => {
            let args = vec![
                "set-sink-volume".to_owned(),
                DEFAULT_PACTL_SINK.to_owned(),
                format!("{percent}%"),
            ];
            run_command("pactl", &args)?;
            pactl_read()
        }
        Action::Mute(muted) => {
            let args = vec![
                "set-sink-mute".to_owned(),
                DEFAULT_PACTL_SINK.to_owned(),
                if muted { "yes" } else { "no" }.to_owned(),
            ];
            run_command("pactl", &args)?;
            pactl_read()
        }
        Action::Set(_) => Err(CommandFailure::Failed),
    }
}

fn pactl_read() -> Result<Level, CommandFailure> {
    let volume_args = vec!["get-sink-volume".to_owned(), DEFAULT_PACTL_SINK.to_owned()];
    let mute_args = vec!["get-sink-mute".to_owned(), DEFAULT_PACTL_SINK.to_owned()];
    let volume = run_command("pactl", &volume_args)?;
    let muted = run_command("pactl", &mute_args)?;
    parse_pactl(&volume, &muted).ok_or(CommandFailure::Failed)
}

fn parse_pactl(volume: &str, muted: &str) -> Option<Level> {
    let percent = volume.split_whitespace().find_map(|token| {
        token
            .strip_suffix('%')
            .and_then(|value| value.parse::<u16>().ok())
    })?;
    let muted = muted.split_whitespace().find_map(|token| match token {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    })?;
    Some(Level {
        percent: percent.min(100) as u8,
        muted,
        device: "default-sink".to_owned(),
    })
}

fn brightness_error(error: CommandFailure) -> String {
    match error {
        CommandFailure::Unavailable => E_BRIGHTNESS_UNAVAILABLE.to_owned(),
        CommandFailure::Timeout => E_TIMEOUT.to_owned(),
        CommandFailure::Failed => E_BRIGHTNESS_FAILED.to_owned(),
    }
}
