// Combined with timings.rs and the queue methods by scheduler.py.
use smithay::reexports::calloop::{
    EventLoop, LoopHandle, RegistrationToken,
    timer::{TimeoutAction, Timer},
};
use std::mem;
use tracing::{trace, warn};

struct Desktop;

// The timer harness has no physical input source.
#[cfg(candidate)]
fn take_input(_: &Desktop) -> (Duration, Duration) {
    (Duration::ZERO, Duration::ZERO)
}

impl Desktop {
    fn name(&self) -> &str {
        "test"
    }
    fn read(&self) -> &Self {
        self
    }
    fn animations_going_on(&self, _: &Self) -> bool {
        false
    }
}

#[derive(Default)]
struct TestWork {
    calls: u64,
}

struct Harness {
    trace: Option<TestTrace>,
    timings: Timings,
    clock: Clock<Monotonic>,
    state: QueueState,
    loop_handle: LoopHandle<'static, Self>,
    compositor: Option<()>,
    paused: bool,
    mirroring: Option<Desktop>,
    output: Desktop,
    shell: Desktop,
    frame_callback_seq: u32,
    retry_at_estimated_vblank: bool,
    #[cfg(candidate)]
    queued_wakeup: Option<()>,
    renders: usize,
}

impl Harness {
    // QUEUE METHODS
    fn send_frame_callbacks(&self) {}
    fn redraw(
        &mut self,
        target: Duration,
        _: Option<Duration>,
        #[cfg(candidate)] _: Duration,
    ) -> Result<(), ()> {
        // First render has no damage. Second is a cursor-only update with a
        // fullscreen client now driving VRR. Stub Smithay returning EmptyFrame.
        self.renders += 1;
        let skip = self.renders == 2
            && self.timings.vrr()
            && !self.timings.past_min_render_time(&self.clock);
        assert_eq!(skip, self.renders == 2);
        self.queue_estimated_vblank(target, skip);
        Ok(())
    }
}

fn seed_history(h: &mut Harness, period: Duration) -> Duration {
    let ms = Duration::from_millis;
    h.timings.previous_frames.clear();
    let last = Duration::from(h.clock.now());
    for i in (0..5).rev() {
        let end = last - period * i;
        h.timings.previous_frames.push_back(Frame {
            render_start: (end - ms(5)).into(),
            render_duration_elements: Duration::ZERO,
            render_duration_draw: ms(2),
            presentation_submitted: (end - ms(3)).into(),
            presentation_presented: end.into(),
        });
    }
    last
}

