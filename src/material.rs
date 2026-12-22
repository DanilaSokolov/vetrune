use eframe::egui::*;

// Bake the dock's optical displacement once per wallpaper,
// then stretch the middle portion as the magnification wave changes its width.
pub fn dock_texture(ctx: &Context, back: &[Color32]) -> TextureHandle {
    let (width, height) = crate::display::size();
    let scale = crate::display::scale();
    let (w, h) = ((504. * scale) as usize, (88. * scale) as usize);
    let mut out = Vec::with_capacity(w * h);
    let dist = |x: f32, y: f32| {
        let q = vec2(x.abs() - 223., y.abs() - 15.);
        q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.) - 29.
    };
    for j in 0..h {
        for i in 0..w {
            let x = (i as f32 + 0.5) / scale - 252.;
            let y = (j as f32 + 0.5) / scale - 44.;
            let d = dist(x, y);
            if d > 0.5 {
                out.push(Color32::TRANSPARENT);
                continue;
            }
            let n = vec2(dist(x + 0.3, y) - d, dist(x, y + 0.3) - d).normalized();
            let edge = (d / 8.).exp();
            let sample = vec2(
                width as f32 * 0.5 + x * scale,
                height as f32 + (y - 56.) * scale,
            ) - n * edge * 24. * scale;
            let light = n.dot(vec2(-0.56, -0.83));
            let shine = 0.34 * light.abs().powf(2.8) * (-(d + 1.).abs() * 1.3).exp()
                + 0.10 * light * edge
                + 0.07 * (-(d + 5.).abs() * 0.5).exp();
            let mut c = [0u8; 3];
            for channel in 0..3 {
                let mut s = 0.;
                for dy in -2..=2 {
                    for dx in -2..=2 {
                        let v = sample + vec2(dx as f32, dy as f32) * 4.;
                        let index =
                            (v.y as usize).min(height - 1) * width + (v.x as usize).min(width - 1);
                        s += back[index].to_array()[channel] as f32;
                    }
                }
                c[channel] = (s / 25. * 0.73 + 255. * (0.24 + shine * 0.78 - y * 0.0011)) as u8;
            }
            out.push(Color32::from_rgba_unmultiplied(
                c[0],
                c[1],
                c[2],
                ((0.5 - d) * 255.) as u8,
            ));
        }
    }
    ctx.load_texture(
        "Refractive shelf",
        ColorImage::new([w, h], out),
        TextureOptions::LINEAR,
    )
}
pub fn dock(p: &Painter, r: Rect, t: &TextureHandle, classic: bool, hover: Option<Pos2>) {
    let radius = if classic { 17 } else { 29 };
    let shadow = epaint::Shadow {
        offset: [0, 5],
        blur: 19,
        spread: 1,
        color: Color32::from_black_alpha(68),
    };
    p.add(shadow.as_shape(r, CornerRadius::same(radius)));
    if classic {
        p.rect_filled(r, radius, Color32::from_white_alpha(219));
    } else {
        let xs = [r.left(), r.left() + 38., r.right() - 38., r.right()];
        let uv = [0., 38. / 504., 466. / 504., 1.];
        for i in 0..3 {
            p.image(
                t.id(),
                Rect::from_min_max(pos2(xs[i], r.top()), pos2(xs[i + 1], r.bottom())),
                Rect::from_min_max(pos2(uv[i], 0.), pos2(uv[i + 1], 1.)),
                Color32::WHITE,
            );
        }
    }
    if !classic {
        p.rect_stroke(
            r.shrink(1.3),
            radius - 1,
            Stroke::new(1_f32, Color32::from_black_alpha(21)),
            StrokeKind::Inside,
        );
        p.rect_stroke(
            r.shrink(2.3),
            radius - 2,
            Stroke::new(1_f32, Color32::from_white_alpha(25)),
            StrokeKind::Inside,
        );
    }
    p.rect_filled(r, radius, crate::theme::inspect(|t| t.dock));
    p.rect_stroke(
        r,
        radius,
        Stroke::new(1_f32, Color32::from_white_alpha(153)),
        StrokeKind::Inside,
    );
    if let Some(pt) = hover.filter(|pt| r.expand(30.).contains(*pt)) {
        let x = pt.x.clamp(r.left() + 36., r.right() - 36.);
        for j in -12i32..12 {
            let start = pos2(x + 3. * j as f32, r.top() + 0.7);
            p.line_segment(
                [start, start + vec2(3., 0.)],
                Stroke::new(
                    1.4_f32,
                    Color32::from_white_alpha((12i32 - j.abs()) as u8 * 14),
                ),
            );
        }
    }
}
