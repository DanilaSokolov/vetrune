use eframe::egui::{Color32, Painter, Pos2, Rect};

// Keep common locations recognizable on Linux without an imported pack.
pub(super) fn draw(p: &Painter, center: Pos2, size: f32, name: &str) {
    use eframe::egui::{Shape, Stroke, StrokeKind, vec2};
    let u = size / 128.;
    let q = |x: f32, y: f32| center + vec2(x - 64., y - 64.) * u;
    let ink = Color32::from_rgba_unmultiplied(0, 100, 166, 53);
    let stroke = |width: f32| Stroke::new((u * width).max(0.75 / p.ctx().pixels_per_point()), ink);
    let rect = |l, t, r, b| Rect::from_min_max(q(l, t), q(r, b));
    let line = |a, b, w| {
        p.line_segment([a, b], stroke(w));
    };
    match name {
        "DownloadsFolder" => {
            p.circle_filled(q(64., 69.), 26.5 * u, ink);
            let paper = Color32::from_rgb(120, 211, 253);
            p.rect_filled(rect(58., 51., 70., 70.), 0, paper);
            p.add(Shape::convex_polygon(
                vec![q(49., 68.), q(79., 68.), q(64., 87.)],
                paper,
                Stroke::NONE,
            ));
        }
        "DocumentsFolderIcon" => {
            p.add(Shape::closed_line(
                vec![
                    q(44., 44.),
                    q(66., 44.),
                    q(84., 62.),
                    q(84., 94.),
                    q(44., 94.),
                ],
                stroke(3.),
            ));
            p.add(Shape::convex_polygon(
                vec![q(66., 44.), q(84., 62.), q(66., 62.)],
                ink,
                Stroke::NONE,
            ));
        }
        "DesktopFolderIcon" => {
            p.rect_stroke(
                rect(34., 42., 94., 95.),
                4. * u,
                stroke(3.),
                StrokeKind::Inside,
            );
            p.rect_filled(rect(36., 45., 92., 52.), u, ink);
        }
        "PicturesFolderIcon" => {
            p.rect_filled(rect(35., 54., 93., 90.), 4. * u, ink);
            p.rect_filled(rect(52., 48., 76., 55.), 3. * u, ink);
            p.circle_stroke(
                q(64., 72.),
                11.5 * u,
                Stroke::new(3. * u, Color32::from_rgb(115, 207, 249)),
            );
        }
        "MusicFolderIcon" => {
            for (x, y) in [(46., 90.), (75., 83.)] {
                p.circle_filled(q(x, y), 7.5 * u, ink);
                line(q(x + 6., y - 4.), q(x + 6., y - 37.), 4.);
            }
            p.add(Shape::convex_polygon(
                vec![q(50., 47.), q(83., 40.), q(83., 53.), q(50., 60.)],
                ink,
                Stroke::NONE,
            ));
        }
        "MovieFolderIcon" => {
            p.rect_stroke(rect(40., 44., 88., 94.), u, stroke(3.), StrokeKind::Inside);
            for (x, edge) in [(49., 43.), (79., 85.)] {
                line(q(x, 46.), q(x, 92.), 3.);
                for y in [51., 57., 63., 69., 75., 81., 87.] {
                    line(q(edge, y), q(x, y), 2.);
                }
            }
            line(q(51., 69.), q(77., 69.), 3.);
        }
        "ApplicationsFolderIcon" => {
            line(q(44., 92.), q(46., 88.), 7.);
            line(q(52., 78.), q(70., 46.), 7.);
            line(q(58., 46.), q(61., 51.), 7.);
            line(q(69., 65.), q(84., 92.), 7.);
            line(q(37., 80.), q(69., 80.), 7.);
            line(q(84., 80.), q(91., 80.), 7.);
        }
        "DeveloperFolderIcon" => {
            line(q(38., 91.), q(79., 53.), 6.);
            p.add(Shape::convex_polygon(
                vec![
                    q(65., 41.),
                    q(76., 44.),
                    q(83., 50.),
                    q(92., 60.),
                    q(86., 65.),
                    q(76., 54.),
                ],
                ink,
                Stroke::NONE,
            ));
        }
        "UtilitiesFolder" => {
            line(q(44., 89.), q(77., 56.), 7.);
            p.circle_filled(q(79., 54.), 9. * u, ink);
            line(q(44., 49.), q(63., 68.), 10.);
            line(q(63., 68.), q(87., 91.), 5.);
        }
        "LibraryFolderIcon" => {
            p.add(Shape::convex_polygon(
                vec![q(37., 57.), q(64., 42.), q(91., 57.)],
                ink,
                Stroke::NONE,
            ));
            for x in [46., 58., 70., 82.] {
                line(q(x, 62.), q(x, 86.), 4.);
            }
            for (x, y) in [(41., 89.), (38., 93.)] {
                line(q(x, y), q(128. - x, y), 2.5);
            }
        }
        "UsersFolderIcon" | "PublicFolderIcon" => {
            let paper = Color32::from_rgb(125, 211, 251);
            if name == "UsersFolderIcon" {
                p.circle_filled(q(64., 69.), 27. * u, ink);
                p.circle_filled(q(64., 63.), 10. * u, paper);
                p.rect_filled(rect(47., 77., 81., 86.), 4. * u, paper);
            } else {
                p.add(Shape::convex_polygon(
                    vec![q(64., 39.), q(94., 69.), q(64., 99.), q(34., 69.)],
                    ink,
                    Stroke::NONE,
                ));
                p.circle_filled(q(61., 55.), 3.5 * u, paper);
                let step = Stroke::new(3. * u, paper);
                for (a, b) in [
                    (q(64., 61.), q(61., 73.)),
                    (q(61., 73.), q(55., 82.)),
                    (q(61., 73.), q(70., 83.)),
                    (q(64., 61.), q(73., 65.)),
                    (q(64., 61.), q(54., 68.)),
                ] {
                    p.line_segment([a, b], step);
                }
            }
        }
        "SitesFolderIcon" => {
            p.circle_stroke(q(64., 69.), 25. * u, stroke(3.));
            p.add(Shape::convex_polygon(
                vec![q(47., 85.), q(61., 65.), q(81., 52.), q(67., 73.)],
                ink,
                Stroke::NONE,
            ));
        }
        "SystemFolderIcon" => {
            line(q(46., 45.), q(82., 93.), 7.);
            line(q(82., 45.), q(46., 93.), 7.);
        }
        _ => {}
    }
}
