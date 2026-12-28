use std::{collections::VecDeque, num::NonZeroU64, time::Duration};

use smithay::{
    backend::drm::DrmNode,
    utils::{Clock, Monotonic, Time},
};
use tracing::{debug, error, info};

const BASE_SAFETY_MARGIN: Duration = Duration::from_millis(3);
const SAMPLE_TIME_WINDOW: usize = 5;

pub struct Timings {
    refresh_interval_ns: Option<NonZeroU64>,
    min_refresh_interval_ns: Option<NonZeroU64>,
    vrr: bool,
    vendor: Option<u32>,
    stats: Option<FrameStats>,
    extra_margin: Duration,
    budget: FrameBudget,

    pub pending_frame: Option<PendingFrame>,
    pub previous_frames: VecDeque<Frame>,
}

#[derive(Debug)]
pub struct PendingFrame {
    planned_start: Option<Duration>,
    render_start: Time<Monotonic>,
    render_duration_elements: Option<Duration>,
    render_duration_draw: Option<Duration>,
    presentation_submitted: Option<Time<Monotonic>>,
}

#[derive(Debug)]
pub struct Frame {
    pub render_start: Time<Monotonic>,
    pub render_duration_elements: Duration,
    pub render_duration_draw: Duration,
    pub presentation_submitted: Time<Monotonic>,
    pub presentation_presented: Time<Monotonic>,
}

impl Frame {
    fn render_time(&self) -> Duration {
        self.render_duration_elements + self.render_duration_draw
    }

    fn submit_time(&self) -> Duration {
        Time::elapsed(&self.render_start, self.presentation_submitted)
    }

    fn frame_time(&self) -> Duration {
        Time::elapsed(&self.render_start, self.presentation_presented)
    }
}

#[derive(Default, Debug)]
struct FrameBudget {
    reduced: bool,
    streak: u8,
}

impl FrameBudget {
    fn observe(&mut self, interval: Duration, work: Duration, missed: bool) {
        if interval.is_zero() {
            return;
        }
        // Require sustained pressure, then a longer run with ample headroom.
        let (qualifies, count) = if self.reduced {
            (!missed && work <= interval / 2, 30)
        } else {
            (missed || work >= interval.mul_f32(0.75), 3)
        };
        self.streak = if qualifies { self.streak + 1 } else { 0 };
        if self.streak >= count {
            self.reduced = !self.reduced;
            self.streak = 0;
        }
    }
}

#[test]
fn budget_tracks_refresh_and_recovers() {
    let ms = Duration::from_millis;
    for interval in [ms(10), Duration::from_nanos(16_666_667)] {
        let mut b = FrameBudget::default();
        for _ in 0..3 {
            b.observe(interval, ms(8), false);
        }
        assert_eq!(b.reduced, interval == ms(10));
        for _ in 0..3 {
            b.observe(interval, ms(2), true);
        }
        assert!(b.reduced);
        for _ in 0..29 {
            b.observe(interval, ms(3), false);
        }
        assert!(b.reduced);
        b.observe(interval, ms(3), false);
        assert!(!b.reduced);
    }
}

impl Timings {
    pub fn reduce_effects(&self) -> bool {
        self.budget.reduced
    }

    const CLEANUP: usize = 360;

    pub fn new(
        refresh_interval: Option<Duration>,
        min_interval: Option<Duration>,
        vrr: bool,
        node: DrmNode,
    ) -> Self {
        let refresh_interval_ns = if let Some(interval) = &refresh_interval {
            assert_eq!(interval.as_secs(), 0);
            Some(NonZeroU64::new(interval.subsec_nanos().into()).unwrap())
        } else {
            None
        };

        let min_refresh_interval_ns = if let Some(interval) = &min_interval {
            assert_eq!(interval.as_secs(), 0);
            Some(NonZeroU64::new(interval.subsec_nanos().into()).unwrap())
        } else {
            None
        };

        let vendor = if let Ok(vendor) = std::fs::read_to_string(format!(
            "/sys/class/drm/renderD{}/device/vendor",
            node.minor()
        )) {
            u32::from_str_radix(&vendor.trim()[2..], 16).ok()
        } else {
            None
        };

        Self {
            refresh_interval_ns,
            min_refresh_interval_ns,
            vrr,
            vendor,
            // RUST_LOG=cosmic_comp::backend::kms::surface::timings=info
            stats: tracing::enabled!(tracing::Level::INFO).then(FrameStats::default),

            extra_margin: Duration::ZERO,
            budget: FrameBudget::default(),
            pending_frame: None,
            previous_frames: VecDeque::new(),
        }
    }

    pub fn refresh_interval(&self) -> Duration {
        match self.refresh_interval_ns {
            Some(ns) => Duration::from_nanos(ns.get()),
            None => Duration::ZERO,
        }
    }

    pub fn set_refresh_interval(&mut self, interval: Option<Duration>) {
        self.refresh_interval_ns = interval
            .map(|duration| duration.subsec_nanos() as u64)
            .and_then(NonZeroU64::new);

        self.previous_frames.clear();
        self.extra_margin = Duration::ZERO;
        self.budget = FrameBudget::default();
        if let Some(stats) = &mut self.stats {
            *stats = FrameStats::default();
        }
    }

    pub fn set_min_refresh_interval(&mut self, min_interval: Option<Duration>) {
        self.min_refresh_interval_ns = min_interval
            .map(|duration| duration.subsec_nanos() as u64)
            .and_then(NonZeroU64::new);
    }

