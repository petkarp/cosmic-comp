// SPDX-License-Identifier: GPL-3.0-only
// Build with TIMINGS_RS set to the patched surface/timings.rs.
#![allow(dead_code)]
include!(env!("TIMINGS_RS"));

fn main() {
    use std::{fs, io::BufRead};
    let ns = Duration::from_nanos;
    let probe = fs::read_to_string(std::env::args().nth(1).expect("probe.csv")).unwrap();
    let mut commits = std::collections::HashMap::new();
    let mut period = Duration::ZERO;
    for line in probe.lines().skip(2) {
        let v: Vec<_> = line
            .split(',')
            .skip(1)
            .map(|s| s.parse::<u64>().unwrap())
            .collect();
        if period.is_zero() {
            period = ns(v[2]);
        }
        assert_eq!(period, ns(v[2]));
        assert_ne!(v[4] & 2, 0);
        commits.insert((v[3], v[1]), ns(v[0]));
    }
    assert_eq!(commits.len(), 192);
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
    let (mut matched, mut retries, mut joins, mut risk) = (0, 0, 0, 0);
    let mut work = Duration::ZERO;
    let mut candidate = None;
    let mut prior_cursor = false;
    let (mut predictions, mut saved, mut tight) = (0, Duration::ZERO, 0);
    for line in std::io::stdin().lock().lines().skip(1) {
        let line = line.unwrap();
        let v: Vec<_> = line
            .split(',')
            .take(34)
            .map(|s| s.parse::<u64>().unwrap())
            .collect();
        assert_eq!(v.len(), 34);
        assert!(
            v[13] == 1 && v[15] == 0 && v[33] == 0,
            "use a contiguous hardware trace without attribution"
        );
        let target = ns(v[10]);
        let presented = ns(v[11]);
        let submitted = ns(v[9]);
        if let Some(&commit) = commits.get(&(v[0], v[11])) {
            matched += 1;
            if let Some((seq, queued, callback, retry, deadline)) = candidate
                && seq == v[0] as u32
                && queued <= commit
                && commit < callback
                && callback <= ns(v[1])
                && presented - commit >= period
                && commit + Duration::from_micros(500) <= retry
            {
                joins += 1;
                // Include observed dispatch jitter and a millisecond for scanout.
                if retry + submitted.saturating_sub(ns(v[2])) + Duration::from_millis(1) > deadline
                {
                    risk += 1;
                }
            }
        }
        candidate = None;
        // A proxy only. KMS framebuffer identity and force/input flags aren't logged.
        let now = ns(v[1]);
        // Use the recorded cursor plane as a proxy for fresh motion. The
        // actual motion timestamp and pending keyboard state are unobserved.
        if prior_cursor && v[30] == 1 {
            let (_, wait) = t.next_frame(now);
            if let Some(delay) = t.cursor_prediction(now, target, now, wait) {
                predictions += 1;
                let first_pass = line
                    .split(',')
                    .nth(36)
                    .map(|s| ns(s.parse().unwrap()))
                    .unwrap_or_default();
                saved += first_pass;
                if now + delay + submitted.saturating_sub(ns(v[2])) + Duration::from_millis(1)
                    > target
                {
                    tight += 1;
                }
            }
        }
        prior_cursor = v[29] == 1
            && v[30] == 1
            && [14, 18, 20, 21, 24, 26, 28, 31, 32]
                .iter()
                .all(|&i| v[i] == 0);
        if prior_cursor && let Some(at) = t.cursor_resample(ns(v[6]), target, ns(v[3])) {
            retries += 1;
            work += ns(v[6] - v[3]);
            candidate = Some((
                (v[0] as u32).wrapping_add(1),
                submitted,
                ns(v[12]),
                at,
                target,
            ));
        }
        t.presented_from_trace(
            ns(v[4]),
            submitted,
            presented,
            target,
            ns(v[4].saturating_sub(v[2])),
        );
    }
    assert_eq!(matched, commits.len());
    println!(
        "possible_predictions={predictions} overlapping_first_pass_time={saved:?} tight_predictions={tight}"
    );
    println!(
        "matched={matched} possible_retries={retries} possible_joins={joins} tight_joins={risk} first_pass_elapsed={work:?}"
    );
}

impl Timings {
    fn presented_from_trace(
        &mut self,
        start: Duration,
        submitted: Duration,
        presented: Duration,
        target: Duration,
        lag: Duration,
    ) {
        let frame = Frame {
            render_start: start.into(),
            render_duration_elements: Duration::ZERO,
            render_duration_draw: submitted - start,
            presentation_submitted: submitted.into(),
            presentation_presented: presented.into(),
        };
        if !target.is_zero() {
            let period = self.refresh_interval();
            self.budget.observe(
                period,
                frame.submit_time(),
                presented.saturating_sub(target) > period / 2,
            );
        }
        self.update_margin(target, presented, submitted, lag);
        self.previous_frames.push_back(frame);
        if self.previous_frames.len() > SAMPLE_TIME_WINDOW {
            self.previous_frames.pop_front();
        }
    }
}
