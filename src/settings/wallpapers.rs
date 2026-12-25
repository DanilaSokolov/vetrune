use super::Config;
use eframe::egui::*;
use std::collections::{HashMap, hash_map::Entry};

const VETRUNE: [usize; 4] = [0, 1, 2, 3];
const FIRST_NEW: usize = 5;
const PER_CATEGORY: usize = 5;

pub(super) fn tab_for_wallpaper(id: usize) -> usize {
    if id < FIRST_NEW {
        0
    } else {
        1 + ((id - FIRST_NEW) / PER_CATEGORY).min(crate::wallpapers::CATEGORIES.len() - 1)
    }
}

fn visible_ids(
    ctx: &Context,
    category: usize,
    cache: &mut HashMap<usize, Option<TextureHandle>>,
) -> Vec<usize> {
    let visible = if category == 0 {
        let mut ids = VETRUNE.to_vec();
        // ID 4 is reserved for a custom theme wallpaper.  The thumbnail API
        // returns None when that optional asset is not installed.
        if texture(ctx, cache, 4).is_some() {
            ids.push(4);
        }
        ids
    } else {
        let selected = FIRST_NEW + (category - 1) * PER_CATEGORY;
        (selected..selected + PER_CATEGORY).collect::<Vec<_>>()
    };
    cache.retain(|id, _| visible.contains(id) || (category == 0 && *id == 4));

    visible
}

/// A single row in Appearance. The dedicated page shares the same selection,
/// category, preview cache and keyboard-accessible tiles.
pub(super) fn strip(
    ui: &mut Ui,
    cfg: &mut Config,
    scale: f32,
    category: &mut usize,
    cache: &mut HashMap<usize, Option<TextureHandle>>,
) {
    use crate::i18n::tr;
    let name = |index: usize| {
        if index == 0 {
            "Vetrune"
        } else {
            tr(crate::wallpapers::CATEGORIES[index - 1])
        }
    };
    ui.horizontal(|ui| {
        ui.strong(tr("Wallpapers"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ComboBox::from_id_salt("appearance-wallpaper-category")
                .selected_text(name(*category))
                .width(192. * scale)
                .show_ui(ui, |ui| {
                    for index in 0..=crate::wallpapers::CATEGORIES.len() {
                        ui.selectable_value(category, index, name(index));
                    }
                });
        });
    });
    ui.add_space(9. * scale);
    let ids = visible_ids(ui.ctx(), *category, cache);
    let gap = 8. * scale;
    let width = ((ui.available_width() + gap) / ids.len() as f32 - gap).min(192. * scale);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for id in ids {
            tile(
                ui,
                id,
                cfg,
                scale,
                cache,
                vec2(width, width * 9. / 16.),
                true,
            );
        }
    });
    ui.add_space(5. * scale);
    ui.small(crate::wallpapers::title(cfg.wallpaper));
}

/// Draw the responsive wallpaper gallery used by the dedicated Settings pane.
///
/// The thumbnail cache is intentionally owned by the Settings window.  A
/// category change drops thumbnails from the previous page, while a repaint of
/// the current page never decodes the same image twice.
pub(super) fn show(
    ui: &mut Ui,
    cfg: &mut Config,
    scale: f32,
    category: &mut usize,
    cache: &mut HashMap<usize, Option<TextureHandle>>,
) {
    let categories = crate::wallpapers::CATEGORIES;
    ScrollArea::vertical()
        .id_salt("wallpaper-gallery")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            vetrune_ui::frames::card().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(7. * scale, 7. * scale);
                    let active_label = crate::i18n::tr("Vetrune");
                    let active = *category == 0;
                    if ui.selectable_label(active, active_label).clicked() {
                        *category = 0;
                    }
                    for (index, key) in categories.iter().enumerate() {
                        let index = index + 1;
                        let active = *category == index;
                        let response = ui.selectable_label(active, crate::i18n::tr(key));
                        if response.clicked() {
                            *category = index;
                        }
                    }
                });

                ui.add_space(13. * scale);
                let heading = if *category == 0 {
                    crate::i18n::tr("Vetrune")
                } else {
                    crate::i18n::tr(categories[*category - 1])
                };
                ui.strong(heading);
                ui.add_space(7. * scale);
                let visible = visible_ids(ui.ctx(), *category, cache);
                grid(ui, &visible, cfg, scale, cache);
            });
        });
}