    pub fn set_vrr(&mut self, vrr: bool) {
        if vrr != self.vrr {
            self.extra_margin = Duration::ZERO;
            self.budget = FrameBudget::default();
        }
        self.vrr = vrr;
    }

    pub fn vrr(&self) -> bool {
        self.vrr
    }

    pub fn start_render(&mut self, clock: &Clock<Monotonic>, planned_start: Option<Duration>) {
        self.pending_frame = Some(PendingFrame {
            planned_start,
            render_start: clock.now(),
            render_duration_elements: None,
            render_duration_draw: None,
            presentation_submitted: None,
        });
    }

    pub fn elements_done(&mut self, clock: &Clock<Monotonic>) {
        if let Some(frame) = self.pending_frame.as_mut() {
            frame.render_duration_elements = Some(Time::elapsed(&frame.render_start, clock.now()));
        }
    }

    pub fn draw_done(&mut self, clock: &Clock<Monotonic>) {
        if let Some(frame) = self.pending_frame.as_mut() {
            frame.render_duration_draw = Some(
                Time::elapsed(&frame.render_start, clock.now())
                    - frame.render_duration_elements.unwrap_or(Duration::ZERO),
            );
        }
    }

    pub fn submitted_for_presentation(&mut self, clock: &Clock<Monotonic>) {
        if let Some(frame) = self.pending_frame.as_mut() {
            frame.presentation_submitted = Some(clock.now());
        }
    }

    pub fn presented(&mut self, value: Time<Monotonic>, output: &str, target: Duration) {
        if let Some(frame) = self.pending_frame.take() {
            let new_frame = Frame {
                render_start: frame.render_start,
                render_duration_elements: frame.render_duration_elements.unwrap_or_default(),
                render_duration_draw: frame.render_duration_draw.unwrap_or_default(),
                presentation_submitted: frame.presentation_submitted.unwrap(),
                presentation_presented: value,
            };
            if new_frame.render_start > new_frame.presentation_submitted {
                debug!(
                    "frame time overflowed: {}",
                    new_frame.frame_time().as_millis()
                );
            }
            let interval = self.refresh_interval();
            // Includes timer jitter and renderer acquisition, both outside submit_time().
            let start_lag = frame.planned_start.map_or(Duration::ZERO, |planned| {
                Duration::from(new_frame.render_start).saturating_sub(planned)
            });
            if let Some(stats) = &mut self.stats {
                stats.max_start_lag = stats.max_start_lag.max(start_lag);
                stats.record(output, &new_frame, target, interval);
            }
            if !self.vrr && self.vendor != Some(0x10de) && !target.is_zero() {
                let late = Duration::from(value).saturating_sub(target) > interval / 2;
                self.budget.observe(interval, new_frame.submit_time(), late);
            }
            self.update_margin(
                target,
                value.into(),
                new_frame.presentation_submitted.into(),
                start_lag,
            );
            self.previous_frames.push_back(new_frame);

            if let Some(overflow) = self.previous_frames.len().checked_sub(Self::CLEANUP * 2) {
                self.previous_frames.drain(..overflow + Self::CLEANUP);
            }
        }
    }

    pub fn discard_current_frame(&mut self) {
        let _ = self.pending_frame.take();
    }

    pub fn max_rendertime(&self) -> Duration {
        self.previous_frames
            .iter()
            .map(|f| f.render_time())
            .max()
            .unwrap_or(Duration::ZERO)
    }

    pub fn min_rendertime(&self) -> Duration {
        self.previous_frames
            .iter()
            .map(|f| f.render_time())
            .min()
            .unwrap_or(Duration::ZERO)
    }

    pub fn max_frametime(&self, window: usize) -> Duration {
        self.previous_frames
            .iter()
            .rev()
            .take(window)
            .map(|f| f.frame_time())
            .max()
            .unwrap_or(Duration::ZERO)
    }

    pub fn min_frametime(&self, window: usize) -> Duration {
        self.previous_frames
            .iter()
            .rev()
            .take(window)
            .map(|f| f.frame_time())
            .min()
            .unwrap_or(Duration::ZERO)
    }

    pub fn avg_rendertime(&self) -> Duration {
        let Some(sum_rendertime) = self
            .previous_frames
            .iter()
            .map(|f| f.render_time())
            .try_fold(Duration::ZERO, |acc, x| acc.checked_add(x))
        else {
            return Duration::ZERO;
        };

        sum_rendertime
            .checked_div(self.previous_frames.len() as u32)
            .unwrap_or(Duration::ZERO)
    }

    pub fn avg_submittime(&self, window: usize) -> Option<Duration> {
        if self.previous_frames.len() < window || window == 0 {
            return None;
        }

        Some(
            self.previous_frames
                .iter()
                .rev()
                .take(window)
                .map(|f| f.submit_time())
                .try_fold(Duration::ZERO, |acc, x| acc.checked_add(x))?
                / (window.min(self.previous_frames.len()) as u32),
        )
    }

    pub fn avg_frametime(&self, window: usize) -> Option<Duration> {
        if self.previous_frames.len() < window || window == 0 {
            return None;
        }

        Some(
            self.previous_frames
                .iter()
                .rev()
                .take(window)
                .map(|f| f.frame_time())
                .try_fold(Duration::ZERO, |acc, x| acc.checked_add(x))?
                / (window.min(self.previous_frames.len()) as u32),
        )
    }

