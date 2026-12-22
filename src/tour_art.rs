//! Scalable, text-free illustrations for the first-run Vetrune tour.
use eframe::egui::*;

const ART_WIDTH: f32 = 650.;
const ART_HEIGHT: f32 = 240.;
pub const ASPECT: f32 = ART_WIDTH / ART_HEIGHT;

pub fn draw(p: &Painter, rect: Rect, page: usize) {
    let p = p.with_clip_rect(rect);
    let scale = (rect.width() / ART_WIDTH)
        .min(rect.height() / ART_HEIGHT)
        .max(0.1);
    let origin = rect.center() - vec2(ART_WIDTH, ART_HEIGHT) * (scale * 0.5);
    let q = |x: f32, y: f32| origin + vec2(x * scale, y * scale);
    match page {
        0 => welcome(&p, rect, &q, scale),
        1 => apps(&p, &q, scale),
        2 => windows(&p, &q, scale),
        3 => controls(&p, &q, scale),
        _ => finish(&p, rect, &q, scale),
    }
}

fn welcome(p: &Painter, rect: Rect, q: &impl Fn(f32, f32) -> Pos2, s: f32) {
    p.rect_filled(rect, 20. * s, Color32::from_rgb(20, 60, 145));
    for (offset, color) in [
        (40., Color32::from_rgb(25, 105, 206)),
        (88., Color32::from_rgb(41, 152, 222)),
        (138., Color32::from_rgb(82, 206, 220)),
    ] {
        // Draw strips so the concave waves keep a clean edge at large scales.
        let mut wave = Mesh::default();
        for i in 0..=80 {
            let x = rect.left() + rect.width() * i as f32 / 80.;
            let u = (x - q(0., 0.).x) / s;
            let y = offset + (u * 0.018).sin() * 22. + u * 0.055;
            wave.colored_vertex(pos2(x, q(0., y).y), color);
            wave.colored_vertex(pos2(x, rect.bottom() - 20. * s), color);
            if i > 0 {
                let n = 2 * i;
                wave.add_triangle(n - 2, n - 1, n);
                wave.add_triangle(n, n - 1, n + 1);
            }
        }
        p.add(wave);
    }
    let radius = (20. * s).round() as u8;
    p.rect_filled(
        Rect::from_min_max(rect.left_bottom() - vec2(0., 24. * s), rect.max),
        CornerRadius {
            sw: radius,
            se: radius,
            ..Default::default()
        },
        Color32::from_rgb(82, 206, 220),
    );
    let card = Rect::from_min_max(q(122., 31.), q(530., 190.));
    p.rect_filled(
        card.translate(vec2(0., 5. * s)),
        14. * s,
        Color32::from_black_alpha(50),
    );
    p.rect_filled(
        card,
        14. * s,
        Color32::from_rgba_unmultiplied(247, 250, 255, 239),
    );
    p.rect_stroke(
        card,
        14. * s,
        Stroke::new(1. * s, Color32::from_white_alpha(190)),
        StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_min_max(q(122., 31.), q(530., 61.)),
        14. * s,
        Color32::from_rgb(232, 239, 249),
    );
    p.rect_filled(
        Rect::from_min_max(q(122., 48.), q(530., 61.)),
        0.,
        Color32::from_rgb(232, 239, 249),
    );
    lights(p, q, s, 143., 46.);
    p.rect_filled(
        Rect::from_min_max(q(122., 61.), q(210., 190.)),
        0.,
        Color32::from_rgb(237, 243, 251),
    );
    for (i, y) in [82., 108., 134., 160.].into_iter().enumerate() {
        let fill = if i == 0 {
            Color32::from_rgb(211, 228, 251)
        } else {
            Color32::TRANSPARENT
        };
        p.rect_filled(
            Rect::from_min_max(q(133., y - 8.), q(199., y + 8.)),
            7. * s,
            fill,
        );
        p.circle_filled(
            q(146., y),
            4. * s,
            if i == 0 {
                Color32::from_rgb(42, 118, 225)
            } else {
                Color32::from_rgb(167, 185, 209)
            },
        );
        p.rect_filled(
            Rect::from_min_max(q(157., y - 2.), q(187., y + 2.)),
            2. * s,
            Color32::from_rgb(169, 185, 207),
        );
    }
    crate::brand::draw(p, q(370., 123.), 102. * s);
    let dock = Rect::from_min_max(q(211., 190.), q(439., 220.));
    p.rect_filled(
        dock.translate(vec2(0., 3. * s)),
        15. * s,
        Color32::from_black_alpha(55),
    );
    p.rect_filled(
        dock,
        15. * s,
        Color32::from_rgba_unmultiplied(247, 251, 255, 208),
    );
    for (i, key) in [
        "files",
        "applications",
        "editor",
        "terminal",
        "settings",
        "trash",
    ]
    .into_iter()
    .enumerate()
    {
        let c = q(232. + i as f32 * 36., 205.);
        let icon = Rect::from_center_size(c, Vec2::splat(24. * s));
        match key {
            "applications" => crate::appicons::launcher(p, icon),
            "trash" => crate::appicons::trash(p, icon, false),
            _ => crate::appicons::draw(p, icon, key),
        }
    }
}

