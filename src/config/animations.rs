// SPDX-License-Identifier: GPL-3.0-only
//! A small copyable settings snapshot shared by the event and render threads.
use cosmic_comp_config::{AnimationCurve, Animations};
use std::{
    sync::{LazyLock, RwLock},
    time::Duration,
};

use std::sync::atomic::{AtomicBool, Ordering};

static ON_BATTERY: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_on_battery(value: bool) {
    ON_BATTERY.store(value, Ordering::Relaxed);
}

fn effective(mut prefs: Animations, on_battery: bool) -> Animations {
    prefs.battery_saver |= prefs.auto_battery_saver && on_battery;
    prefs
}

#[test]
fn automatic_saver_preserves_manual_settings() {
    let mut prefs = Animations::default();
    assert!(effective(prefs, true).battery_saver);
    assert!(!effective(prefs, false).battery_saver);
    prefs.auto_battery_saver = false;
    assert!(!effective(prefs, true).battery_saver);
    prefs.battery_saver = true;
    assert!(effective(prefs, false).battery_saver);
}

static CURRENT: LazyLock<RwLock<Animations>> = LazyLock::new(|| RwLock::new(Animations::default()));

pub(super) fn set(value: Animations) {
    *CURRENT.write().unwrap() = value;
}

pub(crate) fn get() -> Animations {
    effective(*CURRENT.read().unwrap(), ON_BATTERY.load(Ordering::Relaxed))
}

pub(crate) fn duration(field: impl FnOnce(Animations) -> u32) -> Duration {
    let a = get();
    // A nonzero minimum keeps divisions and reversal calculations finite.
    let max = if a.reduce_motion {
        1
    } else if a.battery_saver {
        120
    } else {
        2000
    };
    Duration::from_millis(field(a).clamp(1, max).into())
}

pub(crate) fn progress(elapsed: Duration, duration: Duration, curve: AnimationCurve) -> f32 {
    if elapsed >= duration {
        return 1.;
    }
    let t = elapsed.as_secs_f32() / duration.as_secs_f32();
    match curve {
        AnimationCurve::Linear => t,
        AnimationCurve::Smooth => t * t * (3. - 2. * t),
        AnimationCurve::EaseInOut => {
            if t < 0.5 {
                4. * t * t * t
            } else {
                1. - 4. * (1. - t).powi(3)
            }
        }
        AnimationCurve::Spring => {
            let u = 3. * t / (1. - t).max(f32::EPSILON);
            1. - (1. + u) * (-u).exp()
        }
    }
    .clamp(0., 1.)
}

#[test]
fn curves_reach_rest_without_overshoot() {
    use AnimationCurve::*;
    for curve in [Linear, Smooth, EaseInOut, Spring] {
        let sample = |ms| progress(Duration::from_millis(ms), Duration::from_millis(100), curve);
        assert_eq!(sample(0), 0.);
        for ms in 1..=101 {
            assert!(sample(ms) >= sample(ms - 1));
        }
        assert_eq!(sample(100), 1.);
    }
}
