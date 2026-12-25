// SPDX-License-Identifier: GPL-3.0-only
//! Window motion. Retain the already-imported client textures, never pixels
//! copied from the output (which could contain unrelated windows).
pub(crate) mod edge;
pub(crate) mod genie;
mod motion;
use crate::backend::render::{element::AsGlowRenderer, wayland::SurfaceRenderElement};
pub(crate) use motion::Motion;
use smithay::backend::{
    allocator::Fourcc,
    renderer::{Bind, Color32F, Frame, Offscreen, Renderer, gles::GlesError, glow::GlowRenderer},
};
use smithay::{
    backend::renderer::{
        ContextId, Texture,
        element::{
            Element, Id, Kind, surface::WaylandSurfaceTexture, texture::TextureRenderElement,
        },
        gles::GlesTexture,
        utils::Buffer,
    },
    utils::{Physical, Rectangle, Scale, Transform},
};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

pub(super) fn inset<C>(mut rect: Rectangle<i32, C>, progress: f32) -> Rectangle<i32, C> {
    let fraction = 0.03 * (1.0 - progress.clamp(0., 1.));
    let x = (rect.size.w as f32 * fraction).round() as i32;
    let y = (rect.size.h as f32 * fraction).round() as i32;
    rect.loc.x += x;
    rect.loc.y += y;
    rect.size.w -= 2 * x;
    rect.size.h -= 2 * y;
    rect
}

#[derive(Debug, Clone)]
struct Part {
    id: Id,
    context: ContextId<GlesTexture>,
    texture: GlesTexture,
    // Keep imported storage valid until the last frame using it retires.
    _buffer: Option<Buffer>,
    rect: Rectangle<i32, Physical>,
    src: Rectangle<f64, smithay::utils::Buffer>,
    transform: Transform,
    alpha: f32,
}

#[derive(Debug, Default, Clone)]
pub(super) struct Preview {
    parts: Vec<Part>,
    scale: f64,
}

impl Preview {
    pub(super) fn reset(&mut self, scale: f64) {
        self.parts.clear();
        self.scale = scale;
    }

    pub(super) fn record<R: AsGlowRenderer>(
        &mut self,
        context: &ContextId<GlesTexture>,
        elem: &SurfaceRenderElement<R>,
    ) where
        R::TextureId: Send + 'static,
    {
        let surface = match elem {
            SurfaceRenderElement::Wayland(w) => w,
            SurfaceRenderElement::Clipped(w) => &w.inner,
            _ => return,
        };
        let WaylandSurfaceTexture::Texture(tex) = surface.texture() else {
            return;
        };
        let Some(texture) = R::tex_to_gl(context, tex) else {
            return;
        };
        self.parts.push(Part {
            id: surface.id().clone(),
            context: context.clone(),
            texture,
            _buffer: Some(surface.buffer().clone()),
            rect: surface.geometry(self.scale.into()),
            src: surface.src(),
            transform: surface.transform(),
            alpha: surface.alpha(),
        });
    }

    fn snapshot(
        &self,
        renderer: &mut GlowRenderer,
        bounds: Rectangle<i32, Physical>,
    ) -> Result<Part, GlesError> {
        let size = bounds.size;
        let mut texture: GlesTexture =
            renderer.create_buffer(Fourcc::Abgr8888, (size.w, size.h).into())?;
        {
            let mut fb = renderer.bind(&mut texture)?;
            let mut frame = renderer.render(&mut fb, size, Transform::Normal)?;
            frame.clear(Color32F::new(0., 0., 0., 0.), &[Rectangle::from_size(size)])?;
            // Elements arrive front to back. Composite client parts only, with
            // their original viewport crops, before applying a single fade.
            for part in self.parts.iter().rev() {
                let mut dst = part.rect;
                dst.loc -= bounds.loc;
                frame.render_texture_from_to(
                    &part.texture,
                    part.src,
                    dst,
                    &[Rectangle::from_size(dst.size)],
                    &[],
                    part.transform,
                    part.alpha,
                )?;
            }
            let _sync = frame.finish()?;
        }
        Ok(Part {
            id: Id::new(),
            context: renderer.context_id(),
            _buffer: None,
            rect: bounds,
            src: Rectangle::from_size(texture.size().to_f64()),
            transform: Transform::Normal,
            alpha: 1.,
            texture,
        })
    }

