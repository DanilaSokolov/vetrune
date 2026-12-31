//! The small, self-contained UI used by Vetrune's polkit authentication agent.
//!
//! Authentication is intentionally kept in the caller.  This window only
//! presents the identity and PAM messages and passes a single response back to
//! the agent.  In particular, answers are kept in `Zeroizing<String>` values
//! and are never written to egui's persistence store, logs, or the clipboard.

use eframe::egui::{
    self, Align, Align2, CentralPanel, Context, FontId, Key, Layout, RichText, ScrollArea, Sense,
    TextEdit, Vec2, ViewportBuilder, ViewportCommand,
};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

const MAX_ACTION: usize = 180;
const MAX_MESSAGE: usize = 1_200;
const MAX_PROMPT: usize = 512;
const MAX_STATUS: usize = 512;
const MAX_IDENTITY: usize = 128;

/// Keep data received from polkit/PAM bounded before it reaches an egui label.
/// `chars` is deliberate here: a malformed UTF-8 string cannot get this far,
/// but a very long Unicode string must not make a window allocate unboundedly.
fn bounded(value: &str, max: usize) -> String {
    let mut chars = value.chars();
    let text: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        format!("{text}…")
    } else {
        text
    }
}

fn text(russian: bool, english: &'static str, russian_text: &'static str) -> &'static str {
    if russian { russian_text } else { english }
}

pub(super) fn run(
    action: String,
    message: String,
    identities: Vec<String>,
    prompts: Receiver<super::Prompt>,
    answers: Sender<super::Answer>,
) -> eframe::Result {
    let russian = crate::i18n::ru();
    let title = text(russian, "Authentication", "Авторизация");
    let viewport = ViewportBuilder::default()
        .with_app_id("vetrune-polkit")
        .with_title(title)
        .with_inner_size(crate::display::window([560., 438.]))
        .with_min_inner_size(crate::display::minimum([430., 360.]))
        .with_decorations(false)
        .with_transparent(true);
    eframe::run_native(
        "vetrune-polkit",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            Ok(Box::new(Dialog::new(
                action, message, identities, prompts, answers, russian,
            )))
        }),
    )
}

struct Dialog {
    output_watch: crate::watch::Watch,
    action: String,
    message: String,
    identities: Vec<String>,
    prompts: Receiver<super::Prompt>,
    answers: Sender<super::Answer>,
    russian: bool,
    selected: usize,
    started: bool,
    prompt: Option<(String, bool)>,
    waiting: bool,
    focus_prompt: bool,
    response: Zeroizing<String>,
    info: Option<String>,
    error: Option<String>,
    done: Option<bool>,
    done_at: Option<Instant>,
    cancelled: bool,
}

impl Dialog {
    fn new(
        action: String,
        message: String,
        identities: Vec<String>,
        prompts: Receiver<super::Prompt>,
        answers: Sender<super::Answer>,
        russian: bool,
    ) -> Self {
        let identities = identities
            .into_iter()
            .take(64)
            .map(|identity| bounded(&identity, MAX_IDENTITY))
            .collect();
        Self {
            output_watch: Default::default(),
            action: bounded(&action, MAX_ACTION),
            message: bounded(&message, MAX_MESSAGE),
            identities,
            prompts,
            answers,
            russian,
            selected: 0,
            started: false,
            prompt: None,
            waiting: false,
            focus_prompt: false,
            response: Zeroizing::new(String::new()),
            info: None,
            error: None,
            done: None,
            done_at: None,
            cancelled: false,
        }
    }

