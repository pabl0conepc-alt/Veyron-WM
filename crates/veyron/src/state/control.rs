//! Control socket handling (`veyronctl`): requests, subscriptions and the
//! reports sent back. Only built with the `ipc` feature; the lite edition has
//! no control socket.

use veyron_core::{Rect, Session};
use veyron_ipc::{
    Change, EventReport, OverviewReport, OverviewTileReport, OverviewWindowReport, Response,
    StateReport, ThemeReport, WindowReport, MAX_LINE_BYTES,
};

use super::{Veyron, OVERVIEW_GAP, OVERVIEW_TILE};
use crate::ipc::Job;
use veyron_core::Action;

impl Veyron {
    /// Handle one control-protocol request on the compositor thread.
    pub fn handle_ipc(&mut self, job: Job) {
        let response = match job.request {
            veyron_ipc::Request::Ping => Response::Pong,
            veyron_ipc::Request::Theme => self.theme_report(),
            veyron_ipc::Request::Outputs => Response::Outputs {
                outputs: vec![self.output_report()],
            },
            veyron_ipc::Request::OutputMode { mode } => self.output_mode_request(&mode),
            veyron_ipc::Request::State => Response::State(self.state_report()),
            veyron_ipc::Request::Overview => Response::Overview(self.overview_report()),
            veyron_ipc::Request::CaptureSession => match self.wm.capture_session().to_toml() {
                Ok(toml) => {
                    let response = Response::Session { toml };
                    match serde_json::to_vec(&response) {
                        Ok(encoded) if encoded.len() < MAX_LINE_BYTES => response,
                        Ok(_) => Response::Error {
                            message: format!(
                                "captured session exceeds the {MAX_LINE_BYTES} byte IPC message limit"
                            ),
                        },
                        Err(error) => Response::Error {
                            message: format!("could not encode captured session: {error}"),
                        },
                    }
                }
                Err(message) => Response::Error { message },
            },
            veyron_ipc::Request::RestoreSession { toml } => match Session::from_toml(&toml) {
                Ok(session) => {
                    self.wm.restore_session(&session);
                    self.sync_layout();
                    self.sync_focus();
                    self.needs_redraw = true;
                    Response::Ok
                }
                Err(message) => Response::Error { message },
            },
            veyron_ipc::Request::Launch { query } => match crate::apps::launch(&query) {
                Ok(entry) => Response::Launched {
                    command: entry.command(),
                    name: entry.name,
                },
                Err(message) => Response::Error { message },
            },
            veyron_ipc::Request::Reload => {
                self.apply_action(Action::ReloadConfig);
                Response::Ok
            }
            veyron_ipc::Request::Quit => {
                self.apply_action(Action::Quit);
                Response::Ok
            }
            veyron_ipc::Request::Subscribe => {
                // The reply channel becomes the subscription.
                self.subscribe(job.reply);
                return;
            }
            veyron_ipc::Request::Action { action }
                if std::env::var_os("VEYRON_DEBUG_INPUT").is_some()
                    && action.starts_with("debug-pointer ") =>
            {
                match self.debug_pointer(&action["debug-pointer ".len()..]) {
                    Ok(()) => Response::Ok,
                    Err(message) => Response::Error { message },
                }
            }
            #[cfg(feature = "larry")]
            veyron_ipc::Request::Action { action }
                if std::env::var_os("VEYRON_DEBUG_INPUT").is_some()
                    && action.starts_with("debug-key ") =>
            {
                match self.debug_key(&action["debug-key ".len()..]) {
                    Ok(()) => Response::Ok,
                    Err(message) => Response::Error { message },
                }
            }
            veyron_ipc::Request::Action { action } => match Action::parse(&action) {
                Ok(action) => {
                    self.apply_action(action);
                    Response::Ok
                }
                Err(error) => Response::Error {
                    message: error.to_string(),
                },
            },
        };
        let _ = job.reply.send(response);
    }

