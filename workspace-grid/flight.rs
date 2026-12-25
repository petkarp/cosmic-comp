// SPDX-License-Identifier: GPL-3.0-only
use cosmic::iced::Rectangle;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub(crate) const RETURN_DURATION: Duration = Duration::from_millis(180);
pub(crate) const DURATION: Duration = Duration::from_millis(200);

/// One clock per output. Start when the first layer is drawn, so
/// setup time doesn't consume the transition. A new layer gets a new clock.
pub type Opening = Arc<OnceLock<Instant>>;

pub struct Flight {
    pub layout_size: Option<cosmic::iced::Size>,
    pub stationary: bool,
    pub refresh_mhz: i32,
    pub start: Rectangle,
    pub opening: Opening,
    pub returning: bool,
}

fn bounds(from: Rectangle, to: Rectangle, elapsed: Duration) -> Rectangle {
    let t = (elapsed.as_secs_f32() / DURATION.as_secs_f32()).min(1.0);
    // Keep an immediate response, then reach the slot with zero velocity
    // and acceleration. The derivative of progress is (1.5 + 6t)(1-t)^2.
    let remaining = (1.0 - t).powi(3) * (1.0 + 1.5 * t);
    let lerp = |a: f32, b: f32| b + (a - b) * remaining;
    Rectangle {
        x: lerp(from.x, to.x),
        y: lerp(from.y, to.y),
        width: lerp(from.width, to.width),
        height: lerp(from.height, to.height),
    }
}

#[cfg(not(feature = "no-subsurfaces"))]
impl Flight {
    pub fn motion(self) -> cosmic::iced::platform_specific::shell::subsurface_widget::Motion {
        cosmic::iced::platform_specific::shell::subsurface_widget::Motion {
            stationary: self.stationary,
            period: frame_period(self.refresh_mhz),
            from: self.start,
            clock: self.opening,
            returning: self.returning,
            duration: if self.returning {
                RETURN_DURATION
            } else {
                DURATION
            },
            interpolate: if self.returning {
                return_bounds
            } else {
                bounds
            },
        }
    }
}

#[test]
fn flight_stops_at_the_assigned_rectangle() {
    let a = Rectangle {
        x: 400.,
        y: 120.,
        width: 640.,
        height: 480.,
    };
    let b = Rectangle {
        x: 40.,
        y: 100.,
        width: 320.,
        height: 240.,
    };
    assert_eq!(bounds(a, b, Duration::ZERO), a);
    assert_eq!(bounds(a, b, DURATION), b);
    assert_eq!(bounds(a, b, DURATION * 2), b);
    let half = bounds(a, b, DURATION / 2);
    assert!(half.x > b.x && half.x < (a.x + b.x) / 2.);
    assert_eq!(half.width * 3., half.height * 4.);
}

#[test]
fn flight_converges_without_overshoot() {
    let a = Rectangle {
        x: -1200.,
        y: 120.,
        width: 1920.,
        height: 1080.,
    };
    let b = Rectangle {
        x: 400.,
        y: 0.,
        width: 640.,
        height: 360.,
    };
    for hz in [60, 100, 144] {
        let mut last = a;
        for i in 1..=hz / 4 {
            let at = Duration::from_secs_f64(i as f64 / hz as f64);
            let r = bounds(a, b, at);
            assert!(last.x <= r.x && r.x <= b.x);
            assert!(last.y >= r.y && r.y >= b.y);
            assert!(last.width >= r.width && r.width >= b.width);
            assert!(last.height >= r.height && r.height >= b.height);
            if i == 1 {
                assert!(r.x > a.x && r.x - a.x < (b.x - a.x) * 0.14);
            }
            last = r;
        }
        assert_eq!(last, b);
    }
}

fn return_bounds(from: Rectangle, to: Rectangle, elapsed: Duration) -> Rectangle {
    bounds(
        from,
        to,
        elapsed
            .min(RETURN_DURATION)
            .mul_f64(DURATION.as_secs_f64() / RETURN_DURATION.as_secs_f64()),
    )
}