fn apps(p: &Painter, q: &impl Fn(f32, f32) -> Pos2, s: f32) {
    let panel = Rect::from_min_max(q(78., 27.), q(572., 213.));
    p.rect_filled(
        panel.translate(vec2(0., 5. * s)),
        17. * s,
        Color32::from_black_alpha(45),
    );
    p.rect_filled(
        panel,
        17. * s,
        Color32::from_rgba_unmultiplied(249, 252, 255, 246),
    );
    p.rect_stroke(
        panel,
        17. * s,
        Stroke::new(1. * s, Color32::from_white_alpha(205)),
        StrokeKind::Inside,
    );
    let search = Rect::from_min_max(q(106., 47.), q(544., 78.));
    p.rect_filled(search, 15. * s, Color32::from_rgb(235, 241, 249));
    crate::glyph::draw(
        p,
        q(125., 62.),
        18. * s,
        "search",
        Color32::from_rgb(81, 111, 150),
    );
    p.circle_stroke(
        q(518., 62.),
        6.5 * s,
        Stroke::new(2. * s, Color32::from_rgb(81, 111, 150)),
    );
    p.line_segment(
        [q(523., 67.), q(529., 73.)],
        Stroke::new(2. * s, Color32::from_rgb(81, 111, 150)),
    );
    for (i, key) in ["files", "store", "editor", "terminal", "settings"]
        .into_iter()
        .enumerate()
    {
        let x = 145. + i as f32 * 79.;
        let tile = Rect::from_min_max(q(x - 27., 98.), q(x + 27., 161.));
        p.rect_filled(
            tile,
            12. * s,
            if i == 1 {
                Color32::from_rgb(226, 239, 255)
            } else {
                Color32::from_rgb(244, 247, 252)
            },
        );
        crate::appicons::draw(
            p,
            Rect::from_center_size(q(x, 124.), vec2(33. * s, 33. * s)),
            key,
        );
        p.circle_filled(
            q(x, 175.),
            3. * s,
            if i == 1 {
                Color32::from_rgb(31, 122, 234)
            } else {
                Color32::from_rgb(178, 193, 215)
            },
        );
    }
    p.rect_filled(
        Rect::from_min_max(q(106., 190.), q(250., 196.)),
        3. * s,
        Color32::from_rgb(194, 208, 226),
    );
    p.rect_filled(
        Rect::from_min_max(q(106., 202.), q(364., 208.)),
        3. * s,
        Color32::from_rgb(220, 229, 240),
    );
}

fn windows(p: &Painter, q: &impl Fn(f32, f32) -> Pos2, s: f32) {
    p.rect_filled(
        Rect::from_min_max(q(0., 0.), q(650., 240.)),
        20. * s,
        Color32::from_rgb(41, 119, 218),
    );
    let back = Rect::from_min_max(q(267., 31.), q(573., 187.));
    p.rect_filled(
        back.translate(vec2(0., 5. * s)),
        13. * s,
        Color32::from_black_alpha(48),
    );
    p.rect_filled(
        back,
        13. * s,
        Color32::from_rgba_unmultiplied(246, 250, 255, 225),
    );
    p.rect_stroke(
        back,
        13. * s,
        Stroke::new(1. * s, Color32::from_white_alpha(180)),
        StrokeKind::Inside,
    );
    lights(p, q, s, 286., 46.);
    p.rect_filled(
        Rect::from_min_max(q(267., 61.), q(313., 187.)),
        0.,
        Color32::from_rgb(232, 240, 251),
    );
    for y in [83., 102., 121., 140.] {
        p.rect_filled(
            Rect::from_min_max(q(278., y), q(302., y + 5.)),
            2. * s,
            Color32::from_rgb(180, 201, 228),
        );
    }
    for y in [83., 104., 125., 146.] {
        p.rect_filled(
            Rect::from_min_max(q(329., y), q(537., y + 7.)),
            3. * s,
            Color32::from_rgb(210, 224, 242),
        );
    }
    let front = Rect::from_min_max(q(89., 54.), q(411., 204.));
    p.rect_filled(
        front.translate(vec2(0., 6. * s)),
        14. * s,
        Color32::from_black_alpha(65),
    );
    p.rect_filled(
        front,
        14. * s,
        Color32::from_rgba_unmultiplied(250, 252, 255, 246),
    );
    p.rect_stroke(
        front,
        14. * s,
        Stroke::new(1. * s, Color32::from_white_alpha(215)),
        StrokeKind::Inside,
    );
    lights(p, q, s, 108., 70.);
    p.rect_filled(
        Rect::from_min_max(q(89., 87.), q(180., 204.)),
        0.,
        Color32::from_rgb(239, 245, 253),
    );
    p.rect_filled(
        Rect::from_min_max(q(103., 104.), q(164., 112.)),
        4. * s,
        Color32::from_rgb(75, 139, 230),
    );
    for y in [125., 144., 163., 182.] {
        p.rect_filled(
            Rect::from_min_max(q(103., y), q(160., y + 5.)),
            2. * s,
            Color32::from_rgb(181, 203, 232),
        );
    }
    p.rect_filled(
        Rect::from_min_max(q(199., 104.), q(375., 112.)),
        4. * s,
        Color32::from_rgb(158, 185, 222),
    );
    for y in [126., 145., 164.] {
        p.rect_filled(
            Rect::from_min_max(q(199., y), q(352., y + 6.)),
            3. * s,
            Color32::from_rgb(216, 228, 243),
        );
    }
}

