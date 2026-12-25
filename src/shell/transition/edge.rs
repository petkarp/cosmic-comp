// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use crate::{shell::element::CosmicMapped, utils::prelude::*};
use smithay::backend::renderer::gles::{
    GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType, element::TextureShaderElement,
};

struct Program(GlesTexProgram);

pub(crate) fn init(renderer: &mut GlesRenderer) {
    match renderer.compile_custom_texture_shader(
        include_str!("edge.frag"),
        &[UniformName::new("line", UniformType::_4f)],
    ) {
        Ok(program) => {
            renderer
                .egl_context()
                .user_data()
                .insert_if_missing(|| Program(program));
        }
        Err(err) => tracing::warn!(?err, "Using theme color for resize edges"),
    }
}

// Fill only newly exposed pixels while a resize configure is outstanding.
// Sample the client's own texture on GPU without a readback or a full snapshot.
pub(crate) fn render(
    renderer: &mut GlowRenderer,
    mapped: &CosmicMapped,
    edge: Rectangle<i32, Local>,
    right: bool,
    scale: f64,
    alpha: f32,
) -> Option<TextureShaderElement> {
    let program = renderer
        .egl_context()
        .user_data()
        .get::<Program>()?
        .0
        .clone();
    let preview = mapped.preview.lock().unwrap();
    let [part] = preview.parts.as_slice() else {
        return None;
    };
    let context = renderer.context_id();
    if part.context != context
        || preview.scale != scale
        || part.transform != Transform::Normal
        || part.src.size.w < 48.
        || part.src.size.h < 48.
    {
        return None;
    }
    let size = part.texture.size().to_f64();
    let sample = |x: f64, y: f64| {
        [
            ((part.src.loc.x + x * part.src.size.w) / size.w) as f32,
            ((part.src.loc.y + y * part.src.size.h) / size.h) as f32,
        ]
    };
    let [x, y] = if right {
        sample(0.965, 0.31)
    } else {
        sample(0.31, 0.965)
    };
    let [u, v] = if right {
        sample(0.975, 0.73)
    } else {
        sample(0.73, 0.975)
    };
    let texture = TextureRenderElement::from_static_texture(
        Id::new(),
        context,
        edge.loc.as_logical().to_f64().to_physical(scale),
        part.texture.clone(),
        1,
        Transform::Normal,
        Some(alpha),
        Some(part.src.to_logical(1., Transform::Normal, &size)),
        Some(edge.size.as_logical()),
        None,
        Kind::Unspecified,
    );
    Some(TextureShaderElement::new(
        texture,
        program,
        vec![Uniform::new("line", [x, y, u, v])],
    ))
}
