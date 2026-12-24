// SPDX-License-Identifier: GPL-3.0-only
/// Prefer landscape cards. Penalize unused cells so three desktops fit
/// across an ultrawide and a portrait monitor stacks two vertically.
pub(super) fn columns(count: usize, width: i32, height: i32) -> usize {
    let aspect = width.max(1) as f64 / height.max(1) as f64;
    let score = |cols: usize| {
        let rows = count.div_ceil(cols);
        let shape = aspect * rows as f64 / cols as f64;
        let unused = (cols * rows - count) as f64 / count as f64;
        (shape / 1.5).ln().abs() + unused * 0.9
    };
    (1..=count)
        .min_by(|&a, &b| score(a).total_cmp(&score(b)))
        .unwrap_or(1)
}

#[test]
fn layouts() {
    assert_eq!(columns(0, 0, 0), 1);
    assert_eq!(columns(2, 3840, 2160), 2);
    assert_eq!(columns(2, 1080, 1920), 1);
    assert_eq!(columns(4, 1920, 1200), 2);
    assert_eq!(columns(6, 1920, 1080), 3);
    assert_eq!(columns(9, 3840, 2160), 3);
}
