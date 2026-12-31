//! Paper, enamel and folded edges, drawn on the shared Vetrune grid.
use super::*;

pub(super) fn calendar(i: &mut Icon) {
    i.shadow(32., 56., 38.);
    i.panel([6.5, 11., 57.5, 57.], 9., 0xd5deed, 0x9caccc);
    i.panel([7., 10., 57., 54.], 9., 0xffffff, 0xf9f4e6);
    i.panel([7., 9., 57., 24.], 6., 0x2bd7bd, 0x008888);
    for x in [19., 45.] {
        i.dot((x, 15.), 3.9, 0x09465b, 0x079996);
        i.bar((x, 7.), (x, 15.), 4.2, 0x273651);
    }
    // Use the current day, including in the compact launcher list.
    i.finish();
    let day = chrono::Local::now().format("%-d").to_string();
    let font = FontId::proportional(25. * i.scale);
    let center = i.pos((32., 37.5));
    for x in [-0.3, 0.3] {
        i.painter.text(
            center + vec2(x * i.scale, 0.),
            Align2::CENTER_CENTER,
            &day,
            font.clone(),
            rgb(0x18304c),
        );
    }
}

pub(super) fn notes(i: &mut Icon) {
    i.shadow(32., 56., 35.);
    i.panel([10., 6., 54., 58.], 8., 0xb190ff, 0x683fba);
    i.panel([13., 9., 53., 55.5], 6., 0xfff5f3, 0xddd6fa);
    i.panel([10., 6., 54., 53.], 8., 0xe7cdff, 0x9f80fa);
    i.panel([10., 6., 19., 53.], 5., 0xac7aee, 0x6834be);
    for (y, end) in [(20., 45.), (29., 42.), (38., 36.)] {
        i.bar((26., y), (end, y), 3.2, 0x6441ad);
    }
    i.panel([39., 42., 48., 58.], 2., 0xff9972, 0xec325e);
}

pub(super) fn mail(i: &mut Icon) {
    i.shadow(32., 55., 43.);
    i.facet(
        &[(5., 23.), (32., 3.), (59., 23.), (59., 52.), (5., 52.)],
        6.,
        0x409efa,
        0x273fa9,
    );
    i.panel([13., 13., 51., 45.], 5., 0xffffff, 0xddefff);

    i.bar((21., 21.), (42., 21.), 2.5, 0x86a6cf);
    if !i.small() {
        i.bar((21., 27.), (35., 27.), 2.4, 0xb3cde7);
    }
    i.facet(&[(5., 21.), (49., 55.), (5., 55.)], 4., 0x72e6ff, 0x4186ff);
    i.facet(
        &[(59., 21.), (59., 55.), (15., 55.)],
        4.,
        0x28c2ff,
        0x2670ef,
    );
    i.facet(&[(4., 55.), (32., 31.), (60., 55.)], 5., 0x539fff, 0x255aea);
    i.dot((47., 44.), 7., 0xff9576, 0xfa3c63);
    i.dot((47., 44.), 2.5, 0xffffff, 0xfff6dd);
}

pub(super) fn editor(i: &mut Icon) {
    i.shadow(30., 56., 35.);
    i.panel([7., 5.2, 50., 57.], 8., 0xc0d2ed, 0x8da2c6);
    i.panel([8., 6., 49., 54.5], 7., 0xffffff, 0xe3eeff);
    for (y, x) in [(17., 38.), (25., 32.), (33., 25.)] {
        i.bar((16., y), (x, y), 3., 0x7690bd);
    }
    // The pencil sits over the sheet. A warm bevel keeps its tip distinct.
    i.facet(
        &[(20., 54.), (24., 41.), (34., 50.)],
        1.8,
        0xffc877,
        0xffac47,
    );
    i.facet(
        &[(20., 54.), (22., 48.), (26., 52.)],
        0.8,
        0x353e5b,
        0x192239,
    );
    i.facet(
        &[(24., 41.), (51., 14.), (61., 24.), (34., 51.)],
        1.6,
        0xff9c4c,
        0xe83d38,
    );
    i.facet(
        &[(24., 41.), (51., 14.), (56., 19.), (29., 46.)],
        1.,
        0xffc359,
        0xff8423,
    );
    i.bar((49., 17.), (58., 26.), 3., 0xffebc5);
    i.facet(
        &[(49., 16.), (55., 10.), (65., 20.), (59., 26.)],
        3.,
        0xff9589,
        0xf64771,
    );
}

pub(super) fn print(i: &mut Icon) {
    i.shadow(32., 56., 39.);
    i.panel([4., 4., 60., 60.], 15., 0x213958, 0x10223c);
    i.panel([17., 10., 47., 27.], 3., 0x5ee7d5, 0x2e8bff);
    i.panel([10., 20., 54., 45.], 7., 0xe2faff, 0xb4dafa);
    i.panel([12.5, 22.5, 51.5, 42.5], 5., 0x415f82, 0x203959);
    i.dot((45., 28.5), 2.5, 0xa5ffeb, 0x36daba);
    i.panel([17., 36., 47., 53.], 2., 0xffffff, 0xdceeff);
    i.bar((23., 41.5), (41., 41.5), 2.4, 0x308ae9);
    i.bar((23., 47.), (35., 47.), 2.4, 0x308ae9);
}
