//! Projector layouts are temporary compositor transactions. The worker owns
//! both the quiet-mode lease and the rollback heartbeat, even when minimized.
use crate::{
    i18n::tr,
    monitors::{self, Change, Monitor, Snapshot},
    screens,
    teleport::session::epoch,
};
use eframe::egui::{ComboBox, Context, Ui};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Projector {
    client: screens::Client,
    snapshot: Option<Snapshot>,
    selected: String,
    worker: Option<(mpsc::Sender<()>, mpsc::Receiver<&'static str>)>,
    message: &'static str,
}
fn present(
    snapshot: Snapshot,
    selected: &str,
    stop: mpsc::Receiver<()>,
    send: &impl Fn(&'static str),
) -> &'static str {
    let mut layout = monitors::compact(&snapshot.outputs);
    let Some(target) = layout
        .iter_mut()
        .skip(1)
        .find(|m| m.name == selected && !m.mirror)
    else {
        return "projector.changed";
    };
    target.mirror = true;
    target.x = 0;
    target.y = 0;
    target.vrr = false;
    if !monitors::valid(&layout) {
        return "projector.invalid";
    }
    let Ok(initial) = epoch() else {
        return "projector.unavailable";
    };
    let Ok(lease) = super::Lease::start(None) else {
        return "projector.busy";
    };
    if stop.try_recv() != Err(mpsc::TryRecvError::Empty) {
        return "projector.stopped";
    }
    let Ok(applied) = screens::background(Change::Present(snapshot.generation, layout)) else {
        return "projector.unavailable";
    };
    if !applied.error.is_empty() || !applied.presenting || applied.remaining == 0 {
        return match applied.error.as_str() {
            "busy" => "projector.busy",
            "stale" => "projector.changed",
            _ => "projector.invalid",
        };
    }
    let id = applied.generation;
    send("projector.started");
    let mut renew = Instant::now() + Duration::from_secs(5);
    while matches!(
        stop.recv_timeout(Duration::from_millis(250)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ) {
        if lease.stopped() || epoch().ok().as_ref() != Some(&initial) {
            break;
        }
        if Instant::now() >= renew {
            match screens::background(Change::Extend(id)) {
                Ok(s)
                    if s.presenting
                        && s.generation == id
                        && s.remaining > 0
                        && s.error.is_empty() => {}
                Ok(s) if s.generation != id => return "projector.changed",
                _ => break,
            }
            renew = Instant::now() + Duration::from_secs(5);
        }
    }
    send("projector.restoring");
    match screens::background(Change::Revert(id)) {
        Ok(s)
            if !s.presenting
                && monitors::compact(&s.outputs) == monitors::compact(&snapshot.outputs) =>
        {
            "projector.restored"
        }
        Ok(s) if s.generation != id => "projector.changed",
        _ => "projector.unavailable",
    }
}
impl Projector {
    pub(crate) fn active(&self) -> bool {
        self.worker.is_some()
    }
    pub(crate) fn tick(&mut self, ctx: &Context) {
        if let Some((_, rx)) = &self.worker {
            loop {
                match rx.try_recv() {
                    Ok(m) => self.message = m,
                    Err(mpsc::TryRecvError::Empty) => return,
                    Err(mpsc::TryRecvError::Disconnected) => break,
                }
            }
            self.worker = None;
            self.client = Default::default();
        }
        if let Some(snapshot) = self.client.poll(ctx) {
            self.snapshot = Some(snapshot.clone());
        }
    }
    fn start(&mut self, ctx: Context, snapshot: Snapshot) {
        let (stop, rx) = mpsc::channel();
        let (tx, progress) = mpsc::channel();
        let selected = self.selected.clone();
        self.worker = Some((stop, progress));
        self.message = "projector.applying";
        std::thread::spawn(move || {
            let result = present(snapshot, &selected, rx, &|note| {
                let _ = tx.send(note);
                ctx.request_repaint();
            });
            let _ = tx.send(result);
            drop(tx);
            ctx.request_repaint();
        });
    }
    pub(crate) fn ui(&mut self, ui: &mut Ui) {
        ui.heading(tr("projector.title"));
        ui.label(tr("projector.description"));
        ui.add_space(12.);
        if let Some((stop, _)) = &self.worker {
            ui.strong(&self.selected);
            if ui
                .add(crate::theme::palette().destructive_action(tr("projector.stop")))
                .clicked()
            {
                let _ = stop.send(());
            }
        } else if std::env::var("VETRUNE_NATIVE_DISPLAYS").as_deref() != Ok("1") {
            ui.label(tr("projector.native"));
        } else if let Some(s) = self.snapshot.clone() {
            let choices: Vec<_> = s.outputs.iter().skip(1).filter(|m| !m.mirror).collect();
            if let Some(first) = choices.first() {
                if !choices.iter().any(|m| m.name == self.selected) {
                    self.selected = first.name.clone()
                }
                let label =
                    |m: &Monitor| format!("{} · {} × {}", m.name, m.mode.width, m.mode.height);
                ui.strong(format!("{} →", label(&s.outputs[0])));
                ComboBox::from_id_salt("projector-target")
                    .selected_text(&self.selected)
                    .show_ui(ui, |ui| {
                        for m in choices {
                            ui.selectable_value(&mut self.selected, m.name.clone(), label(m));
                        }
                    });
                if s.remaining > 0 {
                    ui.label(tr("projector.busy"));
                }
                if ui
                    .add_enabled(
                        s.remaining == 0,
                        crate::theme::palette().primary_action(tr("projector.start")),
                    )
                    .clicked()
                {
                    self.start(ui.ctx().clone(), s);
                }
            } else {
                ui.label(tr("projector.noSecond"));
            }
        } else {
            ui.label(tr("projector.detecting"));
        }
        if !self.message.is_empty() {
            ui.label(tr(self.message));
        }
    }
}
