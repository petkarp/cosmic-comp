// SPDX-License-Identifier: GPL-3.0-only
//! Opt-in per-output KMS trace. All timestamps use CLOCK_MONOTONIC.
//! Correlate presented_ns and sequence with wp_presentation feedback.
use crate::backend::redraw::{Batch, Sources};
use smithay::{
    backend::renderer::element::{Element, Id},
    backend::renderer::utils::{CommitCounter, DamageSnapshot},
    output::Output,
    utils::{Buffer, Clock, Monotonic},
    utils::{Physical, Rectangle},
};
use std::{
    env,
    fs::OpenOptions,
    io::{self, BufWriter, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::mpsc::{self, SyncSender, TrySendError},
    time::Duration,
};

// Limit disk use even if the diagnostic variable is left enabled.
const MAX_FRAMES: usize = 36_000;
const HEADER: &str = "sequence,scheduled_ns,planned_ns,start_ns,renderer_ns,elements_ns,draw_ns,sync_start_ns,queue_ns,submitted_ns,target_ns,presented_ns,callback_ns,hw_clock,postprocess,dropped,capture_ns,render_ns,capture_count,elements_count,overlays,primary_changed,damage_rects,damage_pixels,blur_count,blur_ns,fullscreen,overlay_allowed,primary_direct,cursor_plane,cursor_changed,overlays_changed,animations,source_trace,client_commits,overflow_commits,redraw_calls,render_attempts,empty_frames,empty_wall_ns,seat_hide_reason,seat_image_hidden";

#[derive(Default, Debug)]
pub(super) struct Sample {
    work: Work,
    pub hide_reason: u8,
    pub image_hidden: bool,
    pub scheduled: u64,
    pub planned: u64,
    pub start: u64,
    pub renderer: u64,
    pub elements: u64,
    pub draw: u64,
    pub sync_start: u64,
    pub queue: u64,
    pub submitted: u64,
    pub postprocess: bool,
    pub capture_ns: u64,
    pub render_ns: u64,
    pub capture_count: usize,
    pub elements_count: usize,
    pub overlays: usize,
    pub primary_changed: u64,
    pub damage_rects: usize,
    pub damage_pixels: u64,
    pub blur_count: u32,
    pub blur_ns: u64,
    pub fullscreen: bool,
    pub overlay_allowed: bool,
    pub primary_direct: bool,
    pub animations: bool,
    pub sources: Option<Batch>,
    cursor_plane: bool,
    cursor_changed: bool,
    overlays_changed: bool,

    target: u64,
    presented: u64,
    callback: u64,
    sequence: u32,
    hw_clock: bool,
    dropped: usize,
}

impl Sample {
    pub fn begin(scheduled: Duration, planned_start: Option<Duration>, start: Duration) -> Self {
        Self {
            scheduled: ns(scheduled),
            planned: ns(planned_start.unwrap_or(scheduled)),
            start: ns(start),
            ..Default::default()
        }
    }

    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(
            out,
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            self.sequence,
            self.scheduled,
            self.planned,
            self.start,
            self.renderer,
            self.elements,
            self.draw,
            self.sync_start,
            self.queue,
            self.submitted,
            self.target,
            self.presented,
            self.callback,
            self.hw_clock as u8,
            self.postprocess as u8,
            self.dropped,
            self.capture_ns,
            self.render_ns,
            self.capture_count,
            self.elements_count,
            self.overlays,
            self.primary_changed,
            self.damage_rects,
            self.damage_pixels,
            self.blur_count,
            self.blur_ns,
            self.fullscreen as u8,
            self.overlay_allowed as u8,
            self.primary_direct as u8,
            self.cursor_plane as u8,
            self.cursor_changed as u8,
            self.overlays_changed as u8,
            self.animations as u8,
            self.sources.is_some() as u8,
            self.sources.as_ref().unwrap_or(&Batch::default()),
            self.sources.as_ref().map_or(0, |batch| batch.overflow),
            self.work.calls,
            self.work.attempts,
            self.work.empty,
            self.work.empty_ns,
            self.hide_reason,
            self.image_hidden as u8,
        )
    }
}

