use super::config::{self, Config, ConnectionProfile, Cursor, Scheme, Shell};
use crate::{
    i18n::tr,
    theme::{self, rgb},
};
use eframe::egui::{
    Align, Align2, Color32, Context, FontId, Grid, Id, Label, Layout, Modal, Rect, RichText,
    ScrollArea, Sense, Slider, Ui, vec2,
};
use vetrune_ui::frames::{card, dialog};

#[derive(Default)]
pub(super) struct Settings {
    pub active: Config,
    draft: Option<Config>,
    session_page: bool,
    conflict: bool,
    read_error: Option<String>,
    save_error: Option<String>,
}

impl Settings {
    pub fn load() -> Self {
        let mut settings = Self::default();
        settings.reload();
        // Materialize the default file so it can be edited after the first launch.
        if settings.read_error.is_none() && matches!(config::path().try_exists(), Ok(false)) {
            settings.save_error = settings.active.save().err().map(|e| e.to_string());
        }
        settings
    }

    pub fn reload(&mut self) {
        match Config::load() {
            Ok(next) => {
                self.read_error = None;
                if next != self.active {
                    if let Some(draft) = &mut self.draft {
                        if *draft == self.active {
                            *draft = next.clone();
                        } else if *draft != next {
                            self.conflict = true;
                        }
                    }
                    self.active = next;
                }
            }
            Err(err) => self.read_error = Some(err.to_string()),
        }
    }

    pub fn is_open(&self) -> bool {
        self.draft.is_some()
    }

    pub fn open(&mut self) {
        self.draft = Some(self.active.clone());
        self.conflict = false;
        self.session_page = self.read_error.is_some();
    }

    pub fn warning(&self) -> Option<String> {
        if let Some(error) = &self.read_error {
            return Some(format!("{}\n{error}", tr("terminal.invalid")));
        }
        if let Some(error) = &self.save_error {
            return Some(format!("{}\n{error}", tr("Save failed")));
        }
        self.conflict.then(|| tr("terminal.conflict").to_owned())
    }

    fn save(&mut self, next: Config) -> bool {
        if self.conflict || self.read_error.is_some() {
            return false;
        }
        match next.save() {
            Ok(()) => {
                self.active = next;
                self.save_error = None;
                true
            }
            Err(err) => {
                self.save_error = Some(err.to_string());
                false
            }
        }
    }

    pub fn zoom(&mut self, size: u8) {
        // Merge a quick zoom with any changes from another terminal window.
        self.reload();
        let mut next = self.active.clone();
        next.font_size = size;
        if !self.save(next) {
            self.open();
        }
    }

    pub fn save_profiles(&mut self, profiles: Vec<ConnectionProfile>) -> bool {
        self.reload();
        let mut next = self.active.clone();
        next.profiles = profiles;
        self.save(next)
    }

    pub fn show(&mut self, ctx: &Context) {
        let warning = self.warning();
        let Some(draft) = &mut self.draft else { return };
        let mut save = false;
        let mut cancel = false;
        let mut edit_file = false;
        let modal = Modal::new(Id::new("terminal-settings"))
            .frame(dialog())
            .show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 64.).clamp(300., 454.));
                ui.spacing_mut().button_padding = vec2(9., 5.);
                ui.horizontal(|ui| {
                    ui.heading(tr("terminal.title"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.selectable_value(&mut self.session_page, true, tr("terminal.session"));
                        ui.selectable_value(&mut self.session_page, false, tr("terminal.style"));
                    });
                });
                ui.add_space(8.);
                ScrollArea::vertical()
                    .id_salt(("terminal-settings-scroll", self.session_page))
                    .max_height((ctx.screen_rect().height() - 141.).max(80.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_min_height(218.);
                        if self.session_page {
                            session_options(ui, draft);
                            ui.separator();
                            ui.strong(tr("terminal.config"));
                            let path = config::path().display().to_string();
                            ui.add(Label::new(RichText::new(&path).monospace().small()).truncate())
                                .on_hover_text(&path);
                            ui.horizontal(|ui| {
                                edit_file =
                                    ui.add(vetrune_ui::action(tr("terminal.edit"))).clicked();
                                if ui.add(vetrune_ui::action(tr("Copy Path"))).clicked() {
                                    ui.ctx().copy_text(path);
                                }
                            });
                        } else {
                            appearance(ui, draft);
                        }
                        if let Some(warning) = warning {
                            ui.colored_label(Color32::DARK_RED, warning);
                        }
                    });
                ui.add_space(6.);
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.add(vetrune_ui::action(tr("terminal.reset"))).clicked() {
                        *draft = Config::default();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let button = crate::theme::palette().primary_action(tr("Save"));
                        save = ui
                            .add_enabled(!self.conflict && self.read_error.is_none(), button)
                            .clicked();
                        cancel = ui.add(vetrune_ui::action(tr("Cancel"))).clicked();
                    });
                });
            });
        if edit_file {
            match std::process::Command::new("vetrune-editor")
                .arg(config::path())
                .spawn()
            {
                Ok(mut child) => {
                    std::thread::spawn(move || child.wait());
                }
                Err(err) => self.save_error = Some(err.to_string()),
            }
        }
        if save {
            self.reload();
            if self.save(self.draft.as_ref().unwrap().clone()) {
                self.draft = None;
            }
        } else if cancel || modal.should_close() {
            self.draft = None;
            self.conflict = false;
        }
    }
}

