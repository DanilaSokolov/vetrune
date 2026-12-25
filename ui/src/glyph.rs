use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};

mod actions;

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
    // Hardware and connectivity gallery.
    "cpu",
    "fan",
    "thermometer",
    "printer",
    "charging",
    "gpu",
    "mouse",
    "usb",
    "monitor",
    "camera",
    "microphone",
    "headphones",
    "ethernet",
    "router",
    "disk",
    "power",
    "lock",
    "unlock",
    "refresh",
    "settings",
    "check",
    "close",
    "play",
    "pause",
    "stop",
    "terminal",
    "code",
    "package",
    "info",
    "warning",
    "error",
    // Action and application glyphs from the companion module.
    "cut",
    "paste",
    "edit",
    "undo",
    "redo",
    "save",
    "bell",
    "mail",
    "calendar",
    "send",
    "print",
    "zoom_in",
    "zoom_out",
    "fullscreen",
    "minimize",
    "maximize",
    "open_in_new",
    "link",
    "filter",
    "sort",
    "menu",
    "select_all",
    "duplicate",
    "add",
    "remove",
    "record",
    "skip_back",
    "skip_forward",
    "next",
    "previous",
    "mute",
    "repeat",
    "shuffle",
    "bookmark",
    "help",
    "browser",
    "calculator",
    "notes",
    "store",
    "text_editor",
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
        "cpu" => draw_cpu(p, c, s, stroke, color),
        "fan" => draw_fan(p, c, s, stroke, color),
        "thermometer" => draw_thermometer(p, c, s, stroke, color),
        "printer" => draw_printer(p, c, s, stroke),
        "charging" => draw_charging(p, c, s, stroke, color),
        "gpu" => draw_gpu(p, c, s, stroke),
        "mouse" => draw_mouse(p, c, s, stroke),
        "usb" => draw_usb(p, c, s, stroke),
        "monitor" => draw_monitor(p, c, s, stroke),
        "camera" => draw_camera(p, c, s, stroke),
        "microphone" => draw_microphone(p, c, s, stroke),
        "headphones" => draw_headphones(p, c, s, stroke),
        "ethernet" => draw_ethernet(p, c, s, stroke),
        "router" => draw_router(p, c, s, stroke),
        "disk" => draw_disk(p, c, s, stroke),
        "power" => draw_power(p, c, s, stroke),
        "lock" => draw_lock(p, c, s, stroke, true),
        "unlock" => draw_lock(p, c, s, stroke, false),
        "refresh" => draw_refresh(p, c, s, stroke),
        "settings" => draw_settings(p, c, s, stroke, color),
        "check" => draw_check(p, c, s, stroke),
        "close" => draw_close(p, c, s, stroke),
        "error" => {
            p.circle_stroke(c, 10. * s, stroke);
            draw_close(p, c, 0.6 * s, stroke);
        }
        "play" => draw_play(p, c, s, color),
        "pause" => draw_pause(p, c, s, color),
        "stop" => draw_stop(p, c, s, color),
        "terminal" => draw_terminal(p, c, s, stroke),
        "code" => draw_code(p, c, s, stroke),
        "package" => draw_package(p, c, s, stroke),
        "info" => draw_info(p, c, s, stroke, color),
        "warning" => draw_warning(p, c, s, stroke),
        _ => actions::draw(p, c, size, key, color),
    }
}

fn point(c: Pos2, s: f32, x: f32, y: f32) -> Pos2 {
    Pos2::new(c.x + (x - 12.0) * s, c.y + (y - 12.0) * s)
}

fn draw_cpu(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    let body = Rect::from_min_max(q(5., 5.), q(19., 19.));
    p.rect_stroke(body, 2.2 * s, stroke, StrokeKind::Inside);
    p.rect_filled(Rect::from_min_max(q(9., 9.), q(15., 15.)), 1.1 * s, color);
    for x in [7., 12., 17.] {
        line(p, q(x, 2.5), q(x, 5.), stroke);
        line(p, q(x, 19.), q(x, 21.5), stroke);
    }
    for y in [7., 12., 17.] {
        line(p, q(2.5, y), q(5., y), stroke);
        line(p, q(19., y), q(21.5, y), stroke);
    }
}

fn draw_fan(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    p.circle_stroke(c, 9.7 * s, stroke);
    p.circle_filled(c, 1.45 * s, color);
    for i in 0..5 {
        let a = i as f32 * std::f32::consts::TAU / 5.;
        let radial = egui::vec2(a.cos(), a.sin()) * s;
        let tangent = radial.rot90();
        let blade = |x, y| c + radial * x + tangent * y;
        p.add(Shape::convex_polygon(
            vec![
                blade(2., 0.),
                blade(5., -2.2),
                blade(7., -2.),
                blade(7.8, 0.),
                blade(7., 2.5),
                blade(4., 1.2),
            ],
            color,
            Stroke::NONE,
        ));
    }
}

