// SPDX-License-Identifier: GPL-3.0-only
// Minimal stand-ins for the state inspected by the patched Smithay guard.
// check.py inserts the production method at the marker below.
#[derive(Clone, PartialEq)]
enum PreparedFrameKind {
    Full,
    Partial,
}
#[derive(Clone)]
struct Buffer {
    fb: u32,
}
#[derive(Clone)]
struct State {
    skip: bool,
    buffer: Option<Buffer>,
}
impl State {
    fn buffer(&self) -> Option<&Buffer> {
        self.buffer.as_ref()
    }
}
#[derive(Clone)]
struct Frame {
    planes: Vec<(u32, State)>,
}
impl Frame {
    fn plane_buffer(&self, id: u32) -> Option<&Buffer> {
        self.planes.iter().find(|p| p.0 == id)?.1.buffer()
    }
}
#[derive(Clone)]
struct Prepared {
    frame: Frame,
    kind: PreparedFrameKind,
}
impl Prepared {
    fn is_empty(&self) -> bool {
        self.frame.planes.iter().all(|p| p.1.skip)
    }
}
#[derive(Clone)]
struct Surface(bool);
impl Surface {
    fn commit_pending(&self) -> bool {
        self.0
    }
}
#[derive(Clone)]
struct Plane {
    handle: u32,
}
#[derive(Clone)]
struct Planes {
    cursor: Vec<Plane>,
}
#[derive(Clone)]
struct Compositor {
    current_frame: Frame,
    next_frame: Option<Prepared>,
    pending_frame: Option<()>,
    queued_frame: Option<()>,
    reset_pending: bool,
    surface: Surface,
    planes: Planes,
}
impl Compositor {
    // GUARD
}

fn main() {
    let frame = Frame {
        planes: (0..3)
            .map(|id| {
                (
                    id,
                    State {
                        skip: id != 2,
                        buffer: Some(Buffer { fb: id }),
                    },
                )
            })
            .collect(),
    };
    let mut comp = Compositor {
        current_frame: frame.clone(),
        next_frame: Some(Prepared {
            frame,
            kind: PreparedFrameKind::Partial,
        }),
        pending_frame: None,
        queued_frame: None,
        reset_pending: false,
        surface: Surface(false),
        planes: Planes {
            cursor: vec![Plane { handle: 2 }],
        },
    };
    let reject = |edit: fn(&mut Compositor)| {
        let mut c = comp.clone();
        edit(&mut c);
        assert!(!c.discard_cursor_move());
        assert!(c.next_frame.is_some());
    };
    reject(|c| c.pending_frame = Some(()));
    reject(|c| c.queued_frame = Some(()));
    reject(|c| c.reset_pending = true);
    reject(|c| c.surface.0 = true);
    reject(|c| c.next_frame.as_mut().unwrap().kind = PreparedFrameKind::Full);
    reject(|c| c.next_frame.as_mut().unwrap().frame.planes[0].1.skip = false);
    reject(|c| c.next_frame.as_mut().unwrap().frame.planes[1].1.skip = false);
    reject(|c| c.next_frame.as_mut().unwrap().frame.planes[2].1.skip = true);
    reject(|c| c.next_frame.as_mut().unwrap().frame.planes[2].1.buffer = None);
    reject(|c| c.current_frame.planes[2].1.buffer = None);
    reject(|c| c.current_frame.planes[2].1.buffer = Some(Buffer { fb: 8 }));
    assert!(comp.is_cursor_move());
    assert!(comp.next_frame.is_some());
    assert!(comp.discard_cursor_move());
    assert!(comp.next_frame.is_none());
    assert!(!comp.discard_cursor_move());
    println!("cursor plane guard passed");
}
