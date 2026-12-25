// SPDX-License-Identifier: GPL-3.0-only
//! Session-only hotplug state. The live workspace travels with its windows;
//! never retain a disconnected Output or a client just for restoration.
use super::*;
use cosmic_comp_config::workspace::OutputMatch;
use smithay::backend::renderer::element::Id;
use smithay::reexports::wayland_server::Resource;
use std::sync::Arc;
use wayland_backend::server::ObjectId;

// Workspace protocol handles can be recycled. The unique backdrop ID
// survives migration and holds no client resources.
type Rows = Arc<HashMap<Id, usize>>;

#[derive(Default)]
pub(super) struct Restored {
    pub active: Option<usize>,
    pub focused: Vec<usize>,
    pub rows: Rows,
}

#[derive(Debug)]
pub(super) struct ReturnSlot {
    monitor: OutputMatch,
    rows: Rows,
    index: usize,
    active: usize,
    focus: Vec<(usize, ObjectId)>,
    focused_seats: Vec<usize>,
}

impl Workspace {
    pub(super) fn remember_slot(
        &mut self,
        index: usize,
        active: usize,
        seats: &[&Seat<State>],
        rows: &Rows,
    ) {
        let monitor = workspace::output_match_for_output(self.output());
        self.return_slots.retain(|slot| slot.monitor != monitor);
        let mut slot = ReturnSlot {
            monitor,
            rows: rows.clone(),
            index,
            active,
            focus: Vec::new(),
            focused_seats: Vec::new(),
        };
        for seat in seats {
            if let Some(surface) = self
                .focus_stack
                .get(seat)
                .last()
                .and_then(FocusTarget::wl_surface)
            {
                slot.focus.push((seat.id(), surface.id()));
                if index == active && seat.focused_or_active_output() == *self.output() {
                    slot.focused_seats.push(seat.id());
                }
            }
        }
        self.return_slots.push(slot);
    }

    fn take_slot(&mut self, output: &Output) -> Option<ReturnSlot> {
        let pos = self
            .return_slots
            .iter()
            .position(|s| workspace::output_matches(&s.monitor, output, true))
            .or_else(|| {
                self.return_slots
                    .iter()
                    .position(|s| workspace::output_matches(&s.monitor, output, false))
            })?;
        let slot = self.return_slots.remove(pos);
        // Returning directly home skips any intermediate fallback displays.
        self.return_slots.truncate(pos);
        Some(slot)
    }
}

impl WorkspaceSet {
    pub(super) fn restore_slots(
        &mut self,
        moved: Vec<Workspace>,
        seats: &[&Seat<State>],
        global: bool,
        state: &mut WorkspaceUpdateGuard<'_, State>,
    ) -> Restored {
        let mut returning: Vec<_> = moved
            .into_iter()
            .map(|mut w| {
                let slot = w.take_slot(&self.output);
                (slot, w)
            })
            .collect();
        returning.sort_by_key(|(slot, _)| slot.as_ref().map_or(usize::MAX, |s| s.index));
        let mut restored = Restored::default();
        for (slot, mut workspace) in returning {
            if let Some(slot) = slot {
                // In global mode, an empty cell can have a populated neighbor
                // on another screen. Preserve that row until global cleanup.
                while global && self.workspaces.len() < slot.index {
                    self.add_empty_workspace(state);
                }
                if slot.index == slot.active {
                    restored.active = Some(self.workspaces.len());
                } else if global && !slot.rows.is_empty() {
                    // The external cell in the active row may have been empty
                    // while its laptop counterpart was occupied.
                    restored.active.get_or_insert(slot.active);
                }
                restored.rows = slot.rows;
                for seat in seats {
                    let Some((_, id)) = slot.focus.iter().find(|(sid, _)| *sid == seat.id()) else {
                        continue;
                    };
                    // Revalidate membership, liveness and minimized state. A window
                    // closed or moved during undocked use must never be summoned.
                    let saved = workspace
                        .focus_stack
                        .get(seat)
                        .iter()
                        .find(|t| t.wl_surface().is_some_and(|s| s.id() == *id))
                        .cloned();
                    if let Some(target) = saved {
                        workspace.focus_stack.get_mut(seat).append(target);
                        if slot.focused_seats.contains(&seat.id()) {
                            restored.focused.push(seat.id());
                        }
                    }
                }
            }
            self.workspaces.push(workspace);
        }
        restored
    }

    // A row empty on the laptop alone may have been collected while the
    // external display was away. Reinsert gaps before surviving neighbors.
    pub(super) fn restore_neighbors(
        &mut self,
        rows: &Rows,
        state: &mut WorkspaceUpdateGuard<'_, State>,
    ) {
        if rows.is_empty() {
            return;
        }
        let mut i = 0;
        let mut changed = false;
        while i < self.workspaces.len() {
            if let Some(&original) = rows.get(&self.workspaces[i].backdrop_id) {
                while i < original {
                    self.add_empty_workspace(state);
                    self.workspaces[i..].rotate_right(1);
                    if self.active >= i {
                        self.active += 1;
                    }
                    i += 1;
                    changed = true;
                }
            }
            i += 1;
        }
        if changed {
            self.update_workspace_idxs(state);
        }
    }

