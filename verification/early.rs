// Run from the repository root with the release dependencies built.
#![allow(dead_code)]
include!("../src/backend/kms/surface/timings.rs");

fn main() {
    let ms = Duration::from_millis;
    let last = ms(100);
    let mut t = Timings {
        refresh_interval_ns: NonZeroU64::new(16_000_000),
        min_refresh_interval_ns: None,
        vrr: false,
        vendor: None,
        stats: None,
        extra_margin: Duration::ZERO,
        budget: FrameBudget::default(),
        pending_frame: None,
        previous_frames: VecDeque::from([Frame {
            render_start: ms(95).into(),
            render_duration_elements: Duration::ZERO,
            render_duration_draw: ms(2),
            presentation_submitted: ms(97).into(),
            presentation_presented: last.into(),
        }]),
    };
    let (target, delay) = t.next_frame(ms(99));
    println!("now=99ms last={last:?} target={target:?} timer={delay:?}");
    assert_eq!(target, last + ms(16));
    t.update_margin(target, ms(116), ms(101), Duration::ZERO);
    assert_eq!(t.extra_margin, Duration::ZERO);
    println!(
        "extra margin after presentation at 116ms: {:?}",
        t.extra_margin
    );
}
