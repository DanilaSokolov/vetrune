use eframe::egui::*;

/// A solid window with a cutout for the live glass layer supplied by the
/// compositor. Matching quarter arcs keep the outer and inner rims concentric.
pub fn sheet(ui: &Ui, side: Rect, body: Color32, classic: bool) {
    let p = ui.painter();
    let outer = ui.max_rect().expand(7.);
    let body = crate::theme::inspect(|t| t.surface).unwrap_or(body);
    let mut mesh = Mesh::default();
    let arc = |r: Rect, radius: f32, k: usize, i: usize| {
        let origin = match k {
            0 => r.left_top() + vec2(radius, radius),
            1 => r.right_top() + vec2(-radius, radius),
            2 => r.right_bottom() - vec2(radius, radius),
            _ => r.left_bottom() + vec2(radius, -radius),
        };
        let theta = std::f32::consts::FRAC_PI_2 * (2. + k as f32 + i as f32 / 14.);
        origin + vec2(theta.cos(), theta.sin()) * radius
    };
    for k in 0..4 {
        for i in 0..=14 {
            mesh.colored_vertex(arc(outer, 24., k, i), body);
            mesh.colored_vertex(arc(side, 19., k, i), body);
        }
    }
    let len = mesh.vertices.len() as u32;
    for a in (0..len).step_by(2) {
        let b = (a + 2) % len;
        mesh.add_triangle(a, b, b + 1);
        mesh.add_triangle(a, b + 1, a + 1);
    }
    p.add(Shape::mesh(mesh));
    let tint = if classic {
        Color32::from_rgb(231, 235, 242)
    } else {
        crate::theme::inspect(|t| t.sidebar)
    };
    p.rect_filled(side, 19, tint);
    for (inset, alpha) in [(2., 6), (1., 10), (0., 17)] {
        p.rect_stroke(
            side.expand(inset),
            19. + inset,
            Stroke::new(1_f32, Color32::from_black_alpha(alpha)),
            StrokeKind::Outside,
        );
    }
    p.rect_stroke(
        side,
        19,
        Stroke::new(1_f32, Color32::from_white_alpha(168)),
        StrokeKind::Inside,
    );
    p.rect_stroke(
        outer,
        24,
        Stroke::new(1_f32, Color32::from_white_alpha(205)),
        StrokeKind::Inside,
    );
    p.rect_stroke(
        outer,
        24,
        Stroke::new(0.7_f32, Color32::from_black_alpha(36)),
        StrokeKind::Inside,
    );
}

pub fn lights(ui: &mut Ui, first: Pos2) {
    let area = Rect::from_center_size(first + vec2(20., 0.), vec2(60., 22.));
    let hover = ui.rect_contains_pointer(area);
    let focused = ui.ctx().input(|i| i.focused);
    for (i, color) in [0xff5f57, 0xffbd2e, 0x28c840].into_iter().enumerate() {
        let c = first + vec2(i as f32 * 20., 0.);
        let hit = ui.interact(
            Rect::from_center_size(c, Vec2::splat(18.)),
            ui.id().with(("traffic", i)),
            Sense::click(),
        );
        let p = ui.painter();
        let color = if focused || hover {
            crate::theme::rgb(color)
        } else {
            Color32::from_black_alpha(44)
        };
        p.circle_filled(
            c,
            6.6,
            if hit.is_pointer_button_down_on() {
                color.gamma_multiply(0.75)
            } else {
                color
            },
        );
        p.circle_stroke(c, 6.35, Stroke::new(0.7_f32, Color32::from_black_alpha(38)));
        if hover {
            let ink = Color32::from_black_alpha(142);
            let line = Stroke::new(1.2_f32, ink);
            if i == 0 {
                for d in [-1., 1.] {
                    let v = vec2(2.6, 2.6 * d);
                    p.line_segment([c - v, c + v], line);
                }
            } else if i == 1 {
                p.line_segment([c - vec2(3.5, 0.), c + vec2(3.5, 0.)], line);
            } else {
                for f in [-1., 1.] {
                    p.add(Shape::convex_polygon(
                        vec![
                            c + vec2(3., 3.) * f,
                            c + vec2(-1.5, 3.) * f,
                            c + vec2(3., -1.5) * f,
                        ],
                        ink,
                        Stroke::NONE,
                    ));
                }
            }
        }
        if hit.clicked() {
            ui.ctx().send_viewport_cmd(match i {
                0 => ViewportCommand::Close,
                1 => ViewportCommand::Minimized(true),
                _ => ViewportCommand::Maximized(
                    !ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false)),
                ),
            });
        }
    }
}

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