fn draw_thermometer(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    p.circle_filled(qpoint(c, s, 12., 18.), 4.1 * s, color);
    p.rect_stroke(
        Rect::from_min_max(qpoint(c, s, 9.4, 4.), qpoint(c, s, 14.6, 18.)),
        2.6 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.line_segment([qpoint(c, s, 12., 8.), qpoint(c, s, 12., 18.)], stroke);
    for y in [7., 10., 13.] {
        line(p, qpoint(c, s, 16., y), qpoint(c, s, 18., y), stroke);
    }
}

fn draw_printer(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(4., 8.), q(20., 17.)),
        2. * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_stroke(
        Rect::from_min_max(q(7., 3.), q(17., 10.)),
        1.4 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_stroke(
        Rect::from_min_max(q(7., 14.), q(17., 21.)),
        1.4 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.circle_filled(q(17., 12.), 1. * s, stroke.color);
}

fn draw_charging(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    p.rect_stroke(
        Rect::from_min_max(qpoint(c, s, 2., 6.), qpoint(c, s, 20., 18.)),
        2.5 * s,
        stroke,
        StrokeKind::Inside,
    );
    line(p, qpoint(c, s, 22., 10.), qpoint(c, s, 22., 14.), stroke);
    p.add(Shape::convex_polygon(
        vec![
            qpoint(c, s, 13., 3.),
            qpoint(c, s, 7.5, 13.),
            qpoint(c, s, 11.5, 13.),
            qpoint(c, s, 9., 21.),
            qpoint(c, s, 17., 10.),
            qpoint(c, s, 13., 10.),
        ],
        color,
        Stroke::NONE,
    ));
}

fn draw_gpu(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(3., 4.), q(19., 20.)),
        2. * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_stroke(
        Rect::from_min_max(q(7., 8.), q(15., 16.)),
        1.2 * s,
        stroke,
        StrokeKind::Inside,
    );
    for y in [7., 17.] {
        line(p, q(20., y), q(22., y), stroke);
    }
    for x in [7., 17.] {
        line(p, q(x, 2.), q(x, 4.), stroke);
    }
    line(p, q(3., 12.), q(1.5, 12.), stroke);
}

fn draw_mouse(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::closed_line(
        vec![
            q(12., 3.),
            q(18., 8.),
            q(18., 16.),
            q(14., 21.),
            q(10., 21.),
            q(6., 16.),
            q(6., 8.),
            q(12., 3.),
        ],
        stroke,
    ));
    line(p, q(12., 4.), q(12., 11.), stroke);
    p.circle_filled(q(12., 7.), 1.2 * s, stroke.color);
}

fn draw_usb(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    line(p, q(12., 20.), q(12., 5.), stroke);
    line(p, q(12., 9.), q(6., 14.), stroke);
    line(p, q(12., 12.), q(18., 17.), stroke);
    p.add(Shape::convex_polygon(
        vec![q(12., 2.), q(10., 6.), q(14., 6.)],
        stroke.color,
        Stroke::NONE,
    ));
    p.circle_filled(q(6., 15.), 2. * s, stroke.color);
    p.rect_filled(
        Rect::from_min_max(q(17., 16.), q(20., 19.)),
        0.6 * s,
        stroke.color,
    );
}

fn draw_monitor(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(2., 4.), q(22., 17.)),
        2. * s,
        stroke,
        StrokeKind::Inside,
    );
    line(p, q(8., 21.), q(16., 21.), stroke);
    line(p, q(12., 17.), q(12., 21.), stroke);
    p.rect_filled(
        Rect::from_min_max(q(5., 7.), q(19., 14.)),
        1. * s,
        stroke.color.gamma_multiply(0.35),
    );
}

fn draw_camera(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(3., 7.), q(21., 19.)),
        2. * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_min_max(q(7., 4.), q(12., 7.)),
        1. * s,
        stroke.color,
    );
    p.circle_stroke(q(13., 13.), 4. * s, stroke);
    p.circle_filled(q(13., 13.), 1.2 * s, stroke.color);
}

fn draw_microphone(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(8., 3.), q(16., 15.)),
        4. * s,
        stroke,
        StrokeKind::Inside,
    );
    p.add(Shape::line(
        vec![
            q(5., 11.),
            q(5., 15.),
            q(8., 19.),
            q(12., 20.),
            q(16., 19.),
            q(19., 15.),
            q(19., 11.),
        ],
        stroke,
    ));
    line(p, q(12., 20.), q(12., 22.), stroke);
    line(p, q(8., 22.), q(16., 22.), stroke);
}

