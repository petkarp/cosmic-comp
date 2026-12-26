use std::{
    borrow::{Borrow, BorrowMut},
    cell::Cell,
    sync::{LazyLock, Mutex},
};

use glam::{Affine2, Mat3, Vec2};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, BlitFrame, Color32F, ContextId, Frame, FrameContext, ImportAll, Offscreen,
            Renderer, Texture, TextureFilter,
            element::{Element, Id, Kind, RenderElement},
            gles::{
                GlesError, GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform,
                UniformName, UniformType, UniformValue, ffi,
            },
            sync::SyncPoint,
            utils::{CommitCounter, DamageSet},
        },
    },
    utils::{
        Buffer, Logical, Physical, Point, Rectangle, Scale, Size, Transform, user_data::UserDataMap,
    },
    wayland::compositor::SurfaceData,
};
use tracing::trace;

use crate::{
    backend::render::{element::AsGlowRenderer, wayland::clipped_surface::ClippingShader},
    wayland::handlers::background_effect::ComputedBlurRegionCachedState,
};

// Scoped to a single render_frame on the KMS output thread. No clock
// reads or allocations when the optional timing trace is disabled.
thread_local! {
    static BLUR_STATS: Cell<Option<(u32, u64)>> = const { Cell::new(None) };
}

pub(crate) fn begin_blur_stats() {
    BLUR_STATS.set(Some((0, 0)));
}

pub(crate) fn end_blur_stats() -> (u32, u64) {
    BLUR_STATS.take().unwrap_or_default()
}

pub static BLUR_DOWNSAMPLE_SHADER: &str = include_str!("../shaders/blur_downsample.frag");
pub static BLUR_UPSAMPLE_SHADER: &str = include_str!("../shaders/blur_upsample.frag");

const NOISE: f32 = 0.03;
const MAX_STEPS: usize = 15;

#[derive(Debug, Clone, Copy, PartialEq)]
struct BlurParameters {
    passes: usize,
    offset: f64,
    extended_radius: i32,
}

// Keep the full-resolution pipeline as the default and for weak blur.
// The linear capture and final composite replace the outer pair of passes.
static HALF_RES_BLUR: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("COSMIC_HALF_RES_BLUR").is_some_and(|v| v == "1"));

thread_local! {
    static REDUCED: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
}

// Only the current output traversal sees this budget, including on nested renders.
pub(crate) fn with_budget<T>(reduced: bool, render: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            REDUCED.set(self.0);
        }
    }
    let _reset = Reset(REDUCED.replace(reduced));
    render()
}

fn blur_plan(
    src: Size<f64, Buffer>,
    mut params: BlurParameters,
    half_res: bool,
) -> (Size<f64, Buffer>, BlurParameters) {
    if !half_res || params.passes < 3 {
        return (src, params);
    }
    let full = src.to_i32_round();
    let half = full.downscale(2);
    if half.w < 1 << (params.passes - 1) || half.h < 1 << (params.passes - 1) {
        return (src, params);
    }
    // Each remaining level now starts at the same physical resolution as
    // the next level of the original pyramid. Keep its texel offset intact.
    params.passes -= 1;
    if REDUCED.get() && params.passes >= 3 {
        return blur_plan(half.to_f64(), params, true);
    }
    (half.to_f64(), params)
}

static BLUR_PARAMS: LazyLock<Vec<BlurParameters>> = LazyLock::new(|| {
    let mut params = Vec::new();

    let mut remaining_steps = MAX_STEPS as isize;
    let offsets = [
        // min offset, max offset, extended radius to avoid artifacts
        (1.0, 2.0, 10),
        (2.0, 3.0, 20),
        (2.0, 5.0, 50),
        (3.0, 8.0, 150),
    ];

    let sum = offsets.iter().map(|(min, max, _)| *max - *min).sum::<f64>();
    for (i, (min, max, extended_radius)) in offsets.into_iter().enumerate() {
        let mut iter_num = f64::ceil((max - min) / sum * (MAX_STEPS as f64)) as usize;
        remaining_steps -= iter_num as isize;

        if remaining_steps < 0 {
            iter_num = iter_num.saturating_add_signed(remaining_steps);
        }

        let diff = max - min;
        for j in 1..=iter_num {
            params.push(BlurParameters {
                passes: i + 1,
                offset: min + (diff / iter_num as f64) * j as f64,
                extended_radius,
            });
        }
    }

    trace!("Computed blur values: {:#?}", &params);
    params
});