    fn tr(&self, english: &'static str, russian: &'static str) -> &'static str {
        text(self.russian, english, russian)
    }

    fn cancel(&mut self) {
        if self.cancelled || self.done.is_some() {
            return;
        }
        self.cancelled = true;
        self.prompt = None;
        self.waiting = false;
        self.response.zeroize();
        let _ = self.answers.send(super::Answer::Cancel);
    }

    fn submit(&mut self) {
        if self.waiting || self.prompt.is_none() || self.cancelled || self.done.is_some() {
            return;
        }
        // Move the secret out of the widget state.  The receiver owns the
        // zeroizing buffer for the duration of the PAM exchange; this UI keeps
        // only a fresh, empty buffer afterwards.
        let response = std::mem::replace(&mut self.response, Zeroizing::new(String::new()));
        self.waiting = true;
        let _ = self.answers.send(super::Answer::Response(response));
    }

    fn poll(&mut self, ctx: &Context) {
        loop {
            let prompt = match self.prompts.try_recv() {
                Ok(prompt) => prompt,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The worker drops its sender immediately after
                    // Done/Error. Preserve that useful result instead of
                    // replacing it with a generic transport error.
                    if self.done.is_none() && self.error.is_none() && !self.cancelled {
                        self.error = Some(
                            self.tr(
                                "The authentication service is unavailable.",
                                "Служба авторизации недоступна.",
                            )
                            .to_owned(),
                        );
                    }
                    break;
                }
            };
            match prompt {
                super::Prompt::Request(prompt, echo_on) => {
                    self.response.zeroize();
                    self.prompt = Some((bounded(&prompt, MAX_PROMPT), echo_on));
                    self.waiting = false;
                    self.focus_prompt = true;
                    self.info = None;
                    self.error = None;
                }
                super::Prompt::Message(message) => {
                    self.info = Some(bounded(&message, MAX_STATUS));
                }
                super::Prompt::Error(error) => {
                    self.response.zeroize();
                    self.waiting = false;
                    self.error = Some(bounded(&error, MAX_STATUS));
                }
                super::Prompt::Done(success) => {
                    self.response.zeroize();
                    self.prompt = None;
                    self.waiting = false;
                    self.done = Some(success);
                    self.done_at = Some(Instant::now());
                }
                super::Prompt::Cancelled => {
                    self.cancelled = true;
                    self.response.zeroize();
                    self.prompt = None;
                    self.waiting = false;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        if self.done.is_none() && !self.cancelled {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    fn account_picker(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(self.tr("Account", "Учётная запись")).strong());
        if self.identities.is_empty() {
            ui.colored_label(
                crate::theme::rgb(0xae2619),
                self.tr(
                    "No eligible account was provided.",
                    "Нет доступной учётной записи.",
                ),
            );
            return;
        }
        self.selected = self.selected.min(self.identities.len().saturating_sub(1));
        egui::ComboBox::from_id_salt("polkit-identity")
            .selected_text(&self.identities[self.selected])
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (index, identity) in self.identities.iter().enumerate() {
                    ui.selectable_value(&mut self.selected, index, identity);
                }
            });
    }

    fn request_view(&mut self, ui: &mut egui::Ui) {
        let Some((prompt, echo_on)) = self.prompt.clone() else {
            if self.waiting {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(self.tr(
                        "Waiting for the authentication service…",
                        "Ожидание службы авторизации…",
                    ));
                });
            }
            return;
        };
        ui.label(RichText::new(prompt).strong());
        let hint = self.tr("Enter your response", "Введите ответ");
        let response = ui.add_enabled(
            !self.waiting,
            TextEdit::singleline(&mut *self.response)
                .id_salt("polkit-response")
                .password(!echo_on)
                .char_limit(1024)
                .desired_width(ui.available_width())
                .hint_text(hint),
        );
        if self.focus_prompt && !self.waiting {
            response.request_focus();
            self.focus_prompt = false;
        }
        let enter = (response.has_focus() || response.lost_focus())
            && ui.input(|input| input.key_pressed(Key::Enter));
        ui.label(
            RichText::new(self.tr("Press Enter to continue", "Нажмите Enter для продолжения"))
                .small()
                .weak(),
        );
        if enter {
            self.submit();
        }
    }

    fn close_button(&mut self, ui: &mut egui::Ui, ctx: &Context) {
        if ui
            .add(
                vetrune_ui::action(RichText::new(self.tr("Cancel", "Отмена")))
                    .min_size(Vec2::new(96., 34.)),
            )
            .clicked()
        {
            self.cancel();
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

impl eframe::App for Dialog {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        crate::display::watch_output(ctx, &mut self.output_watch);
        self.poll(ctx);

        // The polkit exchange is complete once Done arrives.  Keep the result
        // visible for a moment, then let the helper process exit so a caller
        // cannot be left waiting on an authentication window forever.
        if let Some(done_at) = self.done_at {
            if done_at.elapsed() >= Duration::from_millis(700) {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            ctx.request_repaint_after(Duration::from_millis(80));
        }

        // Native close requests (window button, WM, or compositor) must be
        // translated into an explicit polkit cancellation before the process
        // exits.  `eframe` exposes the request for exactly this purpose.
        if ctx.input(|input| input.viewport().close_requested()) {
            self.cancel();
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if ctx.input(|input| input.key_pressed(Key::Escape)) {
            self.cancel();
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }

        CentralPanel::default()
            .frame(vetrune_ui::frames::dialog())
            .show(ctx, |ui| {
                let (title_rect, title_hit) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.), Sense::drag());
                vetrune_ui::window::title_bar(&title_hit);
                crate::accessibility::window_controls(
                    ui,
                    title_rect.left_center() + Vec2::new(7., 0.),
                );
                ui.painter().with_clip_rect(title_rect).text(
                    title_rect.center(),
                    Align2::CENTER_CENTER,
                    self.tr("Authentication", "Авторизация"),
                    FontId::proportional(17.),
                    crate::theme::rgb(0x1e3050),
                );
                ui.add_space(3.);

                if let Some(success) = self.done {
                    let heading = if success {
                        self.tr("Authentication successful", "Авторизация выполнена")
                    } else {
                        self.tr("Authentication failed", "Авторизация не выполнена")
                    };
                    let color = if success {
                        crate::theme::rgb(0x18794e)
                    } else {
                        crate::theme::rgb(0xae2619)
                    };
                    ui.vertical_centered(|ui| {
                        ui.add_space(35.);
                        ui.heading(RichText::new(heading).color(color));
                        ui.add_space(20.);
                        if ui
                            .add(
                                crate::theme::palette()
                                    .primary_action(RichText::new(self.tr("Close", "Закрыть")))
                                    .min_size(Vec2::new(96., 34.)),
                            )
                            .clicked()
                        {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                    });
                    return;
                }

                ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        vetrune_ui::frames::card().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new(
                                    self.tr("Administrative action", "Административное действие"),
                                )
                                .small()
                                .weak(),
                            );
                            if !self.action.is_empty() {
                                ui.label(RichText::new(&self.action).strong());
                            }
                            if !self.message.is_empty() {
                                ui.add_space(5.);
                                ScrollArea::vertical().max_height(92.).show(ui, |ui| {
                                    ui.label(&self.message);
                                });
                            }
                        });
                        ui.add_space(10.);

                        if !self.started {
                            vetrune_ui::frames::card().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                self.account_picker(ui);
                                ui.add_space(12.);
                                let can_start = !self.identities.is_empty();
                                if ui
                                    .add_enabled(
                                        can_start,
                                        crate::theme::palette()
                                            .primary_action(
                                                RichText::new(self.tr("Authorize", "Авторизовать"))
                                                    .strong(),
                                            )
                                            .min_size(Vec2::new(96., 34.)),
                                    )
                                    .clicked()
                                {
                                    self.started = true;
                                    self.error = None;
                                    let _ = self.answers.send(super::Answer::Select(self.selected));
                                }
                            });
                        } else {
                            vetrune_ui::frames::card().show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if let Some(identity) = self.identities.get(self.selected) {
                                    ui.label(format!(
                                        "{}: {}",
                                        self.tr("Account", "Учётная запись"),
                                        identity
                                    ));
                                }
                                ui.add_space(10.);
                                self.request_view(ui);
                                if let Some(info) = &self.info {
                                    ui.add_space(7.);
                                    ui.label(RichText::new(info).weak());
                                }
                                if let Some(error) = &self.error {
                                    ui.add_space(7.);
                                    ui.colored_label(crate::theme::rgb(0xae2619), error);
                                }
                            });
                        }
                    });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.close_button(ui, ctx);
                    if self.started
                        && self.prompt.is_some()
                        && !self.waiting
                        && ui
                            .add(
                                crate::theme::palette()
                                    .primary_action(RichText::new(
                                        self.tr("Continue", "Продолжить"),
                                    ))
                                    .min_size(Vec2::new(96., 34.)),
                            )
                            .clicked()
                    {
                        self.submit();
                    }
                });
            });
    }
}
