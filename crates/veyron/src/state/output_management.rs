//! `wlr-output-management-unstable-v1`: output tools (`wlr-randr`,
//! `wdisplays`, `kanshi`) read the screen's modes and switch between them.
//!
//! Veyron drives one screen, unscaled and unrotated, so a configuration is
//! accepted only when it keeps the screen on, at scale 1, with no transform;
//! the mode is the one thing it changes. A change made here lasts until the
//! configuration's `[output]` changes, like `veyronctl output-mode`.

use std::sync::Mutex;

use smithay::reexports::{
    wayland_protocols_wlr::output_management::v1::server::{
        zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
        zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
        zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
        zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
        zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
    },
    wayland_server::{
        protocol::wl_output::Transform, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch,
        New, Resource, WEnum,
    },
};

use super::Veyron;
use crate::drm::ScreenMode;

/// Version 4 only adds adaptive sync, which Veyron does not drive.
pub const VERSION: u32 = 3;

/// What the heads were last described as.
#[derive(Debug, Clone, PartialEq)]
struct Described {
    name: String,
    make: String,
    model: String,
    physical_mm: (i32, i32),
    modes: Vec<ScreenMode>,
    current: Option<ScreenMode>,
}

/// One bound manager and the head (with its modes) it was given.
#[derive(Debug)]
struct Bound {
    manager: ZwlrOutputManagerV1,
    head: Option<ZwlrOutputHeadV1>,
    modes: Vec<ZwlrOutputModeV1>,
}

#[derive(Debug, Default)]
pub struct OutputManagement {
    bound: Vec<Bound>,
    described: Option<Described>,
    /// Sent with `done`; a configuration made for an older one is cancelled.
    serial: u32,
    /// The screen changed since the heads were last described.
    dirty: bool,
}

impl OutputManagement {
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }
}

/// A configuration being put together by a client.
#[derive(Debug, Default)]
pub struct Configuration {
    serial: u32,
    used: bool,
    configured: bool,
    disabled: bool,
    head: Option<ZwlrOutputConfigurationHeadV1>,
}

/// What a client asks of the head.
#[derive(Debug, Default)]
pub struct HeadWish {
    mode: Option<ScreenMode>,
    /// Width, height, millihertz (0: any refresh).
    custom: Option<(i32, i32, i32)>,
    position: Option<(i32, i32)>,
    transform: Option<Transform>,
    scale: Option<f64>,
}

fn same_mode(a: &ScreenMode, b: &ScreenMode) -> bool {
    (a.width, a.height, a.refresh_mhz) == (b.width, b.height, b.refresh_mhz)
}

/// The mode `wish` asks for among `modes`, or why it cannot be had.
fn wanted_mode(
    wish: &HeadWish,
    modes: &[ScreenMode],
    current: Option<ScreenMode>,
) -> Result<Option<ScreenMode>, &'static str> {
    if wish
        .transform
        .is_some_and(|transform| transform != Transform::Normal)
    {
        return Err("Veyron does not rotate the screen");
    }
    if wish.scale.is_some_and(|scale| (scale - 1.0).abs() > 0.001) {
        return Err("Veyron draws the screen at scale 1");
    }
    let target = match (wish.mode, wish.custom) {
        (Some(mode), _) => modes.iter().find(|known| same_mode(known, &mode)).copied(),
        (None, Some((width, height, refresh))) => modes
            .iter()
            .filter(|known| known.width == width && known.height == height)
            .filter(|known| refresh == 0 || (known.refresh_mhz - refresh).abs() <= 1000)
            .min_by_key(|known| (known.refresh_mhz - refresh).abs())
            .copied(),
        (None, None) => return Ok(current),
    };
    target
        .map(Some)
        .ok_or("the screen does not offer that mode")
}

