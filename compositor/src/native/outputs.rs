//! Hotplug, per-connector profiles and time-limited display changes.
//! Only the compositor thread owns DRM objects. The socket thread never
//! performs a modeset and an abandoned settings client cannot strand a VT.
use super::{
    background, devices::Devices, kms, vulkan::Presentation, wire, Mode, Output,
    PhysicalProperties, Result, Smallvil, Subpixel, Transform,
};
use crate::{
    monitors::{self, profile_filename as filename, Change, Monitor, Snapshot},
    preferences,
};
use smithay::reexports::wayland_server::backend::GlobalId;
use std::{
    sync::mpsc::Sender,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Screens {
    pub(crate) sleep_ack: Option<Sender<()>>,
    snapshot: Snapshot,
    last_paths: Vec<&'static str>,
    last_limit: u32,
    pending: Option<(Change, Sender<String>)>,
    scan: Option<Instant>,
    rollback: Option<Instant>,
    pub(crate) suspended: bool,
    pub(super) repaint_at: Option<Instant>,
    pub(crate) event_at: Option<Instant>,
    dpms: Option<kms::Dpms>,
    dpms_at: Option<Instant>,
}
impl Screens {
    pub(super) fn record_vrr(&mut self, targets: &[Presentation], fps: u32) {
        let changed = self.snapshot.active_vrr.is_empty()
            || self.last_limit != fps
            || self
                .last_paths
                .iter()
                .copied()
                .ne(targets.iter().map(Presentation::diagnostics_path));
        if self.snapshot.active_vrr.is_empty() {
            self.snapshot.active_vrr = targets.iter().map(Presentation::vrr_active).collect();
        }
        if changed {
            self.last_limit = fps;
            self.last_paths = targets.iter().map(Presentation::diagnostics_path).collect();
            let outputs=self.snapshot.outputs.iter().zip(targets).map(|(m,t)|serde_json::json!({
                "connector":m.name,"mode":format!("{}x{}",m.mode.width,m.mode.height),
                "refresh_mhz":m.mode.refresh,"scale_milli":(crate::fractional::monitor_scale(m)*1000.).round() as u32,
                "vrr":t.vrr_active(),"path":if m.mirror {"mirror"} else {t.diagnostics_path()}
            })).collect();
            vetrune_log::session("drm", serde_json::Value::Array(outputs), fps);
        }
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        if self.suspended {
            return None;
        }
        self.scan
            .into_iter()
            .chain(self.rollback)
            .chain(self.repaint_at)
            .chain(self.dpms_at)
            .min()
    }

    fn dpms_timeout() -> Option<Duration> {
        let seconds = std::env::var("VETRUNE_LOCK_DPMS_SECONDS")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(60);
        (seconds > 0).then(|| Duration::from_secs(seconds.min(3600)))
    }

    fn set_dpms(&mut self, dpms: Option<kms::Dpms>) {
        if self.dpms.as_ref().is_some_and(kms::Dpms::active) {
            if let Some(current) = self.dpms.as_mut() {
                let _ = current.on();
            }
        }
        self.dpms = dpms;
        self.dpms_at = None;
    }

    pub(crate) fn arm_dpms(&mut self) {
        if self.suspended
            || self.dpms_at.is_some()
            || self.dpms.as_ref().is_none_or(kms::Dpms::active)
        {
            return;
        }
        if let Some(timeout) = Self::dpms_timeout() {
            self.dpms_at = Some(Instant::now() + timeout);
        }
    }

    pub(crate) fn dpms_due(&self) -> bool {
        !self.suspended
            && self
                .dpms_at
                .is_some_and(|deadline| deadline <= Instant::now())
    }

    pub(crate) fn suspend_dpms(&mut self) -> bool {
        if !self.dpms_due() {
            return false;
        }
        self.dpms_at = None;
        let Some(dpms) = self.dpms.as_mut() else {
            return false;
        };
        match dpms.off() {
            Ok(()) => true,
            Err(error) => {
                vetrune_log::warn("dpms_failed");
                eprintln!("Vetrune DRM: DPMS suspend unavailable: {error}");
                false
            }
        }
    }

    // The clock and client commits can schedule a draw while locked.
    // Neither should power the connectors back up. Input wakes them directly.
    pub(crate) fn sleeping(&self) -> bool {
        self.dpms.as_ref().is_some_and(kms::Dpms::active)
            && self.pending.is_none()
            && self.scan.is_none()
            && self.rollback.is_none()
    }

    pub(crate) fn wake_dpms(&mut self) -> bool {
        let Some(dpms) = self.dpms.as_mut() else {
            return false;
        };
        if !dpms.active() {
            return false;
        }
        self.dpms_at = None;
        match dpms.on() {
            Ok(()) => true,
            Err(error) => {
                vetrune_log::warn("dpms_failed");
                eprintln!("Vetrune DRM: DPMS wake restore failed: {error}");
                true
            }
        }
    }
    pub(crate) fn rescan(&mut self, delay: Duration) {
        self.scan = Some(Instant::now() + delay);
    }
    fn respond(&self, tx: Sender<String>, error: &str) {
        let mut snap = self.snapshot.clone();
        snap.remaining = self.rollback.map_or(0, |t| {
            t.saturating_duration_since(Instant::now())
                .as_millis()
                .div_ceil(1000)
                .max(1) as u32
        });
        if !error.is_empty() {
            snap.error = error.into();
        }
        if let Ok(json) = serde_json::to_string(&snap) {
            let _ = tx.send(json);
        }
    }
    pub(crate) fn request(&mut self, line: &str, tx: Sender<String>) -> bool {
        if line == "displays" {
            self.respond(tx, "");
            return false;
        }
        if self.suspended || self.pending.is_some() || self.scan.is_some() {
            self.respond(tx, "busy");
            return false;
        }
        match serde_json::from_str::<Change>(line.trim_start_matches("displays ")) {
            Ok(change) => {
                self.pending = Some((change, tx));
                true
            }
            Err(_) => {
                self.respond(tx, "failed");
                false
            }
        }
    }
}

fn profile(modes: &[kms::Output], former: &[Monitor]) -> Vec<kms::Output> {
    let mut layout = kms::describe(modes);
    if layout.is_empty() {
        return vec![];
    }
    if let Ok(bytes) = std::fs::read(preferences::path(&filename(&layout))) {
        if let Ok(document) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if let Ok(mut settings) = serde_json::from_value::<Vec<Monitor>>(document.clone()) {
                // Profiles written before per-output scale existed have no
                // scale key. Migrate those only from the legacy global
                // override. A serialized null is an explicit automatic choice
                // and must not be replaced by that global value.
                if let Some(entries) = document.as_array() {
                    let legacy = crate::display::override_tenths();
                    for (saved, raw) in settings.iter_mut().zip(entries) {
                        if raw.get("scale_milli").is_none() {
                            saved.scale_milli = legacy;
                        }
                    }
                }
                if monitors::valid(&settings) {
                    for saved in &mut settings {
                        if let Some(current) = layout.iter().find(|m| m.name == saved.name) {
                            if !current.modes.contains(&saved.mode)
                                || (saved.automatic
                                    && (saved.mode.width, saved.mode.height)
                                        != (current.mode.width, current.mode.height))
                            {
                                saved.mode = current.mode;
                                saved.automatic = true;
                            }
                        }
                    }
                    // A changed native size may leave gaps or overlapping edges.
                    if !monitors::valid(&settings) {
                        monitors::arrange(&mut settings, usize::MAX);
                    }
                    if monitors::valid(&settings) {
                        if let Ok(saved) = kms::configure(modes, &settings) {
                            return saved;
                        }
                    }
                }
            }
        }
    }
    // An unseen combination keeps the surviving monitors in their old order.
    if former.is_empty() {
        return modes.to_vec();
    }
    layout.sort_by_key(|m| {
        former
            .iter()
            .position(|p| p.name == m.name)
            .unwrap_or(usize::MAX)
    });
    let mut right = 0;
    let primary_kept = former.first().is_some_and(|m| m.name == layout[0].name);
    for m in &mut layout {
        if let Some(p) = former.iter().find(|p| p.name == m.name) {
            if m.modes.contains(&p.mode)
                && (!p.automatic || (p.mode.width, p.mode.height) == (m.mode.width, m.mode.height))
            {
                m.mode = p.mode;
                m.automatic = p.automatic;
            }
            m.scale_milli = p.scale_milli;
            (m.x, m.y) = (p.x, p.y);
            m.mirror = primary_kept && p.mirror;
            m.vrr = p.vrr && m.vrr_capable && !m.mirror;
        } else {
            m.x = right;
            m.y = 0;
        }
        if !m.mirror {
            right = right.max(m.x + m.mode.width as i32);
        }
    }
    monitors::arrange(&mut layout, usize::MAX);
    if monitors::valid(&layout) {
        if let Ok(selected) = kms::configure(modes, &layout) {
            return selected;
        }
    }
    modes.to_vec()
}

