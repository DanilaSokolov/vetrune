//! One active sampler per shell, running locally or through the session helper.
use super::{Point, Supply, battery, history, now};
use std::path::Path;

#[derive(Default)]
pub(super) struct Sampler {
    controller: super::profile::Controller,
    data: Option<Vec<Point>>,
}

impl Sampler {
    pub(super) fn sample(
        &mut self,
        daemon: bool,
        kernel_events: bool,
    ) -> (Supply, Option<super::profile::Report>, bool) {
        let (value, _) = battery(Path::new("/sys"), true);
        let just_removed = self
            .data
            .as_ref()
            .and_then(|data| data.last())
            .is_some_and(|last| last.energy_wh.is_some() && value.batteries == 0);
        if value.batteries > 0 || just_removed {
            let data = self.data.get_or_insert_with(history::recent);
            let _ = history::record(data, Point::new(now(), &value));
        }
        let report = self.controller.update(&value, daemon, kernel_events);
        let track_load = self.controller.track_load(&value);
        (value, report, track_load)
    }
}

#[derive(Default)]
pub(super) struct Backend {
    local: Sampler,
    #[cfg(target_os = "linux")]
    daemon: Option<super::daemon::Daemon>,
    #[cfg(target_os = "linux")]
    retry: Option<(std::time::Instant, u64)>,
}

impl Backend {
    pub(super) fn sample(
        &mut self,
        _wake: &std::sync::Weak<std::sync::mpsc::SyncSender<()>>,
    ) -> (Supply, Option<super::profile::Report>, bool) {
        #[cfg(target_os = "linux")]
        if !super::profile::experimental() {
            self.daemon = None;
            self.retry = None;
        } else if self
            .retry
            .is_none_or(|(at, _)| std::time::Instant::now() >= at)
        {
            // One writer at a time. Do not keep stale state when switching
            // back, even if the saved profile name has not changed.
            let result = match self.daemon.as_mut() {
                Some(daemon) => daemon.sample(_wake),
                None => super::daemon::Daemon::start().and_then(|mut daemon| {
                    let result = daemon.sample(_wake)?;
                    self.local = Sampler::default();
                    self.daemon = Some(daemon);
                    Ok(result)
                }),
            };
            match result {
                Ok(sample) => {
                    self.retry = None;
                    return sample;
                }
                Err(error) => {
                    self.daemon = None;
                    // Retry only on an existing sampling wakeup. A missing helper
                    // never gets its own timer or a tight restart loop.
                    let delay = self.retry.map_or(60, |(_, last)| (last * 2).min(900));
                    self.retry = Some((
                        std::time::Instant::now() + std::time::Duration::from_secs(delay),
                        delay,
                    ));
                    eprintln!("Vetrune Power: using standard sampler ({error})");
                }
            }
        }
        self.local.sample(false, false)
    }
}