impl Veyron {
    /// What the heads look like now.
    fn describe_heads(&self) -> Described {
        let physical = self.output.physical_properties();
        Described {
            name: self.output.name(),
            make: physical.make,
            model: physical.model,
            physical_mm: (physical.size.w, physical.size.h),
            modes: self.screen_modes(),
            current: self.screen_mode(),
        }
    }

    /// Give `bound` the head and its modes, from scratch.
    fn announce_head(dh: &DisplayHandle, bound: &mut Bound, described: &Described) {
        let Some(client) = bound.manager.client() else {
            return;
        };
        let version = bound.manager.version();
        let Ok(head) = client.create_resource::<ZwlrOutputHeadV1, (), Veyron>(dh, version, ())
        else {
            return;
        };
        bound.manager.head(&head);
        head.name(described.name.clone());
        head.description(format!(
            "{} {} ({})",
            described.make, described.model, described.name
        ));
        if described.physical_mm != (0, 0) {
            head.physical_size(described.physical_mm.0, described.physical_mm.1);
        }
        let mut modes = Vec::new();
        let mut current = None;
        for mode in &described.modes {
            let Ok(object) =
                client.create_resource::<ZwlrOutputModeV1, ScreenMode, Veyron>(dh, version, *mode)
            else {
                continue;
            };
            head.mode(&object);
            object.size(mode.width, mode.height);
            object.refresh(mode.refresh_mhz);
            if mode.preferred {
                object.preferred();
            }
            if described
                .current
                .is_some_and(|known| same_mode(&known, mode))
            {
                current = Some(object.clone());
            }
            modes.push(object);
        }
        head.enabled(1);
        if let Some(current) = &current {
            head.current_mode(current);
        }
        head.position(0, 0);
        head.transform(Transform::Normal);
        head.scale(1.0);
        if version >= 2 {
            head.make(described.make.clone());
            head.model(described.model.clone());
        }
        bound.head = Some(head);
        bound.modes = modes;
    }

    /// Tell `bound` its head is gone.
    fn retire_head(bound: &mut Bound) {
        for mode in bound.modes.drain(..) {
            mode.finished();
        }
        if let Some(head) = bound.head.take() {
            head.finished();
        }
    }

    /// Bring every output tool up to date when the screen changed. Called
    /// once per loop iteration.
    pub(super) fn refresh_output_heads(&mut self) {
        if !std::mem::take(&mut self.output_management.dirty) {
            return;
        }
        self.output_management
            .bound
            .retain(|bound| bound.manager.is_alive());
        if self.output_management.bound.is_empty() {
            self.output_management.described = None;
            return;
        }
        let described = self.describe_heads();
        if self.output_management.described.as_ref() == Some(&described) {
            return;
        }
        let dh = self.display_handle.clone();
        let state = &mut self.output_management;
        let only_current = state.described.as_ref().is_some_and(|old| {
            Described {
                current: described.current,
                ..old.clone()
            } == described
        });
        state.serial = state.serial.wrapping_add(1);
        for bound in &mut state.bound {
            if only_current {
                let current = bound.modes.iter().find(|object| {
                    object
                        .data::<ScreenMode>()
                        .zip(described.current.as_ref())
                        .is_some_and(|(mode, current)| same_mode(mode, current))
                });
                if let (Some(head), Some(current)) = (&bound.head, current) {
                    head.current_mode(current);
                }
            } else {
                Self::retire_head(bound);
                Self::announce_head(&dh, bound, &described);
            }
            bound.manager.done(state.serial);
        }
        state.described = Some(described);
    }