    /// Pointer input sent over IPC, for testing clients by hand or by script
    /// without a mouse. Only enabled when the compositor was started with
    /// `VEYRON_DEBUG_INPUT` set: `move <x> <y>`, `press [button]`,
    /// `release [button]`, `click [button]` (button codes as in
    /// `linux/input-event-codes.h`, default `BTN_LEFT`).
    fn debug_pointer(&mut self, args: &str) -> Result<(), String> {
        use smithay::backend::input::ButtonState;
        const BTN_LEFT: u32 = 0x110;
        let words: Vec<&str> = args.split_whitespace().collect();
        let time = self.start.elapsed().as_millis() as u32;
        let button = |at: usize| -> Result<u32, String> {
            words.get(at).map_or(Ok(BTN_LEFT), |word| {
                word.parse().map_err(|_| format!("bad button: {word}"))
            })
        };
        match words.first().copied() {
            Some("move") => {
                let coordinate = |at: usize| -> Result<f64, String> {
                    words
                        .get(at)
                        .ok_or_else(|| "move needs <x> <y>".to_string())?
                        .parse()
                        .map_err(|_| "move needs numbers".to_string())
                };
                let location = (coordinate(1)?, coordinate(2)?).into();
                self.on_pointer_moved(location, time);
            }
            Some("press") => self.pointer_button(button(1)?, ButtonState::Pressed, time),
            Some("release") => self.pointer_button(button(1)?, ButtonState::Released, time),
            Some("click") => {
                let code = button(1)?;
                self.pointer_button(code, ButtonState::Pressed, time);
                self.pointer_button(code, ButtonState::Released, time);
            }
            _ => return Err("debug-pointer: move <x> <y> | press | release | click".into()),
        }
        self.needs_redraw = true;
        Ok(())
    }

    /// Keys for the Larry sidebar sent over IPC, like [`Self::debug_pointer`]
    /// and only with `VEYRON_DEBUG_INPUT`: `text <s>`, `escape`, `enter`,
    /// `backspace`, `paste <s>`. They take the path a real key takes once
    /// the keyboard filter gave it to the sidebar, so they fail when the
    /// sidebar does not hold the keyboard.
    #[cfg(feature = "larry")]
    fn debug_key(&mut self, args: &str) -> Result<(), String> {
        use super::larry::Tecla;
        let now = std::time::Instant::now();
        let (word, rest) = args.split_once(' ').unwrap_or((args, ""));
        if word == "escape" && !self.larry.quer_teclado() {
            return if !self.lock.is_locked() && self.larry.presa() && self.larry.esc(now) {
                self.needs_redraw = true;
                Ok(())
            } else {
                Err("debug-key: the sidebar is not open".into())
            };
        }
        if self.lock.is_locked() || !self.larry.quer_teclado() {
            return Err("debug-key: the sidebar does not hold the keyboard".into());
        }
        let teclas = match word {
            "text" => rest.chars().map(Tecla::Char).collect(),
            "paste" => vec![Tecla::Colar(rest.to_string())],
            "escape" => vec![Tecla::Esc],
            "enter" => vec![Tecla::Enter],
            "backspace" => vec![Tecla::Backspace],
            _ => return Err("debug-key: text <s> | paste <s> | escape | enter | backspace".into()),
        };
        for tecla in teclas {
            self.larry.tecla(tecla, now);
        }
        self.needs_redraw = true;
        Ok(())
    }

    /// Register a subscriber and send it the current state.
    fn subscribe(&mut self, events: std::sync::mpsc::Sender<Response>) {
        let state = self.state_report();
        let first = EventReport {
            changes: Change::ALL.to_vec(),
            state: state.clone(),
        };
        if events.send(Response::Event(first)).is_ok() {
            self.subscribers.push(events);
            self.published.get_or_insert(state);
        }
    }

    /// Tell subscribers what changed since the last event. Called once per
    /// loop iteration; geometry-only changes (animations) send nothing.
    pub(super) fn publish_events(&mut self) {
        if self.subscribers.is_empty() {
            self.published = None;
            self.theme_unpublished = false;
            return;
        }
        let state = self.state_report();
        let mut changes = self
            .published
            .as_ref()
            .map(|old| Change::between(old, &state))
            .unwrap_or_else(|| Change::ALL.to_vec());
        if std::mem::take(&mut self.theme_unpublished) && !changes.contains(&Change::Theme) {
            changes.push(Change::Theme);
        }
        self.published = Some(state.clone());
        if changes.is_empty() {
            return;
        }
        let event = Response::Event(EventReport { changes, state });
        // A closed connection drops its receiver, which ends the subscription.
        self.subscribers
            .retain(|subscriber| subscriber.send(event.clone()).is_ok());
    }

