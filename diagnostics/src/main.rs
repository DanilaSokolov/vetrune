mod report;

use serde_json::Value;
use std::{
    env,
    io::{self, Read},
    process::ExitCode,
    thread,
    time::Duration,
};

fn usage() {
    eprintln!("Usage: vetrune-diag <status|logs|crashes|report|issue|gpu|power|debug>");
    eprintln!("  logs [--component NAME] [--limit N] [--follow]");
    eprintln!("  report [--preview|--save-preview]");
    eprintln!("  issue --preview");
    eprintln!("  debug <status|on|off>");
}

fn print_json(value: &Value) -> io::Result<()> {
    serde_json::to_writer_pretty(io::stdout().lock(), value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    println!();
    Ok(())
}

fn parse_limit(args: &[String]) -> usize {
    args.windows(2)
        .find_map(|pair| {
            (pair[0] == "--limit")
                .then(|| pair[1].parse().ok())
                .flatten()
        })
        .unwrap_or(100)
        .clamp(1, 500)
}

fn logs(args: &[String]) -> io::Result<()> {
    let limit = parse_limit(args);
    let component = args
        .windows(2)
        .find_map(|pair| (pair[0] == "--component").then(|| pair[1].as_str()));
    let follow = args.iter().any(|arg| arg == "--follow");
    let mut seen = std::collections::HashSet::new();
    let mut previous = None;
    loop {
        if follow {
            let stamp = vetrune_log::state_dir()
                .and_then(|d| d.join("events.jsonl").symlink_metadata())
                .ok()
                .map(|m| (m.len(), m.modified().ok()));
            if previous == Some(stamp) {
                thread::sleep(Duration::from_secs(1));
                continue;
            }
            previous = Some(stamp);
        }
        let events = vetrune_log::events(limit, component);
        let mut fresh = Vec::new();
        let mut next = std::collections::HashSet::new();
        for event in events {
            let safe = report::safe_event(&event);
            let identity = serde_json::to_string(&event).unwrap_or_default();
            if !seen.contains(&identity) {
                fresh.push(safe);
            }
            next.insert(identity);
        }
        seen = next;
        if !follow || !fresh.is_empty() {
            print_json(&serde_json::json!({"events": fresh}))?;
        }
        if !follow {
            break;
        }
        thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}

fn crashes(args: &[String]) -> io::Result<()> {
    let limit = parse_limit(args).min(32);
    let mut items = vetrune_log::crashes(limit)
        .iter()
        .map(report::safe_crash)
        .collect::<Vec<_>>();
    items.extend(report::coredump_metadata());
    items.sort_by_key(|v| std::cmp::Reverse(v["ts"].as_u64()));
    items.truncate(limit);
    print_json(&serde_json::json!({"crashes": items}))
}

fn read_json_stdin() -> io::Result<Value> {
    let mut input = String::new();
    io::stdin().take(1048577).read_to_string(&mut input)?;
    if input.len() > 1048576 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "preview is too large",
        ));
    }
    serde_json::from_str(&input).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn report_command(args: &[String]) -> io::Result<()> {
    if args.iter().any(|arg| arg == "--save-preview") {
        let preview = report::validate_preview(read_json_stdin()?)?;
        let path = report::save_report(&preview, "report")?;
        return print_json(&serde_json::json!({"saved": path, "schema": 1}));
    }
    let value = report::build_report();
    if args.iter().any(|arg| arg == "--preview") {
        return print_json(&value);
    }
    let path = report::save_report(&value, "report")?;
    print_json(&serde_json::json!({"saved": path, "schema": 1}))
}

fn issue_command(args: &[String]) -> io::Result<()> {
    if !args.iter().any(|arg| arg == "--preview") {
        usage();
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "issue requires --preview",
        ));
    }
    let value = report::validate_preview(read_json_stdin()?)?;
    println!("{}", report::issue_url(&value));
    Ok(())
}

fn debug_command(args: &[String]) -> io::Result<()> {
    match args.first().map(String::as_str) {
        Some("status") | None => {
            print_json(&serde_json::json!({"enabled": vetrune_log::debug_enabled()}))
        }
        Some("on") => {
            vetrune_log::set_debug(true)?;
            let _guard = vetrune_log::init("diagnostics");
            vetrune_log::info("debug_enabled");
            print_json(&serde_json::json!({"enabled": true}))
        }
        Some("off") => {
            vetrune_log::set_debug(false)?;
            let _guard = vetrune_log::init("diagnostics");
            vetrune_log::info("debug_disabled");
            print_json(&serde_json::json!({"enabled": false}))
        }
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "debug expects status, on or off",
        )),
    }
}

fn run(args: &[String]) -> io::Result<()> {
    match args.first().map(String::as_str) {
        Some("--help" | "-h" | "help") => {
            usage();
            Ok(())
        }
        Some("status") => print_json(&report::status()),
        Some("logs") => logs(&args[1..]),
        Some("crashes") => crashes(&args[1..]),
        Some("report") => report_command(&args[1..]),
        Some("issue") => issue_command(&args[1..]),
        Some("gpu") => print_json(
            &vetrune_log::snapshot()
                .get("gpu")
                .cloned()
                .unwrap_or(Value::Null),
        ),
        Some("power") => print_json(
            &vetrune_log::snapshot()
                .get("power")
                .cloned()
                .unwrap_or(Value::Null),
        ),
        Some("debug") => debug_command(&args[1..]),
        _ => {
            usage();
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "missing command",
            ))
        }
    }
}

fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("vetrune-diag: {error}");
            ExitCode::from(2)
        }
    }
}
