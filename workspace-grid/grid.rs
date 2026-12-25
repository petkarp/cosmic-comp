// SPDX-License-Identifier: GPL-3.0-only
use super::*;
use cosmic::iced::widget::column;

pub(super) fn overview<'a>(
    app: &'a App,
    surface: &'a LayerSurface,
    id: window::Id,
    tracker: &rectangle_tracker::RectangleTracker<RectId>,
) -> Element<'a, Msg> {
    let output = &surface.output;
    let workspaces: Vec<_> = app.workspaces.for_output(output).collect();
    let (width, height) = app
        .outputs
        .iter()
        .find(|o| o.handle == *output)
        .map_or((1280, 720), |o| (o.width.max(1), o.height.max(1)));
    let count = workspaces.len().max(1);
    let columns = super::layout::columns(count, width, height);
    let rows = count.div_ceil(columns);
    let gap = if rows > 3 || width < 1000 { 10 } else { 20 };
    let mut grid = column![]
        .spacing(gap)
        .width(Length::Fill)
        .height(Length::Fill);
    for chunk in workspaces.chunks(columns) {
        let mut line = row![].spacing(gap).width(Length::Fill).height(Length::Fill);
        for workspace in chunk {
            line = line.push(card(app, workspace, surface, id, tracker));
        }
        // Keep the drop areas in the last row aligned with the rows above.
        for _ in chunk.len()..columns {
            line = line.push(widget::space::horizontal().width(Length::Fill));
        }
        grid = grid.push(line);
    }
    let cards = widget::container(grid.padding(gap)).padding(app.panel_regions(output));
    #[cfg(not(feature = "no-subsurfaces"))]
    if let Some(buffer) = dim_buffer() {
        let refresh = app
            .outputs
            .iter()
            .find(|o| o.handle == *output)
            .map_or(0, |o| o.refresh_mhz);
        let dim = Subsurface::new(buffer)
            .width(Length::Fill)
            .height(Length::Fill)
            .content_fit(iced::ContentFit::Fill)
            .z(-2)
            .motion(Some(flight_for(app, surface, refresh, None).motion()));
        return iced::widget::stack![dim, cards].into();
    }
    cards.into()
}

// A single translucent black pixel behind every preview. Scaling this
// buffer avoids allocating a screen-sized background texture.
#[cfg(not(feature = "no-subsurfaces"))]
fn dim_buffer() -> Option<iced::platform_specific::shell::subsurface_widget::SubsurfaceBuffer> {
    use cosmic::cctk::wayland_client::protocol::wl_shm;
    use iced::platform_specific::shell::subsurface_widget::{Shmbuf, SubsurfaceBuffer};
    use std::{
        io::Write,
        sync::{Arc, OnceLock},
    };
    static PIXEL: OnceLock<Option<SubsurfaceBuffer>> = OnceLock::new();
    PIXEL
        .get_or_init(|| {
            let mut file = std::fs::File::from(crate::utils::create_memfile().ok()?);
            file.write_all(&0x40000000u32.to_ne_bytes()).ok()?;
            let source = Shmbuf {
                fd: file.into(),
                offset: 0,
                width: 1,
                height: 1,
                stride: 4,
                format: wl_shm::Format::Argb8888,
            };
            Some(SubsurfaceBuffer::new(Arc::new(source.into())).0)
        })
        .clone()
}

fn flight_for(
    app: &App,
    surface: &LayerSurface,
    refresh_mhz: i32,
    start: Option<iced::Rectangle>,
) -> flight::Flight {
    flight::Flight {
        layout_size: None,
        stationary: start.is_none(),
        start: start.unwrap_or_default(),
        refresh_mhz,
        opening: app
            .closing
            .clone()
            .unwrap_or_else(|| surface.opening.clone()),
        returning: app.closing.is_some(),
    }
}