fn main() {
    let ms = Duration::from_millis;
    let period = Duration::from_nanos(16_667_778);
    let mut ev = EventLoop::try_new().unwrap();
    let mut h = Harness {
        clock: Clock::new(),
        loop_handle: ev.handle(),
        state: QueueState::Idle,
        paused: false,
        compositor: Some(()),
        output: Desktop,
        shell: Desktop,
        mirroring: None,
        frame_callback_seq: 0,
        trace: None,
        renders: 0,
        retry_at_estimated_vblank: false,
        #[cfg(candidate)]
        queued_wakeup: None,
        timings: Timings {
            refresh_interval_ns: NonZeroU64::new(period.as_nanos() as u64),
            min_refresh_interval_ns: NonZeroU64::new(33_333_333),
            vrr: false,
            vendor: None,
            stats: None,
            extra_margin: Duration::ZERO,
            #[cfg(candidate)]
            budget: FrameBudget::default(),
            pending_frame: None,
            previous_frames: VecDeque::new(),
        },
    };
    let last = seed_history(&mut h, period);
    let mut misses = 0;
    for us in 1..=500 {
        let now = last - Duration::from_micros(us);
        let (target, delay) = h.timings.next_frame(now);
        assert_eq!(target, if cfg!(candidate) { last + period } else { last });
        let wait = (target - now).saturating_sub(ms(5));
        assert_eq!(
            delay,
            if cfg!(candidate) {
                wait.min(period / 4)
            } else {
                wait
            }
        );
        h.timings
            .update_margin(target, last + period, last + ms(2), Duration::ZERO);
        misses += usize::from(!h.timings.extra_margin.is_zero());
        h.timings.extra_margin = Duration::ZERO;
    }
    assert_eq!(misses, if cfg!(candidate) { 0 } else { 500 });
    println!("candidate={} false misses={misses}/500", cfg!(candidate));
    #[cfg(candidate)]
    {
        let mut cases = 0;
        for ns in [
            16_667_778, 16_666_389, 10_000_000, 8_333_333, 6_944_444, 4_166_667,
        ] {
            h.timings.refresh_interval_ns = NonZeroU64::new(ns);
            let cycle = Duration::from_nanos(ns);
            for offset in [1, 100, ns / 2, ns - 1] {
                let (target, _) = h.timings.next_frame(last - Duration::from_nanos(offset));
                assert_eq!(target, last + cycle);
            }
            for step in 0..=10_000 {
                let late = Duration::from_nanos(step * ns / 2000);
                let idle_now = last + cycle * 2 + late;
                let (target, delay) = h.timings.next_frame(idle_now);
                assert_eq!(target, last + cycle * (3 + step as u32 / 2000));
                assert!(delay <= cycle / 8);
                assert!(delay <= (target - idle_now).saturating_sub(ms(5)));
                let wait = h.timings.estimated_vblank_delay(last + late, last);
                assert!(wait >= cycle / 2 && wait <= cycle);
                if wait > cycle / 2 {
                    assert_eq!((late + wait).as_nanos() % cycle.as_nanos(), 0);
                }
                cases += 1;
            }
        }
        println!("verified {cases} phase and wait bounds across six refresh periods");
        h.timings.refresh_interval_ns = NonZeroU64::new(period.as_nanos() as u64);
    }
    // Anchor the VRR test to a fresh presentation after the synthetic sweep.
    seed_history(&mut h, period);
    // Register the first empty frame, then request a second before expiry.
    h.timings.set_vrr(true);
    h.queue_redraw(false);
    ev.dispatch(ms(100), &mut h).unwrap();
    assert_eq!(h.renders, 1);
    h.queue_redraw(false);
    ev.dispatch(ms(100), &mut h).unwrap();
    assert_eq!(h.renders, 2);
    ev.dispatch(ms(100), &mut h).unwrap();
    assert_eq!(h.frame_callback_seq, 1);
    println!("after cursor timer: {:?}", h.state);
    assert_eq!(matches!(h.state, QueueState::Queued(_)), cfg!(candidate));
    if let QueueState::Queued(t) = h.state {
        h.loop_handle.remove(t);
    }
    // Empty frames with a known overdue target, plus VRR and unknown controls.
    for (vrr, late) in [(false, 5), (false, 16), (false, 21), (false, 0), (true, 5)] {
        h.timings.set_vrr(vrr);
        let mut waits = vec![];
        for _ in 0..15 {
            h.queue_redraw(false);
            let QueueState::Queued(t) = h.state else {
                panic!()
            };
            h.loop_handle.remove(t); // Stand in for a consumed render timer.
            let now = Duration::from(h.clock.now());
            let target = if late == 0 {
                Duration::ZERO
            } else {
                now - ms(late)
            };
            h.queue_estimated_vblank(target, false);
            ev.dispatch(ms(100), &mut h).unwrap();
            assert!(matches!(h.state, QueueState::Idle));
            waits.push(Duration::from(h.clock.now()) - now);
        }
        waits.sort();
        let lower_bound = if cfg!(candidate) && late != 0 && !vrr {
            period / 2
        } else {
            period
        };
        assert!(waits[0] >= lower_bound);

        println!(
            "vrr={vrr} overdue_ms={late} (0=unknown) median={:?}",
            waits[7]
        );
    }
}