#[derive(Default)]
pub(super) struct Outputs {
    pub(super) modes: Vec<kms::Output>,
    pub(super) waylands: Vec<Output>,
    globals: Vec<GlobalId>,
    pub(super) wallpapers: Vec<Option<wire::Layer>>,
    last: Vec<Monitor>,
    // Separate client geometry from the last accepted placement. Unplugging
    // everything during a preview must not resurrect it on reconnect.
    confirmed: Vec<Monitor>,
    previous: Option<Vec<kms::Output>>,
    recovery: bool,
    pub(super) consecutive_failures: u8,
    // Evaluate only on a profile/layout change, never on a motion event.
    adaptive_profile: Option<u32>,
    adaptive_retry: Option<(u32, Instant)>,
}
type Targets = Option<Vec<Presentation>>;
pub(super) fn mixed(modes: &[kms::Output]) -> bool {
    !modes.iter().any(|mode| mode.mirror)
        && modes
            .windows(2)
            .any(|pair| pair[0].refresh != pair[1].refresh)
}

fn create(devices: &Devices, modes: &[kms::Output]) -> Result<Vec<Presentation>> {
    let mut targets = Vec::with_capacity(modes.len());
    let mirrors = modes.iter().any(|m| m.mirror);
    let independent = mixed(modes);
    for (index, mode) in modes.iter().enumerate() {
        let node = devices.get(mode);
        let presentation = if index == 0 && mirrors {
            node.gpu.mirror_source(node.card.clone(), mode, &targets)
        } else {
            node.gpu
                .presentation(node.card.clone(), mode, &targets, independent)
        };
        targets.push(
            presentation.map_err(|error| format!("{} ({}): {error}", mode.name, mode.gpu_name))?,
        );
    }
    Ok(targets)
}
impl Outputs {
    fn sync_dpms(&self, state: &mut Smallvil, devices: &Devices) {
        let entries = self
            .modes
            .iter()
            .map(|mode| {
                (
                    devices.get(mode).card.clone(),
                    mode.connector,
                    mode.name.clone(),
                )
            })
            .collect();
        state.screens.set_dpms(kms::Dpms::new(entries));
    }