    pub fn avg_fps(&self) -> f64 {
        if self.previous_frames.is_empty() {
            return 0.0;
        }
        let secs = match (self.previous_frames.front(), self.previous_frames.back()) {
            (Some(Frame { render_start, .. }), Some(end_frame)) => {
                Time::elapsed(render_start, end_frame.render_start) + end_frame.frame_time()
            }
            _ => {
                return 0.0;
            }
        }
        .as_secs_f64();

        1.0 / (secs / self.previous_frames.len() as f64)
    }

    // The timer takes a delay, but feedback and estimated vblank need an
    // absolute monotonic timestamp. Derive both from the same clock sample.
    pub fn next_frame(&mut self, now: Duration) -> (Duration, Duration) {
        let delay = self.presentation_delay(now);
        let target = if delay.is_zero() {
            Duration::ZERO
        } else {
            now + delay
        };
        let mut wait = self.render_delay(delay);
        let interval = self.refresh_interval();
        // A vblank can be dispatched on either side of its timestamp.
        // Keep the same headroom through that jitter window, while allowing
        // later client commits to join the frame under the normal policy.
        let jitter = (interval / 16).min(Duration::from_micros(750));
        let near_vblank = delay >= interval.saturating_sub(jitter);
        if !self.vrr && !interval.is_zero() && near_vblank {
            // The early batching cap often wins over render_delay. Apply
            // the recovery allowance to both bounds before taking the min,
            // so pressure has an effect here without counting it twice.
            wait = wait.min((interval / 4).saturating_sub(self.extra_margin));
        }
        // A quiet output can need extra time to wake the GPU. After a
        // skipped refresh keep a short batching window for related commits.
        // Leave the presentation target and continuous animation cadence alone.
        if !self.vrr
            && !interval.is_zero()
            && self.previous_frames.back().is_some_and(|frame| {
                let last: Duration = frame.presentation_presented.into();
                now.saturating_sub(last) >= interval + jitter
            })
        {
            wait = wait.min(interval / 8);
        }
        (target, wait)
    }

    // A very early submission can strand later commits behind a pending flip.
    // Experiment only on the selected fixed-refresh output. Keep the target,
    // a full recent peak cost and at least 5 ms for jitter and GPU completion.
    pub fn batch_delay(&self, now: Duration, target: Duration, wait: Duration) -> Duration {
        let period = self.refresh_interval();
        if self.vrr
            || self.vendor == Some(0x10de)
            || self.reduce_effects()
            || period.is_zero()
            || wait.is_zero()
            || self.previous_frames.len() < SAMPLE_TIME_WINDOW
        {
            return wait;
        }
        // Preserve continuous frames and cold GPU wakeups. Only group short
        // bursts after a skipped refresh, outside the vblank jitter window.
        let last: Duration = self
            .previous_frames
            .back()
            .unwrap()
            .presentation_presented
            .into();
        let gap = now.saturating_sub(last);
        let jitter = (period / 16).min(Duration::from_micros(750));
        if gap < period + jitter || gap > period * 4 {
            return wait;
        }
        let peak = self
            .previous_frames
            .iter()
            .rev()
            .take(SAMPLE_TIME_WINDOW)
            .map(Frame::submit_time)
            .max()
            .unwrap_or_default();
        if peak > period / 5 {
            return wait;
        }
        let reserve = peak + Duration::from_millis(5) + self.extra_margin;
        let available = target.saturating_sub(now).saturating_sub(reserve);
        wait.max(available.min(period * 3 / 8))
    }

    // A continuous pointer stream can otherwise submit a cursor flip before
    // the client has responded to motion. Sample nearer the same vblank,
    // leaving time for a full draw if the client joins the cursor update.
    pub fn motion_delay(
        &self,
        now: Duration,
        target: Duration,
        motion: Duration,
        wait: Duration,
    ) -> Duration {
        let normal = self.input_delay(now, motion, wait);
        let period = self.refresh_interval();
        if self.vrr
            || self.vendor == Some(0x10de)
            || self.reduce_effects()
            || !self.extra_margin.is_zero()
            || period.is_zero()
            || wait.is_zero()
            || motion.is_zero()
            || motion > now
            || now - motion >= period / 2
            || self.previous_frames.len() < SAMPLE_TIME_WINDOW
        {
            return normal;
        }
        let last: Duration = self
            .previous_frames
            .back()
            .unwrap()
            .presentation_presented
            .into();
        if now.abs_diff(last) > (period / 16).min(Duration::from_micros(750)) {
            return normal;
        }
        let peak = self
            .previous_frames
            .iter()
            .rev()
            .take(SAMPLE_TIME_WINDOW)
            .map(Frame::submit_time)
            .max()
            .unwrap_or_default();
        if peak > period / 5 {
            return normal;
        }
        let available = target
            .saturating_sub(now)
            .saturating_sub(peak + Duration::from_millis(6));
        normal.max(available.min((period / 2).saturating_sub(now - motion)))
    }

    // Limit the total wait from input to scheduled work on the next client
    // update. Do not disturb pending timers or change presentation targets.
    pub fn input_delay(&self, now: Duration, input: Duration, wait: Duration) -> Duration {
        let interval = self.refresh_interval();
        if self.vrr
            || interval.is_zero()
            || input.is_zero()
            || input > now
            || now - input >= interval
        {
            return wait;
        }
        wait.min((interval / 4).saturating_sub(now - input))
    }