fn draw_headphones(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::line(
        (0..=18)
            .map(|i| {
                let a = std::f32::consts::PI + std::f32::consts::PI * i as f32 / 18.;
                q(12. + 8. * a.cos(), 12. + 8. * a.sin())
            })
            .collect(),
        stroke,
    ));
    p.rect_stroke(
        Rect::from_min_max(q(3., 13.), q(7., 20.)),
        1.5 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_stroke(
        Rect::from_min_max(q(17., 13.), q(21., 20.)),
        1.5 * s,
        stroke,
        StrokeKind::Inside,
    );
}

fn draw_ethernet(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(5., 3.), q(19., 14.)),
        1.8 * s,
        stroke,
        StrokeKind::Inside,
    );
    for x in [8., 12., 16.] {
        line(p, q(x, 14.), q(x, 18.), stroke);
    }
    line(p, q(8., 18.), q(16., 18.), stroke);
    line(p, q(12., 18.), q(12., 21.), stroke);
}

fn draw_router(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(3., 12.), q(21., 19.)),
        2. * s,
        stroke,
        StrokeKind::Inside,
    );
    for x in [7., 12., 17.] {
        p.circle_filled(q(x, 15.5), 1.1 * s, stroke.color);
    }
    line(p, q(12., 12.), q(12., 5.), stroke);
    p.add(Shape::line(
        (0..=10)
            .map(|i| {
                let a = std::f32::consts::PI + std::f32::consts::PI * i as f32 / 10.;
                q(12. + 6. * a.cos(), 7. + 4. * a.sin())
            })
            .collect(),
        stroke,
    ));
}

fn draw_disk(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(3., 4.), q(21., 20.)),
        2. * s,
        stroke,
        StrokeKind::Inside,
    );
    p.circle_stroke(q(12., 11.), 4. * s, stroke);
    p.circle_filled(q(12., 11.), 1.2 * s, stroke.color);
    line(p, q(6., 17.), q(18., 17.), stroke);
}

fn draw_power(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    p.add(Shape::line(
        (0..=24)
            .map(|i| {
                let a = std::f32::consts::PI * (-0.25 + 1.5 * i as f32 / 24.);
                point(c, s, 12. + 8. * a.cos(), 12. + 8. * a.sin())
            })
            .collect(),
        stroke,
    ));
    line(p, point(c, s, 12., 2.5), point(c, s, 12., 12.), stroke);
}

fn draw_lock(p: &Painter, c: Pos2, s: f32, stroke: Stroke, locked: bool) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(5., 10.), q(19., 21.)),
        2. * s,
        stroke,
        StrokeKind::Inside,
    );
    p.add(Shape::line(
        (0..=14)
            .map(|i| {
                let t = std::f32::consts::PI * i as f32 / 14.;
                q(12. + 4. * t.cos(), 7. - 4. * t.sin())
            })
            .collect(),
        stroke,
    ));
    line(p, q(8., 7.), q(8., 10.), stroke);
    if locked {
        line(p, q(16., 7.), q(16., 10.), stroke);
    }
    line(p, q(12., 14.), q(12., 17.), stroke);
}

fn draw_refresh(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::line(
        (0..=16)
            .map(|i| {
                let a = -0.4 + 4.8 * i as f32 / 16.;
                q(12. + 8. * a.cos(), 12. + 8. * a.sin())
            })
            .collect(),
        stroke,
    ));
    p.add(Shape::convex_polygon(
        vec![q(18., 3.), q(20.5, 8.), q(15.5, 7.)],
        stroke.color,
        Stroke::NONE,
    ));
}

fn draw_settings(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    for (y, offset) in [(7., 3.), (12., -2.), (17., 3.)] {
        line(p, point(c, s, 4., y), point(c, s, 20., y), stroke);
        p.circle_filled(point(c, s, 12. + offset, y), 2. * s, color);
    }
}

fn draw_check(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    line(p, point(c, s, 4., 12.), point(c, s, 10., 18.), stroke);
    line(p, point(c, s, 10., 18.), point(c, s, 20., 6.), stroke);
}

fn draw_close(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    line(p, point(c, s, 5., 5.), point(c, s, 19., 19.), stroke);
    line(p, point(c, s, 19., 5.), point(c, s, 5., 19.), stroke);
}

fn draw_play(p: &Painter, c: Pos2, s: f32, color: Color32) {
    p.add(Shape::convex_polygon(
        vec![
            point(c, s, 7., 4.),
            point(c, s, 20., 12.),
            point(c, s, 7., 20.),
        ],
        color,
        Stroke::NONE,
    ));
}

fn draw_pause(p: &Painter, c: Pos2, s: f32, color: Color32) {
    p.rect_filled(
        Rect::from_min_max(point(c, s, 6., 4.), point(c, s, 10.5, 20.)),
        1. * s,
        color,
    );
    p.rect_filled(
        Rect::from_min_max(point(c, s, 13.5, 4.), point(c, s, 18., 20.)),
        1. * s,
        color,
    );
}

