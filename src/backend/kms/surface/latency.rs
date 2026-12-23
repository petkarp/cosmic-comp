// SPDX-License-Identifier: GPL-3.0-only
//! Opt-in per-output KMS trace. All timestamps use CLOCK_MONOTONIC.
//! Correlate presented_ns and sequence with wp_presentation feedback.
use smithay::utils::{Clock, Monotonic};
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
const HEADER: &str = "sequence,scheduled_ns,planned_ns,start_ns,renderer_ns,elements_ns,draw_ns,sync_start_ns,queue_ns,submitted_ns,target_ns,presented_ns,callback_ns,hw_clock,postprocess,dropped";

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
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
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
            self.dropped
        )
    }
}

pub(super) fn ns(time: impl Into<Duration>) -> u64 {
    time.into().as_nanos() as u64
}

pub(super) struct Trace {
    tx: SyncSender<Sample>,
    pub frame: Sample,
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
            remaining: MAX_FRAMES,
            dropped: 0,
        })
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
    fn trace_bounds_and_backpressure() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut trace = Trace {
            tx,
            frame: Sample::default(),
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
        assert_eq!(row.trim(), "3,0,0,0,0,0,0,0,0,0,4000,4000,4000,0,0,1");
    }
}