#[derive(Debug, Clone)]
pub struct BlurShaders {
    down: GlesTexProgram,
    up: GlesTexProgram,
}

impl BlurShaders {
    pub fn compile(renderer: &mut GlesRenderer) -> Result<BlurShaders, GlesError> {
        let up = renderer.compile_custom_texture_shader(
            BLUR_UPSAMPLE_SHADER,
            &[
                UniformName::new("half_pixel", UniformType::_2f),
                UniformName::new("offset", UniformType::_1f),
            ],
        )?;
        let down = renderer.compile_custom_texture_shader(
            BLUR_DOWNSAMPLE_SHADER,
            &[
                UniformName::new("half_pixel", UniformType::_2f),
                UniformName::new("offset", UniformType::_1f),
            ],
        )?;

        Ok(BlurShaders { up, down })
    }

    pub fn get<R: AsGlowRenderer>(renderer: &R) -> Self {
        Borrow::<GlesRenderer>::borrow(renderer.glow_renderer())
            .egl_context()
            .user_data()
            .get::<BlurShaders>()
            .expect("Custom Shaders not initialized")
            .clone()
    }
}

type BlurTexture<T> = Mutex<Option<T>>;

// Keep the most recent scratch texture and one smaller spare per rendering
// thread and EGL share group. The spare costs at most 16 MiB of RGBA pixels.
// Scratch contents are overwritten, never used as a cached blur result.
#[derive(Default)]
struct BlurScratch(Cell<[Option<GlesTexture>; 2]>);

fn scratch_slot<T>(slots: &mut [Option<T>; 2], matches: impl Fn(&T) -> bool) -> Option<T> {
    slots
        .iter_mut()
        .find(|slot| slot.as_ref().is_some_and(&matches))?
        .take()
}

impl BlurScratch {
    fn take(&self, size: Size<i32, Buffer>) -> Option<GlesTexture> {
        let mut slots = self.0.take();
        let texture = scratch_slot(&mut slots, |tex| tex.size() == size);
        self.0.set(slots);
        texture
    }

    fn put(&self, texture: GlesTexture) {
        let spare = self.0.take().into_iter().flatten().find(|tex| {
            let size = tex.size();
            size != texture.size() && i64::from(size.w) * i64::from(size.h) <= 4 * 1024 * 1024
        });
        self.0.set([Some(texture), spare]);
    }
}

#[derive(Debug)]
pub struct BlurState {
    pub id: Id,
    pub renderer_id: Option<ContextId<GlesTexture>>,
    pub src: Size<f64, Buffer>,
    pub offset: f64,
    pub passes: usize,
    pub region: Vec<Rectangle<i32, Logical>>,
    pub commit: CommitCounter,
}

unsafe impl Send for BlurState {}
unsafe impl Sync for BlurState {}

impl Default for BlurState {
    fn default() -> Self {
        BlurState {
            id: Id::new(),
            renderer_id: None,
            src: Size::new(0., 0.),
            offset: 0.,
            passes: 0,
            region: Vec::new(),
            commit: CommitCounter::default(),
        }
    }
}

pub struct BlurElement {
    id: Id,
    commit: CommitCounter,
    src: Size<f64, Buffer>,
    extended_offset: Point<f64, Logical>,
    filter_inset: i32,
    geometry: Rectangle<f64, Logical>,
    scaling_shaders: BlurShaders,
    render_shader: GlesTexProgram,
    region: Vec<Rectangle<i32, Logical>>,
    offset: f64,
    passes: usize,
    uniforms: Vec<Uniform<'static>>,
}

impl BlurElement {
    pub fn from_state<R: ImportAll + AsGlowRenderer>(
        renderer: &mut R,
        state: &mut BlurState,
        geometry: Rectangle<f64, Logical>,
        output_scale: f64,
        radii: [u8; 4],
        strength: usize,
    ) -> Result<Option<Self>, R::Error> {
        let region = vec![Rectangle::from_size(geometry.size.to_i32_round())];

        Self::internal(
            renderer,
            state,
            geometry,
            &region,
            output_scale,
            radii,
            strength,
        )
    }