pub(super) fn ns(time: impl Into<Duration>) -> u64 {
    time.into().as_nanos() as u64
}

#[derive(PartialEq)]
struct Plane(Id, CommitCounter, Rectangle<i32, Physical>);

#[derive(Default)]
struct Planes {
    cursor: Option<Plane>,
    overlays: Vec<Plane>,
}

/// Cumulative per-output counters survive empty frames and trace backpressure.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Work {
    pub calls: u64,
    pub attempts: u64,
    pub empty: u64,
    pub empty_ns: u64,
}

pub(super) struct Trace {
    pub work: Work,
    pub sources: Option<Sources>,
    presented_planes: Planes,
    pending_planes: Planes,
    tx: SyncSender<Sample>,
    pub frame: Sample,
    last_primary: Option<CommitCounter>,
    remaining: usize,
    dropped: usize,
}

impl Trace {
    pub fn new(display: &Output) -> Option<Self> {
        let output = display.name();
        if env::var_os("COSMIC_KMS_TRACE")?.as_encoded_bytes() != b"1" {
            return None;
        }
        let dir = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?);
        let id = ns(Clock::<Monotonic>::new().now());
        let path = dir.join(format!(
            "cosmic-kms-{}-{}-{id}.csv",
            std::process::id(),
            output.replace('/', "_")
        ));
        let (tx, rx) = mpsc::sync_channel::<Sample>(512);
        let writer = move || -> io::Result<()> {
            let file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(path)?;
            let mut out = BufWriter::new(file);
            writeln!(out, "{HEADER}")?;
            for sample in rx {
                sample.write(&mut out)?;
                out.flush()?;
            }
            Ok(())
        };
        std::thread::Builder::new()
            .name("kms-trace".into())
            .spawn(move || {
                if let Err(err) = writer() {
                    tracing::warn!(%err, "Failed to write KMS trace");
                }
            })
            .ok()?;
        Some(Self {
            tx,
            sources: Sources::new(display),
            work: Work::default(),
            presented_planes: Planes::default(),
            pending_planes: Planes::default(),
            frame: Sample::default(),
            last_primary: None,
            remaining: MAX_FRAMES,
            dropped: 0,
        })
    }

    pub fn record_planes<E: Element>(&mut self, cursor: Option<&E>, overlays: &[&E], scale: f64) {
        let plane = |e: &E| Plane(e.id().clone(), e.current_commit(), e.geometry(scale.into()));
        self.pending_planes.cursor = cursor.map(plane);
        self.pending_planes.overlays.clear();
        self.pending_planes
            .overlays
            .extend(overlays.iter().copied().map(plane));
    }

    // A cursor-only update can reuse the previous damage snapshot. Only
    // count the newest set when the primary commit actually changed.
    pub fn record_damage(&mut self, damage: Option<&DamageSnapshot<i32, Buffer>>) {
        let Some(damage) = damage else {
            self.last_primary = None;
            return;
        };
        let commit = damage.current_commit();
        if self.last_primary.replace(commit) == Some(commit) {
            return;
        }
        if let Some(rects) = damage.raw().next() {
            self.frame.primary_changed = 1;
            for rect in rects {
                self.frame.damage_rects += 1;
                self.frame.damage_pixels += rect.size.w as u64 * rect.size.h as u64;
            }
        }
    }

    // One queued frame per output. Empty/failed draws are replaced on the next
    // render. Only emit records when a real presentation arrives.
    pub fn present(
        &mut self,
        sequence: u32,
        target: Duration,
        presented: Duration,
        callback: Duration,
        hw_clock: bool,
    ) -> bool {
        // Compare with the last *presented* frame, not an empty or rejected attempt.
        self.frame.cursor_plane = self.pending_planes.cursor.is_some();
        self.frame.cursor_changed = self.presented_planes.cursor != self.pending_planes.cursor;
        self.frame.overlays_changed =
            self.presented_planes.overlays != self.pending_planes.overlays;
        std::mem::swap(&mut self.pending_planes, &mut self.presented_planes);
        let frame = Sample {
            sequence,
            target: ns(target),
            presented: ns(presented),
            callback: ns(callback),
            hw_clock,
            work: self.work,
            dropped: self.dropped,
            ..std::mem::take(&mut self.frame)
        };
        match self.tx.try_send(frame) {
            Ok(()) => self.remaining -= 1,
            Err(TrySendError::Full(_)) => self.dropped += 1,
            Err(TrySendError::Disconnected(_)) => return false,
        }
        self.remaining > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn primary_damage_is_not_recounted_for_cursor_only_frames() {
        use smithay::{backend::renderer::utils::DamageBag, utils::Rectangle};
        let (tx, _rx) = mpsc::sync_channel(1);
        let mut trace = Trace {
            tx,
            sources: None,
            work: Work::default(),
            presented_planes: Planes::default(),
            pending_planes: Planes::default(),
            frame: Sample::default(),
            last_primary: None,
            remaining: 3,
            dropped: 0,
        };
        let mut damage = DamageBag::<i32, Buffer>::new(4);
        damage.add([Rectangle::from_size((15, 20).into())]);
        trace.record_damage(Some(&damage.snapshot()));
        assert_eq!(trace.frame.damage_pixels, 300);
        trace.frame = Sample::default();
        trace.record_damage(Some(&damage.snapshot()));
        assert_eq!(trace.frame.damage_rects, 0);
        damage.add([Rectangle::from_size((1, 1).into())]);
        trace.record_damage(Some(&damage.snapshot()));
        assert_eq!(trace.frame.damage_pixels, 1);
    }

    #[test]
    fn cursor_and_overlay_changes_follow_presentations() {
        let (tx, rx) = mpsc::sync_channel(4);
        let mut trace = Trace {
            tx,
            sources: None,
            work: Work::default(),
            presented_planes: Planes::default(),
            pending_planes: Planes::default(),
            frame: Sample::default(),
            last_primary: None,
            remaining: 5,
            dropped: 0,
        };
        let cursor = Id::new();
        let overlay = Id::new();
        let plane = |id: &Id, x| {
            Plane(
                id.clone(),
                CommitCounter::default(),
                Rectangle::new((x, 0).into(), (10, 10).into()),
            )
        };
        for (i, (x, changed, overlay_changed)) in [
            (0, true, true),
            (0, false, false),
            (1, true, false),
            (1, false, true),
        ]
        .into_iter()
        .enumerate()
        {
            trace.pending_planes.cursor = Some(plane(&cursor, x));
            trace.pending_planes.overlays = vec![plane(&overlay, (i == 3) as i32)];
            let t = Duration::ZERO;
            trace.present(i as u32, t, t, t, true);
            let row = rx.recv().unwrap();
            assert!(row.cursor_plane);
            assert_eq!(row.cursor_changed, changed);
            assert_eq!(row.overlays_changed, overlay_changed);
        }
    }

    #[test]
    fn trace_bounds_and_backpressure() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut trace = Trace {
            tx,
            sources: None,
            work: Work::default(),
            presented_planes: Planes::default(),
            pending_planes: Planes::default(),
            frame: Sample::default(),
            last_primary: None,
            remaining: 2,
            dropped: 0,
        };
        let t = Duration::from_micros(4);
        trace.frame.sync_start = 23;
        assert!(trace.present(1, t, t, t, true));
        trace.work.empty = 4;
        assert!(trace.present(2, t, t, t, true));
        assert_eq!(rx.recv().unwrap().sync_start, 23);
        assert!(!trace.present(3, t, t, t, false));
        let sample = rx.recv().unwrap();
        assert_eq!(sample.work.empty, 4);
        let mut csv = Vec::new();
        sample.write(&mut csv).unwrap();
        let row = String::from_utf8(csv).unwrap();
        assert_eq!(row.trim().split(',').count(), HEADER.split(',').count());
        assert_eq!(
            row.trim(),
            "3,0,0,0,0,0,0,0,0,0,4000,4000,4000,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,,0,0,0,4,0,0,0"
        );
    }
}