fn grid(
    ui: &mut Ui,
    ids: &[usize],
    cfg: &mut Config,
    scale: f32,
    cache: &mut HashMap<usize, Option<TextureHandle>>,
) {
    let gap = (12. * scale).round();
    let min_width = if ids.len() == 5 { 137. } else { 180. } * scale;
    let fit = ((ui.available_width() + gap) / (min_width + gap)).floor() as usize;
    let columns = match ids.len() {
        5 if fit >= 5 && ui.available_width() >= 1040. * scale => 5,
        5 => fit.clamp(1, 3),
        _ if fit == 3 => 2,
        _ => fit.clamp(1, 4),
    };
    let width = ((ui.available_width() - gap * (columns.saturating_sub(1)) as f32)
        / columns as f32)
        .max(120.);
    let height = width * 9. / 16.;

    for row in ids.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &id in row {
                tile(ui, id, cfg, scale, cache, vec2(width, height), false);
            }
        });
        ui.add_space(gap);
    }
}

fn tile(
    ui: &mut Ui,
    id: usize,
    cfg: &mut Config,
    scale: f32,
    cache: &mut HashMap<usize, Option<TextureHandle>>,
    image_size: Vec2,
    compact: bool,
) {
    let tile_size = vec2(
        image_size.x,
        image_size.y + if compact { 0. } else { 35. * scale },
    );
    let (rect, response) = ui.allocate_exact_size(tile_size, Sense::click());
    let selected = cfg.wallpaper == id;
    let hovered = response.hovered();
    let focused = response.has_focus();
    let p = ui.painter();
    let thumb = Rect::from_min_size(rect.min, image_size);
    p.rect_filled(
        rect,
        13,
        Color32::from_white_alpha(if hovered { 255 } else { 224 }),
    );

    if let Some(texture) = texture(ui.ctx(), cache, id) {
        Image::new((texture.id(), thumb.size()))
            .corner_radius(11)
            .paint_at(ui, thumb);
    } else {
        p.rect_filled(thumb, 11, Color32::from_gray(218));
        p.text(
            thumb.center(),
            Align2::CENTER_CENTER,
            "—",
            FontId::proportional(22. * scale),
            Color32::from_gray(120),
        );
    }
    p.rect_stroke(
        thumb,
        11,
        Stroke::new(1_f32, Color32::from_black_alpha(18)),
        StrokeKind::Inside,
    );
    if hovered {
        p.rect_filled(thumb, 11, Color32::from_white_alpha(22));
    }
    if selected {
        p.rect_stroke(
            rect.shrink(1.),
            13,
            Stroke::new(2.2_f32, crate::theme::accent()),
            StrokeKind::Outside,
        );
        let radius = if compact { 8. } else { 11. };
        let center = thumb.right_top() + vec2(-1., 1.) * (radius + 5.);
        p.circle_filled(center, radius, crate::theme::accent());
        let ink = Color32::WHITE;
        p.line_segment(
            [center + vec2(-5., 0.), center + vec2(-1., 4.)],
            Stroke::new(1.8_f32, ink),
        );
        p.line_segment(
            [center + vec2(-1., 4.), center + vec2(6., -5.)],
            Stroke::new(1.8_f32, ink),
        );
    } else if focused {
        p.rect_stroke(
            rect.shrink(1.),
            13,
            Stroke::new(1.5_f32, crate::theme::accent()),
            StrokeKind::Outside,
        );
    }

    let label = crate::wallpapers::title(id);
    if compact {
        response.clone().on_hover_text(label);
    } else {
        let font = FontId::proportional(13. * scale);
        let text = p.layout_no_wrap(label.into(), font.clone(), ui.visuals().text_color());
        let fit = ((rect.width() - 14.) / text.size().x).min(1.);
        p.text(
            rect.center_bottom() - vec2(0., 17. * scale),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(font.size * fit),
            ui.visuals().text_color(),
        );
    }
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            crate::wallpapers::title(id),
        )
    });
    if response.clicked() && cache.get(&id).is_some_and(Option::is_some) {
        cfg.wallpaper = id;
    }
}

pub(super) fn texture(
    ctx: &Context,
    cache: &mut HashMap<usize, Option<TextureHandle>>,
    id: usize,
) -> Option<TextureHandle> {
    match cache.entry(id) {
        Entry::Occupied(entry) => entry.get().clone(),
        Entry::Vacant(entry) => {
            let image = crate::wallpapers::thumbnail(id);
            let texture = image.map(|image| {
                ctx.load_texture(
                    format!("settings-wallpaper-{id}"),
                    image,
                    TextureOptions::LINEAR,
                )
            });
            entry.insert(texture.clone());
            texture
        }
    }
}
