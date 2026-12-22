// SPDX-License-Identifier: GPL-3.0-only

use calloop::{
    LoopHandle,
    timer::{TimeoutAction, Timer},
};
use smithay::{
    backend::{
        allocator::{Buffer, Fourcc, format::get_transparent},
        renderer::{
            BufferType, Color32F, ExportMem, ImportAll, ImportMem, Offscreen, buffer_dimensions,
            buffer_type,
            damage::{Error as DTError, OutputDamageTracker, RenderOutputResult},
            element::{
                Element, RenderElement, UnderlyingStorage,
                utils::{Relocate, RelocateRenderElement},
            },
            gles::{GlesError, GlesRenderbuffer},
            sync::SyncPoint,
            utils::with_renderer_surface_state,
        },
    },
    desktop::space::SpaceElement,
    input::Seat,
    output::{Output, OutputNoMode},
    reexports::wayland_server::{Resource, protocol::wl_buffer::WlBuffer},
    utils::{
        Buffer as BufferCoords, IsAlive, Logical, Physical, Point, Rectangle, Scale, Size,
        Transform,
    },
    wayland::{
        dmabuf::get_dmabuf,
        image_copy_capture::{
            CaptureFailureReason, CursorSessionRef, Frame, ImageCopyCaptureHandler, SessionRef,
        },
        seat::WaylandFocus,
        shm::{shm_format_to_fourcc, with_buffer_contents, with_buffer_contents_mut},
    },
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracing::warn;

use crate::{
    backend::render::{
        CursorMode, ElementFilter, RendererRef,
        cursor::{self, CursorRenderElement},
        element::{AsGlowRenderer, CosmicElement, DamageElement},
        render_workspace,
        wayland::SurfaceRenderElement,
    },
    shell::{CosmicMappedRenderElement, CosmicSurface, WorkspaceRenderElement},
    state::{Common, KmsNodes, State},
    utils::prelude::{PointExt, PointGlobalExt, RectExt, RectLocalExt, SeatExt},
    wayland::{
        handlers::image_copy_capture::{
            SessionData, SessionUserData, constraints_for_output, constraints_for_toplevel,
        },
        protocols::workspace::WorkspaceHandle,
    },
};

use super::{
    super::data_device::get_dnd_icon, cursor_capture_constraints, user_data::SessionHolder,
};

pub fn render_element_buffers<R, E>(
    renderer: &mut R,
    elements: &[E],
) -> Vec<smithay::backend::renderer::utils::Buffer>
where
    R: AsGlowRenderer,
    E: RenderElement<R>,
{
    elements
        .iter()
        .filter_map(|elem| match elem.underlying_storage(renderer) {
            Some(UnderlyingStorage::Wayland(buffer)) => Some(buffer.clone()),
            Some(UnderlyingStorage::Memory(_)) | Some(UnderlyingStorage::SolidColor(_)) | None => {
                None
            }
        })
        .collect()
}

pub struct PendingImageCopyData {
    pub frame: Frame,
    // None means no copy was needed. Some(empty) means we repaired a
    // client buffer and still have to complete the copy.
    pub damage: Option<Vec<Rectangle<i32, BufferCoords>>>,
    pub sync: SyncPoint,
    // Hold reference so `wl_buffer` isn't released and sync point isn't signaled
    // until image copy completes.
    _buffers: Vec<smithay::backend::renderer::utils::Buffer>,
}

impl PendingImageCopyData {
    /// Send `success` to image copy frame, once sync point is reached
    pub fn send_success_when_ready<LoopData>(
        self,
        transform: Transform,
        loop_handle: &LoopHandle<'static, LoopData>,
        presented: impl Into<Duration>,
    ) {
        let presented = presented.into();
        if self.sync.is_reached() {
            self.frame.success(transform, self.damage, presented);
        } else if let Some(fence_fd) = self.sync.export() {
            let source = calloop::generic::Generic::new(
                fence_fd,
                calloop::Interest::READ,
                calloop::Mode::OneShot,
            );
            let mut data = Some(self);
            loop_handle
                .insert_source(source, move |_, _, _| {
                    let data = data.take().unwrap();
                    data.frame.success(transform, data.damage, presented);
                    Ok(calloop::PostAction::Remove)
                })
                .expect("Failed to wait on sync point");
        } else {
            // Should be able to export fence; but otherwise wait
            let _ = self.sync.wait();
            self.frame.success(transform, self.damage, presented);
        }
    }
}

// Read one bounding rectangle to avoid a GPU synchronization per damage
// rectangle. Source damage omits client repairs, so keep full copies for those.
fn readback_region(
    size: Size<i32, BufferCoords>,
    damage: &[Rectangle<i32, BufferCoords>],
    repairs: bool,
) -> Rectangle<i32, BufferCoords> {
    let full = Rectangle::from_size(size);
    if repairs {
        return full;
    }
    damage
        .iter()
        .copied()
        .filter(|rect| rect.size.w > 0 && rect.size.h > 0)
        .filter_map(|rect| full.intersection(rect))
        .reduce(|a, b| a.merge(b))
        .unwrap_or(full)
}

pub fn submit_buffer<R>(
    frame: Frame,
    renderer: &mut R,
    offscreen: Option<&mut R::Framebuffer<'_>>,
    transform: Transform,
    damage: Option<&[Rectangle<i32, Physical>]>,
    mut sync: SyncPoint,
    buffers: Vec<smithay::backend::renderer::utils::Buffer>,
) -> Result<Option<PendingImageCopyData>, R::Error>
where
    R: ExportMem + AsGlowRenderer,
{
    let Some(damage) = damage else {
        frame.success(
            transform,
            None,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or(Duration::ZERO),
        );
        return Ok(None);
    };

    let buffer = frame.buffer();
    let buffer_size = buffer_dimensions(&buffer).unwrap();

    let damage: Vec<_> = damage
        .iter()
        .map(|rect| {
            rect.to_logical(1).to_buffer(
                1,
                transform.invert(),
                &buffer_size.to_logical(1, transform),
            )
        })
        .collect();

    if let Some(fb) = offscreen {
        assert!(matches!(buffer_type(&buffer), Some(BufferType::Shm)));
        let region = readback_region(buffer_size, &damage, !frame.damage().is_empty());
        if let Err(err) = with_buffer_contents_mut(&buffer, |ptr, len, data| {
            let format = shm_format_to_fourcc(data.format)
                .expect("We should be able to convert all hardcoded shm screencopy formats");

            renderer.wait(&sync)?;
            let format = get_transparent(format).unwrap_or(format);
            let mapping = renderer.copy_framebuffer(fb, region, format)?;
            let gl_data = renderer.map_texture(&mapping)?;

            // All advertised SHM formats use four bytes per pixel. The GPU
            // mapping is tightly packed, but clients may pad individual rows.
            let row = region.size.w as usize * 4;
            let rows = region.size.h as usize;
            let stride = data.stride as usize;
            let start =
                data.offset as usize + region.loc.y as usize * stride + region.loc.x as usize * 4;
            assert!(rows > 0 && start + (rows - 1) * stride + row <= len);
            assert!(rows * row <= gl_data.len());
            for (i, src) in gl_data[..rows * row].chunks_exact(row).enumerate() {
                // SAFETY: the region is clipped to the buffer and both extents
                // were checked above. The mapping is separate from client SHM.
                unsafe {
                    std::ptr::copy_nonoverlapping(src.as_ptr(), ptr.add(start + i * stride), row);
                }
            }

            // We've already waited on the sync point and copied from the texture
            // TODO: Don't block in this function, and defer copy until ready?
            sync = SyncPoint::signaled();

            Ok(())
        })
        .map_err(|err| R::from_gles_error(GlesError::BufferAccessError(err)))
        .and_then(|x| x)
        {
            frame.fail(CaptureFailureReason::Unknown);
            return Err(err);
        }
    }

    Ok(Some(PendingImageCopyData {
        frame,
        damage: Some(damage),
        sync,
        _buffers: buffers,
    }))
}

pub struct CaptureTrackers<'a> {
    pub buffer: &'a mut OutputDamageTracker,
    source: &'a mut Option<Box<OutputDamageTracker>>,
}