    fn presentation_delay(&mut self, mut now: Duration) -> Duration {
        let Some(refresh_interval_ns) = self.refresh_interval_ns else {
            return Duration::ZERO;
        };
        let Some(last_presentation_time): Option<Duration> = self
            .previous_frames
            .back()
            .map(|frame| frame.presentation_presented.into())
        else {
            return Duration::ZERO;
        };
        let refresh_interval_ns = refresh_interval_ns.get();

        if now <= last_presentation_time {
            // A fixed-refresh event can arrive just before its timestamp. That
            // refresh is already spoken for. Predict the following one using
            // the original clock sample, so the absolute target stays correct.
            let interval = Duration::from_nanos(refresh_interval_ns);
            let lead = last_presentation_time - now;
            if !self.vrr && lead < interval {
                if !lead.is_zero()
                    && let Some(stats) = &mut self.stats
                {
                    stats.early_predictions += 1;
                }
                return interval + lead;
            }
            // Preserve VRR and large clock discontinuity handling.
            let orig_now = now;
            now += Duration::from_nanos(refresh_interval_ns);

            if now < last_presentation_time {
                // Not sure when this can happen.
                error!(
                    now = ?orig_now,
                    ?last_presentation_time,
                    "got a 2+ early VBlank, {:?} until presentation",
                    last_presentation_time - now,
                );
                now = last_presentation_time + Duration::from_nanos(refresh_interval_ns);
            }
        }

        let since_last = now - last_presentation_time;
        let since_last_ns =
            since_last.as_secs() * 1_000_000_000 + u64::from(since_last.subsec_nanos());
        let to_next_ns = (since_last_ns / refresh_interval_ns + 1) * refresh_interval_ns;

        // If VRR is enabled and more than one frame passed since last presentation, assume that we
        // can present immediately.
        if self.vrr && to_next_ns > refresh_interval_ns {
            Duration::ZERO
        } else {
            last_presentation_time + Duration::from_nanos(to_next_ns) - now
        }
    }

    pub fn estimated_vblank_delay(&self, now: Duration, target: Duration) -> Duration {
        if target > now {
            return target - now;
        }
        let interval = self.refresh_interval();
        if self.vrr || target.is_zero() || interval.is_zero() {
            return interval;
        }
        // An overdue empty frame can rejoin the fixed refresh grid. Leave at
        // least half a period before firing to avoid a near-immediate retry.
        let phase = (now - target).as_nanos() % interval.as_nanos();
        (interval - Duration::from_nanos(phase as u64)).max(interval / 2)
    }

    pub fn past_min_render_time(&self, clock: &Clock<Monotonic>) -> bool {
        let now: Duration = clock.now().into();
        let Some(min_refresh_interval_ns) = self.min_refresh_interval_ns else {
            return true;
        };
        let Some(last_presentation_time): Option<Duration> = self
            .previous_frames
            .back()
            .map(|frame| frame.presentation_presented.into())
        else {
            return true;
        };

        let min_refresh_interval_ns = min_refresh_interval_ns.get();
        if now <= last_presentation_time {
            return false;
        }

        const MIN_MARGIN: Duration = Duration::from_millis(3);
        let baseline = if let Some(refresh_interval_ns) = self.refresh_interval_ns {
            MIN_MARGIN.max(Duration::from_nanos(refresh_interval_ns.get() / 2))
        } else {
            MIN_MARGIN
        };

        let next_presentation_time =
            last_presentation_time + Duration::from_nanos(min_refresh_interval_ns);
        let deadline = next_presentation_time.saturating_sub(
            if let Some(avg_submittime) = self.avg_submittime(SAMPLE_TIME_WINDOW) {
                avg_submittime
            } else {
                baseline
            } + BASE_SAFETY_MARGIN,
        );

        now >= deadline
    }

    // A missed fixed refresh costs a whole interval. Temporarily start earlier
    // on this output, then return to the normal latency budget over clean frames.
    fn update_margin(
        &mut self,
        target: Duration,
        presented: Duration,
        submitted: Duration,
        start_lag: Duration,
    ) {
        let interval = self.refresh_interval();
        if self.vrr || target.is_zero() || interval.is_zero() || self.vendor == Some(0x10de) {
            return;
        }
        let cap = Duration::from_millis(2).min(interval / 8);
        if presented.saturating_sub(target) > interval / 2 {
            self.extra_margin = (self.extra_margin + Duration::from_millis(1)).min(cap);
        } else if start_lag >= Duration::from_millis(1)
            && target.saturating_sub(submitted) < BASE_SAFETY_MARGIN / 2
        {
            // Recover some lost slack before a miss. A floor avoids accumulating
            // latency on repeated small delays or double-counting render cost.
            self.extra_margin = self.extra_margin.max((start_lag / 2).min(cap));
        } else {
            self.extra_margin = self.extra_margin.saturating_sub(Duration::from_micros(50));
        }
    }