    pub fn from_surface<R: ImportAll + AsGlowRenderer>(
        renderer: &mut R,
        states: &SurfaceData,
        geometry: Rectangle<f64, Logical>,
        output_scale: f64,
        radii: [u8; 4],
        strength: usize,
    ) -> Result<Option<Self>, R::Error> {
        let mut blur_region_state = states.cached_state.get::<ComputedBlurRegionCachedState>();
        let Some(region) = blur_region_state.current().blur_region.as_ref() else {
            return Ok(None);
        };

        let state = states
            .data_map
            .get_or_insert_threadsafe::<Mutex<BlurState>, _>(Default::default);

        Self::internal(
            renderer,
            &mut state.lock().unwrap(),
            geometry,
            region,
            output_scale,
            radii,
            strength,
        )
    }

    pub fn internal<R: ImportAll + AsGlowRenderer>(
        renderer: &mut R,
        state: &mut BlurState,
        geometry: Rectangle<f64, Logical>,
        region: &Vec<Rectangle<i32, Logical>>,
        output_scale: f64,
        radii: [u8; 4],
        strength: usize,
    ) -> Result<Option<Self>, R::Error> {
        if strength == 0 || geometry.size.w == 0. || geometry.size.h == 0. {
            return Ok(None);
        }

        let geo = geometry.to_physical_precise_round(output_scale);
        let mut extended_geo = geo;
        let radius = BLUR_PARAMS[(strength + 2).min(MAX_STEPS - 1)].extended_radius as f64;
        extended_geo.loc -= Point::<f64, Physical>::new(radius, radius);
        extended_geo.size += Size::<f64, Physical>::new(radius, radius).upscale(2.);

        // compute input_to_geo so that it crops the extended capture radius
        let geo_scale = {
            let Scale { x, y } = geo.size / extended_geo.size;
            Affine2::from_scale(Vec2::new(x as f32, y as f32)).inverse()
        };
        let geo_translation = {
            let offset = geo.loc - extended_geo.loc;
            Affine2::from_translation(-Vec2::new(
                (offset.x / extended_geo.size.w) as f32,
                (offset.y / extended_geo.size.h) as f32,
            ))
        };
        let input_to_geo = Mat3::from(geo_scale * geo_translation);

        let uniforms = vec![
            Uniform::new("geo_size", (geometry.size.w as f32, geometry.size.h as f32)),
            Uniform::new(
                "corner_radius",
                [
                    radii[0] as f32,
                    radii[1] as f32,
                    radii[2] as f32,
                    radii[3] as f32,
                ],
            ),
            Uniform::new(
                "input_to_geo",
                UniformValue::Matrix3x3 {
                    matrices: vec![*AsRef::<[f32; 9]>::as_ref(&input_to_geo)],
                    transpose: false,
                },
            ),
            Uniform::new("noise", UniformValue::_1f(NOISE)),
        ];

        let geometry = extended_geo.to_logical(output_scale);
        let extended_offset = Point::<f64, Physical>::new(radius, radius).to_logical(output_scale);

        let renderer_id = renderer.glow_renderer().context_id();
        let src = geometry.size.to_buffer(output_scale, Transform::Normal);
        // Change only texture coordinates. Geometry, the capture margin,
        // clipping and the logical damage region stay in output space.
        let (src, params) = blur_plan(
            src,
            BLUR_PARAMS[strength.min(MAX_STEPS - 1)],
            *HALF_RES_BLUR || REDUCED.get(),
        );

        let dirty = !(state
            .renderer_id
            .as_ref()
            .is_some_and(|id| id == &renderer_id)
            && state.offset == params.offset
            && state.passes == params.passes
            && &state.region == region
            && state.src == src);

        if dirty {
            state.renderer_id = Some(renderer_id);
            state.offset = params.offset;
            state.passes = params.passes;
            state.region.clone_from(region);
            state.src = src;
            state.commit.increment();
        }

        Ok(Some(BlurElement {
            id: state.id.clone(),
            commit: state.commit,
            src,
            geometry,
            extended_offset,
            filter_inset: filter_inset(radius, extended_geo.size, src.to_i32_round()),
            scaling_shaders: BlurShaders::get(renderer),
            render_shader: ClippingShader::get(renderer),
            offset: state.offset,
            passes: state.passes,
            region: region
                .iter()
                .cloned()
                .map(|mut rect| {
                    rect.loc += extended_offset.to_i32_round();
                    rect
                })
                .collect(),
            uniforms,
        }))
    }
}