impl<'a> CaptureTrackers<'a> {
    fn split(self) -> (&'a mut OutputDamageTracker, &'a mut OutputDamageTracker) {
        let source = self.source.get_or_insert_with(|| {
            Box::new(OutputDamageTracker::from_mode_source(
                self.buffer.mode().clone(),
            ))
        });
        (self.buffer, source)
    }
}

// Buffer repairs belong to this particular client buffer. Reporting them as
// source changes makes clients copy the same damage between buffers forever.
fn report_source_damage<'a>(
    result: &mut RenderOutputResult<'a>,
    source: &'a mut OutputDamageTracker,
    elements: &[impl Element],
) -> Result<(), OutputNoMode> {
    if result.damage.is_some() {
        let (changed, _) = source.damage_output(1, elements)?;
        // Some(empty) still needs to wait for the repair fence and copy SHM.
        // None means no rendering happened at all.
        static UNCHANGED: Vec<Rectangle<i32, Physical>> = Vec::new();
        result.damage = Some(changed.unwrap_or(&UNCHANGED));
    }
    Ok(())
}

fn finish_capture<'a, R, E>(
    renderer: &mut R,
    mut result: RenderOutputResult<'a>,
    source: &'a mut OutputDamageTracker,
    elements: &[E],
) -> Result<
    (
        RenderOutputResult<'a>,
        Vec<smithay::backend::renderer::utils::Buffer>,
    ),
    DTError<R::Error>,
