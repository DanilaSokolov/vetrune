use eframe::egui::*;

pub fn icon() -> IconData {
    let image = image::load_from_memory(include_bytes!("vetrune.png"))
        .expect("Vetrune icon")
        .into_rgba8();
    IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    }
}

pub fn draw(p: &Painter, center: Pos2, size: f32) {
    let key = Id::new("vetrune-logo");
    let cached = p.ctx().data_mut(|d| d.get_temp::<TextureHandle>(key));
    let tex = cached.unwrap_or_else(|| {
        let icon = icon();
        let pixels = ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        let tex = p
            .ctx()
            .load_texture("vetrune", pixels, TextureOptions::LINEAR);
        p.ctx().data_mut(|d| d.insert_temp(key, tex.clone()));
        tex
    });
    p.image(
        tex.id(),
        Rect::from_center_size(center, Vec2::splat(size)),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
}
