use crate::{
    i18n::tr,
    session_proxy::{FILE, Proxy},
};
use eframe::egui::*;
use std::sync::mpsc::{self, Receiver};

#[derive(Default)]
pub struct ProxyPanel {
    draft: Option<Proxy>,
    worker: Option<Receiver<Result<(), &'static str>>>,
    status: Option<Result<(), &'static str>>,
}

impl ProxyPanel {
    pub fn show(&mut self, ui: &mut Ui) {
        if let Some(rx) = &self.worker {
            match rx.try_recv() {
                Ok(result) => {
                    self.status = Some(result);
                    self.worker = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.status = Some(Err("device.failed"));
                    self.worker = None;
                }
                _ => {}
            }
        }
        if self.worker.is_some() {
            ui.disable();
        }
        let draft = self
            .draft
            .get_or_insert_with(|| Proxy::load().unwrap_or_default());
        ui.strong(tr("proxy.mode"));
        ui.horizontal_wrapped(|ui| {
            let direct = ui.selectable_value(&mut draft.manual, false, tr("proxy.direct"));
            let manual = ui.selectable_value(&mut draft.manual, true, tr("proxy.manual"));
            if direct.changed() || manual.changed() {
                self.status = None;
            }
        });
        ui.add_space(8.);
        if draft.manual {
            for (name, field, hint) in [
                ("HTTP", &mut draft.http, "http://proxy.example.org:8080"),
                ("HTTPS", &mut draft.https, "http://proxy.example.org:8080"),
                ("SOCKS5", &mut draft.socks, "socks5h://127.0.0.1:1080"),
                (
                    tr("proxy.bypass"),
                    &mut draft.bypass,
                    "localhost,127.0.0.1,::1,.example.org",
                ),
            ] {
                ui.label(name);
                if ui
                    .add(
                        TextEdit::singleline(field)
                            .hint_text(hint)
                            .char_limit(1024)
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    self.status = None;
                }
            }
            if ui.add(vetrune_ui::action(tr("proxy.same"))).clicked() {
                draft.https.clone_from(&draft.http);
                self.status = None;
            }
            ui.small(tr("proxy.rules"));
        }
        ui.add_space(8.);
        ui.label(tr("proxy.scope"));
        ui.add_space(8.);
        ui.add_enabled_ui(self.worker.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(crate::theme::palette().primary_action(tr("proxy.save")))
                    .clicked()
                {
                    if !draft.manual && draft.normalized().is_err() {
                        // A malformed manual entry must never prevent switching off.
                        draft.clone_from(&Proxy::default());
                    }
                    match draft.normalized() {
                        Ok(proxy) => {
                            let (tx, rx) = mpsc::channel();
                            self.worker = Some(rx);
                            self.status = None;
                            let ctx = ui.ctx().clone();
                            std::thread::spawn(move || {
                                let result = match serde_json::to_vec_pretty(&proxy)
                                    .ok()
                                    .and_then(|data| crate::preferences::write(FILE, &data).ok())
                                {
                                    None => Err("proxy.save_error"),
                                    Some(()) if !proxy.publish() => Err("proxy.partial"),
                                    Some(()) => Ok(()),
                                };
                                let _ = tx.send(result);
                                ctx.request_repaint();
                            });
                        }
                        Err(error) => self.status = Some(Err(error)),
                    }
                }
                if ui.add(vetrune_ui::action(tr("proxy.reset"))).clicked() {
                    *draft = Proxy::load().unwrap_or_default();
                    self.status = None;
                }
            });
        });
        if self.worker.is_some() {
            ui.spinner();
        }
        match self.status {
            Some(Ok(())) => {
                ui.label(tr("proxy.saved"));
            }
            Some(Err(error)) => {
                ui.colored_label(Color32::DARK_RED, tr(error));
            }
            None => {}
        }
    }
}