>
where
    R: AsGlowRenderer,
    E: RenderElement<R>,
{
    if result.damage.is_none() {
        return Ok((result, Vec::new()));
    }
    report_source_damage(&mut result, source, elements)?;
    Ok((result, render_element_buffers(renderer, elements)))
}

impl SessionUserData {
    /// Returns true if the target has no valid previous contents.
    pub(crate) fn ensure_offscreen<R: AsGlowRenderer>(
        &mut self,
        renderer: &mut R,
        format: Fourcc,
        size: Size<i32, BufferCoords>,
    ) -> Result<bool, R::Error> {
        let context = renderer.offscreen_context_id();
        if self.offscreen.as_ref().is_some_and(|(id, target)| {
            *id == context && target.size() == size && target.format() == Some(format)
        }) {
            return Ok(false);
        }
        let target = Offscreen::<GlesRenderbuffer>::create_buffer(renderer, format, size)?;
        self.offscreen = Some((context, target));
        Ok(true)
    }
}

pub fn render_session<F, R>(
    renderer: &mut R,
    session: &SessionData,
    frame: Frame,
    transform: Transform,
    render_fn: F,
) -> Result<Option<PendingImageCopyData>, DTError<R::Error>>
where
    R: AsGlowRenderer,
    F: for<'d> FnOnce(
        &WlBuffer,
        &mut R,
        Option<&mut R::Framebuffer<'_>>,
        CaptureTrackers<'d>,
        usize,
        Vec<Rectangle<i32, BufferCoords>>,
    ) -> Result<
        (
            RenderOutputResult<'d>,
            Vec<smithay::backend::renderer::utils::Buffer>,
        ),
        DTError<R::Error>,
    >,
{
    let mut session_user_data = session.lock().unwrap();

    let buffer = frame.buffer();

    let mut age = 1;
    if matches!(buffer_type(&buffer), Some(BufferType::Shm)) {
        let size = buffer_dimensions(&buffer).ok_or(DTError::OutputNoMode(OutputNoMode))?;
        let format = with_buffer_contents(&buffer, |_, _, data| {
            shm_format_to_fourcc(data.format)
                .expect("We should be able to convert all hardcoded shm screencopy formats")
        })
        .map_err(|_| DTError::OutputNoMode(OutputNoMode))?;

        if session_user_data
            .ensure_offscreen(renderer, format, size)
            .map_err(DTError::Rendering)?
        {
            // New storage has no previous pixels to preserve.
            age = 0;
        }
    } else {
        // If for some reason a capture session is used for shm, but then changes to dmabuf capture,
        // remove the offscreen buffer.
        session_user_data.offscreen = None;
    }

    let SessionUserData {
        dt,
        source_damage,
        offscreen,
    } = &mut *session_user_data;
    let mut fb = offscreen
        .as_mut()
        .map(|(_, tex)| renderer.bind(tex).map_err(DTError::Rendering))
        .transpose()?;
    let (result, buffers) = render_fn(
        &frame.buffer(),
        renderer,
        fb.as_mut(),
        CaptureTrackers {
            buffer: dt,
            source: source_damage,
        },
        age,
        frame.damage(),
    )?;

    if result.damage.is_none() {
        return Ok(Some(PendingImageCopyData {
            frame,
            damage: None,
            sync: result.sync,
            _buffers: buffers,
        }));
    }

    submit_buffer(
        frame,
        renderer,
        fb.as_mut(),
        transform,
        result.damage.map(|x| x.as_slice()),
        result.sync,
        buffers,
    )
    .map_err(DTError::Rendering)
}

