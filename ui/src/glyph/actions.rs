//! Action, navigation and application glyphs.
//!
//! The icons in this module are deliberately drawn from egui primitives rather
//! than imported bitmaps.  Coordinates live in a 24x24 design grid and are
//! scaled around the supplied centre, so the same artwork stays sharp in a
//! toolbar, a HiDPI dock, or a large settings tile.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};

pub fn draw(p: &Painter, c: Pos2, size: f32, key: &str, color: Color32) {
    let s = (size / 24.0).max(0.05);
    let stroke = Stroke::new((1.65 * s).max(1.0), color);
    let soft = Stroke::new((1.35 * s).max(0.85), color.gamma_multiply(0.70));
    let q = |x: f32, y: f32| point(c, s, x, y);

    match key {
        "cut" => draw_cut(p, c, s, stroke, color),
        "paste" => draw_paste(p, c, s, stroke, color),
        "edit" => draw_edit(p, c, s, stroke, color),
        "undo" => draw_undo_redo(p, c, s, stroke, false),
        "redo" => draw_undo_redo(p, c, s, stroke, true),
        "save" => draw_save(p, c, s, stroke, color),
        "bell" => draw_bell(p, c, s, stroke, color),
        "mail" => draw_mail(p, c, s, stroke),
        "calendar" => draw_calendar(p, c, s, stroke, color),
        "send" => draw_send(p, c, s, stroke, color),
        "print" => draw_print(p, c, s, stroke, color),
        "zoom_in" => draw_zoom(p, c, s, stroke, color, true),
        "zoom_out" => draw_zoom(p, c, s, stroke, color, false),
        "fullscreen" => draw_fullscreen(p, c, s, stroke),
        "minimize" => line(p, q(5.0, 18.0), q(19.0, 18.0), stroke),
        "maximize" => {
            p.rect_stroke(
                Rect::from_min_max(q(4.0, 4.0), q(20.0, 20.0)),
                2.0 * s,
                stroke,
                StrokeKind::Inside,
            );
            line(p, q(4.0, 8.0), q(20.0, 8.0), soft);
        }
        "open_in_new" => draw_open_in_new(p, c, s, stroke),
        "link" => draw_link(p, c, s, stroke),
        "filter" => draw_filter(p, c, s, stroke, color),
        "sort" => draw_sort(p, c, s, stroke),
        "menu" => {
            for y in [6.0, 12.0, 18.0] {
                line(p, q(4.0, y), q(20.0, y), stroke);
            }
        }
        "select_all" => draw_select_all(p, c, s, stroke),
        "duplicate" => draw_duplicate(p, c, s, stroke),
        "add" => draw_circle_sign(p, c, s, stroke, color, true),
        "remove" => draw_circle_sign(p, c, s, stroke, color, false),
        "record" => {
            p.circle_stroke(q(12.0, 12.0), 8.2 * s, stroke);
            p.circle_filled(q(12.0, 12.0), 3.8 * s, color);
        }
        "skip_back" => draw_skip(p, c, s, stroke, true),
        "skip_forward" => draw_skip(p, c, s, stroke, false),
        "next" => draw_next_previous(p, c, s, stroke, false),
        "previous" => draw_next_previous(p, c, s, stroke, true),
        "mute" => draw_mute(p, c, s, stroke, color),
        "repeat" => draw_repeat(p, c, s, stroke),
        "shuffle" => draw_shuffle(p, c, s, stroke),
        "bookmark" => draw_bookmark(p, c, s, stroke, color),
        "help" => draw_help(p, c, s, stroke, color),
        "browser" => draw_browser(p, c, s, stroke, color),
        "calculator" => draw_calculator(p, c, s, stroke, color),
        "notes" => draw_notes(p, c, s, stroke, color),
        "store" => draw_store(p, c, s, stroke, color),
        "text_editor" => draw_text_editor(p, c, s, stroke, color),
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

fn arc(
    p: &Painter,
    c: Pos2,
    s: f32,
    centre: (f32, f32),
    radius: f32,
    start: f32,
    end: f32,
    stroke: Stroke,
) {
    let steps = (((end - start).abs() * radius * s) as usize).clamp(8, 32);
    let points = (0..=steps)
        .map(|i| {
            let t = start + (end - start) * i as f32 / steps as f32;
            point(
                c,
                s,
                centre.0 + radius * t.cos(),
                centre.1 + radius * t.sin(),
            )
        })
        .collect::<Vec<_>>();
    polyline(p, &points, stroke);
}

fn draw_cut(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.circle_stroke(q(6.0, 17.0), 3.0 * s, stroke);
    p.circle_stroke(q(6.0, 7.0), 3.0 * s, stroke);
    line(p, q(8.5, 15.4), q(19.5, 5.0), stroke);
    line(p, q(8.5, 8.6), q(19.5, 19.0), stroke);
    p.circle_filled(q(19.5, 5.0), 1.25 * s, color);
    p.circle_filled(q(19.5, 19.0), 1.25 * s, color);
}

fn draw_paste(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(5.0, 5.0), q(19.0, 21.0)),
        2.0 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_min_max(q(8.0, 3.0), q(16.0, 7.0)),
        1.5 * s,
        color,
    );
    line(p, q(8.0, 11.0), q(16.0, 11.0), stroke);
    line(p, q(8.0, 15.0), q(17.0, 15.0), stroke);
}