impl Element for BlurElement {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size(self.src)
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.geometry.to_physical_precise_round(scale)
    }

    fn transform(&self) -> Transform {
        Transform::Normal
    }

    fn damage_since(
        &self,
        scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        if self.commit.distance(commit).is_none_or(|d| d > 0) {
            DamageSet::from_slice(&[Rectangle::new(
                self.extended_offset.to_physical_precise_round(scale),
                self.geometry.size.to_physical_precise_round(scale)
                    - self
                        .extended_offset
                        .to_size()
                        .upscale(2.)
                        .to_physical_precise_round(scale),
            )])
        } else {
            DamageSet::default()
        }
    }

    fn alpha(&self) -> f32 {
        1.0
    }

    fn kind(&self) -> Kind {
        Kind::default()
    }

    fn is_framebuffer_effect(&self) -> bool {
        true
    }
}

impl<R: Renderer + AsGlowRenderer> RenderElement<R> for BlurElement
where
    R::TextureId: Send + 'static,
{
    fn capture_framebuffer(
        &self,
        frame: &mut <R>::Frame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        cache: &UserDataMap,
    ) -> Result<(), <R>::Error> {
        let started = (BLUR_STATS.get().is_some()
            || tracing::enabled!(target: "cosmic_blur", tracing::Level::TRACE))
        .then(std::time::Instant::now);
        let transform = frame.transformation();
        let tex_size = self.src.to_i32_round();
        let glow_frame = <R as AsGlowRenderer>::glow_frame_mut(frame);
        let gles_frame = BorrowMut::<GlesFrame<'_, '_>>::borrow_mut(glow_frame);
        let mut renderer = gles_frame.renderer();

        let texture_ref = cache.get_or_insert_threadsafe(BlurTexture::<R::TextureId>::default);
        let mut texture_entry = texture_ref.lock().unwrap();
        if texture_entry.as_ref().is_some_and(|tex| {
            tex.size() != tex_size
                || R::tex_to_gl(
                    &renderer.as_ref().context_id(),
                    texture_entry.as_ref().unwrap(),
                )
                .is_none()
        }) {
            texture_entry.take();
        }
        if texture_entry.is_none() {
            let gl_texture = renderer
                .as_mut()
                .create_buffer(Fourcc::Abgr8888, tex_size)
                .map_err(R::from_gles_error)?;
            *texture_entry = Some(R::tex_from_gl(&renderer.as_ref().context_id(), gl_texture));
        }

        let mut texture = R::tex_to_gl(
            &renderer.as_ref().context_id(),
            texture_entry.as_ref().unwrap(),
        )
        .unwrap();
        let scratch = renderer
            .as_ref()
            .egl_context()
            .user_data()
            .get::<BlurScratch>()
            .and_then(|scratch| scratch.take(tex_size));
        let mut off_texture = match scratch {
            Some(tex) => tex,
            None => renderer
                .as_mut()
                .create_buffer(Fourcc::Abgr8888, tex_size)
                .map_err(R::from_gles_error)?,
        };
        std::mem::drop(renderer);

        let sync = blit_from_active_fb(gles_frame, src, dst, transform, &mut texture)
            .map_err(R::from_gles_error)?;
        gles_frame.wait(&sync).map_err(R::from_gles_error)?;

        let mut textures = [&mut texture, &mut off_texture];
        render_blur(
            gles_frame.renderer().as_mut(),
            &self.scaling_shaders,
            &mut textures,
            self.offset,
            self.passes,
            self.filter_inset,
        )
        .map_err(R::from_gles_error)?;
        let data = gles_frame.egl_context().user_data();
        data.get_or_insert(BlurScratch::default).put(off_texture);

        if let Some(started) = started {
            let elapsed_ns = started.elapsed().as_nanos() as u64;
            if let Some((count, ns)) = BLUR_STATS.get() {
                BLUR_STATS.set(Some((count + 1, ns + elapsed_ns)));
            }
            trace!(target: "cosmic_blur", width = tex_size.w, height = tex_size.h, passes = self.passes, elapsed_ns, "capture");
        }
        Ok(())
    }

    fn draw(
        &self,
        frame: &mut R::Frame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
        cache: Option<&UserDataMap>,
    ) -> Result<(), R::Error> {
        let src_to_geo = self.geometry.size / self.src;
        let src_log = src
            .upscale(src_to_geo)
            .to_logical(1., Transform::Normal, &Size::default());
        let scale = dst.size.to_f64() / src_log.size;

        let damage = self
            .region
            .iter()
            .flat_map(|rect| {
                let mut rect = rect.to_f64().intersection(src_log)?;
                rect.loc -= src_log.loc;
                Some(rect.to_physical_precise_round(scale))
            })
            .flat_map(|rect| damage.iter().flat_map(move |r| r.intersection(rect)))
            .collect::<Vec<_>>();
        let cache = cache.expect("Framebuffer element without cache?");
        let Some(texture) = cache.get::<BlurTexture<R::TextureId>>() else {
            return Err(R::from_gles_error(GlesError::BlitError));
        };
        let texture_ref = texture.lock().unwrap();

        if let Some(tex) = texture_ref.as_ref() {
            BorrowMut::<GlesFrame>::borrow_mut(<R as AsGlowRenderer>::glow_frame_mut(frame))
                .override_default_tex_program(self.render_shader.clone(), self.uniforms.clone());
            frame.render_texture_from_to(
                tex,
                src,
                dst,
                &damage,
                opaque_regions,
                Transform::Normal,
                1.0,
            )?;
            BorrowMut::<GlesFrame>::borrow_mut(<R as AsGlowRenderer>::glow_frame_mut(frame))
                .clear_tex_program_override();
        }
        Ok(())
    }
}