// A client may immediately recycle a completed frame. Keep an unchanged
// workspace/window capture pending instead of triggering another UI redraw.
// Recheck all idle previews together; changed frames still complete immediately.
fn finish_preview(
    common: &mut Common,
    session: &SessionRef,
    data: PendingImageCopyData,
    transform: Transform,
) {
    if data.damage.is_some() {
        data.send_success_when_ready(transform, &common.event_loop_handle, common.clock.now());
        return;
    }
    if common.pending_previews.is_none() {
        let timer = Timer::from_duration(Duration::from_millis(16));
        if let Err(err) = common
            .event_loop_handle
            .insert_source(timer, |_, _, state| {
                let previews = state.common.pending_previews.take().unwrap_or_default();
                for (session, frame, _) in previews {
                    if !frame.has_failed() && frame.buffer().is_alive() {
                        ImageCopyCaptureHandler::frame(state, &session, frame);
                    }
                }
                TimeoutAction::Drop
            })
        {
            warn!(?err, "Failed to schedule preview refresh");
            data.send_success_when_ready(transform, &common.event_loop_handle, common.clock.now());
            return;
        }
    }
    common.pending_previews.get_or_insert_with(Vec::new).push((
        session.clone(),
        data.frame,
        transform,
    ));
}

pub fn render_workspace_to_buffer(
    state: &mut State,
    session: &SessionRef,
    frame: Frame,
    handle: WorkspaceHandle,
) {
    let shell = state.common.shell.read();
    let Some(workspace) = shell.workspaces.space_for_handle(&handle) else {
        return;
    };

    let mut output = workspace.output().clone();
    let idx = shell.workspaces.idx_for_handle(&output, &handle).unwrap();
    std::mem::drop(shell);

    let mode = output
        .current_mode()
        .map(|mode| mode.size.to_logical(1).to_buffer(1, Transform::Normal));

    let buffer = frame.buffer();
    let buffer_size = buffer_dimensions(&buffer).unwrap();
    if mode != Some(buffer_size) {
        let Some(constraints) = constraints_for_output(&output, &mut state.backend) else {
            output.remove_session(session);
            return;
        };
        session.update_constraints(constraints);
        if let Some(data) = session.user_data().get::<SessionData>() {
            *data.lock().unwrap() = SessionUserData::new(OutputDamageTracker::from_output(&output));
        }
        frame.fail(CaptureFailureReason::BufferConstraints);
        return;
    }

    fn render_fn<'d, R>(
        buffer: &WlBuffer,
        renderer: &mut R,
        offscreen: Option<&mut R::Framebuffer<'_>>,
        trackers: CaptureTrackers<'d>,
        age: usize,
        additional_damage: Vec<Rectangle<i32, BufferCoords>>,
        draw_cursor: bool,
        common: &mut Common,
        output: &Output,
        handle: (WorkspaceHandle, usize),
    ) -> Result<
        (
            RenderOutputResult<'d>,
            Vec<smithay::backend::renderer::utils::Buffer>,
        ),
        DTError<R::Error>,
    >
    where
        R: AsGlowRenderer,
        R::TextureId: Send + Clone + 'static,
        CosmicElement<R>: RenderElement<R>,
        CosmicMappedRenderElement<R>: RenderElement<R>,
        WorkspaceRenderElement<R>: RenderElement<R>,
    {
        let cursor_mode = if draw_cursor {
            CursorMode::All
        } else {
            CursorMode::None
        };

        let area = output
            .current_mode()
            .ok_or(DTError::OutputNoMode(OutputNoMode))
            .map(
                |mode| {
                    mode.size
                        .to_logical(1)
                        .to_buffer(1, Transform::Normal)
                        .to_f64()
                }, /* TODO: Mode is Buffer..., why is this Physical in the first place */
            )?;
        let additional_damage = (!additional_damage.is_empty()).then(|| {
            additional_damage
                .into_iter()
                .map(|rect| {
                    rect.to_f64()
                        .to_logical(
                            output.current_scale().fractional_scale(),
                            output.current_transform(),
                            &area,
                        )
                        .to_i32_round()
                })
                .collect()
        });

        let (dt, source) = trackers.split();
        let (res, elements) = if let Ok(dmabuf) = get_dmabuf(buffer) {
            let mut dmabuf = dmabuf.clone();
            let mut fb = renderer.bind(&mut dmabuf).map_err(DTError::Rendering)?;
            render_workspace(
                None,
                renderer,
                &mut fb,
                dt,
                age,
                additional_damage,
                &common.shell,
                None,
                common.clock.now(),
                output,
                None,
                handle,
                cursor_mode,
                ElementFilter::ExcludeWorkspaceOverview,
            )?
        } else {
            let target = offscreen.expect("shm buffers should have an offscreen target");
            render_workspace(
                None,
                renderer,
                target,
                dt,
                age,
                additional_damage,
                &common.shell,
                None,
                common.clock.now(),
                output,
                None,
                handle,
                cursor_mode,
                ElementFilter::ExcludeWorkspaceOverview,
            )?
        };

        let repairs = elements
            .iter()
            .take_while(|elem| matches!(elem, CosmicElement::Damage(_)))
            .count();
        finish_capture(renderer, res, source, &elements[repairs..])
    }

    let draw_cursor = session.draw_cursor();
    let transform = output.current_transform();
    let common = &mut state.common;

    let renderer = match state.backend.offscreen_renderer(|kms| {
        let render_node = kms
            .target_node_for_output(&output)
            .or(*kms.primary_node.read().unwrap())?;
        let target_node = get_dmabuf(&buffer)
            .ok()
            .and_then(|dma| dma.node())
            .unwrap_or(render_node);

        let buffer_format = match buffer_type(&buffer) {
            Some(BufferType::Dma) => Some(get_dmabuf(&buffer).unwrap().format().code),
            Some(BufferType::Shm) => {
                with_buffer_contents(&buffer, |_, _, data| shm_format_to_fourcc(data.format))
                    .unwrap()
            }
            _ => None,
        };

        Some(KmsNodes {
            render_node,
            target_node,
            copy_format: buffer_format.unwrap_or(Fourcc::Abgr8888),
        })
    }) {
        Ok(renderer) => renderer,
        Err(err) => {
            warn!(?err, "Couldn't use node for screencopy");
            frame.fail(CaptureFailureReason::Unknown);
            return;
        }
    };
    let result = match renderer {
        RendererRef::Glow(renderer) => {
            match render_session(
                renderer,
                session.user_data().get::<SessionData>().unwrap(),
                frame,
                transform,
                |buffer, renderer, offscreen, dt, age, additional_damage| {
                    render_fn(
                        buffer,
                        renderer,
                        offscreen,
                        dt,
                        age,
                        additional_damage,
                        draw_cursor,
                        common,
                        &output,
                        (handle, idx),
                    )
                },
            ) {
                Ok(frame) => frame,
                Err(err) => {
                    tracing::warn!(?err, "Failed to render to screencopy buffer");
                    None
                }
            }
        }
        RendererRef::GlMulti(mut renderer) => {
            match render_session(
                &mut renderer,
                session.user_data().get::<SessionData>().unwrap(),
                frame,
                transform,
                |buffer, renderer, offscreen, dt, age, additional_damage| {
                    render_fn(
                        buffer,
                        renderer,
                        offscreen,
                        dt,
                        age,
                        additional_damage,
                        draw_cursor,
                        common,
                        &output,
                        (handle, idx),
                    )
                },
            ) {
                Ok(frame) => frame,
                Err(err) => {
                    tracing::warn!(?err, "Failed to render to screencopy buffer");
                    None
                }
            }
        }
    };

    if let Some(pending_image_copy_data) = result {
        finish_preview(common, session, pending_image_copy_data, transform);
    }
}