fn card<'a>(
    app: &'a App,
    workspace: &'a Workspace,
    surface: &LayerSurface,
    id: window::Id,
    tracker: &rectangle_tracker::RectangleTracker<RectId>,
) -> Element<'a, Msg> {
    let output = &surface.output;
    let handle = workspace.handle();
    let target = DropTarget::WorkspaceSidebarEntry(handle.clone(), output.clone());
    let dropping = app.drop_target.as_ref() == Some(&target);
    let active = workspace.is_active();
    let hover = workspace.has_cursor;
    let refresh_mhz = app
        .outputs
        .iter()
        .find(|o| o.handle == *output)
        .map_or(0, |o| o.refresh_mhz);
    let mut windows: Vec<_> = app
        .toplevels
        .0
        .iter()
        .filter(|t| {
            app.capture_filter.includes_window(&t.info)
                && t.info.workspace.contains(handle)
                && (workspace.outputs.len() == 1 || t.info.output.contains(output))
        })
        .collect();
    // Discovery and focus order need not match the desktop. Sort references
    // only, so preview, drag target and close button stay together.
    windows.sort_by_key(|t| {
        let rect = t
            .info
            .geometry
            .get(output)
            .filter(|g| g.width > 0 && g.height > 0);
        position_key(rect.map(|g| (g.x, g.y)))
    });
    let now = std::time::Instant::now();
    let desktop = app
        .outputs
        .iter()
        .find(|o| o.handle == *output)
        .and_then(|o| {
            let rects = windows
                .iter()
                .map(|t| t.preview_rect(output, now))
                .collect::<Option<Vec<_>>>()?;
            Some((iced::Size::new(o.width as f32, o.height as f32), rects))
        });
    let lifts = windows.iter().map(|t| t.hover.value).collect();
    let entries: Vec<_> = windows
        .into_iter()
        .map(|t| {
            let dragged =
                matches!(&app.drag_surface, Some((DragSurface::Toplevel(h), _)) if h == &t.handle);
            let start = t
                .info
                .geometry
                .get(output)
                .filter(|g| active && g.width > 0 && g.height > 0)
                .map(|g| iced::Rectangle {
                    x: g.x as f32,
                    y: g.y as f32,
                    width: g.width as f32,
                    height: g.height as f32,
                });
            let flight = (!dragged && t.img.is_some()).then(|| {
                let mut flight = flight_for(app, surface, refresh_mhz, start);
                // Frame delivery and geometry notifications can arrive in either order.
                flight.layout_size = t.preview_rect(output, now).map(|rect| rect.size());
                flight
            });
            toplevel_previews_entry(t, dragged, true, flight, id, tracker)
        })
        .collect();

    let select = Msg::ActivateWorkspace(handle.clone());
    let label = fl!("workspace", number = workspace.info.name.as_str());
    let header = row![
        widget::button::custom(
            row![
                widget::text::heading(label),
                widget::space::horizontal(),
                widget::text::caption(entries.len().to_string())
            ]
            .spacing(8)
            .align_y(Alignment::Center)
        )
        .class(cosmic::theme::Button::Icon)
        .width(Length::Fill)
        .on_press(select.clone())
        .padding([6, 10]),
        pin_button(workspace),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let populated = !entries.is_empty();
    let body: Element<'a, Msg> = if entries.is_empty() {
        let hint = if app.drag_surface.is_some() {
            fl!("grid-drop")
        } else {
            fl!("grid-empty")
        };
        widget::button::custom(
            widget::container(widget::text::body(hint))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .class(cosmic::theme::Button::Icon)
        .on_press(select)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else {
        widget::container(crate::widgets::toplevels(entries).desktop(desktop, lifts))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(6)
            .into()
    };
    let content = widget::container(column![header, body].spacing(6))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(10)
        .class(cosmic::theme::Container::custom(move |theme| {
            let palette = theme.cosmic();
            let accent = iced::Color::from(palette.accent.base);
            let mut bg = iced::Color::from(palette.background(false).component.base);
            bg.a = if populated {
                if dropping { 0.16 } else { 0.0 }
            } else if dropping || hover {
                0.96
            } else {
                0.82
            };
            if dropping {
                bg.r = 0.83 * bg.r + 0.17 * accent.r;
                bg.g = 0.83 * bg.g + 0.17 * accent.g;
                bg.b = 0.83 * bg.b + 0.17 * accent.b;
            }
            iced::widget::container::Style {
                background: Some(bg.into()),
                shadow: Shadow {
                    color: iced::Color::from_rgba(0., 0., 0., 0.22),
                    offset: iced::Vector::new(0., 4.),
                    blur_radius: 12.,
                },
                border: Border {
                    radius: 16.0.into(),
                    color: if dropping || active {
                        accent
                    } else {
                        palette.bg_divider().into()
                    },
                    width: if dropping {
                        4.0
                    } else if active {
                        2.5
                    } else {
                        1.0
                    },
                },
                ..Default::default()
            }
        }));
    let area = iced::widget::mouse_area(content)
        .on_enter(Msg::EnteredWorkspaceSidebarEntry(handle.clone(), true))
        .on_exit(Msg::EnteredWorkspaceSidebarEntry(handle.clone(), false));
    dnd_destination_for_target(target, area.into(), Msg::DndToplevelDrop)
}

fn position_key(position: Option<(i32, i32)>) -> (bool, i32, i32) {
    position.map_or((true, 0, 0), |(x, y)| (false, y, x))
}

#[test]
fn desktop_order_beats_discovery_order() {
    let mut windows = [Some((1924, 40)), None, Some((8, 40)), Some((8, 600))];
    windows.sort_by_key(|p| position_key(*p));
    assert_eq!(
        windows,
        [Some((8, 40)), Some((1924, 40)), Some((8, 600)), None]
    );
}