fn full_blit(
    transform: Transform,
    source: Rectangle<i32, Physical>,
    framebuffer: Size<i32, Physical>,
    destination: Rectangle<i32, Physical>,
    texture: Size<i32, Physical>,
) -> bool {
    transform == Transform::Normal
        && !source.is_empty()
        && Rectangle::from_size(framebuffer).contains_rect(source)
        && destination == Rectangle::from_size(texture)
}

fn blit_from_active_fb(
    frame: &mut GlesFrame<'_, '_>,
    src: Rectangle<f64, Buffer>,
    dst: Rectangle<i32, Physical>,
    transform: Transform,
    to_texture: &mut GlesTexture,
) -> Result<SyncPoint, GlesError> {
    let tex_size = to_texture.size();
    let tex_size_phys = tex_size.to_logical(1, Transform::Normal).to_physical(1);
    let fb_size = frame.output_size();

    let mut renderer = frame.renderer();
    let mut fb = renderer.as_mut().bind(to_texture)?;
    let destination = src
        .to_logical(1., Transform::Normal, &Size::default())
        .to_physical(1.)
        .to_i32_round();
    // A clipped source leaves some destination pixels untouched. Keep the
    // transparent clear for those edges and for transformed captures.
    if full_blit(transform, dst, fb_size, destination, tex_size_phys) {
        std::mem::drop(renderer);
        return frame.blit_to(&mut fb, dst, destination, TextureFilter::Linear);
    }
    let sync = {
        let mut subframe = renderer
            .as_mut()
            .render(&mut fb, tex_size_phys, Transform::Normal)?;
        subframe.clear(
            Color32F::TRANSPARENT,
            &[Rectangle::from_size(tex_size_phys)],
        )?;
        subframe.finish()?
    };

    if transform != Transform::Normal {
        // We need to copy to a temporary texture to do an actual
        // render pass with `render_texture_from_to` to do the rotation.
        // dst is in screen space, but we just want to do a 1:1 copy in
        // buffer space from dst of the current fb, so we need to undo any
        // transforms for the blit.
        let dst_phys = transform.transform_rect_in(dst, &fb_size);
        let dst_buffer = dst_phys
            .to_logical(1)
            .to_buffer(1, Transform::Normal, &Size::default());
        let mut tmp_texture = renderer
            .as_mut()
            .create_buffer(Fourcc::Abgr8888, dst_buffer.size)?;
        let mut fb_tmp = renderer.as_mut().bind(&mut tmp_texture)?;
        std::mem::drop(renderer);
        frame.wait(&sync)?;

        let sync = frame.blit_to(
            &mut fb_tmp,
            dst_phys,
            Rectangle::from_size(dst_phys.size),
            TextureFilter::Linear,
        )?;
        frame.wait(&sync)?;
        std::mem::drop(fb_tmp);

        // now we bind the target texture with `Transform::Normal`
        // and render the temporary texture with inverse transform
        // into src.
        let mut renderer = frame.renderer();
        let mut frame = renderer
            .as_mut()
            .render(&mut fb, tex_size_phys, Transform::Normal)?;
        frame.wait(&sync)?;
        Frame::render_texture_from_to(
            &mut frame,
            &tmp_texture,
            Rectangle::from_size(dst_buffer.size.to_f64()),
            destination,
            &[Rectangle::from_size(dst.size)],
            &[Rectangle::from_size(dst.size)],
            transform.invert(),
            1.0,
        )?;
        std::mem::drop(tmp_texture);
        frame.finish()
    } else {
        std::mem::drop(renderer);
        frame.wait(&sync)?;
        frame.blit_to(&mut fb, dst, destination, TextureFilter::Linear)
    }
}