smithay::render_elements! {
    pub WindowCaptureElement<R> where R: ImportAll + ImportMem + AsGlowRenderer, R::TextureId: Send;
    WaylandElement=SurfaceRenderElement<R>,
    CursorElement=RelocateRenderElement<cursor::CursorRenderElement<R>>,
    DamageElement=DamageElement,
}

pub fn render_window_to_buffer(
    state: &mut State,
    session: &SessionRef,
    frame: Frame,
    toplevel: &CosmicSurface,
) {
    if !toplevel.alive() {
        toplevel.clone().remove_session(session);
        return;
    }

    let buffer = frame.buffer();
    let geometry = toplevel.geometry();
    let buffer_size = buffer_dimensions(&buffer).unwrap();
    if buffer_size != geometry.size.to_buffer(1, Transform::Normal) {
        let Some(constraints) = constraints_for_toplevel(toplevel, &mut state.backend) else {
            toplevel.clone().remove_session(session);
            return;
        };
        session.update_constraints(constraints);

        if let Some(data) = session.user_data().get::<SessionData>() {
            let size = geometry.size.to_physical(1);
            *data.lock().unwrap() =
                SessionUserData::new(OutputDamageTracker::new(size, 1.0, Transform::Normal));
        }
        frame.fail(CaptureFailureReason::BufferConstraints);
        return;
    }

    fn render_fn<'d, R>(
        buffer: &WlBuffer,
        renderer: &mut R,
        offscreen: Option<&mut R::Framebuffer<'_>>,
        trackers: CaptureTrackers<'d>,
        age: usize,
        additional_damage: Vec<Rectangle<i32, BufferCoords>>,
        draw_cursor: bool,
        common: &mut Common,
        toplevel: &CosmicSurface,
        geometry: Rectangle<i32, Logical>,
    ) -> Result<
        (
            RenderOutputResult<'d>,
            Vec<smithay::backend::renderer::utils::Buffer>,
        ),
        DTError<R::Error>,
    >
    where
        R: AsGlowRenderer,
        R::TextureId: Send + Clone + 'static,
        CosmicElement<R>: RenderElement<R>,
        CosmicMappedRenderElement<R>: RenderElement<R>,
    {
        let mut elements: Vec<_> = additional_damage
            .into_iter()
            .filter_map(|rect| {
                let logical_rect = rect.to_logical(
                    1,
                    Transform::Normal,
                    &geometry.size.to_buffer(1, Transform::Normal),
                );
                logical_rect.intersection(Rectangle::from_size(geometry.size))
            })
            .map(DamageElement::new)
            .map(WindowCaptureElement::<R>::from)
            .collect();

        let repairs = elements.len();
        let blur_strength = 9; // TODO
        if draw_cursor {
            let shell = common.shell.read();
            let seat = shell.seats.last_active().clone();
            let pointer = seat.get_pointer().unwrap();
            let pointer_loc = pointer.current_location().to_i32_round().as_global();
            let mut location = None;
            if let Some(element) = shell.element_for_surface(toplevel)
                && pointer
                    .current_focus()
                    .and_then(|f| f.toplevel(&shell))
                    .as_ref()
                    == Some(toplevel)
                && element.has_active_window(toplevel)
                && let Some(workspace) = shell.space_for(element)
                && let Some(geometry) = workspace.element_geometry(element)
            {
                let mut surface_geo = element.active_window_geometry().as_local();
                surface_geo.loc += geometry.loc;
                let global_geo = surface_geo.to_global(workspace.output());
                if global_geo.contains(pointer_loc) {
                    location = Some((pointer_loc - global_geo.loc).as_logical().to_f64());
                }
            };
            std::mem::drop(shell);

            if let Some(location) = location {
                cursor::draw_cursor(
                    renderer,
                    &seat,
                    location,
                    1.0.into(),
                    1.0,
                    common.clock.now(),
                    blur_strength,
                    true,
                    &mut |elem, hotspot| {
                        elements.push(WindowCaptureElement::CursorElement(
                            RelocateRenderElement::from_element(
                                elem,
                                Point::from((-hotspot.x, -hotspot.y)),
                                Relocate::Relative,
                            ),
                        ));
                    },
                );

                if let Some(dnd_icon) = get_dnd_icon(&seat) {
                    cursor::draw_dnd_icon(
                        renderer,
                        &dnd_icon.surface,
                        (location + dnd_icon.offset.to_f64()).to_i32_round(),
                        1.0,
                        blur_strength,
                        &mut |elem| {
                            elements.push(
                                RelocateRenderElement::from_element(
                                    CursorRenderElement::Surface(elem),
                                    Point::new(0, 0),
                                    Relocate::Relative,
                                )
                                .into(),
                            )
                        },
                    );
                }
            }
        }

        toplevel.push_render_elements(
            renderer,
            (-geometry.loc.x, -geometry.loc.y).into(),
            Scale::from(1.0),
            1.0,
            None,
            None,
            false,
            [0; 4],
            blur_strength,
            &mut |elem| elements.push(elem.into()),
            None,
        );

        let (dt, source) = trackers.split();
        let res = if let Ok(dmabuf) = get_dmabuf(buffer) {
            let mut dmabuf_clone = dmabuf.clone();
            let mut fb = renderer
                .bind(&mut dmabuf_clone)
                .map_err(DTError::Rendering)?;
            dt.render_output(renderer, &mut fb, age, &elements, Color32F::TRANSPARENT)?
        } else {
            let fb = offscreen.expect("shm buffer should have an offscreen target");
            dt.render_output(renderer, fb, age, &elements, Color32F::TRANSPARENT)?
        };

        finish_capture(renderer, res, source, &elements[repairs..])
    }

    let common = &mut state.common;
    let draw_cursor = session.draw_cursor();

    let renderer = match state.backend.offscreen_renderer(|kms| {
        get_dmabuf(&buffer)
            .ok()
            .and_then(|dmabuf| dmabuf.node())
            .or_else(|| {
                toplevel
                    .wl_surface()
                    .and_then(|wl_surface| {
                        with_renderer_surface_state(&wl_surface, |state| {
                            let buffer = state.buffer()?;
                            let dmabuf = get_dmabuf(buffer).ok()?;
                            dmabuf.node()
                        })
                    })
                    .flatten()
            })
            .or(*kms.primary_node.read().unwrap())
    }) {
        Ok(renderer) => renderer,
        Err(err) => {
            warn!(?err, "Couldn't use node for screencopy");
            frame.fail(CaptureFailureReason::Unknown);
            return;
        }
    };
    let result = match renderer {
        RendererRef::Glow(renderer) => match render_session(
            renderer,
            session.user_data().get::<SessionData>().unwrap(),
            frame,
            Transform::Normal,
            |buffer, renderer, offscreen, dt, age, additional_damage| {
                render_fn(
                    buffer,
                    renderer,
                    offscreen,
                    dt,
                    age,
                    additional_damage,
                    draw_cursor,
                    common,
                    toplevel,
                    geometry,
                )
            },
        ) {
            Ok(frame) => frame,
            Err(err) => {
                tracing::warn!(?err, "Failed to render to screencopy buffer");
                None
            }
        },
        RendererRef::GlMulti(mut renderer) => match render_session(
            &mut renderer,
            session.user_data().get::<SessionData>().unwrap(),
            frame,
            Transform::Normal,
            |buffer, renderer, offscreen, dt, age, additional_damage| {
                render_fn(
                    buffer,
                    renderer,
                    offscreen,
                    dt,
                    age,
                    additional_damage,
                    draw_cursor,
                    common,
                    toplevel,
                    geometry,
                )
            },
        ) {
            Ok(frame) => frame,
            Err(err) => {
                tracing::warn!(?err, "Failed to render to screencopy buffer");
                None
            }
        },
    };

    if let Some(pending_image_copy_data) = result {
        finish_preview(common, session, pending_image_copy_data, Transform::Normal);
    }
}

