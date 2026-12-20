//! The compositor's virtual desktops (ext-workspace-v1, labwc 0.8.3 and later): their
//! names, which one is active, and the request to switch to one.
//!
//! labwc has one group of workspaces covering every output and announces them in order;
//! the order of announcement is the desktops' order (desktop 1 first). Changes arrive one
//! property at a time and apply together on the manager's `done`.

use smithay_client_toolkit::{
    dispatch2::Dispatch2,
    reexports::{
        client::{Connection, QueueHandle, backend::ObjectData, globals::GlobalList},
        protocols::ext::workspace::v1::client::{
            ext_workspace_group_handle_v1::{self, ExtWorkspaceGroupHandleV1},
            ext_workspace_handle_v1::{self, ExtWorkspaceHandleV1},
            ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1},
        },
    },
};
use std::sync::Arc;

use crate::shell::Shell;

struct Entry {
    handle: ExtWorkspaceHandleV1,
    name: String,
    active: bool,
    hidden: bool,
}

#[derive(Default)]
pub struct Workspaces {
    manager: Option<ExtWorkspaceManagerV1>,
    entries: Vec<Entry>,
    /// The names and the active desktop as last applied (`done`).
    names: Vec<String>,
    active: Option<usize>,
}

impl Workspaces {
    /// Bind the manager when the compositor has it (labwc 0.7 has no desktops protocol:
    /// the keys still work, the panel shows no switcher).
    pub fn bind(globals: &GlobalList, qh: &QueueHandle<Shell>) -> Self {
        let manager = globals
            .bind::<ExtWorkspaceManagerV1, _, _>(qh, 1..=1, ManagerData)
            .map_err(|e| log::info!("no desktop switcher: ext_workspace_manager_v1 missing ({e})"))
            .ok();
        Self {
            manager,
            ..Self::default()
        }
    }

    /// The desktops' names, in order (empty without the protocol).
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The active desktop (from 0), when known.
    pub fn active(&self) -> Option<usize> {
        self.active
    }

    /// Switch to desktop `index` (from 0).
    pub fn activate(&self, index: usize) {
        let (Some(manager), Some(e)) = (&self.manager, self.visible().nth(index)) else {
            return;
        };
        e.handle.activate();
        manager.commit();
    }

    /// Switch `steps` desktops on (negative: back), wrapping around or stopping at either end.
    pub fn step(&self, steps: i32, wrap: bool) {
        if let Some(to) = self
            .active
            .and_then(|a| step_target(a, self.names.len(), steps, wrap))
        {
            self.activate(to);
        }
    }

    fn visible(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| !e.hidden)
    }

    /// Apply the pending changes; true when the names or the active desktop changed.
    fn apply(&mut self) -> bool {
        let names: Vec<String> = self.visible().map(|e| e.name.clone()).collect();
        let active = self.visible().position(|e| e.active);
        let changed = names != self.names || active != self.active;
        self.names = names;
        self.active = active;
        changed
    }
}

pub struct ManagerData;

impl Dispatch2<ExtWorkspaceManagerV1, Shell> for ManagerData {
    fn event(
        &self,
        shell: &mut Shell,
        _: &ExtWorkspaceManagerV1,
        event: ext_workspace_manager_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        use ext_workspace_manager_v1::Event;
        let w = shell.workspaces_mut();
        match event {
            Event::Workspace { workspace } => w.entries.push(Entry {
                handle: workspace,
                name: String::new(),
                active: false,
                hidden: false,
            }),
            // Groups say which outputs the desktops cover; labwc's one group covers all.
            Event::WorkspaceGroup { .. } => {}
            Event::Done => {
                if w.apply() {
                    shell.desktops_changed();
                }
            }
            Event::Finished => {
                log::info!("desktops ended by the compositor");
                w.manager = None;
                for e in w.entries.drain(..) {
                    e.handle.destroy();
                }
                if w.apply() {
                    shell.desktops_changed();
                }
            }
            _ => {}
        }
    }

    fn event_created_child(opcode: u16, qh: &QueueHandle<Shell>) -> Arc<dyn ObjectData> {
        match opcode {
            ext_workspace_manager_v1::EVT_WORKSPACE_GROUP_OPCODE => {
                qh.make_data::<ExtWorkspaceGroupHandleV1, _>(GroupData)
            }
            ext_workspace_manager_v1::EVT_WORKSPACE_OPCODE => {
                qh.make_data::<ExtWorkspaceHandleV1, _>(HandleData)
            }
            _ => panic!("unexpected child object for opcode {opcode} of ext_workspace_manager_v1"),
        }
    }
}

pub struct GroupData;

impl Dispatch2<ExtWorkspaceGroupHandleV1, Shell> for GroupData {
    fn event(
        &self,
        _: &mut Shell,
        group: &ExtWorkspaceGroupHandleV1,
        event: ext_workspace_group_handle_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        if let ext_workspace_group_handle_v1::Event::Removed = event {
            group.destroy();
        }
    }
}

pub struct HandleData;

impl Dispatch2<ExtWorkspaceHandleV1, Shell> for HandleData {
    fn event(
        &self,
        shell: &mut Shell,
        handle: &ExtWorkspaceHandleV1,
        event: ext_workspace_handle_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        use ext_workspace_handle_v1::{Event, State};
        let w = shell.workspaces_mut();
        if let Event::Removed = event {
            w.entries.retain(|e| &e.handle != handle);
            handle.destroy();
            return;
        }
        let Some(e) = w.entries.iter_mut().find(|e| &e.handle == handle) else {
            return;
        };
        match event {
            Event::Name { name } => e.name = name,
            Event::State { state } => {
                let state = state.into_result().unwrap_or(State::empty());
                e.active = state.contains(State::Active);
                e.hidden = state.contains(State::Hidden);
            }
            _ => {}
        }
    }
}

/// The desktop `steps` on from `active` out of `n`: past either end it wraps around, or with
/// `wrap` off stays at the end; `None` when that is where we already are.
fn step_target(active: usize, n: usize, steps: i32, wrap: bool) -> Option<usize> {
    let last = n.checked_sub(1)? as i64;
    let to = active as i64 + i64::from(steps);
    let to = if wrap {
        to.rem_euclid(last + 1)
    } else {
        to.clamp(0, last)
    } as usize;
    (to != active).then_some(to)
}

#[cfg(test)]
mod tests {
    use super::step_target;

    #[test]
    fn step_wraps_around() {
        assert_eq!(step_target(0, 4, 1, true), Some(1));
        assert_eq!(step_target(3, 4, 1, true), Some(0));
        assert_eq!(step_target(0, 4, -1, true), Some(3));
        assert_eq!(step_target(0, 1, 1, true), None);
        assert_eq!(step_target(0, 0, 1, true), None);
    }

    #[test]
    fn step_stops_at_the_ends() {
        assert_eq!(step_target(0, 4, 1, false), Some(1));
        assert_eq!(step_target(2, 4, -1, false), Some(1));
        assert_eq!(step_target(3, 4, 1, false), None);
        assert_eq!(step_target(0, 4, -1, false), None);
        assert_eq!(step_target(1, 4, 5, false), Some(3));
        assert_eq!(step_target(0, 0, 1, false), None);
    }
}
