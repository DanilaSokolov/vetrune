use eframe::egui::{
    Align2, Color32, ColorImage, Context, FontId, Id, Mesh, Painter, Pos2, Rect, TextureHandle,
    TextureOptions, Vec2, vec2,
};
use image::DynamicImage;
use std::{path::Path, process::Command};

const ICON_SIZES: &[u32] = &[16, 22, 24, 32, 48, 64, 96, 128, 192, 256, 384, 512, 1024];

/// Resolve installed hicolor icons without opening arbitrary paths from
/// Wayland app IDs or desktop files. Cache misses as well as textures.
pub fn installed(p: &Painter, r: Rect, name: &str) -> bool {
    if name.is_empty()
        || name.len() > 200
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-+".contains(&c))
    {
        return false;
    }
    let tier = crate::display::icon_tier(r.width());
    let id = Id::new(("vetrune-hicolor", name, tier));
    let cache = p
        .ctx()
        .data_mut(|data| data.get_temp::<InstalledIconCache>(id));
    let cache = cache.unwrap_or_else(|| {
        let texture = resolve_installed(p.ctx(), name, tier);
        let result = InstalledIconCache { texture };
        p.ctx()
            .data_mut(|data| data.insert_temp(id, result.clone()));
        result
    });
    let Some(texture) = cache.texture else {
        return false;
    };
    let rect = pixel_aligned(p.ctx(), r.shrink(r.width() * 0.06));
    p.image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
    true
}

#[derive(Clone, Default)]
struct InstalledIconCache {
    texture: Option<TextureHandle>,
}

fn resolve_installed(ctx: &Context, name: &str, tier: u32) -> Option<TextureHandle> {
    let image = find_svg(name, tier).or_else(|| find_png(name, tier))?;
    let rgba = if image.width().max(image.height()) > tier {
        image.resize(tier, tier, image::imageops::FilterType::Lanczos3)
    } else {
        image
    }
    .into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let pixels = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Some(ctx.load_texture(
        format!("vetrune-hicolor-{name}-{tier}"),
        pixels,
        TextureOptions::LINEAR,
    ))
}

fn find_png(name: &str, target: u32) -> Option<DynamicImage> {
    let mut sizes = ICON_SIZES
        .iter()
        .copied()
        .filter(|size| *size >= target)
        .collect::<Vec<_>>();
    sizes.extend(
        ICON_SIZES
            .iter()
            .copied()
            .rev()
            .filter(|size| *size < target),
    );
    for size in sizes {
        for group in ["apps", "places", "emblems"] {
            let path = format!("/usr/share/icons/hicolor/{size}x{size}/{group}/{name}.png");
            if let Ok(image) = image::open(&path) {
                return Some(image);
            }
        }
    }
    image::open(format!("/usr/share/pixmaps/{name}.png")).ok()
}

fn find_svg(name: &str, target: u32) -> Option<DynamicImage> {
    let mut paths = Vec::new();
    for group in ["apps", "places", "emblems"] {
        paths.push(format!(
            "/usr/share/icons/hicolor/scalable/{group}/{name}.svg"
        ));
    }
    paths.push(format!("/usr/share/pixmaps/{name}.svg"));
    paths
        .into_iter()
        .find_map(|path| render_svg(Path::new(&path), target))
}

fn render_svg(path: &Path, target: u32) -> Option<DynamicImage> {
    if !path.is_file() {
        return None;
    }
    let output = Command::new("rsvg-convert")
        .args(["-a", "-w", &target.to_string(), "-h", &target.to_string()])
        .arg(path)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| image::load_from_memory(&output.stdout).ok())
        .flatten()
}

fn pixel_aligned(ctx: &Context, rect: Rect) -> Rect {
    let scale = ctx.pixels_per_point().max(1.0);
    Rect::from_min_max(
        Pos2::new(
            (rect.min.x * scale).round() / scale,
            (rect.min.y * scale).round() / scale,
        ),
        Pos2::new(
            (rect.max.x * scale).round() / scale,
            (rect.max.y * scale).round() / scale,
        ),
    )
}