fn session_options(ui: &mut Ui, draft: &mut Config) {
    ui.strong(tr("terminal.shell"));
    ui.horizontal(|ui| {
        for shell in [Shell::Bash, Shell::Sh, Shell::Zsh, Shell::Fish] {
            ui.add_enabled_ui(shell.path().is_some(), |ui| {
                ui.selectable_value(&mut draft.shell, shell, shell.name());
            });
        }
    });
    if draft.shell.path().is_none() {
        ui.colored_label(Color32::DARK_RED, tr("terminal.unavailable"));
    }
    ui.add_space(5.);
    ui.horizontal(|ui| {
        ui.label(tr("terminal.history"));
        ui.add(Slider::new(&mut draft.scrollback, 0..=20_000));
    });
    ui.weak(tr("terminal.next"));
    ui.add_space(6.);
    ui.checkbox(&mut draft.scroll_on_input, tr("terminal.follow"));
    ui.add_space(4.);
}

fn appearance(ui: &mut Ui, draft: &mut Config) {
    let (bg, fg) = colors(draft);
    card().inner_margin(8).show(ui, |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.), Sense::hover());
        let painter = ui.painter_at(r);
        painter.rect_filled(r, 10, bg);
        let font = FontId::monospace(draft.font_size.into());
        let sample = painter.text(
            r.left_center() + vec2(draft.padding as f32 + 2., 0.),
            Align2::LEFT_CENTER,
            "vetrune ~ $ ls ",
            font.clone(),
            fg,
        );
        super::paint_cursor(
            &painter,
            Rect::from_min_size(sample.right_top(), vec2(font.size * 0.6, sample.height())),
            draft.cursor,
            fg,
        );
    });
    ui.add_space(5.);
    Grid::new("terminal-look")
        .spacing([14., 6.])
        .show(ui, |ui| {
            ui.label(tr("terminal.scheme"));
            ui.horizontal(|ui| {
                for (scheme, label) in [
                    (Scheme::Theme, "terminal.theme"),
                    (Scheme::Dark, "terminal.dark"),
                    (Scheme::Light, "terminal.light"),
                    (Scheme::Custom, "terminal.custom"),
                ] {
                    ui.selectable_value(&mut draft.scheme, scheme, tr(label));
                }
            });
            ui.end_row();
            if draft.scheme == Scheme::Custom {
                ui.label(tr("terminal.colors"));
                ui.horizontal(|ui| {
                    ui.color_edit_button_srgb(&mut draft.background);
                    ui.label(tr("terminal.background"));
                    ui.color_edit_button_srgb(&mut draft.foreground);
                    ui.label(tr("terminal.text"));
                });
                ui.end_row();
            }
            ui.label(tr("terminal.size"));
            ui.add(Slider::new(&mut draft.font_size, 10..=28));
            ui.end_row();
            ui.label(tr("terminal.line"));
            ui.add(Slider::new(&mut draft.line_height, 100..=180).suffix(" %"));
            ui.end_row();
            ui.label(tr("terminal.padding"));
            ui.add(Slider::new(&mut draft.padding, 0..=36));
            ui.end_row();
            ui.label(tr("terminal.cursor"));
            ui.horizontal(|ui| {
                for (cursor, label) in [
                    (Cursor::Bar, "terminal.bar"),
                    (Cursor::Block, "terminal.block"),
                    (Cursor::Underline, "terminal.underline"),
                ] {
                    ui.selectable_value(&mut draft.cursor, cursor, tr(label));
                }
                ui.checkbox(&mut draft.blink, tr("terminal.blink"));
            });
            ui.end_row();
        });
}

pub(super) fn colors(config: &Config) -> (Color32, Color32) {
    let custom = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
    match config.scheme {
        Scheme::Theme => theme::inspect(|t| (t.terminal_bg, t.terminal_fg)),
        Scheme::Dark => (rgb(0x0d131f), rgb(0xdae2f1)),
        Scheme::Light => (rgb(0xf9fafc), rgb(0x202738)),
        Scheme::Custom => (custom(config.background), custom(config.foreground)),
    }
}
