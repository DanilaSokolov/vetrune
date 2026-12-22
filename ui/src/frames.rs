//! Backgrounds for grouped controls, dialogs and menus.
use crate::Palette;
use egui::*;

/// A translucent settings group.
pub fn card() -> Frame {
    Frame::NONE
        .fill(Color32::from_white_alpha(236))
        .corner_radius(15)
        .inner_margin(15)
        .stroke(Stroke::new(1_f32, Color32::from_white_alpha(230)))
        .shadow(Shadow {
            offset: [0, 3],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(20),
        })
}

/// A compact context menu with a soft drop shadow.
pub fn menu() -> Frame {
    Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(249, 250, 254, 249))
        .stroke(Stroke::new(1_f32, Color32::from_black_alpha(19)))
        .corner_radius(13)
        .inner_margin(6)
        .shadow(Shadow {
            offset: [0, 5],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(46),
        })
}

/// A rounded group of toolbar buttons.
pub fn pill() -> Frame {
    Frame::NONE
        .fill(Color32::from_white_alpha(226))
        .stroke(Stroke::new(1_f32, Color32::from_white_alpha(210)))
        .shadow(Shadow {
            offset: [0, 2],
            blur: 10,
            spread: 0,
            color: Color32::from_black_alpha(24),
        })
        .corner_radius(19)
        .inner_margin(Margin::symmetric(4, 2))
}

/// An opaque modal surface.
pub fn dialog() -> Frame {
    Frame::new()
        .fill(Color32::WHITE)
        .inner_margin(21)
        .corner_radius(18)
        .stroke(Stroke::new(1_f32, Color32::from_black_alpha(32)))
}

/// A floating group, such as Control Center or a menu bar panel.
pub fn popover() -> Frame {
    menu()
        .fill(Color32::from_rgba_unmultiplied(249, 250, 254, 238))
        .stroke(Stroke::new(1_f32, Color32::from_white_alpha(194)))
        .corner_radius(18)
        .inner_margin(11)
        .shadow(Shadow {
            offset: [0, 7],
            blur: 25,
            spread: 1,
            color: Color32::from_black_alpha(46),
        })
}

/// Tint only the backing layer. Icons and text keep their full contrast.
pub fn glass(frame: Frame, opacity: u8) -> Frame {
    let alpha = (u16::from(opacity.min(100)) * 255 / 100) as u8;
    frame
        .fill(Color32::from_rgba_unmultiplied(249, 251, 255, alpha))
        .stroke(Stroke::new(1_f32, Color32::from_white_alpha(alpha)))
        .shadow(Shadow {
            offset: [0, 6],
            blur: 22,
            spread: 1,
            color: Color32::from_black_alpha(alpha / 6),
        })
}

impl Palette {
    pub fn background(self) -> Color32 {
        self.surface.unwrap_or(crate::rgb(0xf6f8fc))
    }

    /// Rounded application surface. The host reserves space for the title bar.
    pub fn window(self) -> Frame {
        Frame::NONE.fill(self.background()).corner_radius(22)
    }

    /// Opaque sidebar for windows without a compositor-provided backdrop.
    pub fn sidebar_fill(self) -> Color32 {
        crate::rgb(0xe2ebf7).blend(self.sidebar)
    }

    /// A solid window with a cutout for the live glass layer supplied by the
    /// compositor. Matching quarter arcs keep the outer and inner rims concentric.
    pub fn sheet(self, ui: &Ui, side: Rect, body: Color32, classic: bool) {
        let p = ui.painter();
        let outer = ui.max_rect().expand(7.);
        let body = self.surface.unwrap_or(body);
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
            self.sidebar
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
}