fn draw_stop(p: &Painter, c: Pos2, s: f32, color: Color32) {
    p.rect_filled(
        Rect::from_min_max(point(c, s, 5., 5.), point(c, s, 19., 19.)),
        2. * s,
        color,
    );
}

fn draw_terminal(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(2., 4.), q(22., 20.)),
        2. * s,
        stroke,
        StrokeKind::Inside,
    );
    line(p, q(6., 9.), q(10., 12.), stroke);
    line(p, q(10., 12.), q(6., 15.), stroke);
    line(p, q(13., 16.), q(18., 16.), stroke);
}

fn draw_code(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    line(p, point(c, s, 9., 5.), point(c, s, 4., 12.), stroke);
    line(p, point(c, s, 4., 12.), point(c, s, 9., 19.), stroke);
    line(p, point(c, s, 15., 5.), point(c, s, 20., 12.), stroke);
    line(p, point(c, s, 20., 12.), point(c, s, 15., 19.), stroke);
    line(p, point(c, s, 13., 4.), point(c, s, 11., 20.), stroke);
}

fn draw_package(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::closed_line(
        vec![
            q(4., 8.),
            q(12., 3.),
            q(20., 8.),
            q(20., 18.),
            q(12., 22.),
            q(4., 18.),
            q(4., 8.),
        ],
        stroke,
    ));
    line(p, q(4., 8.), q(12., 13.), stroke);
    line(p, q(20., 8.), q(12., 13.), stroke);
    line(p, q(12., 13.), q(12., 22.), stroke);
}

fn draw_info(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    p.circle_stroke(c, 9. * s, stroke);
    p.circle_filled(point(c, s, 12., 8.), 1.2 * s, color);
    line(p, point(c, s, 12., 11.), point(c, s, 12., 17.), stroke);
}

fn draw_warning(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::closed_line(
        vec![q(12., 3.), q(21., 20.), q(3., 20.), q(12., 3.)],
        stroke,
    ));
    line(p, q(12., 8.), q(12., 14.), stroke);
    p.circle_filled(q(12., 17.), 1.1 * s, stroke.color);
}

fn qpoint(c: Pos2, s: f32, x: f32, y: f32) -> Pos2 {
    point(c, s, x, y)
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
    use egui::epaint::{
        Mesh,
        tessellator::{Path, path},
    };

    // A single mesh keeps the lip, tab and front panel on the same pixel grid.
    let unit = s * (24. / 128.);
    let q = |x: f32, y: f32| c + egui::vec2(x - 64., y - 64.) * unit;
    let pixel = 1. / p.ctx().pixels_per_point();
    let mut mesh = Mesh::default();
    let mut points = Vec::with_capacity(48);
    let mut outline = Path::default();
    let mut layer = |coords: &[Pos2], top: Color32, bottom: Color32, start: f32, end: f32| {
        let first = mesh.vertices.len();
        outline.add_line_loop(coords);
        outline.fill(pixel, top, &mut mesh);
        outline.clear();
        for v in &mut mesh.vertices[first..] {
            if v.color.a() != 0 {
                let t = egui::remap_clamp(v.pos.y, q(0., start).y..=q(0., end).y, 0.0..=1.0);
                v.color = top.lerp_to_gamma(bottom, t);
            }
        }
    };
    let rgb = Color32::from_rgb;
    let back = rgb(150, 222, 255);
    let tab = [
        q(5., 24.),
        q(5.5, 21.),
        q(7., 19.),
        q(9., 17.6),
        q(12., 17.2),
        q(37., 17.2),
        q(40., 17.6),
        q(42., 19.),
        q(49., 28.),
        q(49., 43.),
        q(5., 43.),
    ];
    layer(&tab, back, back, 17., 43.);
    let mut panel = |top: f32, bottom: f32, radius: f32, a: Color32, b: Color32| {
        path::rounded_rectangle(
            &mut points,
            Rect::from_min_max(q(5., top), q(123., bottom)),
            (radius * unit).into(),
        );
        layer(&points, a, b, top, bottom);
    };
    let shade = Color32::from_black_alpha;
    panel(98., 116., 6., shade(36), shade(0));
    panel(98., 113., 5., shade(0), shade(32));
    panel(26.5, 101., 6., back, rgb(102, 190, 241));
    // The folds overlap only at the lower edge, avoiding repeated fills
    // of the entire surface on file grids.
    panel(96., 110., 4., rgb(127, 215, 255), rgb(79, 177, 223));
    if 128. * unit > pixel * 32. {
        panel(95., 107., 3., rgb(134, 216, 255), rgb(109, 199, 236));
        panel(94., 104., 3., rgb(147, 220, 255), rgb(112, 202, 241));
    }
    panel(32.5, 101., 5., rgb(101, 200, 248), rgb(126, 214, 253));
    p.add(mesh);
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
