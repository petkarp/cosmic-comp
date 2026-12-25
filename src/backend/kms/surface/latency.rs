// SPDX-License-Identifier: GPL-3.0-only
//! Opt-in per-output KMS trace. All timestamps use CLOCK_MONOTONIC.
//! Correlate presented_ns and sequence with wp_presentation feedback.
use smithay::{
    backend::renderer::utils::{CommitCounter, DamageSnapshot},
    utils::{Buffer, Clock, Monotonic},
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
const HEADER: &str = "sequence,scheduled_ns,planned_ns,start_ns,renderer_ns,elements_ns,draw_ns,sync_start_ns,queue_ns,submitted_ns,target_ns,presented_ns,callback_ns,hw_clock,postprocess,dropped,capture_ns,render_ns,capture_count,elements_count,overlays,primary_changed,damage_rects,damage_pixels,blur_count,blur_ns,fullscreen,overlay_allowed,primary_direct";

#[derive(Default, Debug)]
pub(super) struct Sample {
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
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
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
        )
    }
}

pub(super) fn ns(time: impl Into<Duration>) -> u64 {
    time.into().as_nanos() as u64
}

pub(super) struct Trace {
    tx: SyncSender<Sample>,
    pub frame: Sample,
    last_primary: Option<CommitCounter>,
    remaining: usize,
    dropped: usize,
}

impl Trace {
    pub fn new(output: &str) -> Option<Self> {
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
            frame: Sample::default(),
            last_primary: None,
            remaining: MAX_FRAMES,
            dropped: 0,
        })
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
        let frame = Sample {
            sequence,
            target: ns(target),
            presented: ns(presented),
            callback: ns(callback),
            hw_clock,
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
    fn trace_bounds_and_backpressure() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut trace = Trace {
            tx,
            frame: Sample::default(),
            last_primary: None,
            remaining: 2,
            dropped: 0,
        };
        let t = Duration::from_micros(4);
        trace.frame.sync_start = 23;
        assert!(trace.present(1, t, t, t, true));
        assert!(trace.present(2, t, t, t, true));
        assert_eq!(rx.recv().unwrap().sync_start, 23);
        assert!(!trace.present(3, t, t, t, false));
        let sample = rx.recv().unwrap();
        let mut csv = Vec::new();
        sample.write(&mut csv).unwrap();
        let row = String::from_utf8(csv).unwrap();
        assert_eq!(row.trim().split(',').count(), HEADER.split(',').count());
        assert_eq!(
            row.trim(),
            "3,0,0,0,0,0,0,0,0,0,4000,4000,4000,0,0,1,0,0,0,0,0,0,0,0,0,0,0,0,0"
        );
    }
}
