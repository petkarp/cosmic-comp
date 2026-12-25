// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::{shell::element::CosmicMapped, utils::prelude::*};
use smithay::backend::renderer::gles::{
    GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType, element::TextureShaderElement,
};

struct Program(GlesTexProgram);

pub(crate) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let a = crate::config::animations::get();
    !a.reduce_motion
        && !a.battery_saver
        && a.minimize_style == cosmic_comp_config::MinimizeStyle::Genie
        && *ENABLED
            .get_or_init(|| std::env::var("COSMIC_MINIMIZE_ANIMATION").as_deref() != Ok("scale"))
}

pub(crate) fn init(renderer: &mut GlesRenderer) {
    // Compile once so the effect can be switched on at runtime.
    match renderer.compile_custom_texture_shader(
        include_str!("genie.frag"),
        &[
            UniformName::new("edges", UniformType::_4f),
            UniformName::new("axis", UniformType::_3f),
        ],
    ) {
        Ok(program) => {
            renderer
                .egl_context()
                .user_data()
                .insert_if_missing(|| Program(program));
        }
        Err(err) => tracing::warn!(?err, "Genie shader unavailable, using scale animation"),
    }
}

type Rect = Rectangle<i32, Local>;
struct Lamp {
    bounds: Rect,
    edges: [f32; 4],
    horizontal: bool,
    reverse: bool,
}

// The edge closest to the dock pulls ahead. Keep both ends inside a tight
// damage rectangle and interpolate the two side curves in the fragment shader.
fn lamp(window: Rect, icon: Rect, t: f32, screen: (i32, i32)) -> Option<Lamp> {
    if window.size.is_empty() || icon.size.is_empty() {
        return None;
    }
    // Use the nearest output edge even for a tile on the opposite side.
    let x = icon.loc.x as f32 + icon.size.w as f32 * 0.5;
    let y = icon.loc.y as f32 + icon.size.h as f32 * 0.5;
    let right = screen.0 as f32 - x;
    let bottom = screen.1 as f32 - y;
    let horizontal = x.min(right) < y.min(bottom);
    let reverse = if horizontal { x < right } else { y < bottom };
    let project = |r: Rect| {
        let (x, y, w, h) = if horizontal {
            (r.loc.y, r.loc.x, r.size.h, r.size.w)
        } else {
            (r.loc.x, r.loc.y, r.size.w, r.size.h)
        };
        (
            x as f32,
            w as f32,
            if reverse {
                -(y as f32) - h as f32
            } else {
                y as f32
            },
            h as f32,
        )
    };
    let (x, w, y, h) = project(window);
    let (u, v, z, k) = project(icon);
    let smooth = |p: f32| {
        let a = p.clamp(0., 1.);
        a * a * (3. - 2. * a)
    };
    let lead = smooth(t / 0.64);
    let tail = smooth((t - 0.25) / 0.75);
    let mix = |a: f32, b: f32, p: f32| a + (b - a) * p;
    let a = mix(x, u, tail);
    let b = mix(x + w, u + v, tail);
    let c = mix(x, u, lead);
    let d = mix(x + w, u + v, lead);
    let left = a.min(c).floor();
    let width = (b.max(d).ceil() - left).max(1.);
    let top = mix(y, z, tail).round();
    let end = mix(y + h, z + k, lead).round().max(top + 1.);
    let pos = if reverse { -end } else { top };
    let (x, y, w, h) = if horizontal {
        (pos, left, end - top, width)
    } else {
        (left, pos, width, end - top)
    };
    Some(Lamp {
        bounds: Rectangle::new((x as i32, y as i32).into(), (w as i32, h as i32).into()),
        edges: [a, b, c, d].map(|x| (x - left) / width),
        horizontal,
        reverse,
    })
}