    fn render_delay(&self, estimated_presentation_time: Duration) -> Duration {
        let Some(refresh_interval) = self.refresh_interval_ns else {
            return Duration::ZERO; // we don't know what to expect, so render immediately.
        };

        const MIN_MARGIN: Duration = Duration::from_millis(3);
        let baseline = MIN_MARGIN.max(Duration::from_nanos(refresh_interval.get() / 2));

        if estimated_presentation_time.is_zero() {
            return Duration::ZERO;
        }

        // HACK: Nvidia returns `page_flip`/`commit` early, so we have no information to optimize latency on submission.
        if self.vendor == Some(0x10de) {
            return Duration::ZERO;
        }

        let Some(avg_submittime) = self.avg_submittime(SAMPLE_TIME_WINDOW) else {
            return estimated_presentation_time.saturating_sub(baseline + BASE_SAFETY_MARGIN);
        };

        // Include blocking GPU waits and KMS submission in the forecast.
        // Leave small variations inside the existing safety margin and let
        // peaks expire after five frames. Do not stack with late-frame recovery.
        let reserve = if !self.vrr && !self.refresh_interval().is_zero() {
            let peak = self
                .previous_frames
                .iter()
                .rev()
                .take(SAMPLE_TIME_WINDOW)
                .map(Frame::submit_time)
                .max()
                .unwrap_or_default();
            peak.saturating_sub(avg_submittime + BASE_SAFETY_MARGIN / 2)
                .min(self.refresh_interval() / 8)
        } else {
            Duration::ZERO
        };
        let margin = avg_submittime + BASE_SAFETY_MARGIN + self.extra_margin.max(reserve);
        estimated_presentation_time.saturating_sub(margin)
    }
}

#[derive(Default)]
struct FrameStats {
    start: Option<Time<Monotonic>>,
    count: u32,
    elements: Duration,
    draw: Duration,
    submit: Duration,
    max_submit: Duration,
    max_start_lag: Duration,
    targets: u32,
    early_predictions: u64,
    late: u32,
    submitted_after_target: u32,
}