pub fn render_cursor_to_buffer(
    state: &mut State,
    session: &CursorSessionRef,
    frame: Frame,
    seat: &Seat<State>,
) {
    let buffer = frame.buffer();
    let cursor_geometry = seat.cursor_geometry((0.0, 0.0), state.common.clock.now());
    let constraints = cursor_capture_constraints(cursor_geometry);
    let buffer_size = buffer_dimensions(&buffer).unwrap();
    if buffer_size != constraints.size {
        session.update_constraints(constraints.clone());
        if let Some(data) = session.user_data().get::<SessionData>() {
            *data.lock().unwrap() = SessionUserData::new(OutputDamageTracker::new(
                constraints
                    .size
                    .to_logical(1, Transform::Normal)
                    .to_physical(1),
                1.0,
                Transform::Normal,
            ));
        }
        frame.fail(CaptureFailureReason::BufferConstraints);
        return;
    }

    fn render_fn<'d, R>(
        buffer: &WlBuffer,
        renderer: &mut R,
        offscreen: Option<&mut R::Framebuffer<'_>>,
        trackers: CaptureTrackers<'d>,
        age: usize,
        additional_damage: Vec<Rectangle<i32, BufferCoords>>,
        common: &mut Common,
        seat: &Seat<State>,
    ) -> Result<
        (
            RenderOutputResult<'d>,
            Vec<smithay::backend::renderer::utils::Buffer>,
        ),
        DTError<R::Error>,
    >
    where
        R: AsGlowRenderer,
        R::TextureId: Send + Clone + 'static,
        CosmicElement<R>: RenderElement<R>,
        CosmicMappedRenderElement<R>: RenderElement<R>,
    {
        let mut elements: Vec<_> = additional_damage
            .into_iter()
            .filter_map(|rect| {
                let logical_rect = rect.to_logical(1, Transform::Normal, &Size::from((64, 64)));
                logical_rect.intersection(Rectangle::from_size((64, 64).into()))
            })
            .map(DamageElement::new)
            .map(WindowCaptureElement::from)
            .collect();

        let repairs = elements.len();
        cursor::draw_cursor(
            renderer,
            seat,
            Point::from((0.0, 0.0)),
            1.0.into(),
            1.0,
            common.clock.now(),
            0,
            true,
            &mut |elem, _| {
                elements.push(
                    RelocateRenderElement::from_element(elem, (0, 0), Relocate::Relative).into(),
                )
            },
        );

        let (dt, source) = trackers.split();
        let res = if let Ok(dmabuf) = get_dmabuf(buffer) {
            let mut dmabuf_clone = dmabuf.clone();
            let mut fb = renderer
                .bind(&mut dmabuf_clone)
                .map_err(DTError::Rendering)?;
            dt.render_output(renderer, &mut fb, age, &elements, [0.0, 0.0, 0.0, 0.0])?
        } else {
            let fb = offscreen.expect("shm buffers should have offscreen target");
            dt.render_output(renderer, fb, age, &elements, [0.0, 0.0, 0.0, 0.0])?
        };

        finish_capture(renderer, res, source, &elements[repairs..])
    }

    let common = &mut state.common;
    let renderer = match state
        .backend
        .offscreen_renderer(|kms| *kms.primary_node.read().unwrap())
    {
        Ok(renderer) => renderer,
        Err(err) => {
            warn!(?err, "Couldn't use node for screencopy");
            frame.fail(CaptureFailureReason::Unknown);
            return;
        }
    };
    let result = match renderer {
        RendererRef::Glow(renderer) => {
            match render_session(
                renderer,
                session.user_data().get::<SessionData>().unwrap(),
                frame,
                Transform::Normal,
                |buffer, renderer, offscreen, dt, age, additional_damage| {
                    render_fn(
                        buffer,
                        renderer,
                        offscreen,
                        dt,
                        age,
                        additional_damage,
                        common,
                        seat,
                    )
                },
            ) {
                Ok(frame) => frame,
                Err(err) => {
                    tracing::warn!(?err, "Failed to render to screencopy buffer");
                    None
                }
            }
        }
        RendererRef::GlMulti(mut renderer) => {
            match render_session(
                &mut renderer,
                session.user_data().get::<SessionData>().unwrap(),
                frame,
                Transform::Normal,
                |buffer, renderer, offscreen, dt, age, additional_damage| {
                    render_fn(
                        buffer,
                        renderer,
                        offscreen,
                        dt,
                        age,
                        additional_damage,
                        common,
                        seat,
                    )
                },
            ) {
                Ok(frame) => frame,
                Err(err) => {
                    tracing::warn!(?err, "Failed to render to screencopy buffer");
                    None
                }
            }
        }
    };

    if let Some(pending_image_copy_data) = result {
        pending_image_copy_data.send_success_when_ready(
            Transform::Normal,
            &common.event_loop_handle,
            common.clock.now(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::backend::renderer::element::{
        Kind,
        solid::{SolidColorBuffer, SolidColorRenderElement},
    };

    #[test]
    fn readback_clips_and_merges_changes_and_preserves_repairs() {
        let size = (640, 480).into();
        let full = Rectangle::from_size(size);
        let changes = [
            Rectangle::new((10, 20).into(), (4, 8).into()),
            Rectangle::new((20, 30).into(), (6, 10).into()),
        ];
        assert_eq!(
            readback_region(size, &changes, false),
            Rectangle::new((10, 20).into(), (16, 20).into())
        );
        let edge = Rectangle::new((630, 470).into(), (100, 100).into());
        assert_eq!(
            readback_region(size, &[edge], false),
            Rectangle::new((630, 470).into(), (10, 10).into())
        );
        assert_eq!(readback_region(size, &changes, true), full);
        assert_eq!(readback_region(size, &[], false), full);
        let empty = Rectangle::new((10, 10).into(), (0, 5).into());
        assert_eq!(readback_region(size, &[empty], false), full);
    }

    #[test]
    fn buffer_repairs_are_not_reported_as_source_changes() {
        let mut source = OutputDamageTracker::new((320, 200), 1.0, Transform::Normal);
        let full = vec![Rectangle::from_size((320, 200).into())];
        let mut tile = SolidColorBuffer::new((32, 24), [1.0, 0.0, 0.0, 1.0]);
        let mut capture = |tile: &SolidColorBuffer| {
            let elements = [SolidColorRenderElement::from_buffer(
                tile,
                (8, 12),
                1.0,
                1.0,
                Kind::Unspecified,
            )];
            let mut result = RenderOutputResult {
                sync: SyncPoint::signaled(),
                damage: Some(&full),
                states: Default::default(),
            };
            report_source_damage(&mut result, &mut source, &elements).unwrap();
            result
                .damage
                .expect("buffer repair must still be submitted")
                .clone()
        };

        assert_eq!(capture(&tile), full);
        // A second buffer needs a full copy but the source is unchanged.
        assert!(capture(&tile).is_empty());
        tile.set_color([0.0, 1.0, 0.0, 1.0]);
        assert_eq!(
            capture(&tile),
            [Rectangle::new((8, 12).into(), (32, 24).into())]
        );
        assert!(capture(&tile).is_empty());
    }
}
