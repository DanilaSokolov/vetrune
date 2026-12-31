//! Explicit shortcuts to confirmed DRM layouts. The compositor remains the
//! only writer of the active configuration and owns the preview timeout.
use crate::{
    i18n::tr,
    monitors::{self, Monitor, Snapshot},
    preferences, screens,
};
use eframe::egui::*;
use std::{fs, io};

const SLOTS: [(&str, &str); 2] = [("work", "display.work"), ("game", "display.game")];

#[derive(Default)]
pub(super) struct Profiles {
    watch: crate::watch::Watch,
    saved: [Option<Vec<Monitor>>; 2],
    replace: Option<(usize, u64)>,
    notice: Option<&'static str>,
}

fn supported(layout: &[Monitor], connected: &[Monitor]) -> bool {
    layout.len() == connected.len()
        && monitors::valid(layout)
        && layout.iter().all(|item| {
            connected.iter().any(|live| {
                item.name == live.name
                    && live.modes.contains(&item.mode)
                    && (!item.vrr || live.vrr_capable)
                    && (!item.automatic
                        || live.recommended.is_some_and(|mode| {
                            (mode.width, mode.height) == (item.mode.width, item.mode.height)
                        }))
            })
        })
}

fn save(name: &str, layout: &[Monitor]) -> io::Result<()> {
    preferences::write(name, &serde_json::to_vec(layout)?)
}

impl Profiles {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        snap: &Snapshot,
        client: &mut screens::Client,
        edit: bool,
    ) {
        let current = monitors::compact(&snap.outputs);
        if !monitors::valid(&current) {
            return;
        }
        let set = monitors::profile_filename(&current);
        let files = SLOTS.map(|(slot, _)| format!("{slot}-{set}"));
        let paths = files.each_ref().map(|file| preferences::path(file));
        if self.watch.update(ui.ctx(), &paths) {
            self.replace = None;
            self.saved = paths.map(|path| {
                fs::read(path)
                    .ok()
                    .and_then(|data| serde_json::from_slice(&data).ok())
            });
        }
        if !edit && self.saved.iter().all(Option::is_none) {
            return;
        }
        let mut save_slot = None;
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("display.profiles"));
            for (i, (_, label)) in SLOTS.iter().enumerate() {
                let Some(layout) = &self.saved[i] else {
                    continue;
                };
                let selected = *layout == current;
                let available = supported(layout, &snap.outputs);
                let button = ui.add_enabled(available, Button::new(tr(label)).selected(selected));
                if !available {
                    button.on_disabled_hover_text(tr("display.unavailable"));
                } else if !selected && button.clicked() {
                    self.notice = None;
                    self.replace = None;
                    client.apply(snap.generation, layout.clone());
                }
            }
            if edit {
                ui.menu_button(tr("display.save_as"), |ui| {
                    for (i, (_, label)) in SLOTS.iter().enumerate() {
                        if ui.button(tr(label)).clicked() {
                            self.notice = None;
                            if self.saved[i].is_some() {
                                self.replace = Some((i, snap.generation));
                            } else {
                                save_slot = Some(i);
                            }
                            ui.close();
                        }
                    }
                });
            }
        });
        if edit && let Some((i, generation)) = self.replace {
            if generation != snap.generation {
                self.replace = None;
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{} · {}", tr(SLOTS[i].1), tr("display.replace")));
                    if ui.button(tr("Save")).clicked() {
                        save_slot = Some(i);
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        self.replace = None;
                    }
                });
            }
        }
        if let Some(i) = save_slot {
            self.replace = None;
            self.notice = Some(match save(&files[i], &current) {
                Ok(()) => {
                    self.saved[i] = Some(current);
                    "display.saved"
                }
                Err(_) => "Could not save display arrangement.",
            });
        }
        if edit {
            ui.weak(tr(self.notice.unwrap_or("display.profile_hint")));
        }
    }
}