/// All built-ins share a 64-unit canvas. Theme art takes precedence.
pub fn draw(p: &Painter, r: Rect, key: &str) {
    if !r.is_positive() || crate::theme::draw_app(p, r, key) {
        return;
    }
    let mut icon = Icon::new(p, r);
    match key {
        "calendar" => productivity::calendar(&mut icon),
        "mail" => productivity::mail(&mut icon),
        "notes" => productivity::notes(&mut icon),
        "editor" => productivity::editor(&mut icon),
        "files" => system::files(&mut icon),
        "terminal" => system::terminal(&mut icon),
        "monitor" => system::monitor(&mut icon),
        "settings" => system::settings(&mut icon),
        "applications" => collection(&mut icon),
        "ui-gallery" => gallery(&mut icon),
        "teleport" => teleport(&mut icon),
        "tour" => tour(&mut icon),
        "store" => store(&mut icon),
        "trash" | "trash-full" => bin(&mut icon, key == "trash-full"),
        "downloads" => inbox(&mut icon),
        _ => return,
    }
    icon.finish();
}
pub fn launcher(p: &Painter, r: Rect) {
    draw(p, r, "applications");
}
pub fn trash(p: &Painter, r: Rect, full: bool) {
    draw(p, r, if full { "trash-full" } else { "trash" });
}

#[path = "appicons/productivity.rs"]
mod productivity;
#[path = "appicons/system.rs"]
mod system;
use crate::theme::rgb;
use eframe::egui::epaint::tessellator::{Path as Outline, path};
type XY = (f32, f32);
struct Icon<'a> {
    painter: &'a Painter,
    origin: Pos2,
    scale: f32,
    pixel: f32,
    mesh: Mesh,
    path: Outline,
    points: Vec<Pos2>,
}
impl<'a> Icon<'a> {
    fn new(painter: &'a Painter, r: Rect) -> Self {
        let scale = r.width().min(r.height()) / 64.;
        Self {
            painter,
            origin: r.center() - Vec2::splat(32. * scale),
            scale,
            pixel: 1. / painter.ctx().pixels_per_point(),
            mesh: Mesh::default(),
            path: Outline::default(),
            points: Vec::with_capacity(48),
        }
    }
    fn pos(&self, (x, y): XY) -> Pos2 {
        self.origin + vec2(x, y) * self.scale
    }
    fn small(&self) -> bool {
        self.scale * 64. < 34.
    }
    fn finish(&mut self) {
        if !self.mesh.vertices.is_empty() {
            self.painter.add(std::mem::take(&mut self.mesh));
        }
    }
    // Append each layer to one mesh. Preserve the tessellator's transparent
    // outer vertices so the fringe stays a single physical pixel at any DPI.
    fn paint(&mut self, start: u32, end: u32) {
        let first = self.mesh.vertices.len();
        self.path.fill(self.pixel, rgb(start), &mut self.mesh);
        self.path.clear();
        if start == end {
            return;
        }
        let vertices = &mut self.mesh.vertices[first..];
        let project = |p: Pos2| p.x * 0.28 + p.y;
        let (lo, hi) = vertices
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| {
                let t = project(v.pos);
                (a.min(t), b.max(t))
            });
        let span = (hi - lo).max(0.01);
        let (a, b) = (rgb(start), rgb(end));
        for v in vertices {
            if v.color.a() > 0 {
                v.color = a.lerp_to_gamma(b, (project(v.pos) - lo) / span);
            }
        }
    }
    fn panel(&mut self, [x, y, right, bottom]: [f32; 4], radius: f32, top: u32, base: u32) {
        let rect = Rect::from_min_max(self.pos((x, y)), self.pos((right, bottom)));
        path::rounded_rectangle(&mut self.points, rect, (radius * self.scale).into());
        self.path.add_line_loop(&self.points);
        self.paint(top, base);
    }
    fn dot(&mut self, center: XY, radius: f32, top: u32, base: u32) {
        self.path.add_circle(self.pos(center), radius * self.scale);
        self.paint(top, base);
    }
    // Round the corners of a convex outline with short quadratic arcs.
    fn facet(&mut self, points: &[XY], radius: f32, top: u32, base: u32) {
        self.points.clear();
        let n = points.len();
        let steps = (radius * self.scale / self.pixel)
            .sqrt()
            .ceil()
            .clamp(2., 10.) as usize;
        for (i, &point) in points.iter().enumerate() {
            let c = self.pos(point);
            if radius == 0. {
                self.points.push(c);
                continue;
            }
            let control = |j| {
                let d = self.pos(points[j]) - c;
                d.normalized() * (self.scale * radius).min(0.49 * d.length())
            };
            let (a, b) = (control((i + n - 1) % n), control((i + 1) % n));
            for j in 0..=steps {
                let t = j as f32 / steps as f32;
                self.points
                    .push(c + a * ((1. - t) * (1. - t)) + b * (t * t));
            }
        }
        self.path.add_line_loop(&self.points);
        self.paint(top, base);
    }
    fn bar(&mut self, a: XY, b: XY, width: f32, color: u32) {
        let (a, b) = (self.pos(a), self.pos(b));
        let d = (b - a).normalized();
        let n = d.rot90();
        let rad = width * 0.5 * self.scale;
        let steps = (rad / self.pixel).sqrt().ceil().clamp(2., 8.) as usize * 2;
        self.points.clear();
        for (center, sign) in [(a, -1.), (b, 1.)] {
            for i in 0..=steps {
                let (s, c) = (std::f32::consts::PI * i as f32 / steps as f32).sin_cos();
                self.points.push(center + (d * s + n * c) * (rad * sign));
            }
        }
        self.path.add_line_loop(&self.points);
        self.paint(color, color);
    }
    fn shadow(&mut self, x: f32, y: f32, width: f32) {
        // A radial fade avoids a hard ellipse or a folded antialias fringe
        // under shallow silhouettes. The dark band stays inside the icon.
        const N: u32 = 24;
        let center = self.pos((x, y));
        let index = self.mesh.vertices.len() as u32;
        self.mesh
            .colored_vertex(center, Color32::from_rgba_unmultiplied(20, 31, 69, 58));
        for n in 0..N {
            let direction = Vec2::angled(n as f32 * std::f32::consts::TAU / N as f32);
            self.mesh.colored_vertex(
                center + direction * vec2(width * 0.62, 3.6) * self.scale,
                Color32::TRANSPARENT,
            );
            self.mesh
                .add_triangle(index, index + 1 + n, index + 1 + (n + 1) % N);
        }
    }
}

