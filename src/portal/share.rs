//! Display chooser used by the ScreenCast portal.
//!
//! The portal helper passes one display name per line on stdin.  This module
//! deliberately writes nothing until the user presses the explicit action
//! button; cancelling with Escape or the window close button leaves stdout
//! empty, which the portal treats as a cancelled request.

use eframe::egui::{
    self, Align, Align2, CentralPanel, Context, FontId, Key, Layout, RichText, ScrollArea, Sense,
    Vec2, ViewportBuilder, ViewportCommand,
};
use std::io::{self, Read, Write};

const MAX_INPUT: usize = 64 * 1024;
const MAX_ENTRIES: usize = 64;
const MAX_NAME: usize = 512;

fn text(russian: bool, english: &'static str, russian_text: &'static str) -> &'static str {
    if russian {
        russian_text
    } else {
        english
    }
}

fn read_names() -> Vec<String> {
    let mut input = Vec::new();
    let read = io::stdin()
        .lock()
        .take((MAX_INPUT + 1) as u64)
        .read_to_end(&mut input);
    if read.is_err() || input.len() > MAX_INPUT {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&input);
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.is_empty() && line.chars().count() <= MAX_NAME)
        .take(MAX_ENTRIES)
        .map(str::to_owned)
        .collect()
}

fn emit(name: &str) {
    let mut stdout = io::stdout().lock();
    // The helper protocol is intentionally line-oriented.  Names originate
    // from the compositor and have already been split on newlines, so this is
    // exactly one selected name followed by its protocol terminator.
    let _ = stdout.write_all(name.as_bytes());
    let _ = stdout.write_all(b"\n");
    let _ = stdout.flush();
}

pub(super) fn run() -> eframe::Result {
    let names = read_names();
    if names.is_empty() {
        return Ok(());
    }
    let russian = crate::i18n::ru();
    let title = text(russian, "Share display", "Поделиться экраном");
    let viewport = ViewportBuilder::default()
        .with_app_id("vetrune-share-display")
        .with_title(title)
        .with_inner_size(crate::display::window([560., 410.]))
        .with_min_inner_size(crate::display::minimum([430., 330.]))
        .with_decorations(false)
        .with_transparent(true);
    eframe::run_native(
        "vetrune-share-display",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            Ok(Box::new(ShareDisplay {
                output_watch: Default::default(),
                names,
                selected: None,
                russian,
                emitted: false,
            }))
        }),
    )
}

struct ShareDisplay {
    output_watch: crate::watch::Watch,
    names: Vec<String>,
    selected: Option<usize>,
    russian: bool,
    emitted: bool,
}

impl ShareDisplay {
    fn tr(&self, english: &'static str, russian: &'static str) -> &'static str {
        text(self.russian, english, russian)
    }
}

fn action_button(button: egui::Button<'static>) -> egui::Button<'static> {
    button.min_size(Vec2::new(112., 34.))
}

impl eframe::App for ShareDisplay {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        crate::display::watch_output(ctx, &mut self.output_watch);
        // Escape is a cancellation path and must never emit a display name.
        if ctx.input(|input| input.key_pressed(Key::Escape)) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        // A native close request is also cancellation.  Do not call `emit`
        // from this branch; stdout must remain empty for a cancelled request.
        if ctx.input(|input| input.viewport().close_requested()) {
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
                    self.tr("Share display", "Поделиться экраном"),
                    FontId::proportional(17.),
                    crate::theme::rgb(0x1e3050),
                );
                ui.add_space(7.);
                ui.label(
                    RichText::new(self.tr(
                        "Choose the display to share",
                        "Выберите экран для демонстрации",
                    ))
                    .strong(),
                );
                ui.add_space(6.);

                vetrune_ui::frames::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::vertical()
                        .max_height(225.)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for (index, name) in self.names.iter().enumerate() {
                                let selected = self.selected == Some(index);
                                if ui
                                    .selectable_label(
                                        selected,
                                        RichText::new(name).size(15.).strong(),
                                    )
                                    .clicked()
                                {
                                    self.selected = Some(index);
                                }
                            }
                        });
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let can_share = self.selected.is_some() && !self.emitted;
                    if ui
                        .add_enabled(
                            can_share,
                            action_button(
                                crate::theme::palette()
                                    .primary(RichText::new(self.tr("Share", "Поделиться"))),
                            ),
                        )
                        .clicked()
                    {
                        if let Some(index) = self.selected {
                            if let Some(name) = self.names.get(index) {
                                emit(name);
                                self.emitted = true;
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        }
                    }
                    if ui
                        .add(action_button(
                            crate::theme::palette()
                                .secondary(RichText::new(self.tr("Cancel", "Отмена"))),
                        ))
                        .clicked()
                    {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                });
            });
    }
}