fn draw_edit(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::convex_polygon(
        vec![
            q(5.0, 18.7),
            q(6.6, 14.2),
            q(17.0, 3.8),
            q(20.2, 7.0),
            q(9.8, 17.4),
        ],
        color,
        stroke,
    ));
    line(p, q(5.0, 18.7), q(9.8, 17.4), stroke);
    line(p, q(17.0, 3.8), q(20.2, 7.0), stroke);
}

fn draw_undo_redo(p: &Painter, c: Pos2, s: f32, stroke: Stroke, redo: bool) {
    let q = |x: f32, y: f32| point(c, s, if redo { 24. - x } else { x }, y);
    polyline(p, &[q(8., 4.), q(3.5, 8.5), q(8., 13.)], stroke);
    line(p, q(3.5, 8.5), q(14.5, 8.5), stroke);
    let half = std::f32::consts::FRAC_PI_2;
    let a = if redo { half } else { -half };
    arc(
        p,
        c,
        s,
        (if redo { 9.5 } else { 14.5 }, 13.5),
        5.,
        a,
        a + std::f32::consts::PI,
        stroke,
    );
    line(p, q(14.5, 18.5), q(7., 18.5), stroke);
}

fn draw_save(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(4.0, 3.0), q(20.0, 21.0)),
        2.0 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_min_max(q(8.0, 3.8), q(16.0, 9.0)),
        0.6 * s,
        color,
    );
    p.rect_stroke(
        Rect::from_min_max(q(7.0, 14.0), q(17.0, 20.0)),
        1.0 * s,
        stroke,
        StrokeKind::Inside,
    );
}

fn draw_bell(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    polyline(
        p,
        &[
            q(5.0, 17.0),
            q(6.5, 14.5),
            q(6.5, 10.5),
            q(8.2, 6.5),
            q(12.0, 4.5),
            q(15.8, 6.5),
            q(17.5, 10.5),
            q(17.5, 14.5),
            q(19.0, 17.0),
            q(5.0, 17.0),
        ],
        stroke,
    );
    p.circle_filled(q(12.0, 20.0), 1.8 * s, color);
    line(p, q(9.0, 20.0), q(15.0, 20.0), stroke);
}

fn draw_mail(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    let r = Rect::from_min_max(q(3.0, 6.0), q(21.0, 18.0));
    p.rect_stroke(r, 2.0 * s, stroke, StrokeKind::Inside);
    polyline(p, &[q(4.2, 7.5), q(12.0, 13.7), q(19.8, 7.5)], stroke);
    line(p, q(4.0, 17.0), q(9.3, 12.4), stroke);
    line(p, q(20.0, 17.0), q(14.7, 12.4), stroke);
}

