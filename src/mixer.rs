//! Native audio mixer for pipewire-pulse and PulseAudio.
//!
//! The mixer talks to the PulseAudio compatibility protocol directly through
//! pactl. PipeWire's pulse server exposes the same interface, so no desktop
//! environment specific service is required here.
use eframe::egui::{self, Color32, ComboBox, Slider, Ui};
use serde_json::Value;
use std::{
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Default)]
struct Endpoint {
    index: u32,
    name: String,
    description: String,
    percent: u8,
    muted: bool,
    active_port: String,
    ports: Vec<Port>,
}

#[derive(Clone, Debug, Default)]
struct Port {
    name: String,
    description: String,
    available: bool,
}

#[derive(Clone, Debug, Default)]
struct Stream {
    index: u32,
    name: String,
    application: String,
    target: u32,
    recording: bool,
    percent: u8,
    muted: bool,
}

#[derive(Clone, Debug, Default)]
struct Profile {
    name: String,
    description: String,
    available: bool,
}

#[derive(Clone, Debug, Default)]
struct Card {
    index: u32,
    name: String,
    active: String,
    profiles: Vec<Profile>,
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    sinks: Vec<Endpoint>,
    sources: Vec<Endpoint>,
    streams: Vec<Stream>,
    recordings: Vec<Stream>,
    cards: Vec<Card>,
    default_sink: String,
    default_source: String,
}

#[derive(Clone, Debug)]
enum Operation {
    Refresh,
    SinkVolume(String, u8),
    SourceVolume(String, u8),
    StreamVolume(u32, bool, u8),
    SinkMute(String, bool),
    SourceMute(String, bool),
    StreamMute(u32, bool, bool),
    DefaultSink(String),
    DefaultSource(String),
    MoveStream(u32, bool, String),
    SinkPort(String, String),
    SourcePort(String, String),
    Profile(String, String),
    FallbackVolume(u8),
    FallbackMute(bool),
}

enum WorkerResult {
    Snapshot(Snapshot),
    Fallback(crate::levels::Level),
    Error(String),
}

#[derive(Default)]
pub struct Mixer {
    pending: usize,
    snapshot: Option<Snapshot>,
    worker: Option<MixerWorker>,
    last_refresh: Option<Instant>,
    #[cfg(target_os = "linux")]
    events: Option<async_channel::Receiver<()>>,
    error: Option<String>,
    fallback: Option<crate::levels::Level>,
}

impl Mixer {
    pub fn hide(&mut self) {
        self.last_refresh = None;
        #[cfg(target_os = "linux")]
        self.events.take();
    }

    pub fn show(&mut self, ui: &mut Ui, compact: bool) {
        self.poll();
        if self.pending == 0 {
            self.refresh_if_needed(ui.ctx());
        }
        if compact {
            self.compact(ui);
        } else {
            self.full(ui);
        }
    }

    fn refresh_if_needed(&mut self, ctx: &egui::Context) {
        let elapsed = self.last_refresh.map(|time| time.elapsed());
        #[cfg(target_os = "linux")]
        if let Some(events) = &self.events {
            // Keep an event queued until the current edit has finished. A
            // single volume gesture can generate many server notifications.
            if events.is_closed() {
                self.events = None;
            } else if self.snapshot.is_some() {
                if !events.is_empty() {
                    let delay =
                        Duration::from_millis(100).saturating_sub(elapsed.unwrap_or_default());
                    if !delay.is_zero() {
                        ctx.request_repaint_after(delay);
                    } else if events.try_recv().is_ok() {
                        self.start(ctx, Operation::Refresh);
                    }
                }
                return;
            }
        }

        // First display, unavailable subscription, or the simple volume backend.
        // Retry at a bounded rate after a server failure, even if pactl exits
        // immediately. No timer is armed during normal subscribed operation.
        let delay = elapsed.map_or(Duration::ZERO, |age| {
            Duration::from_secs(5).saturating_sub(age)
        });
        if delay.is_zero() {
            #[cfg(target_os = "linux")]
            if self.events.is_none() {
                self.events = subscribe(ctx.clone());
            }
            self.start(ctx, Operation::Refresh);
        } else {
            ctx.request_repaint_after(delay);
        }
    }