    /// Settle a configuration a client applied (`apply`) or tested.
    fn settle_configuration(&mut self, configuration: &ZwlrOutputConfigurationV1, apply: bool) {
        let Some(data) = configuration.data::<Mutex<Configuration>>() else {
            return;
        };
        let (serial, configured, disabled, head) = {
            let Ok(mut state) = data.lock() else {
                return;
            };
            if state.used {
                configuration.post_error(
                    zwlr_output_configuration_v1::Error::AlreadyUsed,
                    "the configuration was already applied or tested",
                );
                return;
            }
            state.used = true;
            (
                state.serial,
                state.configured,
                state.disabled,
                state.head.clone(),
            )
        };
        if serial != self.output_management.serial {
            configuration.cancelled();
            return;
        }
        if !configured {
            configuration.post_error(
                zwlr_output_configuration_v1::Error::UnconfiguredHead,
                "the head was neither enabled nor disabled",
            );
            return;
        }
        if disabled {
            // The only screen cannot go dark.
            configuration.failed();
            return;
        }
        let wish = head
            .as_ref()
            .and_then(|head| head.data::<Mutex<HeadWish>>())
            .and_then(|wish| {
                wish.lock()
                    .ok()
                    .map(|wish| wanted_mode(&wish, &self.screen_modes(), self.screen_mode()))
            });
        let target = match wish {
            Some(Ok(target)) => target,
            Some(Err(reason)) => {
                tracing::info!(reason, "output configuration refused");
                configuration.failed();
                return;
            }
            None => {
                configuration.failed();
                return;
            }
        };
        if !apply {
            configuration.succeeded();
            return;
        }
        match target.map_or(Ok(()), |target| self.set_screen_mode(target)) {
            Ok(()) => configuration.succeeded(),
            Err(error) => {
                tracing::warn!(%error, "output configuration failed");
                configuration.failed();
            }
        }
    }
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for Veyron {
    fn bind(
        state: &mut Self,
        dh: &DisplayHandle,
        _: &Client,
        resource: New<ZwlrOutputManagerV1>,
        _: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        let described = state.describe_heads();
        let mut bound = Bound {
            manager,
            head: None,
            modes: Vec::new(),
        };
        Self::announce_head(dh, &mut bound, &described);
        bound.manager.done(state.output_management.serial);
        state.output_management.bound.push(bound);
        state.output_management.described = Some(described);
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Veyron {
    fn request(
        state: &mut Self,
        _: &Client,
        manager: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                data_init.init(
                    id,
                    Mutex::new(Configuration {
                        serial,
                        ..Configuration::default()
                    }),
                );
            }
            zwlr_output_manager_v1::Request::Stop => {
                if let Some(index) = state
                    .output_management
                    .bound
                    .iter()
                    .position(|bound| &bound.manager == manager)
                {
                    let mut bound = state.output_management.bound.remove(index);
                    Self::retire_head(&mut bound);
                }
                manager.finished();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputHeadV1, ()> for Veyron {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwlrOutputHeadV1,
        _: zwlr_output_head_v1::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        // `release` only.
    }
}

impl Dispatch<ZwlrOutputModeV1, ScreenMode> for Veyron {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ZwlrOutputModeV1,
        _: zwlr_output_mode_v1::Request,
        _: &ScreenMode,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        // `release` only.
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, Mutex<Configuration>> for Veyron {
    fn request(
        state: &mut Self,
        _: &Client,
        configuration: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        data: &Mutex<Configuration>,
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_configuration_v1::Request::EnableHead { id, head: _ } => {
                let object = data_init.init(id, Mutex::new(HeadWish::default()));
                let Ok(mut config) = data.lock() else {
                    return;
                };
                if config.used {
                    configuration.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyUsed,
                        "the configuration was already applied or tested",
                    );
                } else if config.configured {
                    configuration.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyConfiguredHead,
                        "the head was already configured",
                    );
                } else {
                    config.configured = true;
                    config.head = Some(object);
                }
            }
            zwlr_output_configuration_v1::Request::DisableHead { head: _ } => {
                let Ok(mut config) = data.lock() else {
                    return;
                };
                if config.used {
                    configuration.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyUsed,
                        "the configuration was already applied or tested",
                    );
                } else if config.configured {
                    configuration.post_error(
                        zwlr_output_configuration_v1::Error::AlreadyConfiguredHead,
                        "the head was already configured",
                    );
                } else {
                    config.configured = true;
                    config.disabled = true;
                }
            }
            zwlr_output_configuration_v1::Request::Apply => {
                state.settle_configuration(configuration, true);
            }
            zwlr_output_configuration_v1::Request::Test => {
                state.settle_configuration(configuration, false);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, Mutex<HeadWish>> for Veyron {
    fn request(
        _: &mut Self,
        _: &Client,
        head: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        data: &Mutex<HeadWish>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use zwlr_output_configuration_head_v1::{Error, Request};
        let Ok(mut wish) = data.lock() else {
            return;
        };
        let already = |head: &ZwlrOutputConfigurationHeadV1| {
            head.post_error(Error::AlreadySet, "the property was already set");
        };
        match request {
            Request::SetMode { mode } => {
                if wish.mode.is_some() || wish.custom.is_some() {
                    return already(head);
                }
                match mode.data::<ScreenMode>() {
                    Some(mode) => wish.mode = Some(*mode),
                    None => head.post_error(Error::InvalidMode, "not a mode of this head"),
                }
            }
            Request::SetCustomMode {
                width,
                height,
                refresh,
            } => {
                if wish.mode.is_some() || wish.custom.is_some() {
                    return already(head);
                }
                if width <= 0 || height <= 0 || refresh < 0 {
                    return head.post_error(Error::InvalidCustomMode, "the mode is invalid");
                }
                wish.custom = Some((width, height, refresh));
            }
            Request::SetPosition { x, y } => {
                if wish.position.is_some() {
                    return already(head);
                }
                wish.position = Some((x, y));
            }
            Request::SetTransform { transform } => {
                if wish.transform.is_some() {
                    return already(head);
                }
                match transform {
                    WEnum::Value(transform) => wish.transform = Some(transform),
                    WEnum::Unknown(_) => {
                        head.post_error(Error::InvalidTransform, "not a transform");
                    }
                }
            }
            Request::SetScale { scale } => {
                if wish.scale.is_some() {
                    return already(head);
                }
                if scale <= 0.0 {
                    return head.post_error(Error::InvalidScale, "the scale must be positive");
                }
                wish.scale = Some(scale);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODES: [ScreenMode; 3] = [
        ScreenMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 60_000,
            preferred: true,
        },
        ScreenMode {
            width: 1920,
            height: 1080,
            refresh_mhz: 50_000,
            preferred: false,
        },
        ScreenMode {
            width: 1280,
            height: 720,
            refresh_mhz: 60_000,
            preferred: false,
        },
    ];

    #[test]
    fn a_configuration_changes_the_mode_and_nothing_else() {
        let current = Some(MODES[0]);
        let keep = HeadWish {
            position: Some((0, 0)),
            scale: Some(1.0),
            transform: Some(Transform::Normal),
            ..HeadWish::default()
        };
        assert_eq!(wanted_mode(&keep, &MODES, current), Ok(current));

        let listed = HeadWish {
            mode: Some(MODES[2]),
            ..HeadWish::default()
        };
        assert_eq!(wanted_mode(&listed, &MODES, current), Ok(Some(MODES[2])));

        let custom = HeadWish {
            custom: Some((1920, 1080, 50_010)),
            ..HeadWish::default()
        };
        assert_eq!(wanted_mode(&custom, &MODES, current), Ok(Some(MODES[1])));
        let any_rate = HeadWish {
            custom: Some((1280, 720, 0)),
            ..HeadWish::default()
        };
        assert_eq!(wanted_mode(&any_rate, &MODES, current), Ok(Some(MODES[2])));

        for refused in [
            HeadWish {
                custom: Some((800, 600, 60_000)),
                ..HeadWish::default()
            },
            HeadWish {
                scale: Some(2.0),
                ..HeadWish::default()
            },
            HeadWish {
                transform: Some(Transform::_90),
                ..HeadWish::default()
            },
        ] {
            assert!(
                wanted_mode(&refused, &MODES, current).is_err(),
                "{refused:?}"
            );
        }
    }
}