/// Both blur shaders write every fragment with blending disabled (the draw
/// declares its entire destination opaque). Only clear the filter footprint
/// outside that destination. Include the opposite edges for GL_REPEAT and
/// clamp the bands so they never overlap, even on very small textures.
fn clear_rects(
    target: Size<i32, Physical>,
    full: Size<i32, Physical>,
    offset: f64,
) -> [Rectangle<i32, Physical>; 5] {
    let margin = offset.ceil() as i32 + 2;
    let (w, h) = (
        (target.w + margin).min(full.w),
        (target.h + margin).min(full.h),
    );
    let (x, y) = ((full.w - margin).max(w), (full.h - margin).max(h));
    [
        Rectangle::new((target.w, 0).into(), (w - target.w, h).into()),
        Rectangle::new((0, target.h).into(), (target.w, h - target.h).into()),
        Rectangle::new((x, 0).into(), (full.w - x, h).into()),
        Rectangle::new((0, y).into(), (w, full.h - y).into()),
        Rectangle::new((x, y).into(), (full.w - x, full.h - y).into()),
    ]
}

// The clipping shader maps the padded texture back onto the original
// window. No fragment outside that window contributes, but linear sampling
// needs the adjacent texel. Keep a second texel for coordinate rounding.
// Use the actual size ratio, including odd and downsampled textures.
fn filter_inset(radius: f64, padded: Size<f64, Physical>, texture: Size<i32, Buffer>) -> i32 {
    if padded.is_empty() || texture.is_empty() {
        return 0;
    }
    let ratio = (texture.w as f64 / padded.w).min(texture.h as f64 / padded.h);
    ((radius * ratio).floor() as i32 - 2).max(0)
}

// Propagate the required final area backwards through the upsampling
// chain. Each level halves the coordinates (rounding down for odd sizes).
// The furthest tap is offset / (level_size * 2^level) in normalized
// coordinates. full_size / (level_size * 2^level) is always below two.
// Keep two extra texels for bilinear filtering and rounding at each step.
fn upsample_inset(mut inset: i32, level: usize, offset: f64) -> i32 {
    let guard = (2. * offset).ceil() as i32 + 2;
    for _ in 0..level {
        inset = (inset / 2 - guard).max(0);
    }
    inset
}

