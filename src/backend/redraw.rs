// SPDX-License-Identifier: GPL-3.0-only
//! Bounded Wayland commit attribution for opt-in redraw diagnostics.
use smithay::{
    output::Output,
    reexports::wayland_server::{DisplayHandle, Resource, protocol::wl_surface::WlSurface},
};
use std::sync::{Arc, Mutex, Weak};

#[derive(Default, Debug)]
pub(crate) struct Batch {
    // At most eight different clients per output between render attempts.
    clients: [(i32, u32); 8],
    pub overflow: u32,
}

impl Batch {
    fn record(&mut self, pid: i32) {
        if let Some((id, count)) = self
            .clients
            .iter_mut()
            .find(|(id, n)| *n == 0 || *id == pid)
        {
            *id = pid;
            *count = count.saturating_add(1);
        } else {
            self.overflow = self.overflow.saturating_add(1);
        }
    }
}

impl std::fmt::Display for Batch {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, (pid, n)) in self.clients.iter().take_while(|(_, n)| *n > 0).enumerate() {
            if i != 0 {
                write!(out, "|")?;
            }
            write!(out, "{pid}:{n}")?;
        }
        Ok(())
    }
}

// The render thread owns the recorder. Output data must not keep it alive
// beyond the frame limit, or carry pending commits into a new render thread.
#[derive(Debug)]
pub(crate) struct Sources(Arc<Mutex<Batch>>);
#[derive(Default)]
struct Link(Mutex<Weak<Mutex<Batch>>>);

impl Sources {
    pub fn new(output: &Output) -> Option<Self> {
        if std::env::var_os("COSMIC_KMS_SOURCES")?.as_encoded_bytes() != b"1" {
            return None;
        }
        let source = Self(Arc::default());
        let data = output.user_data();
        data.insert_if_missing_threadsafe(Link::default);
        *data.get::<Link>()?.0.lock().unwrap() = Arc::downgrade(&source.0);
        Some(source)
    }

    pub fn take(&self) -> Batch {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

pub(crate) fn commit(output: &Output, surface: &WlSurface, display: &DisplayHandle) {
    let Some(link) = output.user_data().get::<Link>() else {
        return;
    };
    let Some(pending) = link.0.lock().unwrap().upgrade() else {
        return;
    };
    let pid = surface
        .client()
        .and_then(|c| c.get_credentials(display).ok())
        .map_or(0, |c| c.pid);
    pending.lock().unwrap().record(pid);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_drained() {
        let sources = Sources(Arc::default());
        for pid in 1..=10 {
            sources.0.lock().unwrap().record(pid);
        }
        sources.0.lock().unwrap().record(1);
        let batch = sources.take();
        assert_eq!(batch.to_string(), "1:2|2:1|3:1|4:1|5:1|6:1|7:1|8:1");
        assert_eq!(batch.overflow, 2);
        assert!(sources.take().to_string().is_empty());
    }
}
