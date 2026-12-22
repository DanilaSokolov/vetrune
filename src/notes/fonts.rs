//! Extra text faces are scoped to the Notes egui context, including theme reloads.
use crate::{i18n::tr, preferences, theme};
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path, process::Command, sync::Arc};

const CONFIG: &str = "notes-typography";
const MONO: &str = "mono";
type Faces = Arc<BTreeMap<String, Arc<FontData>>>;

fn faces_id() -> Id {
    Id::new("notes.fonts")
}

pub(super) fn prepare(ctx: &Context) {
    let Ok(out) = Command::new("fc-list")
        .args([":lang=ru", "-f", "%{family[0]}\t%{style[0]}\t%{file}\n"])
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let list = String::from_utf8_lossy(&out.stdout);
    let mut candidates = list
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let (name, style, file) = (fields.next()?, fields.next()?, fields.next()?);
            (!name.is_empty()
                && name != MONO
                && matches!(style, "Regular" | "Book" | "Roman")
                && (file.ends_with(".ttf") || file.ends_with(".otf")))
            .then_some((name, Path::new(file)))
        })
        .collect::<Vec<_>>();
    candidates.sort_unstable();
    let mut faces = BTreeMap::new();
    let mut budget = 12 * 1024 * 1024;
    for (name, path) in candidates {
        if faces.len() == 12 {
            break;
        }
        if faces.contains_key(name)
            || !fs::metadata(path).is_ok_and(|m| m.len() <= budget.min(3 * 1024 * 1024))
        {
            continue;
        }
        if let Some(asset) = theme::load_asset(path, &['A', 'a', 'Я', 'я']) {
            budget = budget.saturating_sub(asset.bytes.len() as u64);
            let mut data = FontData::from_owned(asset.bytes);
            data.index = asset.index;
            faces.insert(name.to_owned(), Arc::new(data));
        }
    }
    ctx.data_mut(|d| d.insert_temp(faces_id(), Arc::new(faces)));
}

fn family(name: &str) -> FontFamily {
    match name {
        "" => FontFamily::Proportional,
        MONO => FontFamily::Monospace,
        _ => FontFamily::Name(format!("notes/{name}").into()),
    }
}

pub(crate) fn extend(ctx: &Context, definitions: &mut FontDefinitions) {
    let Some(faces) = ctx.data(|d| d.get_temp::<Faces>(faces_id())) else {
        return;
    };
    for (name, data) in faces.iter() {
        let key = format!("notes/{name}");
        definitions.font_data.insert(key.clone(), data.clone());
        let mut stack = definitions.families[&FontFamily::Proportional].clone();
        stack.insert(0, key);
        definitions.families.insert(family(name), stack);
    }
}

#[derive(Serialize, Deserialize, PartialEq, Clone)]
pub(super) struct Typography {
    face: String,
    size: u8,
}

impl Default for Typography {
    fn default() -> Self {
        Self {
            face: String::new(),
            size: 16,
        }
    }
}

impl Typography {
    pub(super) fn load(ctx: &Context) -> Self {
        let mut t: Self = fs::read(preferences::path(CONFIG))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        t.size = t.size.clamp(12, 26);
        if t.face != MONO
            && !ctx.data(|d| {
                d.get_temp::<Faces>(faces_id())
                    .is_some_and(|f| f.contains_key(&t.face))
            })
        {
            t.face.clear();
        }
        t
    }

    pub(super) fn font(&self, title: bool) -> FontId {
        FontId::new(
            f32::from(self.size) + if title { 8. } else { 0. },
            family(&self.face),
        )
    }

    pub(super) fn menu(&mut self, ui: &mut Ui, center: Pos2) -> std::io::Result<()> {
        let rect = Rect::from_center_size(center, vec2(36., 32.));
        let button = ui
            .put(
                rect,
                Button::new(RichText::new("Aa").size(17.)).frame(false),
            )
            .on_hover_text(tr("Note font"));
        let before = self.clone();
        Popup::menu(&button)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(224.)
            .frame(vetrune_ui::frames::menu())
            .show(|ui| {
                ui.set_width(224.);
                ui.horizontal(|ui| {
                    ui.label(tr("Font size"));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(self.size < 26, Button::new("+")).clicked() {
                            self.size += 1;
                        }
                        ui.label(self.size.to_string());
                        if ui.add_enabled(self.size > 12, Button::new("−")).clicked() {
                            self.size -= 1;
                        }
                    });
                });
                ui.separator();
                let faces = ui
                    .ctx()
                    .data(|d| d.get_temp::<Faces>(faces_id()))
                    .unwrap_or_default();
                ScrollArea::vertical().max_height(228.).show(ui, |ui| {
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        for (key, label) in [("", tr("System font")), (MONO, tr("Monospace"))]
                            .into_iter()
                            .chain(faces.keys().map(|s| (s.as_str(), s.as_str())))
                        {
                            let sample = RichText::new(label).font(FontId::new(15., family(key)));
                            if ui
                                .add(Button::selectable(self.face == key, sample).truncate())
                                .clicked()
                            {
                                self.face = key.to_owned();
                                ui.close();
                            }
                        }
                    });
                });
            });
        if *self != before {
            preferences::write(CONFIG, &serde_json::to_vec(&self)?)?;
        }
        Ok(())
    }
}