    // A hotplug changes indices immediately. Never animate from a stale row.
    pub(super) fn select_restored(
        &mut self,
        index: usize,
        state: &mut WorkspaceUpdateGuard<'_, State>,
    ) {
        self.previously_active = None;
        while self.workspaces.len() <= index {
            self.add_empty_workspace(state);
        }
        if self.active != index {
            state.remove_workspace_state(&self.workspaces[self.active].handle, WState::Active);
            self.active = index;
        }
        state.add_workspace_state(&self.workspaces[index].handle, WState::Active);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wayland::protocols::workspace::WorkspaceState;
    use smithay::{
        output::{Mode, PhysicalProperties, Subpixel},
        reexports::wayland_server::Display,
    };

    fn screen(name: &str, width: i32) -> Output {
        let o = Output::new(
            name.to_owned(),
            PhysicalProperties {
                size: (300, 200).into(),
                subpixel: Subpixel::Unknown,
                make: "Test".into(),
                model: "Screen".into(),
                serial_number: "Unknown".into(),
            },
        );
        let mode = Mode {
            size: (width, 1080).into(),
            refresh: 60_000,
        };
        o.change_current_state(Some(mode), None, None, None);
        if name.starts_with("DP-") {
            o.user_data()
                .insert_if_missing(|| cosmic_comp_config::EdidProduct {
                    manufacturer: ['T', 'S', 'T'],
                    product: 10,
                    serial: Some(23),
                    manufacture_week: 12,
                    manufacture_year: 2024,
                    model_year: None,
                });
        }
        layer_map_for_output(&o).arrange();
        o
    }

    fn cycle(mode: WorkspaceMode, gap_on_laptop: bool) {
        let display = Display::<State>::new().unwrap();
        let dh = display.handle();
        let mut protocol = WorkspaceState::<State>::new(&dh, |_| true);
        let activation = XdgActivationState::new::<State>(&dh);
        let mut state = protocol.update();
        let mut spaces = Workspaces {
            sets: IndexMap::new(),
            backup_set: None,
            layout: Default::default(),
            mode,
            autotile: true,
            autotile_behavior: TileBehavior::Global,
            theme: cosmic::theme::system_preference(),
            appearance: Default::default(),
            window_replacement: Default::default(),
            persisted_workspaces: Vec::new(),
        };
        let laptop = screen("eDP-1", 1920);
        let external = screen("DP-5", 3840);
        for output in [&laptop, &external] {
            spaces.add_output(output, std::iter::empty(), &mut state);
            let set = spaces.sets.get_mut(output).unwrap();
            while set.workspaces.len() < 3 {
                set.add_empty_workspace(&mut state);
            }
            // Pinned cells exercise the real dynamic workspace migration path
            // without creating graphical clients in a unit test.
            set.workspaces[0].pinned = true;
            set.workspaces[1].pinned =
                (output == &laptop) != gap_on_laptop || mode == WorkspaceMode::OutputBound;
            set.workspaces[2].pinned = true;
            set.select_restored(2, &mut state);
        }
        let handles = |set: &WorkspaceSet| {
            set.workspaces
                .iter()
                .filter(|w| w.pinned)
                .map(|w| w.handle)
                .collect::<Vec<_>>()
        };
        let desk = handles(&spaces.sets[&external]);
        let local = handles(&spaces.sets[&laptop]);
        let mut monitor = external;
        for connector in ["DP-5", "DP-8", "DP-5"] {
            spaces.remove_output(&monitor, std::iter::empty(), &mut state, &activation);
            assert_eq!(spaces.sets.len(), 1);
            let host = spaces.sets.get_mut(&laptop).unwrap();
            assert!(desk.iter().all(|id| handles(host).contains(id)));
            host.select_restored(0, &mut state);
            monitor = screen(connector, 3840);
            spaces.add_output(&monitor, std::iter::empty(), &mut state);
            spaces.refresh(&mut state, &activation);
            let set = &spaces.sets[&monitor];
            assert_eq!(handles(set), desk);
            assert_eq!(handles(&spaces.sets[&laptop]), local);
            assert_eq!(
                spaces.sets[&laptop].workspaces[2].handle,
                *local.last().unwrap()
            );
            assert_eq!(set.active, 2);
            assert_eq!(set.workspaces[2].handle, *desk.last().unwrap());
            assert_eq!(
                spaces.sets[&laptop].active,
                if mode == WorkspaceMode::Global { 2 } else { 0 }
            );
            for set in spaces.sets.values() {
                for (i, w) in set.workspaces.iter().enumerate() {
                    assert_eq!(
                        state
                            .workspace_states(&w.handle)
                            .unwrap()
                            .contains(WState::Active),
                        i == set.active
                    );
                }
            }
        }
    }

    #[test]
    fn global_rows_align_after_redocking() {
        cycle(WorkspaceMode::Global, false);
        cycle(WorkspaceMode::Global, true);
    }

    #[test]
    fn independent_outputs_keep_their_own_active_row() {
        cycle(WorkspaceMode::OutputBound, false);
    }
}