fn draw_calendar(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    let r = Rect::from_min_max(q(3.0, 5.0), q(21.0, 20.0));
    p.rect_stroke(r, 2.0 * s, stroke, StrokeKind::Inside);
    line(p, q(3.5, 9.0), q(20.5, 9.0), stroke);
    line(p, q(8.0, 3.0), q(8.0, 7.0), stroke);
    line(p, q(16.0, 3.0), q(16.0, 7.0), stroke);
    p.circle_filled(q(8.0, 13.0), 1.0 * s, color);
    p.circle_filled(q(12.0, 13.0), 1.0 * s, color);
    p.circle_filled(q(16.0, 13.0), 1.0 * s, color);
    p.circle_filled(q(8.0, 17.0), 1.0 * s, color);
    p.circle_filled(q(12.0, 17.0), 1.0 * s, color);
}

fn draw_send(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::convex_polygon(
        vec![q(3.0, 11.5), q(21.0, 3.5), q(15.5, 20.5), q(11.4, 14.3)],
        color.gamma_multiply(0.16),
        stroke,
    ));
    line(p, q(3.0, 11.5), q(12.0, 12.5), stroke);
    line(p, q(12.0, 12.5), q(21.0, 3.5), stroke);
}

fn draw_print(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(5.0, 9.0), q(19.0, 17.0)),
        1.6 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_min_max(q(8.0, 3.0), q(16.0, 10.0)),
        0.8 * s,
        color,
    );
    p.rect_stroke(
        Rect::from_min_max(q(8.0, 14.0), q(16.0, 21.0)),
        0.8 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.circle_filled(q(16.5, 12.0), 0.9 * s, color);
}

fn draw_zoom(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32, plus: bool) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.circle_stroke(q(10.5, 10.5), 6.5 * s, stroke);
    line(p, q(15.2, 15.2), q(20.2, 20.2), stroke);
    line(p, q(7.2, 10.5), q(13.8, 10.5), Stroke::new(1.45 * s, color));
    if plus {
        line(p, q(10.5, 7.2), q(10.5, 13.8), Stroke::new(1.45 * s, color));
    }
}

fn draw_fullscreen(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    for (a, b, d) in [
        ((4.0, 9.0), (4.0, 4.0), (9.0, 4.0)),
        ((15.0, 4.0), (20.0, 4.0), (20.0, 9.0)),
        ((4.0, 15.0), (4.0, 20.0), (9.0, 20.0)),
        ((15.0, 20.0), (20.0, 20.0), (20.0, 15.0)),
    ] {
        line(p, q(a.0, a.1), q(b.0, b.1), stroke);
        line(p, q(b.0, b.1), q(d.0, d.1), stroke);
    }
}

fn draw_open_in_new(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    polyline(p, &[q(13.0, 5.0), q(19.0, 5.0), q(19.0, 11.0)], stroke);
    line(p, q(19.0, 5.0), q(10.5, 13.5), stroke);
    p.rect_stroke(
        Rect::from_min_max(q(4.0, 8.0), q(16.0, 20.0)),
        1.7 * s,
        stroke,
        StrokeKind::Inside,
    );
}

fn draw_link(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    arc(p, c, s, (8.3, 9.0), 4.2, 0.0, 5.3, stroke);
    arc(p, c, s, (15.7, 15.0), 4.2, 3.1, 8.4, stroke);
    line(p, q(8.5, 13.5), q(15.5, 10.5), stroke);
}

fn draw_filter(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::convex_polygon(
        vec![
            q(3.5, 5.0),
            q(20.5, 5.0),
            q(14.5, 12.2),
            q(14.5, 19.0),
            q(10.0, 21.0),
            q(10.0, 12.2),
        ],
        color.gamma_multiply(0.18),
        stroke,
    ));
}

fn draw_sort(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    line(p, q(5.0, 6.0), q(18.5, 6.0), stroke);
    line(p, q(5.0, 12.0), q(15.0, 12.0), stroke);
    line(p, q(5.0, 18.0), q(11.5, 18.0), stroke);
    line(p, q(19.0, 10.0), q(19.0, 19.0), stroke);
    line(p, q(16.5, 16.5), q(19.0, 19.0), stroke);
    line(p, q(21.5, 16.5), q(19.0, 19.0), stroke);
}

