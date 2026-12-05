//! Open windows of other programs (wlr-foreign-toplevel-management v3): titles, app ids
//! and states for the window list, and the requests to activate, minimize, maximize and
//! close them.
//!
//! Changes of a window arrive one property at a time and are applied together on its
//! `done` event; the shell is told once per batch.

use smithay_client_toolkit::{
    dispatch2::Dispatch2,
    reexports::{
        client::{
            Connection, Proxy, QueueHandle,
            backend::ObjectData,
            globals::GlobalList,
            protocol::{wl_output::WlOutput, wl_seat::WlSeat},
        },
        protocols_wlr::foreign_toplevel::v1::client::{
            zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
    },
};
use std::sync::Arc;

use crate::shell::Shell;

/// A window as the window list shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Window {
    /// Stable for the window's life, in the order windows were opened.
    pub key: u64,
    pub title: String,
    pub app_id: String,
    pub activated: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub fullscreen: bool,
    /// Registry names of the outputs it is on.
    pub outputs: Vec<u32>,
    /// Dialogs and other child windows have a parent; lists usually skip them.
    pub has_parent: bool,
}

struct Entry {
    handle: ZwlrForeignToplevelHandleV1,
    /// As last applied (`done`).
    window: Window,
    /// Changes since the last `done`.
    pending: Window,
    /// Shown only after its first `done`.
    ready: bool,
}

#[derive(Default)]
pub struct Toplevels {
    manager: Option<ZwlrForeignToplevelManagerV1>,
    entries: Vec<Entry>,
    next_key: u64,
}

/// What a window action does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Activate,
    Minimize,
    Maximize,
    Unmaximize,
    Close,
}

impl Toplevels {
    /// Bind the manager when the compositor has it (labwc, sway, Hyprland, Wayfire...).
    pub fn bind(globals: &GlobalList, qh: &QueueHandle<Shell>) -> Self {
        let manager = globals
            .bind::<ZwlrForeignToplevelManagerV1, _, _>(qh, 1..=3, ManagerData)
            .map_err(|e| log::warn!("no window list: zwlr_foreign_toplevel_manager_v1 missing ({e})"))
            .ok();
        Self {
            manager,
            ..Self::default()
        }
    }

    /// The windows, oldest first.
    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        self.entries.iter().filter(|e| e.ready).map(|e| &e.window)
    }

    pub fn act(&self, key: u64, action: Action, seat: Option<&WlSeat>) {
        let Some(e) = self.entries.iter().find(|e| e.window.key == key) else {
            return;
        };
        let h = &e.handle;
        match action {
            Action::Activate => {
                if e.window.minimized {
                    h.unset_minimized();
                }
                if let Some(seat) = seat {
                    h.activate(seat);
                }
            }
            Action::Minimize => h.set_minimized(),
            Action::Maximize => h.set_maximized(),
            Action::Unmaximize => h.unset_maximized(),
            Action::Close => h.close(),
        }
    }

    fn entry(&mut self, handle: &ZwlrForeignToplevelHandleV1) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| &e.handle == handle)
    }
}

/// Output registry name of a wl_output (sctk's OutputState keeps it as user data).
fn output_name(output: &WlOutput) -> Option<u32> {
    output
        .data::<smithay_client_toolkit::output::OutputData>()
        .map(|d| d.with_output_info(|i| i.id))
}

pub struct ManagerData;

impl Dispatch2<ZwlrForeignToplevelManagerV1, Shell> for ManagerData {
    fn event(
        &self,
        shell: &mut Shell,
        _: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        let t = shell.toplevels_mut();
        match event {
            zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } => {
                let key = t.next_key;
                t.next_key += 1;
                let window = Window {
                    key,
                    ..Window::default()
                };
                t.entries.push(Entry {
                    handle: toplevel,
                    pending: window.clone(),
                    window,
                    ready: false,
                });
            }
            zwlr_foreign_toplevel_manager_v1::Event::Finished => {
                log::info!("window list ended by the compositor");
                // `finished` destroys the manager; its windows' handles are ours to destroy.
                t.manager = None;
                for e in t.entries.drain(..) {
                    e.handle.destroy();
                }
                shell.windows_changed();
            }
            _ => {}
        }
    }

    fn event_created_child(opcode: u16, qh: &QueueHandle<Shell>) -> Arc<dyn ObjectData> {
        match opcode {
            zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => {
                qh.make_data::<ZwlrForeignToplevelHandleV1, _>(HandleData)
            }
            _ => panic!("unexpected child object for opcode {opcode} of zwlr_foreign_toplevel_manager_v1"),
        }
    }
}

pub struct HandleData;

impl Dispatch2<ZwlrForeignToplevelHandleV1, Shell> for HandleData {
    fn event(
        &self,
        shell: &mut Shell,
        handle: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &Connection,
        _: &QueueHandle<Shell>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Event;
        let t = shell.toplevels_mut();
        if let Event::Closed = event {
            t.entries.retain(|e| &e.handle != handle);
            handle.destroy();
            shell.windows_changed();
            return;
        }
        let Some(e) = t.entry(handle) else { return };
        let p = &mut e.pending;
        match event {
            Event::Title { title } => p.title = title,
            Event::AppId { app_id } => p.app_id = app_id,
            Event::OutputEnter { output } => {
                if let Some(id) = output_name(&output)
                    && !p.outputs.contains(&id)
                {
                    p.outputs.push(id);
                }
            }
            Event::OutputLeave { output } => {
                if let Some(id) = output_name(&output) {
                    p.outputs.retain(|&o| o != id);
                }
            }
            Event::State { state } => {
                let states: Vec<u32> = state
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| u32::from_ne_bytes(*b))
                    .collect();
                p.maximized = states.contains(&0);
                p.minimized = states.contains(&1);
                p.activated = states.contains(&2);
                p.fullscreen = states.contains(&3);
            }
            Event::Parent { parent } => p.has_parent = parent.is_some(),
            Event::Done => {
                let changed = !e.ready || e.window != e.pending;
                e.window = e.pending.clone();
                e.ready = true;
                if changed {
                    shell.windows_changed();
                }
            }
            _ => {}
        }
    }
}
