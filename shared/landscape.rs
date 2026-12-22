//! Built-in Vetrune wallpaper, shared between the shell and auxiliary displays.
pub fn color(x: f32, y: f32, variant: usize) -> [u8; 3] {
    use std::f32::consts::TAU;
    let mut rgb = [29. + 120. * y, 92. + 130. * y, 198. + 50. * y];
    for (k, base) in [
        [118., 232., 251.],
        [34., 160., 245.],
        [38., 85., 224.],
        [32., 42., 163.],
        [20., 27., 90.],
    ]
    .iter()
    .enumerate()
    {
        let t = k as f32;
        let d =
            y - 0.34 - t * 0.125 - 0.21 * (x * 4.4 + t * 0.52).sin() - 0.058 * (TAU * x + t).cos();
        if d >= 0. {
            for c in 0..3 {
                rgb[c] = base[c] * (0.56 + 0.44 * (-d * 7.).exp()) + 35. * (-d * 90.).exp();
            }
        }
    }
    // Ice-blue folds run through the lower band and under the Dock.
    let fold = y - 0.93 + 0.095 * (x * 6.6 - 2.4).sin() - 0.045 * (x * 11.).cos();
    let glow = (-fold.abs() * 15.).exp();
    let crest = (-fold.abs() * 110.).exp();
    let veil = if fold > 0. { 0.62 } else { 0.16 };
    rgb[0] += glow * veil * 25. + crest * 10.;
    rgb[1] += glow * veil * 146. + crest * 21.;
    rgb[2] += glow * veil * 184. + crest * 30.;
    rgb = match variant {
        1 => [rgb[2], rgb[0] * 0.7 + 35., rgb[1] * 0.7 + 40.],
        2 => [rgb[0] * 0.4, rgb[2] * 0.74, rgb[1] * 0.85],
        3 => [rgb[0] * 0.35, rgb[1] * 0.25, rgb[2] * 0.47],
        _ => rgb,
    };

    [rgb[0] as u8, rgb[1] as u8, rgb[2] as u8]
}