// Four curved leaves rotate around an open center.
fn collection(i: &mut Icon) {
    i.shadow(32., 56., 36.);
    for (index, (light, dark)) in [
        (0xffcb58, 0xff6635),
        (0x4ff0cf, 0x00a5a1),
        (0x64baff, 0x3653ef),
        (0xcf9eff, 0x8138e9),
    ]
    .into_iter()
    .enumerate()
    {
        let turn = |mut x: f32, mut y: f32| {
            for _ in 0..index {
                (x, y) = (64. - y, x);
            }
            (x, y)
        };
        i.facet(
            &[
                turn(5., 13.),
                turn(42., 2.),
                turn(46., 18.),
                turn(32., 29.),
                turn(15., 26.),
            ],
            8.,
            light,
            dark,
        );
    }
}

fn teleport(i: &mut Icon) {
    i.shadow(32., 55., 36.);
    i.panel([4., 9., 43., 42.], 9., 0x86fefa, 0x1888d7);
    i.panel([19., 21., 60., 55.], 9., 0x6887ff, 0x4137bd);
    i.bar((28., 38.), (50., 38.), 4., 0xffffff);
    i.bar((43., 31.), (50., 38.), 4., 0xffffff);
    i.bar((43., 45.), (50., 38.), 4., 0xffffff);
}

fn gallery(i: &mut Icon) {
    i.shadow(32., 56., 34.);
    for (y, light, dark) in [
        (42., 0x9382ff, 0x5533bd),
        (31., 0x7cdfff, 0x204de0),
        (20., 0xf6ffff, 0x57bfff),
    ] {
        i.facet(
            &[(3., y), (32., y - 16.), (61., y), (32., y + 16.)],
            6.,
            light,
            dark,
        );
    }
    i.facet(
        &[(20., 20.), (32., 13.), (44., 20.), (32., 27.)],
        3.,
        0x6075f5,
        0x3734ba,
    );
}