    fn state_report(&self) -> StateReport {
        let snapshot = self.wm.snapshot();
        StateReport {
            workspace: snapshot.workspace.clone(),
            workspace_index: snapshot.workspace_index,
            workspace_count: snapshot.workspace_count,
            workspace_position: [snapshot.workspace_position.x, snapshot.workspace_position.y],
            layout: snapshot.layout.to_string(),
            gap: snapshot.gap,
            windows: snapshot
                .placements
                .iter()
                .map(|placement| {
                    let window = self.wm.window(placement.window);
                    WindowReport {
                        id: placement.window.0,
                        rect: [
                            placement.rect.x,
                            placement.rect.y,
                            placement.rect.w,
                            placement.rect.h,
                        ],
                        floating: placement.floating,
                        fullscreen: placement.fullscreen,
                        app_id: window
                            .map(|window| window.app_id().to_string())
                            .unwrap_or_default(),
                        title: window
                            .map(|window| window.title().to_string())
                            .unwrap_or_default(),
                        opacity: placement.opacity,
                        pinned: self.wm.is_pinned(placement.window),
                        maximized: self.wm.is_maximized(placement.window),
                        marks: self
                            .wm
                            .marks_of(placement.window)
                            .into_iter()
                            .map(str::to_string)
                            .collect(),
                    }
                })
                .collect(),
            focused: snapshot.focused.map(|id| id.0),
            scroll: snapshot.scroll,
            #[cfg(feature = "larry")]
            larry: Some(self.larry.modo_nome().to_string()),
            #[cfg(not(feature = "larry"))]
            larry: None,
            #[cfg(feature = "larry")]
            pet: Some(self.larry.pet_nome().to_string()),
            #[cfg(not(feature = "larry"))]
            pet: None,
        }
    }

    fn overview_report(&self) -> OverviewReport {
        let overview = self.wm.overview(OVERVIEW_TILE, OVERVIEW_GAP);
        let rect = |rect: Rect| [rect.x, rect.y, rect.w, rect.h];
        OverviewReport {
            bounds: rect(overview.bounds),
            viewport: rect(overview.viewport),
            tiles: overview
                .tiles
                .iter()
                .map(|tile| OverviewTileReport {
                    workspace: tile.workspace.clone(),
                    index: tile.index,
                    position: [tile.position.x, tile.position.y],
                    active: tile.active,
                    rect: rect(tile.rect),
                    windows: tile
                        .windows
                        .iter()
                        .map(|window| OverviewWindowReport {
                            id: window.window,
                            rect: rect(window.rect),
                            floating: window.floating,
                        })
                        .collect(),
                })
                .collect(),
        }
    }

    fn output_report(&self) -> veyron_ipc::OutputReport {
        let report = |mode: crate::drm::ScreenMode| veyron_ipc::ModeReport {
            width: mode.width,
            height: mode.height,
            refresh_mhz: mode.refresh_mhz,
            preferred: mode.preferred,
        };
        let modes = self.screen_modes();
        // The current mode carries its own preferred flag from the list.
        let current = self.screen_mode().map(|current| {
            modes
                .iter()
                .find(|mode| {
                    (mode.width, mode.height, mode.refresh_mhz)
                        == (current.width, current.height, current.refresh_mhz)
                })
                .copied()
                .unwrap_or(current)
        });
        let physical = self.output.physical_properties();
        veyron_ipc::OutputReport {
            name: self.output.name(),
            make: physical.make,
            model: physical.model,
            physical_mm: [physical.size.w, physical.size.h],
            current: current.map(report),
            modes: modes.into_iter().map(report).collect(),
            switchable: matches!(self.backend, super::Backend::Drm(_)),
        }
    }

    fn output_mode_request(&mut self, text: &str) -> Response {
        let modes = self.screen_modes();
        let target = if text.trim() == "auto" {
            modes
                .iter()
                .find(|mode| mode.preferred)
                .or(modes.first())
                .copied()
        } else {
            let Some(wish) = veyron_core::config::ModeWish::parse(text) else {
                return Response::Error {
                    message: format!("not a mode: {text:?} (WIDTHxHEIGHT[@HZ] or auto)"),
                };
            };
            let sizes: Vec<(i32, i32, i32)> = modes
                .iter()
                .map(|mode| (mode.width, mode.height, mode.refresh_mhz))
                .collect();
            wish.pick(&sizes).map(|index| modes[index])
        };
        let Some(target) = target else {
            return Response::Error {
                message: format!("the screen does not offer {text}"),
            };
        };
        match self.set_screen_mode(target) {
            Ok(()) => Response::Ok,
            Err(message) => Response::Error { message },
        }
    }

    fn theme_report(&self) -> Response {
        let theme = &self.wm.config().theme;
        Response::Theme(ThemeReport {
            mode: theme.mode.as_str().to_string(),
            seed: theme.seed.clone(),
            variant: theme.variant.clone(),
            colors: self
                .palette
                .roles
                .iter()
                .map(|(role, hex)| ((*role).to_string(), hex.clone()))
                .collect(),
            export_dir: veyron_core::theme::export_dir()
                .filter(|_| theme.export)
                .map(|dir| dir.display().to_string()),
        })
    }
}
