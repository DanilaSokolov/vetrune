use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};

/// Available icon keys in gallery order.
pub const KEYS: &[&str] = &[
    "battery",
    "keyboard",
    "touchpad",
    "shield",
    "fingerprint",
    "wifi",
    "network",
    "bluetooth",
    "brightness",
    "volume",
    "back",
    "forward",
    "up",
    "grid",
    "list",
    "columns",
    "gallery",
    "search",
    "share",
    "more",
    "plus",
    "sidebar",
    "eye",
    "home",
    "downloads",
    "documents",
    "pictures",
    "trash",
    "drive",
    "eject",
    "star",
    "clock",
    "tag",
    "cloud",
    "copy",
    "folder",
    "file",
];

/// Draw one of the small Vetrune glyphs in a square `size` box.
///
/// The artwork is deliberately kept as vector primitives so it remains crisp at
/// both the 1x and retina scales used by the desktop shell.
pub fn draw(p: &Painter, c: Pos2, size: f32, key: &str, color: Color32) {
    let s = (size / 24.0).max(0.05);
    let w = (1.55 * s).max(1.0);
    let stroke = Stroke::new(w, color);
    let soft = Stroke::new(w, color.gamma_multiply(0.72));
    let q = |x: f32, y: f32| point(c, s, x, y);

    match key {
        "network" => {
            for x in [5., 19.] {
                p.line_segment([q(x, 17.), q(x, 12.)], stroke);
                p.line_segment([q(x, 12.), q(12., 12.)], stroke);
                p.circle_filled(q(x, 19.), 3. * s, color);
            }
            p.line_segment([q(12., 6.), q(12., 12.)], stroke);
            p.circle_filled(q(12., 5.), 3. * s, color);
        }
        "eject" => {
            p.add(Shape::convex_polygon(
                vec![q(2., 14.), q(12., 3.), q(22., 14.)],
                color,
                Stroke::NONE,
            ));
            p.rect_filled(Rect::from_min_max(q(2., 17.), q(22., 21.)), 1., color);
        }
        "battery" => {
            p.rect_stroke(
                Rect::from_min_max(q(1., 6.), q(21., 18.)),
                3,
                stroke,
                StrokeKind::Inside,
            );
            p.line_segment([q(23., 10.), q(23., 14.)], stroke);
            p.rect_filled(Rect::from_min_max(q(4., 9.), q(14., 15.)), 1, color);
        }
        "keyboard" => {
            p.rect_stroke(
                Rect::from_min_max(q(0.5, 4.), q(23.5, 20.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
            for row in [8., 12.] {
                for x in [4., 8., 12., 16., 20.] {
                    p.rect_filled(
                        Rect::from_min_max(q(x - 1., row - 1.), q(x + 1., row + 1.)),
                        0.4,
                        color,
                    );
                }
            }
            p.line_segment([q(7., 16.), q(17., 16.)], stroke);
        }
        "touchpad" => {
            p.rect_stroke(
                Rect::from_min_max(q(1., 3.), q(23., 21.)),
                2,
                stroke,
                StrokeKind::Inside,
            );
            p.line_segment([q(2., 15.), q(22., 15.)], stroke);
            p.line_segment([q(12., 15.), q(12., 20.)], stroke);
        }
        "shield" => {
            p.add(Shape::closed_line(
                vec![
                    q(12., 1.5),
                    q(21., 5.),
                    q(20., 13.),
                    q(17., 18.),
                    q(12., 22.),
                    q(7., 18.),
                    q(4., 13.),
                    q(3., 5.),
                ],
                stroke,
            ));
            p.add(Shape::line(
                vec![q(8., 11.), q(11., 14.), q(16., 8.)],
                stroke,
            ));
        }
        "fingerprint" => {
            for (radius, start, end) in [(10., 3.64, 5.84), (7.4, 2.95, 6.61), (4.65, 2.78, 6.76)] {
                let mut points: Vec<_> = (0..=25)
                    .map(|i| {
                        let a = start + (end - start) * i as f32 / 25.;
                        q(12. + radius * a.cos(), 11.7 + radius * a.sin())
                    })
                    .collect();
                if radius < 9. {
                    points.insert(
                        0,
                        q(12. - radius - 1.2, if radius > 6. { 16. } else { 19. }),
                    );
                    points.push(q(12. + radius - 1., if radius > 6. { 18. } else { 21. }));
                }
                p.add(Shape::line(points, stroke));
            }
            p.add(Shape::line(
                vec![q(12., 11.), q(12., 15.), q(11., 19.), q(9., 22.)],
                stroke,
            ));
        }
        "wifi" => {
            for (radius, angle) in [(13., 0.82_f32), (9., 0.80), (5., 0.78)] {
                let pts = (0..=18)
                    .map(|i| {
                        let t = angle * (i as f32 / 9. - 1.);
                        q(12. + radius * t.sin(), 18. - radius * t.cos())
                    })
                    .collect();
                p.add(Shape::line(pts, Stroke::new(2.35 * s, color)));
            }
            p.circle_filled(q(12., 18.), 1.65 * s, color);
        }
        "bluetooth" => {
            p.add(Shape::line(
                vec![
                    q(6., 6.),
                    q(18., 16.),
                    q(12., 22.),
                    q(12., 2.),
                    q(18., 8.),
                    q(6., 18.),
                ],
                Stroke::new(2. * s, color),
            ));
        }
        "brightness" => {
            p.circle_stroke(c, 4.9 * s, stroke);
            for i in 0..8 {
                let t = i as f32 * std::f32::consts::FRAC_PI_4;
                let v = egui::vec2(t.cos(), t.sin()) * s;
                p.line_segment([c + v * 7.5, c + v * 10.], stroke);
            }
        }
        "volume" => {
            p.add(Shape::convex_polygon(
                vec![
                    q(2., 9.),
                    q(6., 9.),
                    q(12., 4.),
                    q(12., 20.),
                    q(6., 15.),
                    q(2., 15.),
                ],
                color,
                Stroke::NONE,
            ));
            for r in [5., 8.5] {
                let pts = (0..=12)
                    .map(|i| {
                        let t = (i as f32 / 6. - 1.) * 0.9;
                        q(13. + r * t.cos(), 12. + r * t.sin())
                    })
                    .collect();
                p.add(Shape::line(pts, stroke));
            }
        }
        "back" => {
            line(p, q(19.0, 12.0), q(5.0, 12.0), stroke);
            line(p, q(5.0, 12.0), q(10.0, 7.0), stroke);
            line(p, q(5.0, 12.0), q(10.0, 17.0), stroke);
        }
        "forward" => {
            line(p, q(5.0, 12.0), q(19.0, 12.0), stroke);
            line(p, q(19.0, 12.0), q(14.0, 7.0), stroke);
            line(p, q(19.0, 12.0), q(14.0, 17.0), stroke);
        }
        "up" => {
            line(p, q(12.0, 19.0), q(12.0, 5.0), stroke);
            line(p, q(12.0, 5.0), q(7.0, 10.0), stroke);
            line(p, q(12.0, 5.0), q(17.0, 10.0), stroke);
        }
        "grid" => {
            for (x, y) in [(4.0, 4.0), (13.0, 4.0), (4.0, 13.0), (13.0, 13.0)] {
                let r = Rect::from_min_max(q(x, y), q(x + 7.0, y + 7.0));
                p.rect_filled(r, 1.8 * s, color);
            }
        }
        "list" => {
            for y in [5.5, 12.0, 18.5] {
                p.circle_filled(q(4.5, y), 1.15 * s, color);
                line(p, q(8.5, y), q(20.0, y), stroke);
            }
        }
        "columns" => {
            for x in [4.0, 10.0, 16.0] {
                let r = Rect::from_min_max(q(x, 4.0), q(x + 4.0, 20.0));
                p.rect_stroke(r, 1.2 * s, stroke, StrokeKind::Inside);
            }
        }
        "gallery" => {
            let r = Rect::from_min_max(q(3.0, 4.0), q(21.0, 20.0));
            p.rect_stroke(r, 2.0 * s, stroke, StrokeKind::Inside);
            p.circle_filled(q(16.5, 8.0), 1.45 * s, color);
            polyline(
                p,
                &[
                    q(4.4, 17.8),
                    q(9.2, 12.6),
                    q(12.0, 15.2),
                    q(15.0, 11.8),
                    q(20.0, 17.8),
                ],
                stroke,
            );
        }
        "search" => {
            p.circle_stroke(q(10.5, 10.5), 5.7 * s, stroke);
            line(p, q(14.8, 14.8), q(20.0, 20.0), stroke);
        }
        "share" => {
            line(p, q(8.0, 12.0), q(16.6, 7.0), stroke);
            line(p, q(8.0, 12.0), q(16.6, 17.0), stroke);
            p.circle_filled(q(6.0, 12.0), 2.35 * s, color);
            p.circle_filled(q(18.0, 6.0), 2.35 * s, color);
            p.circle_filled(q(18.0, 18.0), 2.35 * s, color);
            p.circle_filled(q(6.0, 12.0), 0.85 * s, Color32::TRANSPARENT);
        }
        "more" => {
            for x in [5.0, 12.0, 19.0] {
                p.circle_filled(q(x, 12.0), 1.75 * s, color);
            }
        }
        "plus" => {
            line(p, q(12.0, 4.0), q(12.0, 20.0), stroke);
            line(p, q(4.0, 12.0), q(20.0, 12.0), stroke);
        }
        "sidebar" => {
            let r = Rect::from_min_max(q(3.0, 3.5), q(21.0, 20.5));
            p.rect_stroke(r, 2.2 * s, stroke, StrokeKind::Inside);
            line(p, q(9.0, 4.5), q(9.0, 19.5), stroke);
        }
        "eye" => {
            // A smooth almond made from two shallow arcs, with a quiet pupil.
            polyline(
                p,
                &[
                    q(3.0, 12.0),
                    q(5.4, 8.2),
                    q(8.7, 6.0),
                    q(12.0, 5.2),
                    q(15.3, 6.0),
                    q(18.6, 8.2),
                    q(21.0, 12.0),
                    q(18.6, 15.8),
                    q(15.3, 18.0),
                    q(12.0, 18.8),
                    q(8.7, 18.0),
                    q(5.4, 15.8),
                    q(3.0, 12.0),
                ],
                stroke,
            );
            p.circle_filled(q(12.0, 12.0), 3.0 * s, soft.color);
            p.circle_filled(q(12.0, 12.0), 1.35 * s, color);
        }
        "home" => {
            polyline(p, &[q(3.2, 11.0), q(12.0, 4.0), q(20.8, 11.0)], stroke);
            let r = Rect::from_min_max(q(5.4, 10.0), q(18.6, 20.0));
            p.rect_stroke(r, 1.6 * s, stroke, StrokeKind::Inside);
            let door = Rect::from_min_max(q(10.0, 15.0), q(14.0, 20.0));
            p.rect_stroke(door, 1.0 * s, stroke, StrokeKind::Inside);
        }
        "downloads" => {
            line(p, q(12.0, 3.5), q(12.0, 15.0), stroke);
            line(p, q(12.0, 15.0), q(7.5, 10.5), stroke);
            line(p, q(12.0, 15.0), q(16.5, 10.5), stroke);
            polyline(
                p,
                &[q(4.0, 17.0), q(4.0, 20.0), q(20.0, 20.0), q(20.0, 17.0)],
                stroke,
            );
        }
        "documents" => draw_documents(p, c, s, stroke),
        "pictures" => {
            let r = Rect::from_min_max(q(3.0, 4.0), q(21.0, 20.0));
            p.rect_stroke(r, 2.0 * s, stroke, StrokeKind::Inside);
            p.circle_filled(q(16.7, 8.1), 1.45 * s, color);
            polyline(
                p,
                &[
                    q(4.5, 17.6),
                    q(9.2, 12.4),
                    q(12.6, 15.2),
                    q(15.6, 11.6),
                    q(20.0, 17.6),
                ],
                stroke,
            );
        }
        "trash" => {
            p.rect_stroke(
                Rect::from_min_max(q(6.0, 7.0), q(18.0, 20.0)),
                1.8 * s,
                stroke,
                StrokeKind::Inside,
            );
            line(p, q(4.0, 7.0), q(20.0, 7.0), stroke);
            line(p, q(9.0, 4.0), q(15.0, 4.0), stroke);
            line(p, q(9.5, 10.5), q(9.5, 17.0), soft);
            line(p, q(14.5, 10.5), q(14.5, 17.0), soft);
        }
        "drive" => {
            polyline(
                p,
                &[
                    q(8.0, 4.0),
                    q(16.0, 4.0),
                    q(21.0, 18.5),
                    q(3.0, 18.5),
                    q(8.0, 4.0),
                ],
                stroke,
            );
            line(p, q(5.0, 14.5), q(19.0, 14.5), soft);
            p.circle_filled(q(7.0, 17.0), 1.0 * s, color);
            p.circle_filled(q(17.0, 17.0), 1.0 * s, color);
        }
        "star" => {
            let mut points = Vec::with_capacity(10);
            for i in 0..10 {
                let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let radius = if i % 2 == 0 { 8.7 } else { 4.0 };
                points.push(q(12.0 + angle.cos() * radius, 12.0 + angle.sin() * radius));
            }
            p.add(Shape::convex_polygon(points, Color32::TRANSPARENT, stroke));
        }
        "clock" => {
            p.circle_stroke(q(12.0, 12.0), 8.1 * s, stroke);
            line(p, q(12.0, 7.0), q(12.0, 12.0), stroke);
            line(p, q(12.0, 12.0), q(16.0, 14.5), stroke);
        }
        "tag" => {
            let points = vec![
                q(3.5, 6.0),
                q(13.0, 4.0),
                q(20.5, 11.5),
                q(12.0, 20.0),
                q(4.5, 12.5),
            ];
            p.add(Shape::convex_polygon(points, Color32::TRANSPARENT, stroke));
            p.circle_stroke(q(8.0, 8.5), 1.35 * s, stroke);
        }
        "cloud" => {
            polyline(
                p,
                &[
                    q(6.0, 18.0),
                    q(4.4, 16.5),
                    q(4.4, 13.8),
                    q(6.1, 11.5),
                    q(8.7, 10.9),
                    q(10.0, 7.0),
                    q(13.0, 5.0),
                    q(16.3, 5.4),
                    q(18.4, 8.2),
                    q(18.6, 10.8),
                    q(20.3, 11.7),
                    q(20.5, 14.7),
                    q(18.4, 17.8),
                    q(6.0, 18.0),
                ],
                stroke,
            );
        }
        "copy" => {
            p.rect_stroke(
                Rect::from_min_max(q(7.0, 3.5), q(19.5, 17.0)),
                1.7 * s,
                stroke,
                StrokeKind::Inside,
            );
            p.rect_stroke(
                Rect::from_min_max(q(4.5, 7.0), q(17.0, 20.5)),
                1.7 * s,
                soft,
                StrokeKind::Inside,
            );
        }
        "folder" => draw_folder(p, c, s),
        "file" => draw_file(p, c, s),
        _ => {}
    }
}

fn point(c: Pos2, s: f32, x: f32, y: f32) -> Pos2 {
    Pos2::new(c.x + (x - 12.0) * s, c.y + (y - 12.0) * s)
}

fn line(p: &Painter, a: Pos2, b: Pos2, stroke: Stroke) {
    p.line_segment([a, b], stroke);
}

fn polyline(p: &Painter, points: &[Pos2], stroke: Stroke) {
    p.add(Shape::line(points.to_vec(), stroke));
}

fn draw_documents(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    let back = Rect::from_min_max(q(4.0, 5.0), q(16.5, 18.5));
    p.rect_stroke(back, 1.4 * s, stroke, StrokeKind::Inside);
    let front = Rect::from_min_max(q(7.5, 3.5), q(20.0, 17.0));
    p.rect_stroke(front, 1.4 * s, stroke, StrokeKind::Inside);
    line(p, q(10.0, 8.0), q(17.0, 8.0), stroke);
    line(p, q(10.0, 11.5), q(17.0, 11.5), stroke);
}

fn draw_folder(p: &Painter, c: Pos2, s: f32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    let edge = Stroke::new((1.0 * s).max(0.8), Color32::from_rgb(28, 93, 188));

    // Tab first, then the body: this is the familiar Finder silhouette.
    p.rect_filled(
        Rect::from_min_max(q(3.0, 4.8), q(10.7, 9.5)),
        2.4 * s,
        Color32::from_rgb(71, 166, 255),
    );
    let body = Rect::from_min_max(q(2.5, 6.4), q(21.5, 19.4));
    p.rect_filled(body, 3.0 * s, Color32::from_rgb(35, 126, 235));

    // Two broad color bands give a restrained vertical blue gradient.
    p.rect_filled(
        Rect::from_min_max(q(3.0, 7.0), q(21.0, 12.8)),
        2.2 * s,
        Color32::from_rgb(88, 183, 255),
    );
    p.rect_filled(
        Rect::from_min_max(q(3.0, 12.0), q(21.0, 18.8)),
        2.2 * s,
        Color32::from_rgb(32, 112, 220),
    );
    p.rect_stroke(body, 3.0 * s, edge, StrokeKind::Inside);
    p.add(Shape::line(
        vec![q(4.2, 8.2), q(19.5, 8.2)],
        Stroke::new((0.8 * s).max(0.7), Color32::from_white_alpha(110)),
    ));
    p.add(Shape::line(
        vec![q(5.0, 10.0), q(17.0, 10.0)],
        Stroke::new((0.7 * s).max(0.6), Color32::from_white_alpha(62)),
    ));
}

fn draw_file(p: &Painter, c: Pos2, s: f32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    let outline = Stroke::new((1.1 * s).max(0.8), Color32::from_rgb(177, 190, 210));
    let body = vec![
        q(5.0, 3.0),
        q(14.5, 3.0),
        q(19.0, 7.5),
        q(19.0, 21.0),
        q(5.0, 21.0),
    ];
    p.add(Shape::convex_polygon(
        body,
        Color32::from_rgb(250, 252, 255),
        outline,
    ));
    // Folded upper-right corner, with a cool gray underside and white face.
    p.add(Shape::convex_polygon(
        vec![q(14.5, 3.2), q(14.5, 7.6), q(18.8, 7.6)],
        Color32::from_rgb(215, 224, 237),
        Stroke::NONE,
    ));
    line(p, q(14.5, 3.4), q(14.5, 7.5), outline);
    line(p, q(14.5, 7.5), q(18.5, 7.5), outline);
    let faint = Stroke::new((0.9 * s).max(0.7), Color32::from_rgb(170, 184, 204));
    line(p, q(8.0, 12.0), q(16.0, 12.0), faint);
    line(p, q(8.0, 15.5), q(16.0, 15.5), faint);
}