impl FrameStats {
    fn record(&mut self, output: &str, frame: &Frame, target: Duration, interval: Duration) {
        let Some(start) = self.start else {
            self.start = Some(frame.presentation_presented);
            return;
        };
        self.count += 1;
        self.elements += frame.render_duration_elements;
        self.draw += frame.render_duration_draw;
        self.submit += frame.submit_time();
        self.max_submit = self.max_submit.max(frame.submit_time());
        // Ignore small timestamp jitter and frames with no predicted vblank.
        if !target.is_zero() && !interval.is_zero() {
            self.targets += 1;
            if Duration::from(frame.presentation_submitted) > target {
                self.submitted_after_target += 1;
            }
            if Duration::from(frame.presentation_presented) > target + interval / 2 {
                self.late += 1;
            }
        }
        if self.count == 120 {
            let elapsed = Time::elapsed(&start, frame.presentation_presented);
            if !elapsed.is_zero() {
                info!(
                    output,
                    fps = self.count as f64 / elapsed.as_secs_f64(),
                    avg_elements_us = (self.elements / self.count).as_micros() as u64,
                    avg_draw_us = (self.draw / self.count).as_micros() as u64,
                    avg_start_to_submit_us = (self.submit / self.count).as_micros() as u64,
                    max_start_to_submit_us = self.max_submit.as_micros() as u64,
                    max_start_lag_us = self.max_start_lag.as_micros() as u64,
                    predicted = self.targets,
                    early_predictions = self.early_predictions,
                    late = self.late,
                    submitted_after_target = self.submitted_after_target,
                    "KMS frame stats"
                );
            }
            *self = Self {
                start: Some(frame.presentation_presented),
                ..Self::default()
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_distinguish_late_submissions_from_late_presentations() {
        let ms = Duration::from_millis;
        let mut stats = FrameStats::default();
        for (submitted, presented, target) in [
            (1, 16, 0),
            (20, 33, 32),
            (46, 64, 48),
            (81, 96, 80),
            (99, 112, 0),
        ] {
            let frame = Frame {
                render_start: ms(submitted - 1).into(),
                render_duration_elements: Duration::ZERO,
                render_duration_draw: ms(1),
                presentation_submitted: ms(submitted).into(),
                presentation_presented: ms(presented).into(),
            };
            stats.record("test", &frame, ms(target), ms(16));
        }
        assert_eq!(stats.count, 4);
        assert_eq!(stats.targets, 3);
        assert_eq!(stats.late, 2);
        assert_eq!(stats.submitted_after_target, 1);
    }

    fn fixed_refresh() -> Timings {
        Timings {
            refresh_interval_ns: NonZeroU64::new(16_000_000),
            min_refresh_interval_ns: None,
            vrr: false,
            vendor: None,
            stats: None,
            extra_margin: Duration::ZERO,
            budget: FrameBudget::default(),
            pending_frame: None,
            previous_frames: VecDeque::new(),
        }
    }

    #[test]
    fn motion_groups_only_warm_frames_with_deadline_room() {
        let ms = Duration::from_millis;
        let mut t = fixed_refresh();
        let delay =
            |t: &Timings, age: u64, wait| t.motion_delay(ms(100), ms(116), ms(100 - age), ms(wait));
        assert_eq!(delay(&t, 2, 4), ms(2));
        for n in 0..5 {
            let at = ms(36 + n * 16);
            t.previous_frames.push_back(Frame {
                render_start: (at - ms(4)).into(),
                presentation_submitted: (at - ms(2)).into(),
                presentation_presented: at.into(),
                render_duration_elements: Duration::ZERO,
                render_duration_draw: ms(2),
            });
        }
        assert_eq!(delay(&t, 0, 4), ms(8));
        assert_eq!(delay(&t, 2, 4), ms(6));
        assert_eq!(delay(&t, 0, 0), ms(0));
        assert_eq!(delay(&t, 9, 4), ms(0));
        assert_eq!(t.motion_delay(ms(100), ms(110), ms(100), ms(2)), ms(2));
        assert_eq!(t.motion_delay(ms(116), ms(132), ms(116), ms(2)), ms(2));
        t.extra_margin = ms(1);
        assert_eq!(delay(&t, 2, 4), ms(2));
        t.extra_margin = Duration::ZERO;
        t.vendor = Some(0x10de);
        assert_eq!(delay(&t, 2, 4), ms(2));
        t.vendor = None;
        t.set_vrr(true);
        assert_eq!(delay(&t, 2, 4), ms(4));
    }

    #[test]
    fn batching_keeps_deadline_reserve_and_pressure_fallbacks() {
        let ms = Duration::from_millis;
        let mut t = fixed_refresh();
        let now = ms(100);
        assert_eq!(t.batch_delay(now, ms(116), ms(2)), ms(2));
        for _ in 0..5 {
            t.previous_frames.push_back(Frame {
                render_start: ms(62).into(),
                presentation_submitted: ms(64).into(),
                presentation_presented: ms(68).into(),
                render_duration_elements: Duration::ZERO,
                render_duration_draw: ms(2),
            });
        }
        assert_eq!(t.batch_delay(ms(68), ms(84), ms(4)), ms(4));
        assert_eq!(t.batch_delay(ms(148), ms(164), ms(2)), ms(2));
        assert_eq!(t.batch_delay(now, ms(116), ms(2)), ms(6));
        assert_eq!(t.batch_delay(now, ms(110), ms(2)), ms(3));
        assert_eq!(t.batch_delay(now, ms(116), Duration::ZERO), Duration::ZERO);
        assert_eq!(t.batch_delay(now, ms(116), ms(8)), ms(8));
        t.extra_margin = ms(1);
        assert_eq!(t.batch_delay(now, ms(110), ms(2)), ms(2));
        t.set_vrr(true);
        assert_eq!(t.batch_delay(now, ms(116), ms(2)), ms(2));
        t.set_vrr(false);
        t.budget.reduced = true;
        assert_eq!(t.batch_delay(now, ms(116), ms(2)), ms(2));
        t.budget.reduced = false;
        t.previous_frames.front_mut().unwrap().render_start = ms(60).into();
        assert_eq!(t.batch_delay(now, ms(116), ms(2)), ms(2));
    }

    #[test]
    fn input_budget_counts_client_time_and_expires() {
        let ms = Duration::from_millis;
        let mut t = fixed_refresh();
        for interval in [ms(10), Duration::from_nanos(16_666_667)] {
            t.set_refresh_interval(Some(interval));
            let now = ms(100);
            let delay = |stamp| t.input_delay(now, stamp, ms(8));
            assert_eq!(delay(now), interval / 4);
            assert_eq!(delay(now - ms(2)), interval / 4 - ms(2));
            assert_eq!(delay(now - ms(5)), Duration::ZERO);
            for stale in [now - interval, Duration::ZERO, now + ms(1)] {
                assert_eq!(delay(stale), ms(8));
            }
            assert_eq!(t.input_delay(now, now, ms(1)), ms(1));
        }
        t.set_vrr(true);
        assert_eq!(t.input_delay(ms(100), ms(100), ms(8)), ms(8));
    }

    #[test]
    fn slow_submission_reserve_is_bounded_and_expires() {
        let mut t = fixed_refresh();
        let ms = Duration::from_millis;
        let frame = |cost: u64| Frame {
            render_start: ms(10).into(),
            presentation_submitted: ms(10 + cost).into(),
            presentation_presented: ms(26).into(),
            render_duration_elements: Duration::ZERO,
            render_duration_draw: Duration::ZERO,
        };
        t.previous_frames.push_back(frame(12));
        for _ in 0..4 {
            t.previous_frames.push_back(frame(2));
        }
        assert_eq!(t.render_delay(ms(16)), ms(7));
        t.previous_frames.push_back(frame(2));
        assert_eq!(t.render_delay(ms(16)), ms(11));
    }

    #[test]
    fn missed_refresh_advances_rendering_but_preserves_target_and_recovers() {
        let mut timings = fixed_refresh();
        let ms = Duration::from_millis;
        for i in 1..=5 {
            let end = ms(16 * i);
            timings.previous_frames.push_back(Frame {
                render_start: (end - ms(5)).into(),
                render_duration_elements: Duration::ZERO,
                render_duration_draw: ms(2),
                presentation_submitted: (end - ms(3)).into(),
                presentation_presented: end.into(),
            });
        }
        assert_eq!(timings.next_frame(ms(81)), (ms(96), ms(10)));
        timings.update_margin(ms(0), ms(80), Duration::ZERO, Duration::ZERO);
        timings.update_margin(ms(80), ms(81), Duration::ZERO, Duration::ZERO);
        assert_eq!(timings.extra_margin, ms(0));
        timings.update_margin(ms(64), ms(80), Duration::ZERO, Duration::ZERO);
        assert_eq!(timings.next_frame(ms(81)), (ms(96), ms(9)));
        for _ in 0..10 {
            timings.update_margin(ms(64), ms(80), Duration::ZERO, Duration::ZERO);
        }
        assert_eq!(timings.next_frame(ms(81)), (ms(96), ms(8)));
        assert_eq!(timings.next_frame(ms(95)), (ms(96), ms(0)));
        for _ in 0..40 {
            timings.update_margin(ms(80), ms(80), Duration::ZERO, Duration::ZERO);
        }
        assert_eq!(timings.next_frame(ms(81)), (ms(96), ms(10)));
    }

    #[test]
    fn tight_presentation_advances_next_timer_without_changing_the_target() {
        let ms = Duration::from_millis;
        let mut timings = fixed_refresh();
        timings.stats = Some(FrameStats::default());
        for i in 1..=5 {
            let target = ms(16 * i);
            let planned = target - ms(5);
            let start = if i == 5 { planned + ms(2) } else { planned };
            timings.pending_frame = Some(PendingFrame {
                planned_start: Some(planned),
                render_start: start.into(),
                render_duration_elements: None,
                render_duration_draw: Some(ms(2)),
                presentation_submitted: Some((start + ms(2)).into()),
            });
            timings.presented(target.into(), "test", target);
        }
        // Five 2 ms submissions normally leave a 5 ms lead. The last
        // started 2 ms late and finished only 1 ms before the refresh.
        assert_eq!(timings.next_frame(ms(81)), (ms(96), ms(9)));
        let stats = timings.stats.unwrap();
        assert_eq!(stats.max_start_lag, ms(2));
        assert_eq!(stats.late, 0);
    }

    #[test]
    fn late_start_only_advances_tight_frames_and_does_not_stack() {
        let mut timings = fixed_refresh();
        let ms = Duration::from_millis;
        timings.update_margin(ms(16), ms(16), ms(14), ms(2));
        timings.update_margin(ms(16), ms(16), ms(15), Duration::ZERO);
        assert_eq!(timings.extra_margin, Duration::ZERO);
        for _ in 0..10 {
            timings.update_margin(ms(16), ms(16), ms(15), ms(2));
        }
        assert_eq!(timings.extra_margin, ms(1));
        timings.update_margin(ms(16), ms(16), ms(15), ms(9));
        assert_eq!(timings.extra_margin, ms(2));
        for _ in 0..40 {
            timings.update_margin(ms(16), ms(16), ms(13), Duration::ZERO);
        }
        assert_eq!(timings.extra_margin, Duration::ZERO);
    }

    #[test]
    fn margin_respects_mode_changes_and_fast_displays() {
        let mut timings = fixed_refresh();
        let ms = Duration::from_millis;
        timings.update_margin(ms(16), ms(32), Duration::ZERO, Duration::ZERO);
        timings.set_refresh_interval(Some(ms(4)));
        assert_eq!(timings.extra_margin, ms(0));
        timings.update_margin(ms(16), ms(20), Duration::ZERO, Duration::ZERO);
        assert_eq!(timings.extra_margin, Duration::from_micros(500));
        timings.set_vrr(true);
        timings.update_margin(ms(16), ms(20), Duration::ZERO, Duration::ZERO);
        assert_eq!(timings.extra_margin, ms(0));
        timings.set_vrr(false);
        timings.vendor = Some(0x10de);
        timings.update_margin(ms(16), ms(20), Duration::ZERO, Duration::ZERO);
        assert_eq!(timings.extra_margin, ms(0));
    }

    #[test]
    fn loaded_vblank_starts_earlier_then_recovers() {
        for period in [16_666_667, 10_000_000] {
            let interval = Duration::from_nanos(period);
            let mut t = fixed_refresh();
            t.set_refresh_interval(Some(interval));
            for i in 1..=5 {
                let last = interval * i;
                t.previous_frames.push_back(Frame {
                    render_start: (last - Duration::from_millis(2)).into(),
                    render_duration_elements: Duration::ZERO,
                    render_duration_draw: Duration::from_millis(1),
                    presentation_submitted: (last - Duration::from_millis(1)).into(),
                    presentation_presented: last.into(),
                });
                if i == 1 {
                    // With no five-frame forecast the half-period fallback
                    // can already be earlier than the batching cap at 100 Hz.
                    let fallback = interval / 2 - BASE_SAFETY_MARGIN;
                    t.update_margin(last, last + interval, last, Duration::ZERO);
                    assert_eq!(
                        t.next_frame(last),
                        (
                            last + interval,
                            fallback.min(interval / 4 - Duration::from_millis(1))
                        )
                    );
                    t.extra_margin = Duration::ZERO;
                }
            }
            let last = interval * 5;
            let baseline = t.next_frame(last);
            t.update_margin(last, last + interval, last, Duration::ZERO);
            let recovered = t.next_frame(last);
            assert_eq!(baseline.0, recovered.0);
            assert_eq!(baseline.1 - recovered.1, Duration::from_millis(1));
            for _ in 0..20 {
                t.update_margin(last, last, last, Duration::ZERO);
            }
            assert_eq!(t.next_frame(last), baseline);
        }
    }

    #[test]
    fn vblank_dispatch_jitter_preserves_headroom_at_60_and_100_hz() {
        for period in [16_666_667, 10_000_000] {
            let interval = Duration::from_nanos(period);
            let mut t = fixed_refresh();
            t.set_refresh_interval(Some(interval));
            for i in 1..=5 {
                let end = interval * i;
                t.previous_frames.push_back(Frame {
                    render_start: (end - Duration::from_millis(2)).into(),
                    render_duration_elements: Duration::ZERO,
                    render_duration_draw: Duration::from_millis(1),
                    presentation_submitted: (end - Duration::from_millis(1)).into(),
                    presentation_presented: end.into(),
                });
            }
            let last = interval * 5;
            let delta = Duration::from_micros(500);
            for now in [last - delta, last, last + delta] {
                assert_eq!(t.next_frame(now), (last + interval, interval / 4));
            }
            t.set_vrr(true);
            assert!(t.next_frame(last + delta).1 > interval / 4);
        }
    }

    #[test]
    fn early_callback_caps_wait_without_delaying_slow_frames() {
        let ms = Duration::from_millis;
        for period in [4, 8, 16, 32] {
            for cost in [1, period] {
                let mut t = fixed_refresh();
                t.set_refresh_interval(Some(ms(period)));
                for i in 1..=5 {
                    let end = ms(period * i);
                    t.previous_frames.push_back(Frame {
                        render_start: (end - ms(cost)).into(),
                        render_duration_elements: Duration::ZERO,
                        render_duration_draw: ms(cost),
                        presentation_submitted: end.into(),
                        presentation_presented: end.into(),
                    });
                }
                let last = ms(period * 5);
                let (target, wait) = t.next_frame(last - ms(1));
                assert_eq!(target, last + ms(period));
                assert_eq!(
                    wait,
                    (ms(period + 1).saturating_sub(ms(cost + 3))).min(ms(period) / 4)
                );
                // Ordinary commits retain the original moving-average policy.
                assert_eq!(
                    t.next_frame(last + ms(1)).1,
                    ms(period - 1).saturating_sub(ms(cost + 3))
                );
            }
        }
    }

    #[test]
    fn idle_wakeup_caps_only_the_wait_and_preserves_deadlines() {
        let ms = Duration::from_millis;
        for interval in [ms(10), Duration::from_nanos(16_666_667)] {
            let mut t = fixed_refresh();
            t.set_refresh_interval(Some(interval));
            let last = ms(100);
            for i in (0..SAMPLE_TIME_WINDOW as u32).rev() {
                let end = last - interval * i;
                t.previous_frames.push_back(Frame {
                    render_start: (end - ms(5)).into(),
                    render_duration_elements: Duration::ZERO,
                    render_duration_draw: ms(2),
                    presentation_submitted: (end - ms(3)).into(),
                    presentation_presented: end.into(),
                });
            }
            assert_eq!(t.next_frame(last), (last + interval, interval / 4));
            assert_eq!(
                t.next_frame(last + interval + ms(1)),
                (last + interval * 2, interval / 8)
            );
            assert_eq!(
                t.next_frame(last + interval * 6 - ms(1)),
                (last + interval * 6, Duration::ZERO)
            );
            t.set_vrr(true);
            assert_eq!(
                t.next_frame(last + interval * 2),
                (Duration::ZERO, Duration::ZERO)
            );
        }
    }

    #[test]
    fn early_fixed_refresh_targets_the_following_vblank() {
        let ms = Duration::from_millis;
        let mut t = fixed_refresh();
        t.stats = Some(FrameStats::default());
        t.previous_frames.push_back(Frame {
            render_start: ms(95).into(),
            render_duration_elements: Duration::ZERO,
            render_duration_draw: ms(2),
            presentation_submitted: ms(97).into(),
            presentation_presented: ms(100).into(),
        });
        let (target, delay) = t.next_frame(ms(99));
        assert_eq!((target, delay), (ms(116), ms(4)));
        t.update_margin(target, ms(116), ms(110), Duration::ZERO);
        assert!(t.extra_margin.is_zero());
        assert_eq!(t.next_frame(ms(100)), (ms(116), ms(4)));
        assert_eq!(
            t.next_frame(ms(100) + Duration::from_micros(250)),
            (ms(116), ms(4))
        );
        t.set_vrr(true);
        assert_eq!(t.next_frame(ms(99)), (ms(100), ms(0)));
        assert_eq!(t.stats.unwrap().early_predictions, 1);
    }

    #[test]
    fn overdue_empty_frames_recover_phase_with_a_bounded_wait() {
        let ms = Duration::from_millis;
        let mut t = fixed_refresh();
        for (now, target, delay) in [
            (99, 100, 1),
            (100, 100, 16),
            (105, 100, 11),
            (115, 100, 8),
            (116, 100, 16),
            (121, 100, 11),
            (105, 0, 16),
        ] {
            assert_eq!(t.estimated_vblank_delay(ms(now), ms(target)), ms(delay));
        }
        t.set_vrr(true);
        assert_eq!(t.estimated_vblank_delay(ms(105), ms(100)), ms(16));
        t.set_vrr(false);
        t.set_refresh_interval(None);
        assert_eq!(t.estimated_vblank_delay(ms(105), ms(100)), ms(0));
    }

    #[test]
    fn presentation_target_is_absolute_but_render_timer_is_relative() {
        let mut timings = fixed_refresh();
        let last = Duration::from_secs(1234);
        let ms = Duration::from_millis;
        assert_eq!(timings.next_frame(last), (Duration::ZERO, Duration::ZERO));
        timings.previous_frames.push_back(Frame {
            render_start: last.into(),
            render_duration_elements: Duration::ZERO,
            render_duration_draw: Duration::ZERO,
            presentation_submitted: last.into(),
            presentation_presented: last.into(),
        });
        assert_eq!(timings.next_frame(last + ms(2)), (last + ms(16), ms(3)));
        assert_eq!(timings.next_frame(last + ms(15)), (last + ms(16), ms(0)));
        assert_eq!(timings.next_frame(last + ms(19)), (last + ms(32), ms(2)));
        timings.set_vrr(true);
        assert_eq!(timings.next_frame(last + ms(19)), (ms(0), ms(0)));
    }
}
