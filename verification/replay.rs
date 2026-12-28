// SPDX-License-Identifier: GPL-3.0-only
// Replay a single fixed-refresh COSMIC_KMS_TRACE stream with recorded costs.
#![allow(dead_code)]
include!(env!("TIMINGS_RS"));

fn main() {
    use std::io::BufRead;
    let interval: u64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let mode = std::env::args().nth(2);
    let batch = mode.as_deref() == Some("--batch");
    let motion = mode.as_deref() == Some("--motion");
    let (mut extended, mut new_late, mut new_tight) = (0, 0, 0);
    let ns = Duration::from_nanos;
    let mut t = Timings {
        refresh_interval_ns: Some(NonZeroU64::new(interval).unwrap()),
        min_refresh_interval_ns: None,
        vrr: false,
        vendor: None,
        stats: None,
        extra_margin: Duration::ZERO,
        budget: FrameBudget::default(),
        pending_frame: None,
        previous_frames: VecDeque::new(),
    };
    let (mut early, mut stale, mut tight, mut late) = (0, 0, 0, 0);
    let mut last = Duration::ZERO;
    let (mut idle, mut idle_wait_ns, mut idle_misses) = (0, 0u128, 0);
    let jitter = (ns(interval) / 16).min(Duration::from_micros(750));
    let mut dropped = 0;
    let (mut frames, mut misses, mut close, mut wait_ns) = (0, 0, 0, 0u128);
    for line in std::io::stdin().lock().lines().skip(1) {
        let v: Vec<u64> = line
            .unwrap()
            .split(',')
            .take(if motion { 32 } else { 16 }) // Later columns can include nonnumeric client attribution.
            .map(|s| s.parse().unwrap())
            .collect();
        assert!(v.len() >= 16);
        let now = ns(v[1]);
        let presented = ns(v[11]);
        if v[13] == 0 || v[15] != dropped {
            t.previous_frames.clear();
            t.extra_margin = Duration::ZERO;
            t.budget = FrameBudget::default();
            dropped = v[15];
            last = Duration::ZERO;
            continue;
        }
        let (target, wait) = t.next_frame(now);
        let wait = if batch { t.batch_delay(now, target, wait) } else { wait };
        // Cursor changes are a proxy. The trace lacks input timestamps and
        // does not distinguish forced redraws or simultaneous key events.
        let wait = if motion {
            assert!(v.len() >= 32, "motion replay requires plane data");
            let recorded = ns(v[2] - v[1]);
            if v[30] == 1 && !recorded.is_zero() && !wait.is_zero() && target == ns(v[10]) {
                let age = (ns(interval) / 4).saturating_sub(recorded);
                let proposed = t.motion_delay(now, target, now.saturating_sub(age), recorded);
                let extra = proposed.saturating_sub(recorded);
                let before = ns(v[9]);
                let after = before + extra;
                let tight = target.saturating_sub(Duration::from_millis(1));
                extended += usize::from(!extra.is_zero());
                new_late += usize::from(before <= target && after > target);
                new_tight += usize::from(before <= tight && after > tight);
                recorded + extra
            } else {
                recorded
            }
        } else {
            wait
        };
        // Keep the observed dispatch lag and submission cost. No simulated
        // change to subsequent event arrival or actual presentation times.
        let submitted = now + wait + ns(v[9] - v[2]);
        if !target.is_zero() {
            if !last.is_zero() && now.saturating_sub(last) >= ns(interval) + jitter {
                idle += 1;
                idle_wait_ns += wait.as_nanos();
                idle_misses += usize::from(submitted > target);
            }
            frames += 1;
            wait_ns += wait.as_nanos();
            misses += usize::from(submitted > target);
            close += usize::from(submitted + Duration::from_millis(1) > target);
        }
        if now < last && last - now < ns(interval) {
            early += 1;
            let deadline = last + ns(interval);
            stale += usize::from(target != deadline);
            tight += usize::from(submitted + Duration::from_millis(1) > deadline);
            late += usize::from(submitted > deadline);
        }
        t.update_margin(target, presented, submitted, ns(v[4] - v[2]));
        t.previous_frames.push_back(Frame {
            render_start: ns(v[4]).into(),
            render_duration_elements: ns(v[5] - v[4]),
            render_duration_draw: ns(v[6] - v[5]),
            presentation_submitted: ns(v[9]).into(),
            presentation_presented: presented.into(),
        });
        if t.previous_frames.len() > 5 {
            t.previous_frames.pop_front();
        }
        last = presented;
    }
    if motion {
        println!("extended={extended} additional_late={new_late} additional_under_1ms={new_tight}");
    }
    println!(
        "frames={frames} submitted_after_target={misses} under_1ms={close} total_wait_ns={wait_ns}"
    );
    println!("idle_frames={idle} idle_submitted_late={idle_misses} idle_wait_ns={idle_wait_ns}");
    println!("early={early} stale_targets={stale} under_1ms_slack={tight} submitted_late={late}");
}
