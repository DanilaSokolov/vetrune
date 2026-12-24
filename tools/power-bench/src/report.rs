use crate::trace::{self, Header, ResultRow, Target};
use std::{collections::HashSet, fs::File, io::Write};

struct Group {
    title: String,
    rows: Vec<ResultRow>,
}

fn stats(rows: &[ResultRow], metric: impl Fn(&ResultRow) -> f64) -> (f64, f64, f64) {
    let mut values: Vec<_> = rows.iter().map(metric).collect();
    values.sort_by(f64::total_cmp);
    let last = values.len() - 1;
    (
        (values[last / 2] + values[values.len() / 2]) / 2.,
        values[0],
        values[last],
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn compare_runs(files: &[String]) -> Result<(Header, Vec<Group>), String> {
    let mut seen = HashSet::new();
    let mut groups: Vec<Group> = Vec::new();
    let mut reference: Option<Header> = None;
    let (mut start_min, mut start_max) = (100_f64, 0_f64);
    let (mut full_min, mut full_max) = (f64::MAX, 0_f64);
    let (mut end_min, mut end_max) = (100_f64, 0_f64);
    for file in files {
        let (header, row) = trace::load(file).map_err(|e| format!("{file}: {e}"))?;
        if !seen.insert(row.timestamp) {
            return Err(format!("{file}: duplicate start timestamp"));
        }
        if let Some(a) = &reference
            && (a.device != header.device
                || a.scenario != header.scenario
                || a.conditions != header.conditions
                || a.interval != header.interval
                || a.target != header.target
                || groups[0].rows[0].packs != row.packs)
        {
            return Err(format!(
                "{file}: device, scenario, conditions, interval, target and battery count must match"
            ));
        }
        start_min = start_min.min(row.start);
        start_max = start_max.max(row.start);
        end_min = end_min.min(row.end);
        end_max = end_max.max(row.end);
        full_min = full_min.min(row.full);
        full_max = full_max.max(row.full);
        if full_max > full_min * 1.05
            || start_max - start_min > 2.0
            || (matches!(header.target, Target::Percent(_)) && end_max - end_min > 2.0)
        {
            return Err(format!(
                "{file}: capacity differs by over 5% or discharge boundaries by over 2 percentage points"
            ));
        }
        let title = header.group();
        if let Some(group) = groups.iter_mut().find(|g| g.title == title) {
            if group.rows[0].estimated != row.estimated {
                return Err(format!("{file}: mixed measurement methods within a group"));
            }
            group.rows.push(row);
        } else {
            groups.push(Group {
                title,
                rows: vec![row],
            });
        }
        reference.get_or_insert(header);
    }
    Ok((reference.ok_or("Provide one or more .vpb files")?, groups))
}

pub fn compare(args: Vec<String>) -> Result<(), String> {
    let mut files = vec![];
    let mut output = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--html" if output.is_none() => {
                output = Some(args.next().ok_or("Missing HTML filename")?)
            }
            flag if flag.starts_with("--") => return Err(format!("Unexpected option {flag}")),
            _ => files.push(arg),
        }
    }
    let (header, groups) = compare_runs(&files)?;
    let target = match header.target {
        Target::Percent(n) => format!("Discharge to {n}%"),
        Target::Minutes(n) => format!("{n} minutes"),
    };
    let summary = format!(
        "{} · {} · {} · {target} · {} s sampling",
        header.device, header.scenario, header.conditions, header.interval
    );
    let mut notes = vec![
        "Medians across runs, with minimum and maximum. Changes are relative to the first group.",
    ];
    if groups.iter().any(|g| g.rows.len() < 3) {
        notes.push("Preliminary. At least one group has fewer than three runs.");
    }
    if groups.iter().any(|g| g.rows[0].estimated) {
        notes.push("* Estimated Wh and W use charge times design voltage. Differences across methods can reflect measurement bias.");
    }
    if matches!(header.target, Target::Minutes(_)) {
        notes.push("Fixed duration. Power savings do not establish a full battery runtime.");
    } else {
        notes.push("Measured runtime covers only the observed charge window. Endpoints may differ within the allowed tolerance.");
    }
    let baseline = stats(&groups[0].rows, ResultRow::watts).0;
    let base_time = stats(&groups[0].rows, |r| r.hours).0;
    let max_power = groups
        .iter()
        .map(|g| stats(&g.rows, ResultRow::watts).0)
        .fold(0., f64::max);
    let mut html = format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Vetrune Power Bench</title><style>{}</style>
<main><header>VETRUNE &nbsp; / &nbsp; POWER BENCH</header><h1>Battery discharge</h1><p>{}</p>
<div class="scroll"><table><thead><tr><th>System and profile</th><th>Runs</th>
<th>Charge</th><th>Energy · Wh</th><th>Power · W</th><th>Δ power</th><th>Time · min</th><th>Δ time</th>
</tr></thead><tbody>"#,
        include_str!("report.css"),
        escape(&summary)
    );
    println!("{summary}");
    for (i, g) in groups.iter().enumerate() {
        let rows = &g.rows;
        let title = format!("{}{}", g.title, if rows[0].estimated { " *" } else { "" });
        let n = rows.len();
        let (watts, min, max) = stats(rows, ResultRow::watts);
        let (energy, low, high) = stats(rows, |r| r.wh);
        let (mins, short, long) = stats(rows, |r| r.hours * 60.);
        let range = format!(
            "{:.1} → {:.1}%",
            stats(rows, |r| r.start).0,
            stats(rows, |r| r.end).0
        );
        let power_diff = if i == 0 {
            "baseline".into()
        } else {
            format!("{:+.1}%", 100. * (watts / baseline - 1.))
        };
        let time_diff = if i == 0 || matches!(header.target, Target::Minutes(_)) {
            "—".into()
        } else {
            format!("{:+.1}%", 100. * (mins / (60. * base_time) - 1.))
        };
        println!(
            "\n{title}   n={n}   {range}\n  {energy:.2} Wh [{low:.2}–{high:.2}]   {watts:.2} W [{min:.2}–{max:.2}] ({power_diff})   {mins:.1} min [{short:.1}–{long:.1}] ({time_diff})"
        );
        html.push_str(&format!(
            r#"<tr><th>{}<i style="width:{:.1}%"></i></th><td>{n}</td>
<td>{range}</td><td>{energy:.2}<small>{low:.2}–{high:.2}</small></td>
<td><b>{watts:.2}</b><small>{min:.2}–{max:.2}</small></td><td>{power_diff}</td>
<td>{mins:.1}<small>{short:.1}–{long:.1}</small></td><td>{time_diff}</td></tr>"#,
            escape(&title),
            watts / max_power * 100.
        ));
    }
    html.push_str("</tbody></table></div><footer>");
    for note in notes {
        println!("{note}");
        html.push_str(&format!("<p>{note}</p>"));
    }
    if let Some(path) = output {
        html.push_str("</footer></main></html>");
        File::create_new(&path)
            .and_then(|mut f| f.write_all(html.as_bytes()))
            .map_err(|e| format!("{path}: {e}"))?;
        println!("Report: {path}");
    }
    Ok(())
}