    fn compact(&mut self, ui: &mut Ui) {
        ui.spacing_mut().slider_width = (ui.available_width() - 196.).clamp(86., 140.);
        let Some(snapshot) = self.snapshot.as_ref() else {
            if let Some(level) = self.fallback.clone() {
                ui.horizontal_wrapped(|ui| {
                    let mut percent = level.percent;
                    if ui
                        .add(
                            Slider::new(&mut percent, 0..=100)
                                .show_value(false)
                                .trailing_fill(true),
                        )
                        .changed()
                    {
                        self.start(ui.ctx(), Operation::FallbackVolume(percent));
                    }
                    if ui
                        .add(vetrune_ui::action(crate::i18n::tr(if level.muted {
                            "mixer.unmute"
                        } else {
                            "mixer.mute"
                        })))
                        .clicked()
                    {
                        self.start(ui.ctx(), Operation::FallbackMute(!level.muted));
                    }
                    ui.label(format!("{}%", level.percent));
                });
            } else {
                ui.weak(crate::i18n::tr(if self.pending != 0 {
                    "mixer.checking"
                } else {
                    "mixer.unavailable"
                }));
            }
            return;
        };
        if snapshot.sinks.is_empty() {
            ui.weak(crate::i18n::tr("mixer.no_outputs"));
            return;
        }
        let current = &snapshot.default_sink;
        let selected = if snapshot.sinks.len() == 1 && snapshot.sinks[0].name == *current {
            &snapshot.sinks[0]
        } else {
            let Some(sink) =
                pick_endpoint(ui, "mixer-compact-output", snapshot.sinks.iter(), current)
            else {
                return;
            };
            sink
        };
        let sink = selected.clone();
        if sink.name != *current {
            self.start(ui.ctx(), Operation::DefaultSink(sink.name.clone()));
        }
        self.endpoint_controls(ui, &sink, true, false);
    }