fn draw_select_all(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    for (x, y, dx, dy) in [
        (4.0, 8.0, 4.0, 4.0),
        (20.0, 8.0, -4.0, 4.0),
        (4.0, 16.0, 4.0, -4.0),
        (20.0, 16.0, -4.0, -4.0),
    ] {
        line(p, q(x, y), q(x + dx, y), stroke);
        line(p, q(x, y), q(x, y + dy), stroke);
    }
    p.circle_filled(q(12.0, 12.0), 2.0 * s, stroke.color);
}

fn draw_duplicate(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(7.0, 3.5), q(19.5, 17.0)),
        1.5 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_stroke(
        Rect::from_min_max(q(4.5, 7.0), q(17.0, 20.5)),
        1.5 * s,
        stroke,
        StrokeKind::Inside,
    );
}

fn draw_circle_sign(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32, plus: bool) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.circle_stroke(q(12.0, 12.0), 8.2 * s, stroke);
    line(p, q(7.5, 12.0), q(16.5, 12.0), Stroke::new(1.55 * s, color));
    if plus {
        line(p, q(12.0, 7.5), q(12.0, 16.5), Stroke::new(1.55 * s, color));
    }
}

fn draw_skip(p: &Painter, c: Pos2, s: f32, stroke: Stroke, back: bool) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    if back {
        line(p, q(6.0, 4.0), q(6.0, 20.0), stroke);
        p.add(Shape::convex_polygon(
            vec![q(18.0, 5.0), q(18.0, 19.0), q(8.0, 12.0)],
            stroke.color,
            Stroke::NONE,
        ));
    } else {
        line(p, q(18.0, 4.0), q(18.0, 20.0), stroke);
        p.add(Shape::convex_polygon(
            vec![q(6.0, 5.0), q(6.0, 19.0), q(16.0, 12.0)],
            stroke.color,
            Stroke::NONE,
        ));
    }
}

fn draw_next_previous(p: &Painter, c: Pos2, s: f32, stroke: Stroke, previous: bool) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    if previous {
        line(p, q(18.0, 4.0), q(18.0, 20.0), stroke);
        p.add(Shape::convex_polygon(
            vec![q(6.0, 12.0), q(16.0, 5.0), q(16.0, 19.0)],
            stroke.color,
            Stroke::NONE,
        ));
    } else {
        line(p, q(6.0, 4.0), q(6.0, 20.0), stroke);
        p.add(Shape::convex_polygon(
            vec![q(18.0, 12.0), q(8.0, 5.0), q(8.0, 19.0)],
            stroke.color,
            Stroke::NONE,
        ));
    }
}

fn draw_mute(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::convex_polygon(
        vec![
            q(3.0, 9.0),
            q(7.0, 9.0),
            q(12.0, 4.0),
            q(12.0, 20.0),
            q(7.0, 15.0),
            q(3.0, 15.0),
        ],
        color,
        Stroke::NONE,
    ));
    line(p, q(16.0, 9.0), q(21.0, 15.0), stroke);
    line(p, q(21.0, 9.0), q(16.0, 15.0), stroke);
}

fn draw_repeat(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    polyline(
        p,
        &[q(5.0, 9.0), q(7.0, 6.0), q(18.0, 6.0), q(20.0, 9.0)],
        stroke,
    );
    line(p, q(20.0, 9.0), q(16.8, 9.0), stroke);
    line(p, q(20.0, 9.0), q(18.2, 6.8), stroke);
    polyline(
        p,
        &[q(19.0, 15.0), q(17.0, 18.0), q(6.0, 18.0), q(4.0, 15.0)],
        stroke,
    );
    line(p, q(4.0, 15.0), q(7.2, 15.0), stroke);
    line(p, q(4.0, 15.0), q(5.8, 17.2), stroke);
}