    fn apply_adaptive(
        &mut self,
        state: &mut Smallvil,
        devices: &Devices,
        target: &mut Targets,
    ) -> Result<()> {
        // 30 FPS limits compositing only. Keep the same KMS policy as Power
        // Saver to avoid a modeset when crossing the low-battery threshold.
        let display_hz = state.power_hz.max(60);
        if self.previous.is_some()
            || self.adaptive_profile == Some(display_hz)
            || self
                .adaptive_retry
                .is_some_and(|(hz, retry)| hz == display_hz && Instant::now() < retry)
            || self.modes.is_empty()
            || target.is_none()
            || state.screens.scan.is_some()
        {
            return Ok(());
        }
        if std::env::var("VETRUNE_ADAPTIVE_REFRESH").as_deref() == Ok("0") {
            self.adaptive_profile = Some(display_hz);
            return Ok(());
        }
        self.adaptive_retry = None;
        let mut next = kms::configure(&self.modes, &self.confirmed)?;
        kms::adaptive_refresh(&mut next, display_hz);
        if next
            .iter()
            .zip(&self.modes)
            .any(|(a, b)| !kms::same_configuration(a, b))
        {
            // A transient refresh change does not invalidate a draft in Settings.
            let generation = state.screens.snapshot.generation;
            let error = state.screens.snapshot.error.clone();
            if let Err(err) = self.switch(state, devices, target, next) {
                if target.is_none() {
                    return Err(err);
                }
                eprintln!("Vetrune DRM: keeping previous refresh rates ({err})");
                // Try again on a later real frame, never on every redraw.
                self.adaptive_retry = Some((display_hz, Instant::now() + Duration::from_secs(60)));
            }
            state.screens.snapshot.generation = generation;
            state.screens.snapshot.error = error;
        }
        if self.adaptive_retry.is_none() {
            self.adaptive_profile = Some(display_hz);
        }
        // The selector edits the user's mode. The read-only indicator reports
        // the active KMS rate, even after rollback to a temporary mode.
        for (monitor, saved) in state
            .screens
            .snapshot
            .outputs
            .iter_mut()
            .zip(&self.confirmed)
        {
            monitor.mode.refresh = saved.mode.refresh;
        }
        Ok(())
    }