fn controls(p: &Painter, q: &impl Fn(f32, f32) -> Pos2, s: f32) {
    p.rect_filled(
        Rect::from_min_max(q(0., 0.), q(650., 240.)),
        20. * s,
        Color32::from_rgb(29, 88, 190),
    );
    let panel = Rect::from_min_max(q(143., 22.), q(507., 218.));
    p.rect_filled(
        panel.translate(vec2(0., 5. * s)),
        18. * s,
        Color32::from_black_alpha(55),
    );
    p.rect_filled(
        panel,
        18. * s,
        Color32::from_rgba_unmultiplied(248, 251, 255, 246),
    );
    p.rect_stroke(
        panel,
        18. * s,
        Stroke::new(1. * s, Color32::from_white_alpha(200)),
        StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_min_max(q(163., 43.), q(324., 96.)),
        12. * s,
        Color32::from_rgb(235, 243, 253),
    );
    p.rect_filled(
        Rect::from_min_max(q(337., 43.), q(487., 96.)),
        12. * s,
        Color32::from_rgb(235, 243, 253),
    );
    crate::glyph::draw(
        p,
        q(188., 69.),
        27. * s,
        "wifi",
        Color32::from_rgb(34, 116, 225),
    );
    crate::glyph::draw(
        p,
        q(364., 69.),
        27. * s,
        "bluetooth",
        Color32::from_rgb(34, 116, 225),
    );
    p.circle_filled(q(291., 70.), 6. * s, Color32::from_rgb(52, 135, 232));
    p.circle_filled(q(455., 70.), 6. * s, Color32::from_rgb(52, 135, 232));
    for (y, icon) in [(126., "brightness"), (165., "volume")] {
        crate::glyph::draw(
            p,
            q(178., y),
            20. * s,
            icon,
            Color32::from_rgb(89, 117, 155),
        );
        p.rect_filled(
            Rect::from_min_max(q(205., y - 3.), q(465., y + 3.)),
            3. * s,
            Color32::from_rgb(215, 226, 241),
        );
        p.rect_filled(
            Rect::from_min_max(
                q(205., y - 3.),
                q(if y < 140. { 358. } else { 416. }, y + 3.),
            ),
            3. * s,
            Color32::from_rgb(48, 128, 232),
        );
        p.circle_filled(
            q(if y < 140. { 358. } else { 416. }, y),
            9. * s,
            Color32::WHITE,
        );
        p.circle_stroke(
            q(if y < 140. { 358. } else { 416. }, y),
            9. * s,
            Stroke::new(1. * s, Color32::from_black_alpha(35)),
        );
    }
}

fn finish(p: &Painter, rect: Rect, q: &impl Fn(f32, f32) -> Pos2, s: f32) {
    p.rect_filled(rect, 20. * s, Color32::from_rgb(221, 242, 253));
    let center = q(325., 121.);
    p.circle_filled(
        center + vec2(0., 5. * s),
        57. * s,
        Color32::from_black_alpha(25),
    );
    p.circle_filled(center, 57. * s, Color32::from_rgb(45, 190, 125));
    p.circle_stroke(
        center,
        57. * s,
        Stroke::new(2. * s, Color32::from_white_alpha(180)),
    );
    p.add(Shape::line(
        vec![q(293., 121.), q(316., 144.), q(359., 92.)],
        Stroke::new(10. * s, Color32::WHITE),
    ));
    for (x, y, color, r) in [
        (105., 55., 0x3c8eea, 4.),
        (166., 182., 0xffbb4d, 3.),
        (490., 62., 0x6e6adf, 4.),
        (543., 164., 0x38b887, 3.),
        (80., 145., 0xf07a68, 3.),
        (568., 114., 0xffc94c, 4.),
        (211., 53., 0x4aa6ed, 3.),
        (448., 193., 0xef7388, 3.),
    ] {
        p.circle_filled(
            q(x, y),
            r * s,
            Color32::from_rgb((color >> 16) as u8, (color >> 8) as u8, color as u8),
        );
    }
}

fn lights(p: &Painter, q: &impl Fn(f32, f32) -> Pos2, s: f32, x: f32, y: f32) {
    for (i, color) in [0xff5f57, 0xffbd2e, 0x28c840].into_iter().enumerate() {
        let c = q(x + i as f32 * 14., y);
        p.circle_filled(
            c,
            4.2 * s,
            Color32::from_rgb((color >> 16) as u8, (color >> 8) as u8, color as u8),
        );
        p.circle_stroke(
            c,
            4.2 * s,
            Stroke::new(0.6 * s, Color32::from_black_alpha(35)),
        );
    }
}
