//! The recorder and the offline reader enforce the same acceptance rules.
//! Results are derived from the trace, never from a cached summary.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Reading {
    pub energy_wh: f64,
    pub full_wh: f64,
    pub percent: f64,
    pub packs: u32,
    pub on_ac: bool,
    pub discharging: bool,
    pub estimated: bool,
}
impl Reading {
    pub fn validate(&self) -> Result<(), String> {
        if self.packs == 0
            || !(0.1..=10000.).contains(&self.full_wh)
            || !(0.0..=self.full_wh).contains(&self.energy_wh)
            || (self.percent - self.energy_wh / self.full_wh * 100.).abs() > 0.01
        {
            return Err("Inconsistent battery energy or capacity".into());
        }
        if self.on_ac || !self.discharging {
            return Err("Unplug the charger and wait for battery discharge".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Minutes(u64),
    Percent(u64),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Header {
    pub format: u32,
    pub device: String,
    pub scenario: String,
    pub conditions: String,
    pub target: Target,
    pub interval: u64,
    pub os: String,
    pub profile: Option<String>,
    pub label: String,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Sample {
    pub elapsed_ms: u64,
    pub wall_ms: u64,
    pub reading: Reading,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Start(Header),
    Sample(Sample),
    Complete { final_profile: Option<String> },
    Aborted { reason: String },
}

pub struct ResultRow {
    pub wh: f64,
    pub hours: f64,
    pub start: f64,
    pub end: f64,
    pub full: f64,
    pub packs: u32,
    pub estimated: bool,
    pub timestamp: u64,
}
impl ResultRow {
    pub fn watts(&self) -> f64 {
        self.wh / self.hours
    }
}

impl Header {
    pub fn group(&self) -> String {
        let mut s = format!(
            "{} · {}",
            self.os,
            self.profile.as_deref().unwrap_or("manual")
        );
        if !self.label.is_empty() {
            s.push_str(" · ");
            s.push_str(&self.label);
        }
        s
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.format != 1 {
            return Err("Unknown trace version".into());
        }
        for s in [
            &self.device,
            &self.scenario,
            &self.conditions,
            &self.os,
            self.profile.as_ref().unwrap_or(&self.label),
        ] {
            if s.trim().is_empty() || s.len() > 512 || s.contains(char::is_control) {
                return Err("Missing or invalid experiment metadata".into());
            }
        }
        if self.label.len() > 256 || self.label.contains(char::is_control) {
            return Err("Invalid label".into());
        }
        if !(10..=60).contains(&self.interval)
            || !matches!(
                self.target,
                Target::Minutes(10..=1440) | Target::Percent(10..=90)
            )
        {
            return Err("Expected 10..1440 minutes or 10..90% and a 10..60 second interval".into());
        }
        if let Target::Minutes(n) = self.target
            && !(n * 60).is_multiple_of(self.interval)
        {
            return Err("Choose a sampling interval that evenly divides the duration".into());
        }
        Ok(())
    }
    pub fn check_start(&self, percent: f64) -> Result<(), String> {
        let min = match self.target {
            Target::Percent(n) => n as f64 + 5.,
            Target::Minutes(_) => 15.,
        };
        if percent < min {
            return Err(format!("Start at {:.1}% charge or higher", min));
        }
        Ok(())
    }
    pub fn check_sample(&self, samples: &[Sample], next: &Sample) -> Result<bool, String> {
        let b = next.reading;
        b.validate()?;
        let Some(first) = samples.first() else {
            self.check_start(b.percent)?;
            return Ok(false);
        };
        let prev = samples.last().unwrap();
        let a = first.reading;
        if b.packs != a.packs || b.estimated != a.estimated || (b.full_wh - a.full_wh).abs() > 0.01
        {
            return Err("Battery count, measurement method or full capacity changed".into());
        }
        if b.energy_wh > prev.reading.energy_wh {
            return Err("Stored energy increased during discharge".into());
        }
        let dt = next.elapsed_ms.saturating_sub(prev.elapsed_ms);
        let schedule = samples.len() as u64 * self.interval * 1000;
        let wall = next.wall_ms.saturating_sub(prev.wall_ms);
        if next
            .elapsed_ms
            .saturating_sub(first.elapsed_ms)
            .abs_diff(schedule)
            > 3000
            || dt.abs_diff(self.interval * 1000) > 3000
            || dt.abs_diff(wall) > 2000
            || next
                .wall_ms
                .saturating_sub(first.wall_ms)
                .abs_diff(next.elapsed_ms.saturating_sub(first.elapsed_ms))
                > 3000
        {
            return Err("Sampling gap, suspend or clock change".into());
        }
        match self.target {
            Target::Minutes(_) if b.percent <= 10. => {
                Err("Stopped at the 10% battery reserve".into())
            }
            Target::Minutes(m) => Ok(schedule >= m * 60000),
            Target::Percent(n) => Ok(b.percent <= n as f64),
        }
    }
    pub fn finish(
        &self,
        samples: &[Sample],
        end_profile: &Option<String>,
    ) -> Result<ResultRow, String> {
        if end_profile != &self.profile {
            return Err("Power profile changed or detection failed".into());
        }
        let first = samples.first().ok_or("Empty trace")?;
        let last = samples.last().unwrap();
        let hours = (last.elapsed_ms - first.elapsed_ms) as f64 / 3600000.;
        let wh = first.reading.energy_wh - last.reading.energy_wh;
        let drops = samples
            .windows(2)
            .filter(|s| s[0].reading.energy_wh > s[1].reading.energy_wh)
            .count();
        if last.elapsed_ms - first.elapsed_ms < 599_000 || wh < 0.5 || drops < 3 {
            return Err("Insufficient resolution. Record at least 10 minutes, 0.5 Wh and three counter drops".into());
        }
        Ok(ResultRow {
            hours,
            wh,
            start: first.reading.percent,
            end: last.reading.percent,
            full: first.reading.full_wh,
            packs: first.reading.packs,
            estimated: first.reading.estimated,
            timestamp: first.wall_ms,
        })
    }
}

pub fn load(path: &str) -> Result<(Header, ResultRow), String> {
    use std::io::{BufRead, BufReader};
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
        return Err("Trace too large".into());
    }
    let mut events = BufReader::new(file).lines().map(|line| {
        serde_json::from_str::<Event>(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    });
    let Event::Start(header) = events.next().ok_or("Empty trace")?? else {
        return Err("Missing header".into());
    };
    header.validate()?;
    let mut samples = Vec::new();
    let mut done = false;
    while let Some(item) = events.next() {
        match item? {
            Event::Sample(sample) if !done => {
                done = header.check_sample(&samples, &sample)?;
                samples.push(sample);
            }
            Event::Aborted { reason } => return Err(format!("Aborted: {reason}")),
            Event::Complete { final_profile } if done && events.next().is_none() => {
                let row = header.finish(&samples, &final_profile)?;
                return Ok((header, row));
            }
            _ => return Err("Invalid event order or target not reached".into()),
        }
    }
    Err("Incomplete run".into())
}