#[test]
fn return_reaches_desktop_from_interrupted_position() {
    let a = Rectangle {
        x: 120.,
        y: 30.,
        width: 650.,
        height: 390.,
    };
    let b = Rectangle {
        x: 0.,
        y: 0.,
        width: 1800.,
        height: 1040.,
    };
    assert_eq!(return_bounds(a, b, Duration::ZERO), a);
    assert_eq!(return_bounds(a, b, RETURN_DURATION), b);
    assert_eq!(return_bounds(a, b, RETURN_DURATION * 2), b);
}

pub(crate) fn frame_period(mhz: i32) -> Duration {
    let mhz = if (10_000..=1_000_000).contains(&mhz) {
        mhz
    } else {
        60_000
    };
    Duration::from_secs_f64(1000. / f64::from(mhz))
}

#[test]
fn use_current_output_mode() {
    assert_eq!(frame_period(0), Duration::from_nanos(16_666_667));
    assert_eq!(frame_period(100_000), Duration::from_millis(10));
    assert_eq!(frame_period(144_000), Duration::from_nanos(6_944_444));
    assert!(frame_period(59_996) > frame_period(60_001));
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Hover {
    pub over: bool,
    pub start: Option<Instant>,
    pub value: f32,
    origin: f32,
}

impl Hover {
    pub fn retarget(&mut self, over: bool, now: Instant) {
        self.over = over;
        self.origin = self.value;
        self.start = Some(now);
    }

    pub fn advance(&mut self, now: Instant) -> bool {
        let Some(start) = self.start else {
            return false;
        };
        let t = now.saturating_duration_since(start).as_secs_f32() / 0.13;
        let target = if self.over { 1. } else { 0. };
        if t >= 1. {
            self.value = target;
            self.start = None;
            return false;
        }
        let x = 7. * t;
        self.value = target + (self.origin - target) * (1. + x) * (-x).exp();
        true
    }
}

#[test]
fn hover_reverses_without_jumping_or_running_at_rest() {
    let now = Instant::now();
    let mut hover = Hover::default();
    hover.retarget(true, now);
    let mid = now + Duration::from_millis(40);
    assert!(hover.advance(mid));
    let value = hover.value;
    assert!(value > 0. && value < 1.);
    hover.retarget(false, mid);
    assert!(hover.advance(mid));
    assert_eq!(hover.value, value);
    assert!(!hover.advance(mid + Duration::from_millis(130)));
    assert_eq!(hover.value, 0.);
}

/// Only animate changed desktop rectangles while the overview is open.
#[derive(Clone, Debug)]
pub(crate) struct Reflow {
    pub from: Rectangle,
    pub start: Instant,
}

impl Reflow {
    const DURATION: Duration = Duration::from_millis(140);

    pub fn finished(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= Self::DURATION
    }

    pub fn sample(&self, target: Rectangle, now: Instant) -> Rectangle {
        let elapsed = now
            .saturating_duration_since(self.start)
            .min(Self::DURATION);
        bounds(
            self.from,
            target,
            DURATION.mul_f32(elapsed.as_secs_f32() / Self::DURATION.as_secs_f32()),
        )
    }
}

#[test]
fn restored_tile_reverses_from_visible_size() {
    let start = Instant::now();
    let half = Rectangle {
        width: 800.,
        height: 450.,
        ..Default::default()
    };
    let full = Rectangle {
        height: 900.,
        ..half
    };
    let grow = Reflow { from: half, start };
    let now = start + Duration::from_millis(50);
    let from = grow.sample(full, now);
    assert!(half.height < from.height && from.height < full.height);
    let shrink = Reflow { from, start: now };
    assert_eq!(shrink.sample(half, now), from);
    assert_eq!(shrink.sample(half, now + Reflow::DURATION), half);
    assert!(shrink.finished(now + Reflow::DURATION));
}
