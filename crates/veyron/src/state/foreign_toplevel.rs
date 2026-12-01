//! `wlr-foreign-toplevel-management-unstable-v1`: the list of open windows
//! for taskbars and docks (waybar's `wlr/taskbar`, nwg-dock), with
//! activate, close, maximize and fullscreen from the bar.
//!
//! Every bound manager gets one handle per window. Changes are sent once
//! per loop iteration, only when something a bar shows changed, and only
//! while a bar is connected.

use std::collections::HashMap;

use smithay::reexports::{
    wayland_protocols_wlr::foreign_toplevel::v1::server::{
        zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
        zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
    },
    wayland_server::{
        backend::ClientId, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
    },
};
use veyron_core::WindowId;

use super::Veyron;

/// Protocol version offered.
pub const VERSION: u32 = 3;

/// What a bar shows of one window.
#[derive(Debug, Clone, Default, PartialEq)]
struct Info {
    title: String,
    app_id: String,
    activated: bool,
    maximized: bool,
    fullscreen: bool,
}

impl Info {
    /// The protocol's state array: `u32` values in native byte order.
    fn state(&self) -> Vec<u8> {
        use zwlr_foreign_toplevel_handle_v1::State;
        [
            (self.maximized, State::Maximized),
            (self.activated, State::Activated),
            (self.fullscreen, State::Fullscreen),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .flat_map(|(_, state)| (state as u32).to_ne_bytes())
        .collect()
    }
}

/// Managers bound by bars and the handles they were given.
#[derive(Debug, Default)]
pub struct ForeignToplevels {
    managers: Vec<ZwlrForeignToplevelManagerV1>,
    handles: HashMap<WindowId, Vec<ZwlrForeignToplevelHandleV1>>,
    sent: HashMap<WindowId, Info>,
}

impl Veyron {
    fn toplevel_infos(&self) -> HashMap<WindowId, Info> {
        let snapshot = self.wm.snapshot();
        self.windows
            .keys()
            .map(|id| {
                let window = self.wm.window(*id);
                (
                    *id,
                    Info {
                        title: window.map(|w| w.title().to_string()).unwrap_or_default(),
                        app_id: window.map(|w| w.app_id().to_string()).unwrap_or_default(),
                        activated: snapshot.focused == Some(*id),
                        maximized: self.wm.is_maximized(*id),
                        fullscreen: snapshot.is_fullscreen(*id),
                    },
                )
            })
            .collect()
    }

    /// Create the handle of window `id` for `manager` and describe it.
    fn announce_toplevel(
        dh: &DisplayHandle,
        manager: &ZwlrForeignToplevelManagerV1,
        id: WindowId,
        info: &Info,
    ) -> Option<ZwlrForeignToplevelHandleV1> {
        let client = manager.client()?;
        let handle = client
            .create_resource::<ZwlrForeignToplevelHandleV1, WindowId, Veyron>(
                dh,
                manager.version(),
                id,
            )
            .ok()?;
        manager.toplevel(&handle);
        send_info(&handle, info, None);
        Some(handle)
    }

    /// Bring every bar up to date. Called once per loop iteration.
    pub(super) fn refresh_foreign_toplevels(&mut self) {
        if self.foreign_toplevels.managers.is_empty() {
            self.foreign_toplevels.handles.clear();
            self.foreign_toplevels.sent.clear();
            return;
        }
        let infos = self.toplevel_infos();
        let dh = self.display_handle.clone();
        let state = &mut self.foreign_toplevels;

        let gone: Vec<WindowId> = state
            .sent
            .keys()
            .filter(|id| !infos.contains_key(id))
            .copied()
            .collect();
        for id in gone {
            for handle in state.handles.remove(&id).unwrap_or_default() {
                handle.closed();
            }
            state.sent.remove(&id);
        }

        for (id, info) in &infos {
            match state.sent.get(id) {
                Some(previous) if previous == info => {}
                Some(previous) => {
                    for handle in state.handles.get(id).into_iter().flatten() {
                        send_info(handle, info, Some(previous));
                    }
                    state.sent.insert(*id, info.clone());
                }
                None => {
                    let handles: Vec<_> = state
                        .managers
                        .iter()
                        .filter_map(|manager| Self::announce_toplevel(&dh, manager, *id, info))
                        .collect();
                    state.handles.insert(*id, handles);
                    state.sent.insert(*id, info.clone());
                }
            }
        }
    }
}

/// Send what changed since `previous` (everything without it), then `done`.
fn send_info(handle: &ZwlrForeignToplevelHandleV1, info: &Info, previous: Option<&Info>) {
    if previous.is_none_or(|previous| previous.title != info.title) {
        handle.title(info.title.clone());
    }
    if previous.is_none_or(|previous| previous.app_id != info.app_id) {
        handle.app_id(info.app_id.clone());
    }
    if previous.is_none_or(|previous| previous.state() != info.state()) {
        handle.state(info.state());
    }
    handle.done();
}

impl GlobalDispatch<ZwlrForeignToplevelManagerV1, ()> for Veyron {
    fn bind(
        state: &mut Self,
        dh: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        // A new bar learns about every window already open.
        let infos = state.toplevel_infos();
        for (id, info) in &infos {
            if let Some(handle) = Self::announce_toplevel(dh, &manager, *id, info) {
                state
                    .foreign_toplevels
                    .handles
                    .entry(*id)
                    .or_default()
                    .push(handle);
            }
            state.foreign_toplevels.sent.insert(*id, info.clone());
        }
        state.foreign_toplevels.managers.push(manager);
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for Veyron {
    fn request(
        state: &mut Self,
        _: &Client,
        manager: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Request::Stop = request {
            state
                .foreign_toplevels
                .managers
                .retain(|other| other != manager);
            manager.finished();
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, manager: &ZwlrForeignToplevelManagerV1, _: &()) {
        state
            .foreign_toplevels
            .managers
            .retain(|other| other != manager);
    }
}

impl Dispatch<ZwlrForeignToplevelHandleV1, WindowId> for Veyron {
    fn request(
        state: &mut Self,
        _: &Client,
        handle: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        id: &WindowId,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Request;
        let id = *id;
        let changed = match request {
            // A taskbar click: focus it, switching to its workspace.
            Request::Activate { .. } => !state.lock.is_locked() && state.wm.focus_window(id),
            Request::Close => {
                if let Some(toplevel) = state.windows.get(&id).and_then(|w| w.toplevel()) {
                    toplevel.send_close();
                }
                false
            }
            Request::SetMaximized => state.wm.set_maximized(id, true),
            Request::UnsetMaximized => state.wm.set_maximized(id, false),
            Request::SetFullscreen { .. } => state.wm.set_fullscreen(id, true),
            Request::UnsetFullscreen => state.wm.set_fullscreen(id, false),
            Request::Destroy => {
                for handles in state.foreign_toplevels.handles.values_mut() {
                    handles.retain(|other| other != handle);
                }
                false
            }
            // Veyron has no minimized state; rectangles only hint animations.
            _ => false,
        };
        if changed {
            state.sync_layout();
            state.sync_focus();
            state.needs_redraw = true;
        }
    }

    fn destroyed(
        state: &mut Self,
        _: ClientId,
        handle: &ZwlrForeignToplevelHandleV1,
        _: &WindowId,
    ) {
        for handles in state.foreign_toplevels.handles.values_mut() {
            handles.retain(|other| other != handle);
        }
    }
}
