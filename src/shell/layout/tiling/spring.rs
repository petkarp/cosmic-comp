// SPDX-License-Identifier: GPL-3.0-only
use super::{Data, Duration, HashMap, Local, NodeId, Rectangle, Tree};

type Rect = Rectangle<i32, Local>;

// Logical edges and their velocities in pixels per second. Interpolate edges
// rather than widths so adjacent tiles keep a common boundary after rounding.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(super) struct Motion {
    edges: [f64; 4],
    speed: [f64; 4],
}

impl Motion {
    fn still(r: Rect) -> Self {
        let x = f64::from(r.loc.x);
        let y = f64::from(r.loc.y);
        Self {
            edges: [x, y, x + f64::from(r.size.w), y + f64::from(r.size.h)],
            speed: [0.; 4],
        }
    }
    fn rect(self) -> Rect {
        let [x, y, right, bottom] = self.edges.map(|v| v.round() as i32);
        Rectangle::new(
            (x, y).into(),
            ((right - x).max(1), (bottom - y).max(1)).into(),
        )
    }
}

// Solve the critically damped spring analytically. Warp elapsed time so the
// spring reaches rest at the layout deadline, independent of display rate.
#[derive(Clone, Copy)]
pub(super) struct Spring {
    offset: f64,
    carry: f64,
    derivative: f64,
    decay: f64,
}

impl Spring {
    pub(super) fn new(elapsed: Duration, duration: Duration) -> Self {
        if elapsed >= duration {
            return Self {
                offset: 0.,
                carry: 0.,
                derivative: 0.,
                decay: 0.,
            };
        }
        let d = duration.as_secs_f64();
        let k = d / (duration - elapsed).as_secs_f64();
        let time = elapsed.as_secs_f64() * k;
        let omega = 3. / d;
        let u = omega * time;
        let exp = (-u).exp();
        Self {
            offset: (1. + u) * exp,
            carry: time * exp,
            derivative: -omega * u * exp * k * k,
            decay: (1. - u) * exp * k * k,
        }
    }

    fn sample(self, from: Motion, to: Rect) -> Motion {
        let mut result = Motion::still(to);
        for i in 0..4 {
            let delta = from.edges[i] - result.edges[i];
            result.edges[i] += delta * self.offset + from.speed[i] * self.carry;
            result.speed[i] = delta * self.derivative + from.speed[i] * self.decay;
        }
        result
    }
}

#[derive(Clone, Copy)]
pub(super) struct Frame<'a> {
    pub spring: Spring,
    pub origins: &'a HashMap<NodeId, Motion>,
    pub drag_samples: Option<&'a std::sync::Mutex<HashMap<NodeId, Motion>>>,
}

impl Frame<'_> {
    fn sample(self, id: &NodeId, old: Rect, target: Rect) -> Motion {
        let start = self
            .origins
            .get(id)
            .copied()
            .unwrap_or_else(|| Motion::still(old));
        self.spring.sample(start, target)
    }
    pub(super) fn geometry(self, id: &NodeId, old: Rect, target: Rect) -> Rect {
        let motion = self.sample(id, old, target);
        if let Some(samples) = self.drag_samples {
            samples.lock().unwrap().insert(id.clone(), motion);
        }
        motion.rect()
    }
    // Allocate only on interruption. Never change committed layout geometry
    // or send intermediate configure requests to clients.
    pub(super) fn interrupt(
        self,
        old: &Tree<Data>,
        target: &Tree<Data>,
    ) -> HashMap<NodeId, Motion> {
        let mut samples = HashMap::new();
        if let Some(root) = target.root_node_id() {
            for id in target.traverse_pre_order_ids(root).unwrap() {
                let Some(before) = old.get(&id).ok() else {
                    continue;
                };
                let after = target.get(&id).unwrap().data();
                if let Data::Mapped { mapped, .. } = after
                    && before.data().is_mapped(Some(mapped))
                {
                    samples.insert(
                        id.clone(),
                        self.sample(&id, *before.data().geometry(), *after.geometry()),
                    );
                }
            }
        }
        samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_redirect_starts_at_last_scaled_sample() {
        let mut tree = Tree::new();
        let id = tree
            .insert(id_tree::Node::new(()), id_tree::InsertBehavior::AsRoot)
            .unwrap();
        let samples = std::sync::Mutex::new(HashMap::new());
        let d = Duration::from_millis(155);
        let frame = Frame {
            spring: Spring::new(d / 3, d),
            origins: &HashMap::new(),
            drag_samples: Some(&samples),
        };
        let visible = frame.geometry(&id, tile(400), tile(800));
        let origins = samples.into_inner().unwrap();
        let reverse = Frame {
            spring: Spring::new(Duration::ZERO, d),
            origins: &origins,
            drag_samples: None,
        };
        let first = reverse.sample(&id, tile(800), tile(300));
        assert_eq!(first.rect(), visible);
        assert!(first.speed[2] > 0.);
        assert_eq!(first.speed, origins[&id].speed);
    }

    fn tile(w: i32) -> Rect {
        Rectangle::new((8, 40).into(), (w, 1000).into())
    }
    #[test]
    fn reverse_carries_velocity_then_settles() {
        let duration = Duration::from_millis(260);
        let moving =
            Spring::new(duration / 3, duration).sample(Motion::still(tile(500)), tile(1000));
        assert!(moving.speed[2] > 0.);
        let first = Spring::new(Duration::ZERO, duration).sample(moving, tile(400));
        assert_eq!(moving, first);
        assert_eq!(
            Spring::new(duration, duration).sample(moving, tile(400)),
            Motion::still(tile(400))
        );
    }
    #[test]
    fn refresh_independent_and_monotonic() {
        for hz in [60, 100, 144] {
            let mut last = 500;
            for step in 0..=hz {
                let frame = Spring::new(
                    Duration::from_secs_f64(step as f64 / hz as f64),
                    Duration::from_secs(1),
                );
                let width = frame
                    .sample(Motion::still(tile(500)), tile(1000))
                    .rect()
                    .size
                    .w;
                assert!((last..=1000).contains(&width));
                last = width;
            }
            assert_eq!(last, 1000);
        }
    }
}