    fn publish(&mut self, state: &mut Smallvil, modes: Vec<kms::Output>) {
        let mut old: Vec<_> = self
            .waylands
            .drain(..)
            .zip(self.globals.drain(..))
            .collect();
        let mut wallpaper = std::mem::take(&mut self.wallpapers);
        let next = kms::describe(&modes);
        let logical = crate::fractional::logical_layout(&next);
        let x11_changed = state.update_x11_scale(
            next.iter()
                .filter(|m| !m.mirror)
                .map(crate::fractional::monitor_scale),
        );
        for (index, mode) in modes.iter().enumerate() {
            let logical_mode = &logical[index];
            if mode.mirror {
                // A mirror is an extra scanout of the primary's coordinates.
                // Advertising it to Wayland would give clients a second,
                // possibly larger rectangle at the origin.
                self.wallpapers.push(None);
                continue;
            }
            let (w, h) = mode.mode.size();
            let current = Mode {
                size: (w as i32, h as i32).into(),
                refresh: mode.refresh as i32,
            };
            let (out, id) = if let Some(i) = old.iter().position(|(out, _)| out.name() == mode.name)
            {
                old.remove(i)
            } else {
                let out = Output::new(
                    mode.name.clone(),
                    PhysicalProperties {
                        size: (0, 0).into(),
                        subpixel: Subpixel::Unknown,
                        make: "DRM".into(),
                        model: mode.name.clone(),
                    },
                );
                let id = out.create_global::<Smallvil>(&state.display_handle);
                (out, id)
            };
            out.change_current_state(
                Some(current),
                Some(Transform::Normal),
                Some(smithay::output::Scale::Fractional(
                    crate::fractional::monitor_scale(&next[index]),
                )),
                Some((logical_mode.x, logical_mode.y).into()),
            );
            out.set_preferred(current);
            state
                .space
                .map_output(&out, (logical_mode.x, logical_mode.y));
            self.waylands.push(out);
            self.globals.push(id);
            let reuse = wallpaper
                .iter_mut()
                .find(|l| {
                    l.as_ref().is_some_and(|l| {
                        mode.position != (0, 0) && l.width == w as u32 && l.height == h as u32
                    })
                })
                .and_then(Option::take);
            self.wallpapers.push(reuse.or_else(|| background(mode)));
            eprintln!(
                "Vetrune DRM: {} {w}x{h} @ {:.3} Hz at {:?}",
                mode.name,
                mode.refresh as f64 / 1000.,
                mode.position
            );
        }
        for (out, id) in old {
            state.space.unmap_output(&out);
            state.display_handle.remove_global::<Smallvil>(id);
        }
        if !next.is_empty() {
            if self.last.first().map(crate::fractional::monitor_scale)
                != next.first().map(crate::fractional::monitor_scale)
            {
                state.overlay = None;
                state.dock_bounds = None;
            }
            if !self.last.is_empty() {
                let old_logical = crate::fractional::logical_layout(&self.last)
                    .into_iter()
                    .filter(|m| !m.mirror)
                    .collect::<Vec<_>>();
                let new_logical = logical
                    .iter()
                    .filter(|m| !m.mirror)
                    .cloned()
                    .collect::<Vec<_>>();
                state.rearrange(&old_logical, &new_logical, x11_changed);
            }
            self.last = monitors::compact(&next);
        }
        vetrune_log::info("outputs_changed");
        self.modes = modes;
        let snap = &mut state.screens.snapshot;
        snap.outputs = next;
        snap.active_vrr.clear();
        snap.active_refresh = self.modes.iter().map(|mode| mode.refresh).collect();
        snap.generation += 1;
        snap.error.clear();
        state.refresh_scales();
        state.force_redraw = true;
    }
    pub(super) fn start(
        &mut self,
        state: &mut Smallvil,
        devices: &Devices,
        target: &mut Targets,
        defaults: Vec<kms::Output>,
    ) -> Result<()> {
        let cancelled = self.previous.take().is_some();
        state.screens.snapshot.presenting = false;
        state.screens.rollback = None;
        let manual_start = self.modes.is_empty()
            && self.last.is_empty()
            && ["VETRUNE_RESOLUTION", "VETRUNE_DRM_PRIMARY"]
                .iter()
                .any(|k| std::env::var_os(k).is_some_and(|s| !s.is_empty()));
        let recovering = self.recovery && kms::same_hardware(&self.modes, &defaults);
        let mut modes = if recovering && self.last != self.confirmed {
            // set_crtc can fail on first present after successful target creation.
            // Retry the last confirmed rates using the freshly probed CRTCs.
            kms::configure(&defaults, &self.confirmed).unwrap_or_else(|_| defaults.clone())
        } else if manual_start || recovering {
            defaults.clone()
        } else {
            profile(&defaults, &self.confirmed)
        };
        let next = create(devices, &modes).or_else(|e| {
            eprintln!("Vetrune DRM: cannot restore layout ({e}), trying default modes");
            modes = defaults;
            create(devices, &modes)
        })?;
        *target = Some(next);
        // Suppress another attempt at a rejected timing until the user changes
        // profile or the monitor configuration changes.
        self.adaptive_profile = recovering.then_some(state.power_hz.max(60));
        self.adaptive_retry = None;
        let recovered = self.recovery;
        self.publish(state, modes);
        self.sync_dpms(state, devices);
        if !self.modes.is_empty() {
            self.confirmed = self.last.clone();
        }
        if cancelled {
            state.screens.snapshot.error = "reverted".into();
        }
        if recovered {
            state.screens.snapshot.error = "failed".into();
        }
        self.recovery = false;
        Ok(())
    }
    fn switch(
        &mut self,
        state: &mut Smallvil,
        devices: &Devices,
        target: &mut Targets,
        modes: Vec<kms::Output>,
    ) -> Result<()> {
        // Repositioning displays needs no display lease or framebuffer changes.
        let order: Option<Vec<_>> = modes
            .iter()
            .map(|m| {
                self.modes.iter().position(|old| {
                    m.gpu == old.gpu
                        && m.connector == old.connector
                        && m.crtc == old.crtc
                        && m.mode == old.mode
                        && m.vrr == old.vrr
                        && m.mirror == old.mirror
                })
            })
            .collect();
        // Changing the primary in a mirrored layout changes the readback source.
        let new_source = modes.iter().any(|m| m.mirror)
            && modes.first().map(|m| &m.name) != self.modes.first().map(|m| &m.name);
        if let (Some(order), Some(frames)) = (order.filter(|_| !new_source), target.as_mut()) {
            let mut bank: Vec<_> = frames.drain(..).map(Some).collect();
            frames.extend(order.into_iter().map(|i| bank[i].take().unwrap()));
        } else {
            target.take();
            match create(devices, &modes) {
                Ok(frames) => *target = Some(frames),
                Err(e) => {
                    *target = create(devices, &self.modes).ok();
                    state.force_redraw = true;
                    return Err(e);
                }
            }
        }
        self.publish(state, modes);
        self.sync_dpms(state, devices);
        Ok(())
    }
    fn revert(
        &mut self,
        state: &mut Smallvil,
        devices: &Devices,
        target: &mut Targets,
    ) -> Result<()> {
        state.screens.rollback = None;
        state.screens.snapshot.presenting = false;
        if let Some(previous) = self.previous.take() {
            if let Err(e) = self.switch(state, devices, target, previous) {
                // An unavailable old mode must not leave the preview in use.
                target.take();
                return Err(e);
            }
            state.screens.snapshot.error = "reverted".into();
        }
        Ok(())
    }
    fn change(
        &mut self,
        state: &mut Smallvil,
        devices: &Devices,
        target: &mut Targets,
        change: Change,
    ) -> Result<&'static str> {
        let presenting = matches!(change, Change::Present(_, _));
        let id = match &change {
            Change::Apply(id, _)
            | Change::Present(id, _)
            | Change::Extend(id)
            | Change::Confirm(id)
            | Change::Revert(id) => *id,
        };
        if id != state.screens.snapshot.generation {
            return Ok("stale");
        }
        match change {
            Change::Apply(_, layout) | Change::Present(_, layout)
                if self.previous.is_none() && monitors::valid(&layout) =>
            {
                let next = kms::configure(&self.modes, &layout)?;
                if monitors::compact(&layout) == self.confirmed {
                    return Ok("");
                }
                let old = self.modes.clone();
                self.switch(state, devices, target, next)?;
                self.previous = Some(old);
                state.screens.snapshot.presenting = presenting;
                self.adaptive_profile = None;
                self.adaptive_retry = None;
                state.screens.rollback = Some(Instant::now() + Duration::from_secs(15));
            }
            // Share projector mode must not call Confirm because that writes
            // a display profile. Extend only renews the in-memory rollback
            // lease and preserves the previous layout for Revert.
            Change::Extend(_)
                if self.previous.is_some()
                    && state.screens.snapshot.presenting
                    && state.lock.is_none() =>
            {
                state.screens.rollback = Some(Instant::now() + Duration::from_secs(15));
            }
            Change::Confirm(_) if self.previous.is_some() && !state.screens.snapshot.presenting => {
                let data = serde_json::to_vec(&self.last)?;
                if let Err(e) = preferences::write(&filename(&self.last), &data) {
                    eprintln!("Vetrune DRM: saving profile failed: {e}");
                    return Ok("save");
                }
                self.confirmed = self.last.clone();
                self.previous = None;
                state.screens.rollback = None;
                state.screens.snapshot.generation += 1;
                state.screens.snapshot.error.clear();
            }
            Change::Revert(_) if self.previous.is_some() => self.revert(state, devices, target)?,
            _ => return Ok("failed"),
        }
        Ok("")
    }
    pub(super) fn update(
        &mut self,
        state: &mut Smallvil,
        devices: &mut Devices,
        target: &mut Targets,
    ) -> Result<()> {
        // Display settings and hotplug notifications are also valid wake
        // sources when the connector was powered down by the lock timeout.
        state.screens.wake_dpms();
        let now = Instant::now();
        if state.screens.scan.is_some_and(|t| t <= now) {
            state.screens.scan = None;
            let probed = devices.scan(false)?;
            if target.is_none() || !kms::same_hardware(&self.modes, &probed) {
                target.take();
                // Query again after releasing the old scanouts: save the VT's
                // previous framebuffer, never one of our just-dropped buffers.
                let defaults = devices.scan(false)?;
                self.start(state, devices, target, defaults)?;
            }
        }
        if state.screens.rollback.is_some_and(|t| t <= now)
            || (state.screens.snapshot.presenting && state.lock.is_some())
        {
            self.revert(state, devices, target)?;
        }
        if let Some((change, tx)) = state.screens.pending.take() {
            if state.screens.scan.is_some() || target.is_none() {
                state.screens.respond(tx, "busy");
                return Ok(());
            }
            let reply = self
                .change(state, devices, target, change)
                .unwrap_or_else(|e| {
                    eprintln!("Vetrune DRM: cannot change display layout: {e}");
                    "failed"
                });
            let applied = self.apply_adaptive(state, devices, target);
            state
                .screens
                .respond(tx, if applied.is_err() { "failed" } else { reply });
            applied?;
            if target.is_none() {
                return Err("could not restore display".into());
            }
            return Ok(());
        }
        self.apply_adaptive(state, devices, target)
    }
    pub(super) fn failed(
        &mut self,
        state: &mut Smallvil,
        target: &mut Targets,
        error: Box<dyn std::error::Error>,
    ) {
        vetrune_log::error("output_failed");
        eprintln!("Vetrune DRM: {error}, rescanning outputs");
        target.take();
        if let Some((_, tx)) = state.screens.pending.take() {
            state.screens.respond(tx, "failed");
        }
        self.recovery = self.previous.is_none();
        state.screens.rollback = None;
        // Bound retries for a disconnected GPU or persistent modeset error.
        // A fresh hotplug event can still bring the deadline forward.
        let delay = 400u64 << self.consecutive_failures.min(5);
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        state
            .screens
            .rescan(Duration::from_millis(delay.min(10_000)));
    }
}