fn draw_shuffle(p: &Painter, c: Pos2, s: f32, stroke: Stroke) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    polyline(
        p,
        &[q(4.0, 7.0), q(8.0, 7.0), q(16.0, 17.0), q(20.0, 17.0)],
        stroke,
    );
    polyline(
        p,
        &[q(4.0, 17.0), q(8.0, 17.0), q(16.0, 7.0), q(20.0, 7.0)],
        stroke,
    );
    line(p, q(17.0, 4.8), q(20.0, 7.0), stroke);
    line(p, q(17.0, 9.2), q(20.0, 7.0), stroke);
    line(p, q(17.0, 14.8), q(20.0, 17.0), stroke);
    line(p, q(17.0, 19.2), q(20.0, 17.0), stroke);
}

fn draw_bookmark(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::convex_polygon(
        vec![
            q(6.0, 3.5),
            q(18.0, 3.5),
            q(18.0, 20.5),
            q(12.0, 16.5),
            q(6.0, 20.5),
        ],
        color.gamma_multiply(0.18),
        stroke,
    ));
}

fn draw_help(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.circle_stroke(q(12.0, 12.0), 8.5 * s, stroke);
    p.add(Shape::line(
        vec![
            q(9.5, 9.0),
            q(10.0, 7.5),
            q(12.0, 6.5),
            q(14.3, 7.3),
            q(15.0, 9.2),
            q(14.2, 11.0),
            q(12.0, 12.6),
        ],
        stroke,
    ));
    p.circle_filled(q(12.0, 16.5), 1.0 * s, color);
}

fn draw_browser(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(3.0, 4.0), q(21.0, 20.0)),
        2.2 * s,
        stroke,
        StrokeKind::Inside,
    );
    line(p, q(3.5, 8.5), q(20.5, 8.5), stroke);
    for x in [6.0, 9.0, 12.0] {
        p.circle_filled(q(x, 6.2), 0.8 * s, color);
    }
    p.rect_stroke(
        Rect::from_min_max(q(8.0, 11.0), q(16.0, 17.0)),
        1.0 * s,
        stroke,
        StrokeKind::Inside,
    );
}

fn draw_calculator(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(5.0, 3.0), q(19.0, 21.0)),
        2.0 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_min_max(q(8.0, 6.0), q(16.0, 9.0)),
        0.7 * s,
        color,
    );
    for y in [12.0, 16.0] {
        for x in [8.0, 12.0, 16.0] {
            p.circle_filled(q(x, y), 1.0 * s, color);
        }
    }
}

fn draw_notes(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.add(Shape::convex_polygon(
        vec![q(5.0, 3.5), q(18.0, 3.5), q(18.0, 20.5), q(5.0, 20.5)],
        color.gamma_multiply(0.12),
        stroke,
    ));
    line(p, q(8.0, 8.0), q(16.0, 8.0), stroke);
    line(p, q(8.0, 12.0), q(16.0, 12.0), stroke);
    line(p, q(8.0, 16.0), q(13.5, 16.0), stroke);
}

fn draw_store(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(5.0, 9.0), q(19.0, 20.0)),
        1.4 * s,
        stroke,
        StrokeKind::Inside,
    );
    p.add(Shape::convex_polygon(
        vec![q(4.0, 9.0), q(20.0, 9.0), q(18.0, 4.0), q(6.0, 4.0)],
        color.gamma_multiply(0.2),
        stroke,
    ));
    line(p, q(9.0, 9.0), q(9.0, 20.0), stroke);
    line(p, q(15.0, 9.0), q(15.0, 20.0), stroke);
}

fn draw_text_editor(p: &Painter, c: Pos2, s: f32, stroke: Stroke, color: Color32) {
    let q = |x: f32, y: f32| point(c, s, x, y);
    p.rect_stroke(
        Rect::from_min_max(q(4.0, 3.0), q(20.0, 21.0)),
        1.8 * s,
        stroke,
        StrokeKind::Inside,
    );
    for y in [7.0, 11.0, 15.0, 19.0] {
        line(p, q(7.0, y), q(17.0, y), Stroke::new(1.25 * s, color));
    }
    line(p, q(7.0, 19.0), q(12.0, 19.0), stroke);
}