fn render_blur(
    renderer: &mut GlesRenderer,
    shaders: &BlurShaders,
    textures: &mut [&mut GlesTexture; 2],
    offset: f64,
    passes: usize,
    filter_inset: i32,
) -> Result<(), GlesError> {
    // Every pass uses this same GLES context. finish() still records Smithay's
    // texture fences. The next pass samples the preceding write in command
    // order, so it needs no additional EGL wait on the exported frame fence.
    for step in 0..2 * passes {
        let down = step < passes;
        let level = if down { step } else { 2 * passes - step };
        let next = if down { level + 1 } else { level - 1 };
        let tex_size = textures[0].size();
        let [src_tex, target_tex] = textures;
        let mut fb = renderer.bind(*target_tex)?;
        let adjusted_tex_size = tex_size.downscale(1 << level);
        let target_tex_size = tex_size
            .downscale(1 << next)
            .to_logical(1, Transform::Normal)
            .to_physical(1);
        let half_pixel = [
            0.5 / (adjusted_tex_size.w as f32),
            0.5 / (adjusted_tex_size.h as f32),
        ];

        let mut frame = renderer.render(
            &mut fb,
            tex_size.to_logical(1, Transform::Normal).to_physical(1),
            Transform::Normal,
        )?;
        let full = tex_size.to_logical(1, Transform::Normal).to_physical(1);
        if target_tex_size != full {
            let mut bands = clear_rects(target_tex_size, full, offset);
            let mut count = 0;
            for i in 0..bands.len() {
                if !bands[i].is_empty() {
                    bands[count] = bands[i];
                    count += 1;
                }
            }
            frame.clear(Color32F::TRANSPARENT, &bands[..count])?;
        }
        // Scissor the original quad to preserve texture coordinates and
        // interpolation exactly. Leave capture, downsampling and clears intact.
        let inset = if down {
            0
        } else {
            upsample_inset(filter_inset, next, offset)
        };
        let restrict = inset > 0 && 2 * inset < target_tex_size.w.min(target_tex_size.h);
        frame.with_context(|gl| unsafe {
            if restrict {
                gl.Scissor(
                    inset,
                    inset,
                    target_tex_size.w - 2 * inset,
                    target_tex_size.h - 2 * inset,
                );
            }
            gl.TexParameteri(
                ffi::TEXTURE_2D,
                ffi::TEXTURE_WRAP_S,
                ffi::CLAMP_TO_EDGE as i32,
            );
            gl.TexParameteri(
                ffi::TEXTURE_2D,
                ffi::TEXTURE_WRAP_T,
                ffi::CLAMP_TO_EDGE as i32,
            );
        })?;
        let result = frame.render_texture_from_to(
            src_tex,
            Rectangle::from_size(adjusted_tex_size.to_f64()),
            Rectangle::from_size(target_tex_size),
            &[Rectangle::from_size(target_tex_size)],
            &[Rectangle::from_size(target_tex_size)],
            Transform::Normal,
            1.0,
            Some(if down { &shaders.down } else { &shaders.up }),
            &[
                Uniform::new("half_pixel", half_pixel),
                Uniform::new("offset", (offset / (1 << level) as f64) as f32),
            ],
        );
        frame.with_context(|gl| unsafe {
            if restrict {
                gl.Scissor(0, 0, full.w, full.h);
            }
            gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::REPEAT as i32);
            gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::REPEAT as i32);
        })?;
        result?;
        drop(frame.finish()?);
        std::mem::drop(fb);

        textures.swap(0, 1);
    }

    // textures always end up the right way around with `self.texture` containing our final render,
    // since we render PASSES * 2 (downscale and upscale), so the number of swaps is always even.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_panel_filters_only_visible_texels_and_guard() {
        let padded = Size::from((2100., 340.));
        let inset = filter_inset(150., padded, Size::from((1050, 170)));
        assert_eq!(inset, 73);
        assert_eq!(170 - 2 * inset, 24);
        assert_eq!(filter_inset(0., padded, Size::from((1050, 170))), 0);
        assert_eq!(filter_inset(150., padded, Size::from((1, 1))), 0);
    }

    #[test]
    fn every_upsample_tap_stays_inside_the_previous_draw() {
        for full in [301, 340, 621, 1050, 2099, 4140] {
            for factor in [1, 2, 4] {
                let texture = full / factor;
                let final_inset = filter_inset(
                    150.,
                    Size::from((full as f64, full as f64)),
                    Size::from((texture, texture)),
                );
                for offset in [1.5, 3., 5., 8.] {
                    for level in 1..=4 {
                        let input = texture >> level;
                        let output = texture >> (level - 1);
                        let required = upsample_inset(final_inset, level - 1, offset);
                        let written = upsample_inset(final_inset, level, offset);
                        if written == 0 {
                            continue;
                        }
                        // Extremal tap at either edge, in input texels.
                        let edge = (required as f64 + 0.5) * input as f64 / output as f64;
                        let reach = offset * texture as f64 / (input << level) as f64;
                        assert!(edge - reach >= written as f64 + 0.5);
                    }
                }
            }
        }
    }

    #[test]
    fn filter_bands_cover_only_unwritten_samples() {
        for (width, height) in [(1, 1), (3, 5), (21, 17), (64, 37)] {
            let full = Size::from((width, height));
            for level in 0..=4 {
                let target = full.downscale(1 << level);
                for offset in [0.5_f64, 3.25, 8.] {
                    let margin = offset.ceil() as i32 + 2;
                    let bands = clear_rects(target, full, offset);
                    for y in 0..height {
                        for x in 0..width {
                            let written = x < target.w && y < target.h;
                            let sampled = (x < target.w + margin || x >= width - margin)
                                && (y < target.h + margin || y >= height - margin);
                            let hits = bands.iter().filter(|r| r.contains((x, y))).count();
                            assert_eq!(hits, usize::from(sampled && !written));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn budget_only_changes_the_current_output() {
        let size = Size::<f64, Buffer>::from((3840., 2160.));
        let params = *BLUR_PARAMS.last().unwrap();
        let normal = blur_plan(size, params, true);
        with_budget(true, || {
            let (src, plan) = blur_plan(size, params, true);
            assert_eq!(src.w, 960.);
            assert_eq!(plan.passes, 2);
            assert_eq!(plan.extended_radius, params.extended_radius);
            with_budget(false, || assert_eq!(blur_plan(size, params, true), normal));
            assert_eq!(blur_plan(size, params, true).0, src);
        });
        assert_eq!(blur_plan(size, params, true), normal);
    }

    #[test]
    fn half_resolution_preserves_margin_and_smallest_level() {
        for size in [(3840, 2160), (641, 481), (301, 300)] {
            let full = Size::<i32, Buffer>::from(size);
            for &params in BLUR_PARAMS.iter() {
                assert_eq!(
                    blur_plan(full.to_f64(), params, false),
                    (full.to_f64(), params)
                );
                let (src, plan) = blur_plan(full.to_f64(), params, true);
                if params.passes < 3 {
                    assert_eq!((src, plan), (full.to_f64(), params));
                } else {
                    assert_eq!(plan.extended_radius, params.extended_radius);
                    assert_eq!(plan.passes + 1, params.passes);
                    assert_eq!(
                        src.to_i32_round().downscale(1 << plan.passes),
                        full.downscale(1 << params.passes)
                    );
                    assert_eq!(plan.offset, params.offset);
                }
            }
        }
        let tiny = Size::from((3.0, 2.0));
        let params = BLUR_PARAMS[MAX_STEPS - 1];
        assert_eq!(blur_plan(tiny, params, true), (tiny, params));
    }

    #[test]
    fn clear_is_required_for_partial_or_transformed_blits() {
        let screen = Size::from((100, 80));
        let size = Size::from((32, 24));
        let target = Rectangle::from_size(size);
        let source = Rectangle::new((68, 56).into(), size);
        assert!(full_blit(Transform::Normal, source, screen, target, size));
        for origin in [(-1, 0), (0, -1), (69, 0), (0, 57)] {
            assert!(!full_blit(
                Transform::Normal,
                Rectangle::new(origin.into(), size),
                screen,
                target,
                size
            ));
        }
        assert!(!full_blit(Transform::_90, source, screen, target, size));
        assert!(!full_blit(
            Transform::Normal,
            source,
            screen,
            Rectangle::from_size((31, 24).into()),
            size
        ));
        assert!(!full_blit(
            Transform::Normal,
            source,
            screen,
            Rectangle::new((1, 0).into(), size),
            size
        ));
    }

    #[test]
    fn scratch_lookup_preserves_unrelated_sizes() {
        let mut slots = [Some(1), Some(2)];
        assert_eq!(scratch_slot(&mut slots, |n| *n == 3), None);
        assert_eq!(scratch_slot(&mut slots, |n| *n == 2), Some(2));
        assert_eq!(slots, [Some(1), None]);
        assert_eq!(scratch_slot(&mut slots, |n| *n == 1), Some(1));
    }
}