    fn full(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading(crate::i18n::tr("mixer.title"));
            if ui
                .add(vetrune_ui::action(crate::i18n::tr("mixer.refresh")))
                .clicked()
            {
                self.start(ui.ctx(), Operation::Refresh);
            }
            if self.pending != 0 && self.snapshot.is_none() && self.fallback.is_none() {
                ui.spinner();
            }
        });
        if let Some(error) = &self.error {
            ui.colored_label(Color32::DARK_RED, error);
        }
        let Some(mut snapshot) = self.snapshot.clone() else {
            if self.fallback.is_some() {
                self.compact(ui);
                ui.weak(crate::i18n::tr("mixer.pactl"));
                return;
            }
            ui.weak(crate::i18n::tr(if self.pending != 0 {
                "mixer.checking"
            } else {
                "mixer.unavailable"
            }));
            return;
        };
        self.primary_endpoint(ui, &mut snapshot, true);
        ui.add_space(8.);
        self.primary_endpoint(ui, &mut snapshot, false);
        self.additional(ui, &snapshot);
        ui.separator();
        ui.strong(crate::i18n::tr("mixer.applications"));
        if snapshot.streams.is_empty() {
            ui.weak(crate::i18n::tr("mixer.no_streams"));
        } else {
            for stream in &snapshot.streams {
                self.stream_row(ui, &snapshot, stream);
            }
        }
        ui.separator();
        ui.strong(crate::i18n::tr("mixer.recording"));
        if snapshot.recordings.is_empty() {
            ui.weak(crate::i18n::tr("mixer.no_recordings"));
        } else {
            for stream in &snapshot.recordings {
                self.stream_row(ui, &snapshot, stream);
            }
        }
    }

    fn primary_endpoint(&mut self, ui: &mut Ui, snapshot: &mut Snapshot, sink: bool) {
        let (title, endpoints, current) = if sink {
            ("mixer.output", &snapshot.sinks, &mut snapshot.default_sink)
        } else {
            (
                "mixer.microphone",
                &snapshot.sources,
                &mut snapshot.default_source,
            )
        };
        ui.strong(crate::i18n::tr(title));
        let devices = endpoints
            .iter()
            .filter(|endpoint| sink || !endpoint.is_monitor());
        if devices.clone().next().is_none() {
            ui.weak(crate::i18n::tr(if sink {
                "mixer.no_outputs"
            } else {
                "mixer.no_mics"
            }));
            return;
        }
        let Some(endpoint) = pick_endpoint(ui, title, devices, current) else {
            return;
        };
        if endpoint.name != *current {
            current.clone_from(&endpoint.name);
            self.start(
                ui.ctx(),
                if sink {
                    Operation::DefaultSink(current.clone())
                } else {
                    Operation::DefaultSource(current.clone())
                },
            );
        }
        self.endpoint_controls(ui, endpoint, sink, false);
    }

    fn endpoint_controls(&mut self, ui: &mut Ui, endpoint: &Endpoint, sink: bool, show_name: bool) {
        ui.push_id((sink, &endpoint.name), |ui| {
            if show_name {
                ui.add(egui::Label::new(label(endpoint)).truncate())
                    .on_hover_text(&endpoint.name);
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 196.).max(86.);
                let mut percent = endpoint.percent;
                if ui
                    .add(
                        Slider::new(&mut percent, 0..=100)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                {
                    self.start(
                        ui.ctx(),
                        if sink {
                            Operation::SinkVolume(endpoint.name.clone(), percent)
                        } else {
                            Operation::SourceVolume(endpoint.name.clone(), percent)
                        },
                    );
                }
                if ui
                    .add(vetrune_ui::action(crate::i18n::tr(if endpoint.muted {
                        "mixer.unmute"
                    } else {
                        "mixer.mute"
                    })))
                    .clicked()
                {
                    self.start(
                        ui.ctx(),
                        if sink {
                            Operation::SinkMute(endpoint.name.clone(), !endpoint.muted)
                        } else {
                            Operation::SourceMute(endpoint.name.clone(), !endpoint.muted)
                        },
                    );
                }
                ui.label(format!("{}%", percent));
            });
        });
    }

    fn additional(&mut self, ui: &mut Ui, snapshot: &Snapshot) {
        let has_extra =
            snapshot.sinks.iter().any(|endpoint| {
                endpoint.name != snapshot.default_sink || !endpoint.ports.is_empty()
            }) || snapshot.sources.iter().any(|endpoint| {
                endpoint.is_monitor()
                    || endpoint.name != snapshot.default_source
                    || !endpoint.ports.is_empty()
            }) || snapshot.cards.iter().any(|card| !card.profiles.is_empty());
        if !has_extra {
            return;
        }
        ui.collapsing(crate::i18n::tr("mixer.additional"), |ui| {
            if snapshot.sources.iter().any(Endpoint::is_monitor) {
                ui.strong(crate::i18n::tr("mixer.all_inputs"));
                if let Some(source) = pick_endpoint(
                    ui,
                    "mixer-all-inputs",
                    snapshot.sources.iter(),
                    &snapshot.default_source,
                ) && source.name != snapshot.default_source
                {
                    self.start(ui.ctx(), Operation::DefaultSource(source.name.clone()));
                }
            }
            for (sink, endpoints, current) in [
                (true, &snapshot.sinks, &snapshot.default_sink),
                (false, &snapshot.sources, &snapshot.default_source),
            ] {
                let mut others = endpoints
                    .iter()
                    .filter(|endpoint| {
                        endpoint.name != *current || (!sink && endpoint.is_monitor())
                    })
                    .peekable();
                if others.peek().is_some() {
                    ui.strong(crate::i18n::tr(if sink {
                        "mixer.outputs"
                    } else {
                        "mixer.inputs"
                    }));
                    for endpoint in others {
                        self.endpoint_controls(ui, endpoint, sink, true);
                    }
                    ui.add_space(6.);
                }
            }
            let ports = snapshot
                .sinks
                .iter()
                .map(|endpoint| (true, endpoint))
                .chain(snapshot.sources.iter().map(|endpoint| (false, endpoint)));
            let mut has_ports = false;
            for (sink, endpoint) in ports {
                if endpoint.ports.is_empty() {
                    continue;
                }
                if !has_ports {
                    ui.strong(crate::i18n::tr("mixer.ports"));
                    has_ports = true;
                }
                self.port_control(ui, endpoint, sink);
            }
            if has_ports {
                ui.add_space(6.);
            }
            if snapshot.cards.iter().any(|card| !card.profiles.is_empty()) {
                ui.strong(crate::i18n::tr("mixer.profiles"));
                for card in &snapshot.cards {
                    self.card_row(ui, card);
                }
            }
        });
    }

    fn port_control(&mut self, ui: &mut Ui, endpoint: &Endpoint, sink: bool) {
        ui.vertical(|ui| {
            ui.add(egui::Label::new(label(endpoint)).truncate())
                .on_hover_text(&endpoint.name);
            let mut port = endpoint.active_port.clone();
            let selected_port = if port.is_empty() {
                crate::i18n::tr("mixer.default").to_owned()
            } else {
                endpoint
                    .ports
                    .iter()
                    .find(|item| item.name == port)
                    .map(port_label)
                    .unwrap_or_else(|| port.clone())
            };
            ComboBox::from_id_salt(("mixer-port", sink, &endpoint.name))
                .width(ui.available_width().min(350.))
                .truncate()
                .selected_text(selected_port)
                .show_ui(ui, |ui| {
                    for item in endpoint.ports.iter().filter(|item| item.available) {
                        ui.selectable_value(&mut port, item.name.clone(), port_label(item));
                    }
                });
            if port != endpoint.active_port && !port.is_empty() {
                self.start(
                    ui.ctx(),
                    if sink {
                        Operation::SinkPort(endpoint.name.clone(), port)
                    } else {
                        Operation::SourcePort(endpoint.name.clone(), port)
                    },
                );
            }
        });
    }

    fn stream_row(&mut self, ui: &mut Ui, snapshot: &Snapshot, stream: &Stream) {
        ui.push_id((stream.recording, stream.index), |ui| {
            ui.add_space(4.);
            let title = if stream.application.is_empty() {
                &stream.name
            } else {
                &stream.application
            };
            ui.add(egui::Label::new(title).truncate())
                .on_hover_text(&stream.name);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 196.).max(86.);
                let mut percent = stream.percent;
                if ui
                    .add(
                        Slider::new(&mut percent, 0..=100)
                            .show_value(false)
                            .trailing_fill(true),
                    )
                    .changed()
                {
                    self.start(
                        ui.ctx(),
                        Operation::StreamVolume(stream.index, stream.recording, percent),
                    );
                }
                if ui
                    .add(vetrune_ui::action(crate::i18n::tr(if stream.muted {
                        "mixer.unmute"
                    } else {
                        "mixer.mute"
                    })))
                    .clicked()
                {
                    self.start(
                        ui.ctx(),
                        Operation::StreamMute(stream.index, stream.recording, !stream.muted),
                    );
                }
                ui.label(format!("{}%", percent));
            });
            ui.horizontal(|ui| {
                let destinations = if stream.recording {
                    &snapshot.sources
                } else {
                    &snapshot.sinks
                };
                let mut destination = stream.target;
                ComboBox::from_id_salt(("mixer-destination", stream.recording, stream.index))
                    .width(ui.available_width().min(350.))
                    .truncate()
                    .selected_text(
                        destinations
                            .iter()
                            .find(|endpoint| endpoint.index == destination)
                            .map(label)
                            .unwrap_or_else(|| crate::i18n::tr("mixer.default").to_owned()),
                    )
                    .show_ui(ui, |ui| {
                        for endpoint in destinations {
                            ui.selectable_value(&mut destination, endpoint.index, label(endpoint));
                        }
                    });
                if destination != stream.target {
                    if let Some(endpoint) =
                        destinations.iter().find(|item| item.index == destination)
                    {
                        self.start(
                            ui.ctx(),
                            Operation::MoveStream(
                                stream.index,
                                stream.recording,
                                endpoint.name.clone(),
                            ),
                        );
                    }
                }
            });
        });
    }

    fn card_row(&mut self, ui: &mut Ui, card: &Card) {
        if card.profiles.is_empty() {
            return;
        }
        let mut selected = card.active.clone();
        ui.add(egui::Label::new(&card.name).truncate());
        let active = card
            .profiles
            .iter()
            .find(|p| p.name == card.active)
            .map(|p| &p.description)
            .unwrap_or(&card.active);
        ComboBox::from_id_salt(("mixer-card", card.index))
            .width(ui.available_width().min(350.))
            .truncate()
            .selected_text(active)
            .show_ui(ui, |ui| {
                for profile in &card.profiles {
                    if profile.available {
                        ui.selectable_value(
                            &mut selected,
                            profile.name.clone(),
                            &profile.description,
                        );
                    }
                }
            });
        if selected != card.active {
            self.start(ui.ctx(), Operation::Profile(card.name.clone(), selected));
        }
    }

    fn start(&mut self, ctx: &egui::Context, operation: Operation) {
        self.optimistic(&operation);
        self.error = None;
        self.last_refresh = Some(Instant::now());
        let worker = self
            .worker
            .get_or_insert_with(|| MixerWorker::new(ctx.clone()));
        if worker.tx.send(operation).is_ok() {
            self.pending += 1;
        } else {
            self.disconnected();
        }
    }

    fn disconnected(&mut self) {
        self.error = Some(crate::i18n::tr("mixer.failed").into());
        self.worker = None;
        self.pending = 0;
    }

    fn optimistic(&mut self, operation: &Operation) {
        let Some(snapshot) = self.snapshot.as_mut() else {
            if let Some(level) = self.fallback.as_mut() {
                match operation {
                    Operation::FallbackVolume(percent) => level.percent = *percent,
                    Operation::FallbackMute(muted) => level.muted = *muted,
                    _ => {}
                }
            }
            return;
        };
        match operation {
            Operation::SinkVolume(name, percent) => {
                if let Some(endpoint) = snapshot.sinks.iter_mut().find(|item| item.name == *name) {
                    endpoint.percent = *percent;
                }
            }
            Operation::SourceVolume(name, percent) => {
                if let Some(endpoint) = snapshot.sources.iter_mut().find(|item| item.name == *name)
                {
                    endpoint.percent = *percent;
                }
            }
            Operation::StreamVolume(index, recording, percent) => {
                if let Some(stream) = stream_mut(snapshot, *index, *recording) {
                    stream.percent = *percent;
                }
            }
            Operation::SinkMute(name, muted) => {
                if let Some(endpoint) = snapshot.sinks.iter_mut().find(|item| item.name == *name) {
                    endpoint.muted = *muted;
                }
            }
            Operation::SourceMute(name, muted) => {
                if let Some(endpoint) = snapshot.sources.iter_mut().find(|item| item.name == *name)
                {
                    endpoint.muted = *muted;
                }
            }
            Operation::StreamMute(index, recording, muted) => {
                if let Some(stream) = stream_mut(snapshot, *index, *recording) {
                    stream.muted = *muted;
                }
            }
            Operation::DefaultSink(name) => snapshot.default_sink = name.clone(),
            Operation::DefaultSource(name) => snapshot.default_source = name.clone(),
            Operation::MoveStream(index, recording, target) => {
                let target_index = if *recording {
                    snapshot
                        .sources
                        .iter()
                        .find(|endpoint| endpoint.name == *target)
                        .map(|endpoint| endpoint.index)
                } else {
                    snapshot
                        .sinks
                        .iter()
                        .find(|endpoint| endpoint.name == *target)
                        .map(|endpoint| endpoint.index)
                };
                if let Some(target_index) = target_index {
                    if let Some(stream) = stream_mut(snapshot, *index, *recording) {
                        stream.target = target_index;
                    }
                }
            }
            Operation::SinkPort(name, port) => {
                if let Some(endpoint) = snapshot.sinks.iter_mut().find(|item| item.name == *name) {
                    endpoint.active_port = port.clone();
                }
            }
            Operation::SourcePort(name, port) => {
                if let Some(endpoint) = snapshot.sources.iter_mut().find(|item| item.name == *name)
                {
                    endpoint.active_port = port.clone();
                }
            }
            Operation::Profile(card, profile) => {
                if let Some(item) = snapshot.cards.iter_mut().find(|item| item.name == *card) {
                    item.active = profile.clone();
                }
            }
            Operation::FallbackVolume(percent) => {
                if let Some(level) = self.fallback.as_mut() {
                    level.percent = *percent;
                }
            }
            Operation::FallbackMute(muted) => {
                if let Some(level) = self.fallback.as_mut() {
                    level.muted = *muted;
                }
            }
            Operation::Refresh => {}
        }
    }

    fn poll(&mut self) {
        let Some(worker) = &self.worker else {
            return;
        };
        loop {
            match worker.rx.try_recv() {
                Ok((count, result)) => {
                    self.pending -= count;
                    // While dragging, keep the newest value the user has chosen.
                    if self.pending != 0 {
                        continue;
                    }
                    match result {
                        WorkerResult::Snapshot(snapshot) => {
                            self.snapshot = Some(snapshot);
                            self.fallback = None;
                        }
                        WorkerResult::Fallback(level) => {
                            self.snapshot = None;
                            self.fallback = Some(level);
                        }
                        WorkerResult::Error(error) => {
                            self.snapshot = None;
                            self.fallback = None;
                            self.error = Some(error);
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.disconnected();
                    return;
                }
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn subscribe(ctx: egui::Context) -> Option<async_channel::Receiver<()>> {
    crate::device_cmd::subscribe(ctx, "pactl", "subscribe", |line| {
        // Ignore client events from our own pactl list/info commands.
        let facility = line
            .split_once(" on ")
            .and_then(|(_, rest)| rest.split_whitespace().next());
        matches!(
            facility,
            Some("sink" | "source" | "sink-input" | "source-output" | "server" | "card")
        )
    })
}

// Drain pending edits even if the user closes the panel mid-drag.
// The worker sleeps on recv between requests and exits when the UI drops its sender.
struct MixerWorker {
    tx: mpsc::Sender<Operation>,
    rx: Receiver<(usize, WorkerResult)>,
}
impl MixerWorker {
    fn new(ctx: egui::Context) -> Self {
        let (tx, commands) = mpsc::channel();
        let (updates, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("vetrune-mixer".into())
            .spawn(move || {
                while let Ok(first) = commands.recv() {
                    let mut batch = vec![first];
                    let mut count = 1;
                    for op in commands.try_iter() {
                        count += 1;
                        if let Some(slot) = batch.iter_mut().find(|item| same_slot(item, &op)) {
                            *slot = op;
                        } else {
                            batch.push(op);
                        }
                    }
                    let mut result = None;
                    let mut error = None;
                    for op in batch {
                        match execute(op) {
                            WorkerResult::Error(msg) => error = Some(msg),
                            value => result = Some(value),
                        }
                    }
                    let result = error.map(WorkerResult::Error).or(result).unwrap();
                    if updates.send((count, result)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
        Self { tx, rx }
    }
}

fn same_slot(left: &Operation, right: &Operation) -> bool {
    match (left, right) {
        (Operation::SinkVolume(a, _), Operation::SinkVolume(b, _))
        | (Operation::SinkMute(a, _), Operation::SinkMute(b, _))
        | (Operation::SinkPort(a, _), Operation::SinkPort(b, _))
        | (Operation::SourceVolume(a, _), Operation::SourceVolume(b, _))
        | (Operation::SourceMute(a, _), Operation::SourceMute(b, _))
        | (Operation::SourcePort(a, _), Operation::SourcePort(b, _))
        | (Operation::Profile(a, _), Operation::Profile(b, _)) => a == b,
        (Operation::StreamVolume(a, b, _), Operation::StreamVolume(c, d, _))
        | (Operation::StreamMute(a, b, _), Operation::StreamMute(c, d, _)) => a == c && b == d,
        (Operation::MoveStream(a, b, _), Operation::MoveStream(c, d, _)) => a == c && b == d,
        (Operation::DefaultSink(_), Operation::DefaultSink(_))
        | (Operation::DefaultSource(_), Operation::DefaultSource(_))
        | (Operation::FallbackVolume(_), Operation::FallbackVolume(_))
        | (Operation::FallbackMute(_), Operation::FallbackMute(_))
        | (Operation::Refresh, Operation::Refresh) => true,
        _ => false,
    }
}

fn stream_mut(snapshot: &mut Snapshot, index: u32, recording: bool) -> Option<&mut Stream> {
    let streams = if recording {
        &mut snapshot.recordings
    } else {
        &mut snapshot.streams
    };
    streams.iter_mut().find(|stream| stream.index == index)
}

fn label(endpoint: &Endpoint) -> String {
    if endpoint.description.is_empty() {
        endpoint.name.clone()
    } else {
        endpoint.description.clone()
    }
}

fn port_label(port: &Port) -> String {
    if port.description.is_empty() {
        port.name.clone()
    } else {
        port.description.clone()
    }
}

impl Endpoint {
    fn is_monitor(&self) -> bool {
        self.name.ends_with(".monitor")
    }
}

fn pick_endpoint<'a>(
    ui: &mut Ui,
    id: &'static str,
    endpoints: impl Iterator<Item = &'a Endpoint> + Clone,
    current: &str,
) -> Option<&'a Endpoint> {
    // A disconnected device or a monitor can be absent from the list. Never
    // promote the first item to the system default without an explicit click.
    let mut selected = endpoints.clone().find(|item| item.name == current);
    ComboBox::from_id_salt(id)
        .width(ui.available_width().min(350.))
        .truncate()
        .selected_text(
            selected
                .map(label)
                .unwrap_or_else(|| crate::i18n::tr("mixer.choose").to_owned()),
        )
        .show_ui(ui, |ui| {
            for endpoint in endpoints {
                if ui
                    .selectable_label(endpoint.name == current, label(endpoint))
                    .clicked()
                {
                    selected = Some(endpoint);
                }
            }
        });
    selected
}

fn execute(operation: Operation) -> WorkerResult {
    match operation {
        Operation::FallbackVolume(percent) => {
            crate::levels::run(true, crate::levels::Action::Set(percent))
                .map(WorkerResult::Fallback)
                .unwrap_or_else(WorkerResult::Error)
        }
        Operation::FallbackMute(muted) => {
            crate::levels::run(true, crate::levels::Action::Mute(muted))
                .map(WorkerResult::Fallback)
                .unwrap_or_else(WorkerResult::Error)
        }
        operation => {
            let allow_fallback = matches!(&operation, Operation::Refresh);
            match operate(operation).and_then(|_| snapshot()) {
                Ok(snapshot) => WorkerResult::Snapshot(snapshot),
                Err(error) if allow_fallback => {
                    crate::levels::run(true, crate::levels::Action::Read)
                        .map(WorkerResult::Fallback)
                        .unwrap_or(WorkerResult::Error(error))
                }
                Err(error) => WorkerResult::Error(error),
            }
        }
    }
}

fn pactl_args(args: &[&str]) -> Result<String, String> {
    crate::device_cmd::run("pactl", args, None, 4)
}

fn snapshot() -> Result<Snapshot, String> {
    // Two round trips for all endpoints and streams, independent of device count.
    let json = |args: &[&str]| -> Result<Value, String> {
        serde_json::from_str(&pactl_args(args)?)
            .map_err(|_| crate::i18n::tr("mixer.failed").to_owned())
    };
    let list = json(&["-f", "json", "list"])?;
    let info = json(&["-f", "json", "info"])?;
    let entries = |key: &str| {
        list.get(key)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
    };
    Ok(Snapshot {
        sinks: parse_endpoints(entries("sinks")),
        sources: parse_endpoints(entries("sources")),
        streams: parse_streams(entries("sink_inputs"), false),
        recordings: parse_streams(entries("source_outputs"), true),
        cards: parse_cards(entries("cards")),
        default_sink: value_str(&info, "default_sink_name"),
        default_source: value_str(&info, "default_source_name"),
    })
}

fn value_str(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|item| {
            item.as_str()
                .or_else(|| item.get("name").and_then(Value::as_str))
        })
        .unwrap_or_default()
        .to_owned()
}

fn value_num(value: &Value, key: &str) -> u32 {
    value
        .get(key)
        .and_then(|item| {
            item.as_u64()
                .or_else(|| item.as_str().and_then(|text| text.parse::<u64>().ok()))
        })
        .unwrap_or(0)
        .min(u32::MAX as u64) as u32
}

fn value_bool(value: &Value, key: &str, default: bool) -> bool {
    match value.get(key) {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => match value.to_ascii_lowercase().as_str() {
            "yes" | "true" | "available" => true,
            "no" | "false" | "unavailable" => false,
            _ => default,
        },
        _ => default,
    }
}

fn parse_percent(value: &Value) -> u8 {
    let Some(volumes) = value.get("volume") else {
        return 0;
    };
    let values = volumes
        .as_object()
        .map(|items| items.values().collect::<Vec<_>>())
        .or_else(|| {
            volumes
                .as_array()
                .map(|items| items.iter().collect::<Vec<_>>())
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|channel| {
            channel
                .get("value_percent")
                .and_then(|item| {
                    item.as_str()
                        .and_then(|text| text.trim_end_matches('%').parse::<f64>().ok())
                        .or_else(|| item.as_f64())
                })
                .or_else(|| {
                    channel
                        .get("value")
                        .and_then(Value::as_f64)
                        .map(|number| number / 655.36)
                })
        })
        .filter(|number| number.is_finite())
        .collect::<Vec<_>>();
    if values.is_empty() {
        0
    } else {
        (values.iter().sum::<f64>() / values.len() as f64)
            .round()
            .clamp(0., 100.) as u8
    }
}

fn parse_port(name_hint: Option<&str>, value: &Value) -> Port {
    let name = value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.get("name").and_then(Value::as_str).map(str::to_owned))
        .or_else(|| name_hint.map(str::to_owned))
        .unwrap_or_default();
    let description = value
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_else(|| name.as_str())
        .to_owned();
    Port {
        name,
        description,
        available: value_bool(value, "available", value_bool(value, "availability", true)),
    }
}

fn parse_ports(value: &Value) -> (String, Vec<Port>) {
    let active = value
        .get("active_port")
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .or_else(|| item.get("name").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default()
        })
        .unwrap_or_default();
    let ports = match value.get("ports") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| parse_port(None, item))
            .collect::<Vec<_>>(),
        Some(Value::Object(items)) => items
            .iter()
            .map(|(name, item)| parse_port(Some(name), item))
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    (active, ports)
}

fn parse_endpoints(values: &[Value]) -> Vec<Endpoint> {
    values
        .iter()
        .map(|value| {
            let (active_port, ports) = parse_ports(value);
            Endpoint {
                index: value_num(value, "index"),
                name: value_str(value, "name"),
                description: value_str(value, "description"),
                percent: parse_percent(value),
                muted: value_bool(value, "mute", false),
                active_port,
                ports,
            }
        })
        .filter(|endpoint| !endpoint.name.is_empty())
        .collect()
}

fn parse_streams(values: &[Value], recording: bool) -> Vec<Stream> {
    let target_key = if recording { "source" } else { "sink" };
    values
        .iter()
        .filter(|value| value.get("index").and_then(Value::as_u64).is_some())
        .map(|value| {
            let properties = value.get("properties");
            let application = properties
                .and_then(|item| item.get("application.name"))
                .and_then(Value::as_str)
                .or_else(|| {
                    properties
                        .and_then(|item| item.get("application.process.binary"))
                        .and_then(Value::as_str)
                })
                .unwrap_or_default()
                .to_owned();
            let name = value_str(value, "name");
            let name = if name.is_empty() {
                properties
                    .and_then(|item| item.get("media.name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            } else {
                name
            };
            Stream {
                index: value_num(value, "index"),
                name,
                application,
                target: value_num(value, target_key),
                recording,
                percent: parse_percent(value),
                muted: value_bool(value, "mute", false),
            }
        })
        .collect()
}

fn profile_name(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .or_else(|| value.get("name").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default()
}

fn parse_cards(values: &[Value]) -> Vec<Card> {
    values
        .iter()
        .map(|value| {
            let active = value
                .get("active_profile")
                .map(profile_name)
                .unwrap_or_default();
            let profiles = match value.get("profiles") {
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|profile| Profile {
                        name: profile_name(profile),
                        description: value_str(profile, "description"),
                        available: value_bool(profile, "available", true),
                    })
                    .collect::<Vec<_>>(),
                Some(Value::Object(items)) => items
                    .iter()
                    .map(|(name, profile)| Profile {
                        name: if profile_name(profile).is_empty() {
                            name.clone()
                        } else {
                            profile_name(profile)
                        },
                        description: value_str(profile, "description"),
                        available: value_bool(profile, "available", true),
                    })
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            };
            Card {
                index: value_num(value, "index"),
                name: value_str(value, "name"),
                active,
                profiles,
            }
        })
        .filter(|card| !card.name.is_empty())
        .collect()
}

fn operate(operation: Operation) -> Result<(), String> {
    let result = match operation {
        Operation::Refresh => return Ok(()),
        Operation::SinkVolume(target, percent) => {
            pactl_args(&["set-sink-volume", &target, &format!("{percent}%")])
        }
        Operation::SourceVolume(target, percent) => {
            pactl_args(&["set-source-volume", &target, &format!("{percent}%")])
        }
        Operation::StreamVolume(index, recording, percent) => pactl_args(&[
            if recording {
                "set-source-output-volume"
            } else {
                "set-sink-input-volume"
            },
            &index.to_string(),
            &format!("{percent}%"),
        ]),
        Operation::SinkMute(target, muted) => {
            pactl_args(&["set-sink-mute", &target, if muted { "1" } else { "0" }])
        }
        Operation::SourceMute(target, muted) => {
            pactl_args(&["set-source-mute", &target, if muted { "1" } else { "0" }])
        }
        Operation::StreamMute(index, recording, muted) => pactl_args(&[
            if recording {
                "set-source-output-mute"
            } else {
                "set-sink-input-mute"
            },
            &index.to_string(),
            if muted { "1" } else { "0" },
        ]),
        Operation::DefaultSink(target) => pactl_args(&["set-default-sink", &target]),
        Operation::DefaultSource(target) => pactl_args(&["set-default-source", &target]),
        Operation::MoveStream(index, recording, target) => pactl_args(&[
            if recording {
                "move-source-output"
            } else {
                "move-sink-input"
            },
            &index.to_string(),
            &target,
        ]),
        Operation::SinkPort(target, port) => pactl_args(&["set-sink-port", &target, &port]),
        Operation::SourcePort(target, port) => pactl_args(&["set-source-port", &target, &port]),
        Operation::Profile(card, profile) => pactl_args(&["set-card-profile", &card, &profile]),
        Operation::FallbackVolume(_) | Operation::FallbackMute(_) => return Ok(()),
    }?;
    let _ = result;
    Ok(())
}
