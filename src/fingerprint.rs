//! Fingerprint enrollment and verification controls for System Settings.
//!
//! The actual sensor access lives in `backend`, which talks to fprintd on
//! Linux.  This module owns the egui state and keeps all D-Bus work off the
//! UI thread. Login is handled separately by the system PAM stack.

use eframe::egui::*;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

#[cfg(target_os = "linux")]
pub(crate) mod access;
#[cfg(target_os = "linux")]
mod backend;

#[cfg(not(target_os = "linux"))]
mod backend {
    use super::*;
    pub(super) fn run(
        _action: Action,
        tx: mpsc::Sender<Event>,
        _cancel: Arc<AtomicBool>,
        _ctx: Context,
    ) {
        let _ = tx.send(Event::Error("fingerprint_linux_only"));
    }
}

#[derive(Clone, Debug)]
pub(super) enum Action {
    List,
    Enroll(String),
    Verify(String),
    Delete(String),
}

#[derive(Clone, Debug)]
pub(super) enum Event {
    Ready {
        reader: String,
        fingers: Vec<String>,
        swipe: bool,
    },
    Progress {
        key: &'static str,
        step: u32,
        total: u32,
    },
    Done(&'static str),
    Error(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    List,
    Enroll,
    Verify,
    Delete,
}

/// The ten conventional fprintd names.  Keeping these stable means an
/// installation can be moved between Vetrune sessions without losing labels.
const FINGERS: [&str; 10] = [
    "left-thumb",
    "left-index-finger",
    "left-middle-finger",
    "left-ring-finger",
    "left-little-finger",
    "right-thumb",
    "right-index-finger",
    "right-middle-finger",
    "right-ring-finger",
    "right-little-finger",
];

pub struct FingerprintSettings {
    lock_finger: bool,
    #[cfg(target_os = "linux")]
    access: access::Access,
    rx: mpsc::Receiver<Event>,
    cancel: Option<Arc<AtomicBool>>,
    operation: Option<Operation>,
    reader: Option<String>,
    fingers: Vec<String>,
    selected: usize,
    verify_selected: usize,
    swipe: bool,
    progress: Option<(String, u32, u32)>,
    message: Option<&'static str>,
    confirm_delete: Option<String>,
    loading: bool,
    discovery_failed: bool,
}

impl Default for FingerprintSettings {
    fn default() -> Self {
        let (_, rx) = mpsc::channel();
        Self {
            rx,
            lock_finger: std::fs::read(crate::preferences::path("lock-fingerprint"))
                .is_ok_and(|bytes| bytes == b"1"),
            #[cfg(target_os = "linux")]
            access: Default::default(),
            cancel: None,
            operation: None,
            reader: None,
            fingers: Vec::new(),
            selected: 0,
            verify_selected: 0,
            swipe: false,
            progress: None,
            message: None,
            confirm_delete: None,
            loading: false,
            discovery_failed: false,
        }
    }
}

impl FingerprintSettings {
    fn start(&mut self, action: Action, operation: Operation, ctx: &Context) {
        self.stop();
        self.confirm_delete = None;
        let cancel = Arc::new(AtomicBool::new(false));
        // A fresh channel prevents a cancelled worker from changing the next
        // operation's UI state after a slow fprintd call returns.
        let (tx, rx) = mpsc::channel();
        self.rx = rx;
        let worker_cancel = cancel.clone();
        let worker_ctx = ctx.clone();
        self.cancel = Some(cancel);
        self.operation = Some(operation);
        self.loading = true;
        self.progress = None;
        if operation != Operation::List {
            self.message = None;
        }
        thread::spawn(move || backend::run(action, tx, worker_cancel, worker_ctx));
    }

    pub fn cancel(&mut self) {
        self.stop();
        self.confirm_delete = None;
        self.message = None;
        self.discovery_failed = false;
        self.reader = None;
        self.fingers.clear();
        self.rx = mpsc::channel().1;
    }

    fn stop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.operation = None;
        self.loading = false;
        self.progress = None;
    }

    fn display_finger(name: &str) -> String {
        let key = match name {
            "left-thumb" => "Left thumb",
            "left-index-finger" => "Left index finger",
            "left-middle-finger" => "Left middle finger",
            "left-ring-finger" => "Left ring finger",
            "left-little-finger" => "Left little finger",
            "right-thumb" => "Right thumb",
            "right-index-finger" => "Right index finger",
            "right-middle-finger" => "Right middle finger",
            "right-ring-finger" => "Right ring finger",
            "right-little-finger" => "Right little finger",
            _ => name,
        };
        crate::i18n::tr(key).to_owned()
    }

    fn receive(&mut self, event: Event, ctx: &Context) {
        match event {
            Event::Ready {
                reader,
                fingers,
                swipe,
            } => {
                self.reader = Some(reader);
                self.fingers = fingers;
                self.swipe = swipe;
                self.selected = self.selected.min(FINGERS.len() - 1);
                self.verify_selected = self.verify_selected.min(self.fingers.len());
                self.operation = None;
                self.loading = false;
                self.progress = None;
                self.discovery_failed = false;
            }
            Event::Progress { key, step, total } => {
                self.progress = Some((key.to_owned(), step, total.max(1)))
            }
            Event::Done(key) => {
                self.operation = None;
                self.loading = false;
                self.progress = None;
                self.message = Some(key);
                self.start(Action::List, Operation::List, ctx);
            }
            Event::Error(key) => {
                if self.operation == Some(Operation::List) {
                    self.reader = None;
                    self.fingers.clear();
                    self.discovery_failed = true;
                }
                self.operation = None;
                self.loading = false;
                self.progress = None;
                self.message = Some(key);
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, ctx: &Context) {
        while let Ok(event) = self.rx.try_recv() {
            self.receive(event, ctx);
        }
        if self.reader.is_none()
            && self.operation.is_none()
            && !self.loading
            && !self.discovery_failed
        {
            self.start(Action::List, Operation::List, ctx);
        }
        if self.loading {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.header(ui);
                if crate::windows::can_lock()
                    && std::path::Path::new("/etc/pam.d/vetrune-fingerprint").is_file()
                {
                    let mut enabled = self.lock_finger;
                    let can_toggle = enabled || (!self.fingers.is_empty() && !self.loading);
                    let changed = ui
                        .add_enabled_ui(can_toggle, |ui| {
                            crate::theme::palette().toggle(
                                ui,
                                1.,
                                crate::i18n::tr("lock_finger"),
                                &mut enabled,
                            )
                        })
                        .inner
                        .changed();
                    if changed {
                        if crate::preferences::write(
                            "lock-fingerprint",
                            if enabled { b"1" } else { b"0" },
                        )
                        .is_ok()
                        {
                            self.lock_finger = enabled;
                        } else {
                            self.message = Some("lock_save");
                        }
                    }
                    ui.small(crate::i18n::tr("lock_hint"));
                }
                ui.add_space(12.);
                if let Some(progress) = &self.progress {
                    let (key, step, total) = progress;
                    ui.add(
                        ProgressBar::new(*step as f32 / *total as f32).text(crate::i18n::tr(key)),
                    );
                    ui.add_space(8.);
                }
                if let Some(message) = self.message {
                    let color = if matches!(message, "verified" | "deleted" | "enrolled") {
                        Color32::from_rgb(32, 145, 78)
                    } else {
                        Color32::from_rgb(190, 78, 52)
                    };
                    ui.label(RichText::new(crate::i18n::tr(message)).color(color));
                    ui.add_space(6.);
                }
                if self.reader.is_none() {
                    if self.loading {
                        ui.spinner();
                        return;
                    }
                    ui.label(crate::i18n::tr("No fingerprint reader found"));
                    if ui
                        .add(crate::theme::palette().primary_action(crate::i18n::tr("fp_refresh")))
                        .clicked()
                    {
                        self.message = None;
                        self.start(Action::List, Operation::List, ctx);
                    }
                    #[cfg(target_os = "linux")]
                    self.access.show(ui, false);
                    return;
                }
                self.reader_card(ui);
                if ui
                    .add_enabled(
                        !self.loading,
                        crate::theme::palette().primary_action(crate::i18n::tr("fp_refresh")),
                    )
                    .clicked()
                {
                    self.message = None;
                    self.start(Action::List, Operation::List, ctx);
                }
                ui.add_space(10.);
                self.enrollment_card(ui, ctx);
                ui.add_space(10.);
                self.verify_card(ui, ctx);
                #[cfg(target_os = "linux")]
                self.access
                    .show(ui, !self.fingers.is_empty() && !self.loading);
            });
    }

    fn header(&self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(58., 58.), Sense::hover());
            let p = ui.painter();
            p.circle_filled(
                rect.center(),
                28.,
                crate::theme::accent().gamma_multiply(0.14),
            );
            crate::glyph::draw(p, rect.center(), 44., "fingerprint", crate::theme::accent());
            ui.vertical(|ui| {
                ui.strong(crate::i18n::tr("Fingerprint"));
                ui.label(RichText::new(crate::i18n::tr("fp_subtitle")).small().weak());
            });
        });
    }

    fn reader_card(&self, ui: &mut Ui) {
        vetrune_ui::frames::card()
            .corner_radius(10.)
            .inner_margin(10.)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr("Fingerprint reader")).strong());
                    ui.label(self.reader.as_deref().unwrap_or_default());
                    if self.swipe {
                        ui.label(
                            RichText::new(crate::i18n::tr("Swipe sensor"))
                                .small()
                                .weak(),
                        );
                    }
                });
                ui.label(format!(
                    "{} {}",
                    crate::i18n::tr("Enrolled fingers"),
                    self.fingers.len()
                ));
            });
    }

    fn enrollment_card(&mut self, ui: &mut Ui, ctx: &Context) {
        vetrune_ui::frames::card()
            .corner_radius(10.)
            .inner_margin(10.)
            .show(ui, |ui| {
                ui.strong(crate::i18n::tr("Add a fingerprint"));
                ui.horizontal_wrapped(|ui| {
                    ComboBox::from_id_salt("finger-enroll")
                        .selected_text(Self::display_finger(FINGERS[self.selected]))
                        .show_ui(ui, |ui| {
                            for (index, finger) in FINGERS.iter().enumerate() {
                                ui.selectable_value(
                                    &mut self.selected,
                                    index,
                                    Self::display_finger(finger),
                                );
                            }
                        });
                    let active = self.operation.is_some();
                    let already = self
                        .fingers
                        .iter()
                        .any(|finger| finger == FINGERS[self.selected]);
                    if ui
                        .add_enabled(
                            !active && !already,
                            crate::theme::palette()
                                .primary_action(crate::i18n::tr("Add fingerprint")),
                        )
                        .clicked()
                    {
                        self.start(
                            Action::Enroll(FINGERS[self.selected].into()),
                            Operation::Enroll,
                            ctx,
                        );
                    }
                    if active
                        && self.operation == Some(Operation::Enroll)
                        && ui
                            .add(vetrune_ui::action(crate::i18n::tr("Cancel")))
                            .clicked()
                    {
                        self.cancel();
                    }
                });
                if self.operation == Some(Operation::Enroll) && !self.swipe {
                    ui.label(
                        RichText::new(crate::i18n::tr(
                            "Place the same finger on the sensor several times",
                        ))
                        .small()
                        .weak(),
                    );
                }
            });
    }

    fn verify_card(&mut self, ui: &mut Ui, ctx: &Context) {
        vetrune_ui::frames::card()
            .corner_radius(10.)
            .inner_margin(10.)
            .show(ui, |ui| {
                ui.strong(crate::i18n::tr("Test fingerprint"));
                ui.horizontal_wrapped(|ui| {
                    ComboBox::from_id_salt("finger-verify")
                        .selected_text(if self.verify_selected == self.fingers.len() {
                            crate::i18n::tr("Any enrolled finger").to_owned()
                        } else {
                            Self::display_finger(
                                self.fingers
                                    .get(self.verify_selected)
                                    .map(String::as_str)
                                    .unwrap_or(""),
                            )
                        })
                        .show_ui(ui, |ui| {
                            for (index, finger) in self.fingers.iter().enumerate() {
                                ui.selectable_value(
                                    &mut self.verify_selected,
                                    index,
                                    Self::display_finger(finger),
                                );
                            }
                            ui.selectable_value(
                                &mut self.verify_selected,
                                self.fingers.len(),
                                crate::i18n::tr("Any enrolled finger"),
                            );
                        });
                    let active = self.operation.is_some();
                    if ui
                        .add_enabled(
                            !active && !self.fingers.is_empty(),
                            crate::theme::palette().primary_action(crate::i18n::tr("Verify")),
                        )
                        .clicked()
                    {
                        let finger = if self.verify_selected == self.fingers.len() {
                            "any".into()
                        } else {
                            self.fingers[self.verify_selected].clone()
                        };
                        self.start(Action::Verify(finger), Operation::Verify, ctx);
                    }
                    if active
                        && self.operation == Some(Operation::Verify)
                        && ui
                            .add(vetrune_ui::action(crate::i18n::tr("Cancel")))
                            .clicked()
                    {
                        self.cancel();
                    }
                });
                if !self.fingers.is_empty() {
                    ui.add_space(6.);
                    let mut delete = None;
                    for finger in &self.fingers {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(Self::display_finger(finger));
                            if ui
                                .add_enabled(
                                    self.operation.is_none(),
                                    vetrune_ui::action(crate::i18n::tr("Remove")),
                                )
                                .clicked()
                            {
                                delete = Some(finger.clone());
                            }
                        });
                    }
                    if let Some(finger) = self.confirm_delete.clone() {
                        ui.colored_label(
                            Color32::from_rgb(180, 65, 47),
                            format!(
                                "{} {}?",
                                crate::i18n::tr("Remove fingerprint"),
                                Self::display_finger(&finger)
                            ),
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    crate::theme::palette()
                                        .destructive_action(crate::i18n::tr("Remove")),
                                )
                                .clicked()
                            {
                                self.confirm_delete = None;
                                self.start(Action::Delete(finger), Operation::Delete, ctx);
                            }
                            if ui
                                .add(vetrune_ui::action(crate::i18n::tr("Cancel")))
                                .clicked()
                            {
                                self.confirm_delete = None;
                            }
                        });
                    } else if let Some(finger) = delete {
                        self.confirm_delete = Some(finger);
                    }
                }
            });
    }
}
impl Drop for FingerprintSettings {
    fn drop(&mut self) {
        self.stop();
    }
}