    pub(super) fn snapshot_animation(mut self, tiled: bool) -> Option<Snapshot> {
        let bounds = self
            .parts
            .iter()
            .map(|p| p.rect)
            .reduce(|a, b| a.merge(b))?;
        for p in &mut self.parts {
            p.id = Id::new();
        }
        Some(Snapshot {
            start: Instant::now(),
            bounds,
            tiled,
            preview: Mutex::new((self, tiled)),
        })
    }
}

#[derive(Debug)]
pub(super) struct Snapshot {
    start: Instant,
    bounds: Rectangle<i32, Physical>,
    tiled: bool,
    preview: Mutex<(Preview, bool)>,
}
impl Snapshot {
    pub(super) fn deadline(&self) -> Instant {
        self.start + self.duration()
    }

    pub(super) fn running(&self) -> bool {
        self.start.elapsed() < self.duration()
    }
    fn duration(&self) -> Duration {
        crate::config::animations::duration(|a| {
            if self.tiled {
                a.window_close_ms
            } else {
                a.floating_close_ms
            }
        })
    }
    fn prepare(
        &self,
        renderer: &mut GlowRenderer,
        scale: f64,
        preview: &mut Preview,
        pending: &mut bool,
    ) -> bool {
        let context = renderer.context_id();
        if preview.scale != scale || preview.parts.iter().any(|p| p.context != context) {
            return false;
        }
        if *pending {
            *pending = false;
            // Allocate once on the owning render thread. Oversized or failed
            // allocations fall back to the original imported textures.
            let size = self.bounds.size;
            if size.w > 0 && size.h > 0 && i64::from(size.w) * i64::from(size.h) <= 4096 * 2160 {
                match preview.snapshot(renderer, self.bounds) {
                    Ok(part) => {
                        preview.parts.clear();
                        preview.parts.push(part);
                    }
                    Err(err) => tracing::debug!(?err, "Using imported textures for transition"),
                }
            }
        }
        true
    }

    // Reveal the live tile underneath without rescaling glyphs. The old
    // maximized image moves with the top-left corner and is cropped to fit.
    pub(super) fn draw_restore(
        &self,
        mapped: &super::element::CosmicMapped,
        frame_time: Instant,
        renderer: &mut GlowRenderer,
        scale: f64,
        tile: Rectangle<i32, Physical>,
        mut push: impl FnMut(TextureRenderElement<GlesTexture>),
    ) {
        let t = frame_time
            .saturating_duration_since(self.start)
            .as_secs_f64()
            / self.duration().as_secs_f64();
        if t >= 1. || tile.is_empty() {
            return;
        }
        let mut state = self.preview.lock().unwrap();
        let (preview, pending) = &mut *state;
        if !self.prepare(renderer, scale, preview, pending) {
            return;
        }
        let [part] = preview.parts.as_slice() else {
            return;
        };
        if part._buffer.is_some() {
            return;
        }
        let t = 1.
            - mapped.zoom_motion.lock().unwrap().sample(
                frame_time,
                t as f32,
                false,
                self.duration(),
                false,
            ) as f64;
        let rect = restore_bounds(self.bounds, tile, t);
        let size = rect
            .size
            .to_f64()
            .to_logical(Scale::from(scale))
            .to_i32_round();
        if size.is_empty() {
            return;
        }
        push(TextureRenderElement::from_static_texture(
            part.id.clone(),
            renderer.context_id(),
            rect.loc.to_f64(),
            part.texture.clone(),
            1,
            Transform::Normal,
            Some(((1. - t) * 3.).min(1.) as f32),
            Some(Rectangle::from_size(
                (rect.size.w as f64, rect.size.h as f64).into(),
            )),
            Some(size),
            None,
            Kind::Unspecified,
        ));
    }
    // A translucent client would darken if its own image were drawn behind it.
    // Sample only the strip vacated by its latest buffer, at native scale.
    pub(super) fn draw_split(
        &self,
        renderer: &mut GlowRenderer,
        scale: f64,
        strip: Rectangle<i32, Physical>,
        opacity: f32,
        mut push: impl FnMut(TextureRenderElement<GlesTexture>),
    ) {
        let context = renderer.context_id();
        let state = self.preview.lock().unwrap();
        let preview = &state.0;
        if preview.scale != scale {
            return;
        }
        for part in &preview.parts {
            if part.context != context || part.rect.is_empty() {
                continue;
            }
            let Some(rect) = part.rect.intersection(strip) else {
                continue;
            };
            let size = rect
                .size
                .to_f64()
                .to_logical(Scale::from(scale))
                .to_i32_round();
            if size.is_empty() {
                continue;
            }
            let mut src = part
                .src
                .to_logical(1., part.transform, &part.texture.size().to_f64());
            let ratio = src.size / part.rect.size.to_f64().to_logical(1.);
            src.loc += (rect.loc - part.rect.loc)
                .to_f64()
                .to_logical(1.)
                .upscale(ratio);
            src.size = rect.size.to_f64().to_logical(1.).upscale(ratio);
            push(TextureRenderElement::from_static_texture(
                part.id.clone(),
                context.clone(),
                rect.loc.to_f64(),
                part.texture.clone(),
                1,
                part.transform,
                Some(part.alpha * opacity),
                Some(src),
                Some(size),
                None,
                Kind::Unspecified,
            ));
        }
    }

