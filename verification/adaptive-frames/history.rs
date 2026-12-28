// SPDX-License-Identifier: GPL-3.0-only
#![allow(dead_code)]
include!(env!("TIMINGS_RS"));

#[test]
fn presentation_history_resets_and_bounds() {
    let ms = Duration::from_millis;
    for hz in [30, 60, 75, 100, 120, 144] {
        let period = Duration::from_nanos(1_000_000_000 / hz);
        let mut t = Timings {
            refresh_interval_ns: NonZeroU64::new(period.as_nanos() as u64),
            min_refresh_interval_ns: None,
            vrr: false,
            vendor: None,
            stats: None,
            extra_margin: Duration::ZERO,
            budget: FrameBudget::default(),
            pending_frame: None,
            previous_frames: VecDeque::new(),
        };
        let now = ms(1000);
        let target = now + period;
        let wait = period - BASE_SAFETY_MARGIN;
        for (heavy, end, work) in [(false, now - period, ms(1)), (true, now, ms(4))] {
            t.pending_frame = Some(PendingFrame {
                planned_start: None,
                render_start: (end - work).into(),
                render_duration_elements: None,
                render_duration_draw: None,
                presentation_submitted: Some(end.into()),
            });
            t.record_workload(heavy);
            t.presented(end.into(), "test", end);
            assert!(t.budget.forecast.pending.is_none());
        }
        let adjusted = t.adaptive_wait(now, target, wait);
        assert!(adjusted < wait && wait - adjusted <= period / 10);
        t.vendor = Some(0x10de);
        assert_eq!(t.adaptive_wait(now, target, wait), wait);
        t.vendor = None;
        for n in 0..=1000 {
            let delay = period * n / 1000;
            let earlier = t.adaptive_wait(now, target, delay);
            assert!(earlier <= delay && delay - earlier <= period / 10);
        }
        t.set_vrr(true);
        assert_eq!(t.adaptive_wait(now, target, wait), wait);
        t.set_vrr(false);
        assert_eq!(t.adaptive_wait(now, target, wait), wait);
        t.budget.forecast.last_heavy = Some(now);
        t.set_refresh_interval(Some(period));
        assert!(t.budget.forecast.last_heavy.is_none());
    }
}