fn store(i: &mut Icon) {
    i.shadow(32., 56., 33.);
    i.facet(
        &[
            (6., 17.),
            (32., 4.),
            (58., 17.),
            (58., 47.),
            (32., 60.),
            (6., 47.),
        ],
        5.,
        0xffb346,
        0xf0561f,
    );
    i.facet(
        &[(32., 31.), (58., 18.), (58., 47.), (32., 60.)],
        3.,
        0xfe803e,
        0xde3940,
    );
    i.facet(
        &[(5., 18.), (32., 4.), (59., 18.), (32., 32.)],
        4.,
        0xffdf74,
        0xffae35,
    );
    i.facet(
        &[(16., 12.5), (25., 8.), (51., 22.), (42., 26.5)],
        1.,
        0xfff7dc,
        0xffe5ad,
    );
    i.facet(
        &[(42., 26.), (51., 21.5), (51., 33.), (42., 37.)],
        1.5,
        0xffe9bd,
        0xffbc82,
    );
    i.bar((13., 36.), (24., 41.5), 3.5, 0xffffff);
    i.bar((18.5, 32.5), (18.5, 45.), 3.5, 0xffffff);
}

fn tour(i: &mut Icon) {
    i.shadow(32., 56., 41.);
    i.facet(
        &[(5., 15.), (24., 7.), (24., 49.), (5., 57.)],
        4.,
        0x69ebcd,
        0x16bbac,
    );
    i.facet(
        &[(23., 7.), (42., 15.), (42., 57.), (23., 49.)],
        2.,
        0x18bab7,
        0x1370a4,
    );
    i.facet(
        &[(41., 15.), (59., 7.), (59., 49.), (41., 57.)],
        4.,
        0xa1f6c6,
        0x2dcdad,
    );
    for pair in [(13., 43.), (22., 32.), (33., 40.), (45., 24.)].windows(2) {
        i.bar(pair[0], pair[1], 3.7, 0xf4fff9);
    }
    i.dot((13., 43.), 4., 0xffffff, 0xe8fff7);
    i.facet(
        &[(34., 19.), (56., 19.), (45., 36.)],
        2.,
        0xff5d39,
        0xee304d,
    );
    i.dot((45., 16.), 11., 0xff9d56, 0xff4b48);
    i.dot((45., 16.), 4.6, 0xffffff, 0xfff1d3);
}

fn bin(i: &mut Icon, full: bool) {
    i.shadow(32., 56., 35.);
    i.facet(
        &[(11., 16.), (53., 16.), (49., 57.), (15., 57.)],
        6.,
        0xb2cae6,
        0x577599,
    );
    for x in [23., 32., 41.] {
        i.bar((x, 28.), (32. + (x - 32.) * 0.82, 46.), 3.6, 0xe5f2ff);
    }
    if full {
        i.facet(
            &[(12., 10.), (26., 5.), (34., 18.), (18., 21.)],
            2.,
            0xffdb64,
            0xff995b,
        );
        i.facet(
            &[(30., 10.), (43., 4.), (51., 18.), (31., 19.)],
            2.,
            0xe5fff1,
            0x42dbc3,
        );
        i.facet(
            &[(6., 16.), (55., 9.), (57., 17.), (8., 24.)],
            4.,
            0xff975f,
            0xff4b49,
        );
    } else {
        i.panel([23., 6., 41., 18.], 5., 0x6883aa, 0x364465);
        i.panel([27., 9.5, 37., 17.], 2., 0xcadcf1, 0x98b5d4);
        i.panel([7., 13., 57., 22.], 5., 0x6588b4, 0x304775);
    }
}

fn inbox(i: &mut Icon) {
    i.shadow(32., 55., 40.);
    i.facet(
        &[
            (4., 40.),
            (11., 24.),
            (53., 24.),
            (60., 40.),
            (56., 55.),
            (8., 55.),
        ],
        5.,
        0x4167ab,
        0x1c3482,
    );
    i.facet(
        &[(4., 38.), (60., 38.), (56., 55.), (8., 55.)],
        5.,
        0x6bd9f6,
        0x3583e5,
    );
    i.bar((25., 46.), (39., 46.), 3., 0xe1f6ff);
    i.panel([27., 6., 37., 27.], 4., 0x63f1cc, 0x23d9b1);
    i.facet(
        &[(13., 21.), (51., 21.), (32., 37.)],
        4.,
        0x2cdbb6,
        0x08a599,
    );
}