    pub(super) fn draw(
        &self,
        frame_time: Instant,
        renderer: &mut GlowRenderer,
        scale: f64,
        mut push: impl FnMut(TextureRenderElement<GlesTexture>),
    ) {
        let t = frame_time
            .saturating_duration_since(self.start)
            .as_secs_f64()
            / self.duration().as_secs_f64();
        if t >= 1. {
            return;
        }
        let context = renderer.context_id();
        let mut state = self.preview.lock().unwrap();
        let (preview, pending) = &mut *state;
        if !self.prepare(renderer, scale, preview, pending) {
            return;
        }
        let (factor, opacity) = close_motion(t, self.tiled);
        let center = self.bounds.loc.to_f64() + self.bounds.size.to_f64().to_point().downscale(2.);
        for p in &preview.parts {
            let location = center + (p.rect.loc.to_f64() - center).upscale(factor);
            let size = p
                .rect
                .size
                .to_f64()
                .to_logical(Scale::from(scale))
                .upscale(factor)
                .to_i32_round();
            if size.w < 1 || size.h < 1 {
                continue;
            }
            push(TextureRenderElement::from_static_texture(
                p.id.clone(),
                context.clone(),
                location,
                p.texture.clone(),
                1,
                p.transform,
                Some(p.alpha * opacity as f32),
                Some(
                    p.src
                        .to_logical(1., p.transform, &p.texture.size().to_f64()),
                ),
                Some(size),
                None,
                Kind::Unspecified,
            ));
        }
    }
}

#[test]
fn window_opens_from_center() {
    let a = Rectangle::<i32, Physical>::new((-200, 40).into(), (1000, 600).into());
    assert_eq!(
        inset(a, 0.),
        Rectangle::new((-170, 58).into(), (940, 564).into())
    );
    assert_eq!(inset(a, 1.), a);
}

fn close_motion(t: f64, tiled: bool) -> (f64, f64) {
    let smooth = |x: f64| x * x * (3. - 2. * x);
    if tiled {
        // Keep the tile readable during the first part of the shrink.
        (
            1. - 0.10 * smooth(t),
            1. - smooth(((t - 0.15) / 0.85).clamp(0., 1.)),
        )
    } else {
        (1. - 0.06 * smooth(t), 1. - smooth(t))
    }
}

#[test]
fn tile_shrinks_before_fading() {
    assert_eq!(close_motion(0., true), (1., 1.));
    assert_eq!(close_motion(1., true), (0.9, 0.));
    assert!(close_motion(0.1, true).0 < 1.);
    assert_eq!(close_motion(0.1, true).1, 1.);
    assert!(close_motion(0.5, true).1 > 0.5);
    assert_eq!(close_motion(0.5, false), (0.97, 0.5));
}

fn restore_bounds(
    from: Rectangle<i32, Physical>,
    to: Rectangle<i32, Physical>,
    t: f64,
) -> Rectangle<i32, Physical> {
    let p = t;
    let mix = |a: i32, b: i32| (a as f64 + (b as f64 - a as f64) * p).round() as i32;
    Rectangle::new(
        (mix(from.loc.x, to.loc.x), mix(from.loc.y, to.loc.y)).into(),
        (
            mix(from.size.w, to.size.w.min(from.size.w)),
            mix(from.size.h, to.size.h.min(from.size.h)),
        )
            .into(),
    )
}

#[test]
fn restore_crops_monotonically_to_right_tile() {
    let full = Rectangle::new((0, 0).into(), (3840, 2160).into());
    let tile = Rectangle::new((1924, 8).into(), (1908, 2080).into());
    let mut prev = full;
    assert_eq!(restore_bounds(full, tile, 0.), full);
    for step in 1..=100 {
        let r = restore_bounds(full, tile, step as f64 / 100.);
        assert!(r.loc.x >= prev.loc.x && r.size.w <= prev.size.w && r.size.h <= prev.size.h);
        prev = r;
    }
    assert_eq!(prev, tile);
}
