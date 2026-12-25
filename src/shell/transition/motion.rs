// SPDX-License-Identifier: GPL-3.0-only
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(crate) struct Motion(Option<Segment>);

#[derive(Debug)]
struct Segment {
    toward: bool,
    at: Instant,
    phase: f32,
    origin: f32,
    tangent: f32,
    value: f32,
    velocity: f32,
    redirected: bool,
}

impl Motion {
    // Hermite interpolation in normalized coordinates. Velocity is in units
    // per second so a reverse trip can have a different duration.
    pub(crate) fn sample(
        &mut self,
        now: Instant,
        phase: f32,
        toward: bool,
        duration: Duration,
        linear: bool,
    ) -> f32 {
        let t = phase.clamp(0., 1.);
        let seconds = duration.as_secs_f32();
        let end = if toward { 1. } else { 0. };
        if self
            .0
            .as_ref()
            .is_none_or(|s| s.toward != toward || t + 0.001 < s.phase)
        {
            let previous = self.0.as_ref().filter(|s| {
                s.toward != toward
                    && now.saturating_duration_since(s.at) < Duration::from_millis(120)
            });
            let origin = previous.map_or(1. - end, |s| s.value);
            // Bound momentum toward the old endpoint to keep the curve on-screen.
            let tangent = previous.map_or(0., |s| {
                (s.velocity * seconds).clamp(-6. * origin, 6. * (1. - origin))
            });
            self.0 = Some(Segment {
                toward,
                at: now,
                phase: t,
                origin,
                tangent,
                value: origin,
                velocity: 0.,
                redirected: previous.is_some(),
            });
        }
        let s = self.0.as_mut().unwrap();
        s.at = now;
        s.phase = t;
        if linear && !s.redirected {
            s.value = s.origin + (end - s.origin) * t;
            s.velocity = (end - s.origin) / seconds;
        } else {
            let d = end - s.origin;
            s.value = (s.origin + d * t * t * (3. - 2. * t) + s.tangent * t * (1. - t).powi(2))
                .clamp(0., 1.);
            s.velocity = (6. * d * t * (1. - t) + s.tangent * (1. - t) * (1. - 3. * t)) / seconds;
        }
        s.value
    }
}

#[test]
fn reverse_twice_keeps_position_and_momentum() {
    for linear in [false, true] {
        let mut m = Motion::default();
        let now = Instant::now();
        let mut at = |t, dir| {
            m.sample(
                now,
                t,
                dir,
                Duration::from_millis(if dir { 380 } else { 340 }),
                linear,
            )
        };
        let x = at(0.45, true);
        assert_eq!(at(0., false), x);
        assert!(at(0.01, false) > x);
        let y = at(0.65, false);
        assert_eq!(at(0., true), y);
        assert!(at(0.01, true) < y);
        assert_eq!(at(1., true), 1.);
    }
}