pub(crate) fn render<R: AsGlowRenderer>(
    renderer: &mut R,
    mapped: &CosmicMapped,
    window: Rect,
    icon: Rect,
    phase: f32,
    minimizing: bool,
    frame_time: std::time::Instant,
    output: &smithay::output::Output,
    opacity: f32,
) -> Option<TextureShaderElement> {
    if !enabled() {
        return None;
    }
    let renderer = renderer.glow_renderer_mut();
    let program = renderer
        .egl_context()
        .user_data()
        .get::<Program>()?
        .0
        .clone();
    let scale = output.current_scale().fractional_scale();
    let screen = output.geometry().size;
    let t = mapped.dock_motion.lock().unwrap().sample(
        frame_time,
        phase,
        minimizing,
        crate::config::animations::duration(|a| {
            if minimizing {
                a.minimize_ms
            } else {
                a.restore_ms
            }
        }),
        true,
    );
    let shape = lamp(window, icon, t, (screen.w, screen.h))?;
    let mut preview = mapped.preview.lock().unwrap();
    let context = renderer.context_id();
    if preview.scale != scale || preview.parts.iter().any(|p| p.context != context) {
        return None;
    }
    // Flatten subsurfaces once. A rendered preview is reset the next time
    // the real window draws, so restore can reuse the minimized image.
    if preview.parts.len() != 1 || preview.parts[0]._buffer.is_some() {
        let bounds = preview
            .parts
            .iter()
            .map(|p| p.rect)
            .reduce(|a, b| a.merge(b))?;
        let size = bounds.size;
        if size.is_empty() || i64::from(size.w) * i64::from(size.h) > 4096 * 2160 {
            return None;
        }
        let snapshot = preview.snapshot(renderer, bounds).ok()?;
        preview.parts.clear();
        preview.parts.push(snapshot);
    }
    let part = preview.parts.first()?;
    let size = shape.bounds.size.as_logical();
    let across = if shape.horizontal { size.h } else { size.w };
    let texture = TextureRenderElement::from_static_texture(
        part.id.clone(),
        context,
        shape.bounds.loc.as_logical().to_f64().to_physical(scale),
        part.texture.clone(),
        1,
        Transform::Normal,
        Some(opacity * ((1. - t) * 12.).clamp(0., 1.)),
        Some(Rectangle::from_size(
            part.texture
                .size()
                .to_f64()
                .to_logical(1., Transform::Normal),
        )),
        Some(size),
        None,
        Kind::Unspecified,
    );
    Some(TextureShaderElement::new(
        texture,
        program,
        vec![
            Uniform::new("edges", shape.edges),
            Uniform::new(
                "axis",
                [
                    shape.horizontal as u8 as f32,
                    shape.reverse as u8 as f32,
                    across as f32 * scale as f32,
                ],
            ),
        ],
    ))
}

#[test]
fn dock_edges_and_endpoints() {
    let rect = |x, y, w, h| Rect::new((x, y).into(), (w, h).into());
    let window = rect(100, 50, 960, 760);
    let lamp = |w, i, t| lamp(w, i, t, (1200, 940));
    for (icon, horizontal, reverse) in [
        (rect(620, 880, 52, 40), false, false),
        (rect(420, 0, 40, 40), false, true),
        (rect(4, 350, 48, 48), true, true),
        (rect(1150, 400, 40, 40), true, false),
    ] {
        assert_eq!(lamp(window, icon, 0.).unwrap().bounds, window);
        assert_eq!(lamp(window, icon, 1.).unwrap().bounds, icon);
        let mid = lamp(window, icon, 0.5).unwrap();
        assert_eq!((mid.horizontal, mid.reverse), (horizontal, reverse));
        assert!(mid.edges[1] - mid.edges[0] > mid.edges[3] - mid.edges[2]);
        for i in 0..=100 {
            let frame = lamp(window, icon, i as f32 / 100.).unwrap();
            assert!(frame.edges.iter().all(|v| (0.0..=1.0).contains(v)));
            assert!(!frame.bounds.size.is_empty());
        }
    }
}
