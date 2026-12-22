//! Everyday tools. Use broad strokes and keep the silhouettes distinct at 24 px.
use super::*;

pub(super) fn files(i: &mut Icon) {
    i.shadow(32., 55., 42.);
    i.panel([5., 11., 31., 34.], 6., 0x13bdb8, 0x007495);
    i.panel([5., 17., 57., 55.], 7., 0x14abb8, 0x055d8a);
    i.bar((12., 16.), (22., 16.), 3.2, 0xffdf77);
    i.facet(
        &[(13., 23.), (49., 13.), (54., 36.), (16., 44.)],
        3.5,
        0xc4e9ff,
        0x99bcf7,
    );
    i.panel([12., 21., 53., 47.], 4., 0xffffff, 0xd5edff);
    i.facet(
        &[(5., 28.), (61., 25.), (56., 56.), (5., 56.)],
        7.,
        0x019baa,
        0x006487,
    );
    i.facet(
        &[(5., 27.), (61., 24.), (56., 54.), (5., 54.)],
        7.,
        0x5cf5de,
        0x00a4ba,
    );
    i.bar((13., 34.), (23., 33.5), 3.5, 0xf5fffa);
}

pub(super) fn terminal(i: &mut Icon) {
    i.shadow(32., 55., 42.);
    i.panel([5., 12., 59., 56.], 10., 0x6d90ff, 0x414be1);
    i.panel([5., 9., 59., 53.], 10., 0x4b5e8c, 0x111c3a);
    i.panel([6.3, 10.4, 57.7, 51.6], 8.7, 0x2a3959, 0x0c132b);
    if !i.small() {
        i.bar((14., 16.), (24., 16.), 1.6, 0x8296b9);
    }
    i.bar((17., 24.), (25., 31.5), 4.8, 0x6affdb);
    i.bar((25., 31.5), (17., 39.), 4.8, 0x6affdb);
    i.bar((32., 39.), (45., 39.), 4.6, 0xf4f9ff);
}

pub(super) fn monitor(i: &mut Icon) {
    i.shadow(32., 56., 34.);
    i.facet(
        &[
            (32., 2.),
            (58., 14.),
            (58., 50.),
            (32., 62.),
            (6., 50.),
            (6., 14.),
        ],
        11.,
        0x18ceb8,
        0x086576,
    );
    i.facet(
        &[
            (32., 5.),
            (56., 16.),
            (56., 48.),
            (32., 59.),
            (8., 48.),
            (8., 16.),
        ],
        10.,
        0x087c86,
        0x06324c,
    );
    let path = [
        (15., 33.),
        (22., 33.),
        (27., 23.),
        (34., 42.),
        (40., 29.),
        (43., 33.),
        (49., 33.),
    ];
    for pair in path.windows(2) {
        i.bar(pair[0], pair[1], 3.8, 0x5efee1);
    }
    if !i.small() {
        i.dot((32., 15.), 1.65, 0xbcfff5, 0x3cd2cf);
    }
}

pub(super) fn settings(i: &mut Icon) {
    i.shadow(32., 56., 38.);
    i.panel([8., 6., 56., 58.], 13., 0x979cff, 0x4548a8);
    i.panel([9., 7., 55., 56.], 12., 0x7778ec, 0x322b91);
    for (x, y) in [(24., 19.), (40., 32.), (29., 45.)] {
        i.bar((18., y + 0.8), (46., y + 0.8), 4.4, 0x8782f5);
        i.bar((18., y), (46., y), 4.2, 0x342d89);
        i.bar((18., y), (x, y), 4.2, 0xb9bfff);
        i.dot((x, y + 1.3), 5.45, 0x4e49a4, 0x282670);
        i.dot((x, y), 5.3, 0xffffff, 0xd0dfff);
    }
}
