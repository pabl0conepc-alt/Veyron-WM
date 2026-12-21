//! The glass shell's control centre: a glass panel under its button in the
//! menu bar. Toggles for Wi-Fi (NetworkManager), Bluetooth (when there is
//! an adapter), do not disturb and the dark theme; sliders for the screen
//! (through logind, no root needed) and the sound; the music playing; and
//! a row of Veryon's own buttons (the next layout, the wallpaper, lock, the
//! settings).
//!
//! In the Fluent shell the same panel opens over the taskbar's tray with
//! its own look: a grid of buttons, the sliders and a footer with the
//! battery, the lock and the settings.
//!
//! Reading and changing the system runs on one worker thread: requests
//! that pile up while one runs become one (a slider dragged fast sends only
//! its last value), and the panel only shows answers.

use std::{
    path::PathBuf,
    sync::mpsc::{channel, Receiver, Sender, TryRecvError},
    time::Instant,
};

use veryon_core::AudioBackend;

use super::super::menu::Colors;
use super::super::orb::feeds::{Control as MediaControl, Feeds};
use super::super::orb::{fill_in, Cached};
use super::{glass_panel_over, paint_through, Through, SHADOW};
use crate::ui::kit::{self, fill_rounded, Interaction, Rect};
use crate::ui::tokens::{mix, radius, with_alpha, Elevation, Ink};
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

/// The panel's inner width, its padding and the space between tiles.
pub const WIDTH: i32 = 344;
const PAD: i32 = 12;
const GAP: i32 = 10;
const TILE_H: i32 = 58;
const SLIDER_H: i32 = 66;
const MEDIA_H: i32 = 66;
const BUTTON_H: i32 = 74;
const RADIUS: f32 = 16.0;

/// Fluent's panel: its width, the room for its shadow, padding, gaps,
/// a grid button and its name under it, a slider row and the footer.
pub const FLUENT_WIDTH: i32 = 360;
pub const FLUENT_MARGIN: i32 = 28;
const F_PAD: i32 = 20;
const F_GAP: i32 = 12;
const F_TILE: i32 = 48;
const F_LABEL: i32 = 28;
const F_SLIDER: i32 = 40;
const F_FOOTER: i32 = 56;
const F_ICON_BUTTON: i32 = 36;
/// Room at each end of a Fluent slider: the icon and the number.
const F_SLIDER_END: i32 = 44;

/// What the system says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// `None`: no NetworkManager.
    pub wifi: Option<bool>,
    /// The connection in use.
    pub network: Option<String>,
    /// `None`: no Bluetooth adapter.
    pub bluetooth: Option<bool>,
    /// The screen's brightness (0–1); `None`: no backlight.
    pub brightness: Option<f64>,
    /// The sound's level in percent and whether it is muted.
    pub volume: Option<(u32, bool)>,
}

#[derive(Debug, Clone, PartialEq)]
enum Job {
    Read,
    Wifi(bool),
    Bluetooth(bool),
    Brightness(f64),
    Volume(u32),
    Mute,
}

/// Where a press landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Tile(Toggle),
    Brightness,
    Volume,
    Mute,
    Media(MediaControl),
    Button(Button),
    /// The "›" at the right end of the Wi-Fi and Bluetooth tiles: opens
    /// the list of networks or devices.
    More(Toggle),
}

/// The width at the right end of the Wi-Fi and Bluetooth tiles that opens
/// their list instead of switching them.
const MORE_W: i32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    Wifi,
    Bluetooth,
    Quiet,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Layout,
    Wallpaper,
    Lock,
    Settings,
}

const BUTTONS: [Button; 4] = [
    Button::Layout,
    Button::Wallpaper,
    Button::Lock,
    Button::Settings,
];

/// What the panel asks the compositor to do.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlOutput {
    /// Do not disturb on or off.
    Quiet(bool),
    /// Switch between the dark and the light theme.
    Dark,
    Button(Button),
    /// Open the networks (`Toggle::Wifi`) or devices (`Toggle::Bluetooth`).
    Open(Toggle),
}

#[derive(Debug)]
pub struct ControlCentre {
    pub open: bool,
    status: Status,
    jobs: Option<Sender<Job>>,
    answers: Option<Receiver<Status>>,
    backend: AudioBackend,
    max_volume: u32,
    pub feeds: Feeds,
    pub quiet: bool,
    pub dark: bool,
    /// The slider being dragged and its value as shown.
    dragging: Option<(Target, f64)>,
    held: Option<Target>,
    hover: Option<Target>,
    background: Option<Cached>,
    /// The layout the background was drawn for.
    drawn_for: Vec<(Target, (i32, i32, i32, i32))>,
    /// Fluent's look and layout.
    pub fluent: bool,
    /// The battery's charge and whether it charges, for Fluent's footer.
    pub battery: Option<(u8, bool)>,
}

impl Default for ControlCentre {
    fn default() -> Self {
        Self {
            open: false,
            status: Status::default(),
            jobs: None,
            answers: None,
            backend: AudioBackend::Auto,
            max_volume: 150,
            feeds: Feeds::default(),
            quiet: false,
            dark: true,
            dragging: None,
            held: None,
            hover: None,
            background: None,
            drawn_for: Vec::new(),
            fluent: false,
            battery: None,
        }
    }
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = crate::state::child_command(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn backlight() -> Option<PathBuf> {
    std::fs::read_dir("/sys/class/backlight")
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .next()
}

fn bluetooth_switches() -> Vec<PathBuf> {
    std::fs::read_dir("/sys/class/rfkill")
        .map(|dir| {
            dir.flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    std::fs::read_to_string(path.join("type"))
                        .is_ok_and(|kind| kind.trim() == "bluetooth")
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `nmcli -t -f NAME,TYPE con show --active`: the first connection that is
/// not the loopback or a bridge.
pub fn parse_connection(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.rsplit_once(':'))
        .find(|(_, kind)| !matches!(*kind, "loopback" | "bridge" | "tun"))
        .map(|(name, _)| name.replace("\\:", ":"))
}

fn read(backend: AudioBackend) -> Status {
    let wifi = run("nmcli", &["-t", "-f", "WIFI", "g"]).map(|text| text.trim() == "enabled");
    let network = run(
        "nmcli",
        &["-t", "-f", "NAME,TYPE", "con", "show", "--active"],
    )
    .and_then(|text| parse_connection(&text));
    let switches = bluetooth_switches();
    let bluetooth = (!switches.is_empty()).then(|| {
        switches.iter().any(|path| {
            std::fs::read_to_string(path.join("soft")).is_ok_and(|soft| soft.trim() == "0")
        })
    });
    let brightness = backlight().and_then(|path| {
        let value = std::fs::read_to_string(path.join("brightness")).ok()?;
        let max = std::fs::read_to_string(path.join("max_brightness")).ok()?;
        let (value, max) = (
            value.trim().parse::<f64>().ok()?,
            max.trim().parse::<f64>().ok()?,
        );
        (max > 0.0).then(|| (value / max).clamp(0.0, 1.0))
    });
    let volume =
        super::super::osd::read_volume(backend).map(|reading| (reading.percent, reading.muted));
    Status {
        wifi,
        network,
        bluetooth,
        brightness,
        volume,
    }
}

fn apply(job: &Job, backend: AudioBackend) {
    match job {
        Job::Read => {}
        Job::Wifi(on) => {
            run("nmcli", &["radio", "wifi", if *on { "on" } else { "off" }]);
        }
        Job::Bluetooth(on) => {
            run(
                "rfkill",
                &[if *on { "unblock" } else { "block" }, "bluetooth"],
            );
        }
        Job::Brightness(level) => {
            let Some(path) = backlight() else {
                return;
            };
            let Some(max) = std::fs::read_to_string(path.join("max_brightness"))
                .ok()
                .and_then(|max| max.trim().parse::<f64>().ok())
            else {
                return;
            };
            // Never all the way dark: the screen must stay readable.
            let value = (level.clamp(0.02, 1.0) * max).round() as u32;
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            run(
                "busctl",
                &[
                    "call",
                    "org.freedesktop.login1",
                    "/org/freedesktop/login1/session/auto",
                    "org.freedesktop.login1.Session",
                    "SetBrightness",
                    "ssu",
                    "backlight",
                    &name,
                    &value.to_string(),
                ],
            );
        }
        Job::Volume(level) => super::super::osd::set_volume(backend, Some(*level), false),
        Job::Mute => super::super::osd::set_volume(backend, None, true),
    }
}

impl ControlCentre {
    pub fn set_audio(&mut self, backend: AudioBackend, max: u32) {
        self.backend = backend;
        self.max_volume = max;
    }

    fn send(&mut self, job: Job) {
        if cfg!(test) {
            return;
        }
        if self.jobs.is_none() {
            let (jobs, inbox) = channel::<Job>();
            let (outbox, answers) = channel();
            let backend = self.backend;
            let spawned = std::thread::Builder::new()
                .name("veryon-control".into())
                .spawn(move || {
                    while let Ok(first) = inbox.recv() {
                        // Keep only the last request of each kind.
                        let mut batch = vec![first];
                        batch.extend(inbox.try_iter());
                        let mut last: Vec<Job> = Vec::new();
                        for job in batch.into_iter().rev() {
                            let same = |other: &Job| {
                                std::mem::discriminant(other) == std::mem::discriminant(&job)
                            };
                            if job == Job::Mute || !last.iter().any(same) {
                                last.push(job);
                            }
                        }
                        for job in last.iter().rev() {
                            apply(job, backend);
                        }
                        if outbox.send(read(backend)).is_err() {
                            break;
                        }
                    }
                });
            if spawned.is_err() {
                return;
            }
            self.jobs = Some(jobs);
            self.answers = Some(answers);
        }
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(job);
        }
    }

    pub fn set_open(&mut self, open: bool, now: Instant) {
        if open == self.open {
            return;
        }
        self.open = open;
        self.held = None;
        self.dragging = None;
        self.hover = None;
        if open {
            self.send(Job::Read);
            self.feeds.ask(now, true, false);
        }
    }

    /// Take the answers. Returns whether the panel changed.
    pub fn receive(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if let Some(answers) = &self.answers {
            loop {
                match answers.try_recv() {
                    Ok(status) => {
                        if status != self.status {
                            // The layout changes with what exists.
                            if (
                                status.bluetooth.is_some(),
                                status.wifi.is_some(),
                                status.brightness.is_some(),
                            ) != (
                                self.status.bluetooth.is_some(),
                                self.status.wifi.is_some(),
                                self.status.brightness.is_some(),
                            ) {
                                self.background = None;
                            }
                            self.status = status;
                            changed = true;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        self.jobs = None;
                        self.answers = None;
                        break;
                    }
                }
            }
        }
        if self.open {
            self.feeds.ask(now, true, false);
            let had = self.feeds.media.is_some();
            if self.feeds.receive() {
                if had != self.feeds.media.is_some() {
                    self.background = None;
                }
                changed = true;
            }
        }
        changed
    }

    fn toggles(&self) -> Vec<Toggle> {
        let mut toggles = Vec::new();
        if self.status.wifi.is_some() || cfg!(test) {
            toggles.push(Toggle::Wifi);
        }
        if self.status.bluetooth.is_some() {
            toggles.push(Toggle::Bluetooth);
        }
        toggles.push(Toggle::Quiet);
        toggles.push(Toggle::Dark);
        toggles
    }

    /// Every part of the panel and its box, relative to the panel's inner
    /// top-left corner.
    fn layout(&self) -> Vec<(Target, (i32, i32, i32, i32))> {
        if self.fluent {
            return self.fluent_layout();
        }
        let column = (WIDTH - 2 * PAD - GAP) / 2;
        let mut parts = Vec::new();
        let mut y = PAD;
        for (index, toggle) in self.toggles().into_iter().enumerate() {
            let x = PAD + (index as i32 % 2) * (column + GAP);
            parts.push((Target::Tile(toggle), (x, y, column, TILE_H)));
            if index % 2 == 1 {
                y += TILE_H + GAP;
            }
        }
        if self.toggles().len() % 2 == 1 {
            y += TILE_H + GAP;
        }
        let full = WIDTH - 2 * PAD;
        if self.status.brightness.is_some() {
            parts.push((Target::Brightness, (PAD, y, full, SLIDER_H)));
            y += SLIDER_H + GAP;
        }
        parts.push((Target::Volume, (PAD, y, full, SLIDER_H)));
        y += SLIDER_H + GAP;
        if self.feeds.media.is_some() {
            for (slot, control) in [
                MediaControl::Previous,
                MediaControl::PlayPause,
                MediaControl::Next,
            ]
            .into_iter()
            .enumerate()
            {
                let cx = PAD + full - 3 * 40 + slot as i32 * 40;
                parts.push((Target::Media(control), (cx, y + (MEDIA_H - 36) / 2, 36, 36)));
            }
            y += MEDIA_H + GAP;
        }
        let button_w = (full - 3 * GAP) / 4;
        for (index, button) in BUTTONS.into_iter().enumerate() {
            let x = PAD + index as i32 * (button_w + GAP);
            parts.push((Target::Button(button), (x, y, button_w, BUTTON_H)));
        }
        parts
    }

    /// Fluent: the toggles and the layout and wallpaper buttons in a grid
    /// of three, the sliders, the music, and the footer's buttons.
    fn fluent_layout(&self) -> Vec<(Target, (i32, i32, i32, i32))> {
        let full = FLUENT_WIDTH - 2 * F_PAD;
        let column = (full - 2 * F_GAP) / 3;
        let pitch = F_TILE + F_LABEL + 6;
        let mut grid: Vec<Target> = self.toggles().into_iter().map(Target::Tile).collect();
        grid.push(Target::Button(Button::Layout));
        grid.push(Target::Button(Button::Wallpaper));
        let mut parts = Vec::new();
        for (index, target) in grid.iter().enumerate() {
            let x = F_PAD + (index as i32 % 3) * (column + F_GAP);
            let y = F_PAD + (index as i32 / 3) * pitch;
            parts.push((*target, (x, y, column, F_TILE + F_LABEL)));
        }
        let rows = grid.len().div_ceil(3) as i32;
        let mut y = F_PAD + rows * pitch - 6 + 10;
        if self.status.brightness.is_some() {
            parts.push((Target::Brightness, (F_PAD, y, full, F_SLIDER)));
            y += F_SLIDER + 4;
        }
        parts.push((Target::Volume, (F_PAD, y, full, F_SLIDER)));
        y += F_SLIDER + F_GAP;
        if self.feeds.media.is_some() {
            for (slot, control) in [
                MediaControl::Previous,
                MediaControl::PlayPause,
                MediaControl::Next,
            ]
            .into_iter()
            .enumerate()
            {
                let x = F_PAD + full - 8 - 3 * 40 + slot as i32 * 40;
                parts.push((Target::Media(control), (x, y + (MEDIA_H - 36) / 2, 36, 36)));
            }
            y += MEDIA_H + F_GAP;
        }
        // The footer, under a line: its buttons at the right end.
        let footer = y + 4;
        for (slot, button) in [Button::Settings, Button::Lock].into_iter().enumerate() {
            let x = FLUENT_WIDTH - F_PAD + 6 - (slot as i32 + 1) * (F_ICON_BUTTON + 6);
            let y = footer + (F_FOOTER - F_ICON_BUTTON) / 2;
            parts.push((Target::Button(button), (x, y, F_ICON_BUTTON, F_ICON_BUTTON)));
        }
        parts
    }

    /// Where Fluent's footer starts.
    fn fluent_footer(&self) -> i32 {
        let (_, h) = self.size();
        h - F_FOOTER
    }

    /// The panel's inner size.
    pub fn size(&self) -> (i32, i32) {
        if self.fluent {
            let bottom = self
                .layout()
                .iter()
                .filter(|(target, _)| matches!(target, Target::Button(Button::Lock)))
                .map(|(_, (_, y, _, h))| y + h)
                .max()
                .unwrap_or(0);
            return (FLUENT_WIDTH, bottom + (F_FOOTER - F_ICON_BUTTON) / 2);
        }
        let bottom = self
            .layout()
            .iter()
            .map(|(_, (_, y, _, h))| y + h)
            .max()
            .unwrap_or(0);
        (WIDTH, bottom + PAD)
    }

    fn media_box(&self) -> Option<(i32, i32, i32, i32)> {
        let (pad, width) = if self.fluent {
            (F_PAD, FLUENT_WIDTH)
        } else {
            (PAD, WIDTH)
        };
        let full = width - 2 * pad;
        self.layout().iter().find_map(|(target, (_, y, _, _))| {
            matches!(target, Target::Media(MediaControl::Previous)).then_some((
                pad,
                *y - (MEDIA_H - 36) / 2,
                full,
                MEDIA_H,
            ))
        })
    }

    /// The part at `point`, relative to the panel's inner top-left corner.
    pub fn target_at(&self, (x, y): (f64, f64)) -> Option<Target> {
        let (x, y) = (x as i32, y as i32);
        self.layout()
            .into_iter()
            .find(|(_, (bx, by, bw, bh))| x >= *bx && x < bx + bw && y >= *by && y < by + bh)
            .map(|(target, (bx, by, bw, bh))| match target {
                Target::Tile(toggle @ (Toggle::Wifi | Toggle::Bluetooth))
                    if x >= bx + bw - MORE_W && (!self.fluent || y < by + F_TILE) =>
                {
                    Target::More(toggle)
                }
                // The speaker at the left end of the sound slider mutes.
                Target::Volume if self.fluent && x < bx + F_SLIDER_END - 6 => Target::Mute,
                Target::Volume if !self.fluent && x < bx + 40 && y > by + bh / 2 - 6 => {
                    Target::Mute
                }
                other => other,
            })
    }

    fn slider_value(&self, target: Target, x: f64) -> Option<f64> {
        let (_, (bx, _, bw, _)) = *self.layout().iter().find(|(part, _)| *part == target)?;
        let (from, to) = if self.fluent {
            (
                f64::from(bx + F_SLIDER_END),
                f64::from(bx + bw - F_SLIDER_END),
            )
        } else {
            (f64::from(bx + 40), f64::from(bx + bw - 16))
        };
        Some(((x - from) / (to - from)).clamp(0.0, 1.0))
    }

    fn drag_to(&mut self, target: Target, x: f64) {
        let Some(value) = self.slider_value(target, x) else {
            return;
        };
        self.dragging = Some((target, value));
        match target {
            Target::Brightness => self.send(Job::Brightness(value)),
            Target::Volume => {
                let level = (value * 100.0).round() as u32;
                self.send(Job::Volume(level.min(self.max_volume)));
            }
            _ => {}
        }
    }

    /// A press at `point` (inner coordinates). Returns whether anything
    /// changed.
    pub fn press(&mut self, point: (f64, f64)) -> bool {
        let Some(target) = self.target_at(point) else {
            return false;
        };
        self.held = Some(target);
        if matches!(target, Target::Brightness | Target::Volume) {
            self.drag_to(target, point.0);
        }
        true
    }

    pub fn pointer_moved(&mut self, point: (f64, f64)) -> bool {
        if let Some((target, _)) = self.dragging {
            self.drag_to(target, point.0);
            return true;
        }
        let hover = self.target_at(point);
        if hover != self.hover {
            self.hover = hover;
            return true;
        }
        false
    }

    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    pub fn release(&mut self, point: (f64, f64)) -> Option<ControlOutput> {
        let held = self.held.take()?;
        if let Some((target, value)) = self.dragging.take() {
            // Show the value let go of until the system answers.
            match target {
                Target::Brightness => self.status.brightness = Some(value),
                Target::Volume => {
                    let level = ((value * 100.0).round() as u32).min(self.max_volume);
                    self.status.volume = Some((level, false));
                }
                _ => {}
            }
            return None;
        }
        if self.target_at(point) != Some(held) {
            return None;
        }
        match held {
            Target::Tile(Toggle::Wifi) => {
                let on = !self.status.wifi.unwrap_or(false);
                self.status.wifi = Some(on);
                self.send(Job::Wifi(on));
                None
            }
            Target::Tile(Toggle::Bluetooth) => {
                let on = !self.status.bluetooth.unwrap_or(false);
                self.status.bluetooth = Some(on);
                self.send(Job::Bluetooth(on));
                None
            }
            Target::Tile(Toggle::Quiet) => {
                self.quiet = !self.quiet;
                Some(ControlOutput::Quiet(self.quiet))
            }
            Target::Tile(Toggle::Dark) => {
                self.dark = !self.dark;
                Some(ControlOutput::Dark)
            }
            Target::Mute => {
                if let Some((level, muted)) = self.status.volume {
                    self.status.volume = Some((level, !muted));
                }
                self.send(Job::Mute);
                None
            }
            Target::Media(control) => {
                self.feeds.control(control);
                None
            }
            Target::Button(button) => Some(ControlOutput::Button(button)),
            Target::More(toggle) => Some(ControlOutput::Open(toggle)),
            Target::Brightness | Target::Volume => None,
        }
    }

    /// The wallpaper changed: the glass is drawn again.
    pub fn forget(&mut self) {
        self.background = None;
    }

    /// Draw the panel (with its shadow margin), over the frosted wallpaper
    /// when there is one.
    pub fn draw(&mut self, colors: &Colors, through: Option<Through>) -> Canvas {
        let (w, h) = self.size();
        let layout = self.layout();
        if self.drawn_for != layout {
            self.background = None;
        }
        let background = self.background.get_or_insert_with(|| {
            let mut canvas = Canvas::new(w + 2 * SHADOW, h + 2 * SHADOW);
            let (x0, y0) = (SHADOW as f32, SHADOW as f32);
            glass_panel_over(
                &mut canvas,
                (x0, y0, x0 + w as f32, y0 + h as f32),
                RADIUS + 4.0,
                colors,
                through,
                false,
            );
            // The tiles' own lighter glass.
            let mut tile = colors.text;
            tile[3] = 0.07;
            for (target, (bx, by, bw, bh)) in &layout {
                if matches!(target, Target::Media(_)) {
                    continue;
                }
                let (a, b) = ((SHADOW + bx) as f32, (SHADOW + by) as f32);
                let (c, d) = (a + *bw as f32, b + *bh as f32);
                fill_in(&mut canvas, (a, b, c, d), tile, |px, py| {
                    0.5 - rounded_rect(px, py, a, b, c, d, RADIUS - 4.0)
                });
            }
            Cached(canvas)
        });
        self.drawn_for = layout.clone();
        let mut canvas = background.copy();
        let Some(font) = font() else {
            return canvas;
        };
        if let Some((bx, by, bw, bh)) = self.media_box() {
            let mut tile = colors.text;
            tile[3] = 0.07;
            let (a, b) = ((SHADOW + bx) as f32, (SHADOW + by) as f32);
            let (c, d) = (a + bw as f32, b + bh as f32);
            fill_in(&mut canvas, (a, b, c, d), tile, |px, py| {
                0.5 - rounded_rect(px, py, a, b, c, d, RADIUS - 4.0)
            });
        }
        let body = &font.faces[0];
        let label = font.label();
        let pt = super::pt();
        let s = SHADOW;
        for (target, (bx, by, bw, bh)) in &layout {
            let (x, y) = (s + bx, s + by);
            let hovered = self.hover == Some(*target);
            match target {
                Target::Tile(toggle) => {
                    let (on, name, sub) = match toggle {
                        Toggle::Wifi => (
                            self.status.wifi.unwrap_or(false),
                            "Wi-Fi".to_string(),
                            match (self.status.wifi, &self.status.network) {
                                (Some(false), _) => {
                                    if pt { "Desligado" } else { "Off" }.to_string()
                                }
                                (_, Some(network)) => network.clone(),
                                _ => if pt { "Sem rede" } else { "Not connected" }.to_string(),
                            },
                        ),
                        Toggle::Bluetooth => (
                            self.status.bluetooth.unwrap_or(false),
                            "Bluetooth".to_string(),
                            if self.status.bluetooth == Some(true) {
                                if pt {
                                    "Ligado"
                                } else {
                                    "On"
                                }
                            } else if pt {
                                "Desligado"
                            } else {
                                "Off"
                            }
                            .to_string(),
                        ),
                        Toggle::Quiet => (
                            self.quiet,
                            if pt {
                                "Não perturbe"
                            } else {
                                "Do not disturb"
                            }
                            .to_string(),
                            if self.quiet {
                                if pt {
                                    "Ligado"
                                } else {
                                    "On"
                                }
                            } else if pt {
                                "Desligado"
                            } else {
                                "Off"
                            }
                            .to_string(),
                        ),
                        Toggle::Dark => (
                            self.dark,
                            if pt { "Modo escuro" } else { "Dark mode" }.to_string(),
                            if self.dark {
                                if pt {
                                    "Ligado"
                                } else {
                                    "On"
                                }
                            } else if pt {
                                "Desligado"
                            } else {
                                "Off"
                            }
                            .to_string(),
                        ),
                    };
                    if hovered {
                        hover(&mut canvas, (x, y, *bw, *bh), colors);
                    }
                    let (cx, cy) = ((x + 10 + 16) as f32, (y + bh / 2) as f32);
                    let disc = if on {
                        colors.accent
                    } else {
                        faint(colors, 0.14)
                    };
                    fill_in(
                        &mut canvas,
                        (cx - 17.0, cy - 17.0, cx + 17.0, cy + 17.0),
                        disc,
                        |px, py| 0.5 - ((px - cx).hypot(py - cy) - 16.0),
                    );
                    let ink = if on { colors.on_accent } else { colors.text };
                    toggle_icon(&mut canvas, *toggle, cx, cy, ink);
                    let text_x = x + 10 + 32 + 10;
                    let mut room = bw - (text_x - x) - 8;
                    if matches!(toggle, Toggle::Wifi | Toggle::Bluetooth) {
                        room -= MORE_W - 8;
                        let (mx, my) = ((x + bw - MORE_W / 2 - 2) as f32, (y + bh / 2) as f32);
                        if self.hover == Some(Target::More(*toggle)) {
                            canvas.disc(mx, my, 13.0, faint(colors, 0.12));
                        }
                        chevron(&mut canvas, mx, my, colors.muted);
                    }
                    let name = ellipsize(label, &name, room);
                    canvas.text(
                        label,
                        &name,
                        text_x,
                        y + bh / 2 - 3,
                        colors.text,
                        font.coverage,
                    );
                    let sub = ellipsize(body, &sub, room);
                    canvas.text(
                        body,
                        &sub,
                        text_x,
                        y + bh / 2 + body.ascent + 1,
                        colors.muted,
                        font.coverage,
                    );
                }
                Target::Brightness | Target::Volume => {
                    let (name, value) = if *target == Target::Brightness {
                        (
                            if pt { "Tela" } else { "Display" },
                            self.status.brightness.unwrap_or(0.0),
                        )
                    } else {
                        (
                            if pt { "Som" } else { "Sound" },
                            self.status.volume.map_or(0.0, |(level, muted)| {
                                if muted {
                                    0.0
                                } else {
                                    f64::from(level) / 100.0
                                }
                            }),
                        )
                    };
                    let value = match self.dragging {
                        Some((dragged, value)) if dragged == *target => value,
                        _ => value,
                    }
                    .clamp(0.0, 1.0);
                    canvas.text(
                        label,
                        name,
                        x + 12,
                        y + 8 + label.ascent,
                        colors.text,
                        font.coverage,
                    );
                    // The track, the fill and the knob.
                    let ty = (y + bh - 22) as f32;
                    let (t0, t1) = ((x + 40) as f32, (x + bw - 16) as f32);
                    let track = faint(colors, 0.16);
                    fill_in(
                        &mut canvas,
                        (t0 - 12.0, ty - 12.0, t1 + 12.0, ty + 12.0),
                        track,
                        |px, py| {
                            0.5 - rounded_rect(
                                px,
                                py,
                                t0 - 10.0,
                                ty - 10.0,
                                t1 + 10.0,
                                ty + 10.0,
                                10.0,
                            )
                        },
                    );
                    let to = t0 + (t1 - t0) * value as f32;
                    fill_in(
                        &mut canvas,
                        (t0 - 12.0, ty - 12.0, to + 12.0, ty + 12.0),
                        colors.text,
                        |px, py| {
                            0.5 - rounded_rect(
                                px,
                                py,
                                t0 - 10.0,
                                ty - 10.0,
                                to + 10.0,
                                ty + 10.0,
                                10.0,
                            )
                        },
                    );
                    let icon_ink = if value > 0.04 {
                        colors.background
                    } else {
                        colors.text
                    };
                    let mut icon_ink = icon_ink;
                    icon_ink[3] = 1.0;
                    if *target == Target::Brightness {
                        sun(&mut canvas, t0, ty, icon_ink);
                    } else {
                        let muted = self.status.volume.is_some_and(|(_, muted)| muted);
                        speaker(&mut canvas, t0, ty, muted, icon_ink);
                    }
                }
                Target::Media(control) => {
                    let playing = self.feeds.media.as_ref().is_some_and(|media| media.playing);
                    let (cx, cy) = ((x + bw / 2) as f32, (y + bh / 2) as f32);
                    if hovered {
                        fill_in(
                            &mut canvas,
                            (cx - 19.0, cy - 19.0, cx + 19.0, cy + 19.0),
                            faint(colors, 0.12),
                            |px, py| 0.5 - ((px - cx).hypot(py - cy) - 18.0),
                        );
                    }
                    super::super::orb::media_glyph(
                        &mut canvas,
                        *control,
                        playing,
                        cx,
                        cy,
                        colors.text,
                    );
                }
                Target::Button(button) => {
                    if hovered {
                        hover(&mut canvas, (x, y, *bw, *bh), colors);
                    }
                    let (cx, cy) = ((x + bw / 2) as f32, (y + 26) as f32);
                    button_icon(&mut canvas, *button, cx, cy, colors.text);
                    let name = match button {
                        Button::Layout => "Layout",
                        Button::Wallpaper => {
                            if pt {
                                "Fundo"
                            } else {
                                "Wallpaper"
                            }
                        }
                        Button::Lock => {
                            if pt {
                                "Bloquear"
                            } else {
                                "Lock"
                            }
                        }
                        Button::Settings => {
                            if pt {
                                "Ajustes"
                            } else {
                                "Settings"
                            }
                        }
                    };
                    let name = ellipsize(body, name, *bw - 6);
                    let nx = x + (bw - body.measure(&name)) / 2;
                    canvas.text(body, &name, nx, y + bh - 12, colors.muted, font.coverage);
                }
                // Drawn with their tile.
                Target::Mute | Target::More(_) => {}
            }
        }
        // The music playing: its words left of the buttons.
        if let (Some(media), Some((bx, by, _, bh))) = (&self.feeds.media, self.media_box()) {
            let (x, y) = (s + bx, s + by);
            let room = WIDTH - 2 * PAD - 3 * 40 - 24;
            let title = ellipsize(label, &media.title, room);
            canvas.text(
                label,
                &title,
                x + 12,
                y + bh / 2 - 3,
                colors.text,
                font.coverage,
            );
            let artist = ellipsize(body, &media.artist, room);
            canvas.text(
                body,
                &artist,
                x + 12,
                y + bh / 2 + body.ascent + 1,
                colors.muted,
                font.coverage,
            );
        }
        canvas
    }
}

impl ControlCentre {
    fn state(&self, target: Target) -> Interaction {
        Interaction {
            hover: self.hover == Some(target),
            pressed: self.held == Some(target) && self.hover == Some(target),
            disabled: false,
            focused: false,
        }
    }

    /// Fluent's panel, with `FLUENT_MARGIN` around it for the shadow.
    pub fn draw_fluent(&self, ink: &Ink, through: Option<Through>) -> Canvas {
        let (w, h) = self.size();
        let m = FLUENT_MARGIN as f32;
        let mut canvas = Canvas::new(w + 2 * FLUENT_MARGIN, h + 2 * FLUENT_MARGIN);
        let panel = Rect::new(m, m, w as f32, h as f32);
        kit::shadow(&mut canvas, panel, radius::LARGE, Elevation::Overlay, ink);
        let tint = if let Some(through) = through {
            let shape = |px: f32, py: f32| {
                0.5 - rounded_rect(
                    px,
                    py,
                    panel.x,
                    panel.y,
                    panel.right(),
                    panel.bottom(),
                    radius::LARGE,
                )
            };
            paint_through(
                &mut canvas,
                (panel.x, panel.y, panel.right(), panel.bottom()),
                through,
                shape,
            );
            with_alpha(ink.surface, 0.86)
        } else {
            with_alpha(ink.surface, 0.97)
        };
        fill_rounded(&mut canvas, panel, radius::LARGE, tint);
        let footer = m + self.fluent_footer() as f32;
        let band = Rect::new(panel.x, footer, panel.w, panel.bottom() - footer);
        kit::fill_bottom(&mut canvas, band, radius::LARGE, with_alpha(ink.text, 0.04));
        fill_rounded(
            &mut canvas,
            Rect::new(panel.x, footer, panel.w, 1.0),
            0.0,
            with_alpha(ink.outline, 0.6),
        );
        kit::stroke_rounded(
            &mut canvas,
            panel,
            radius::LARGE,
            1.0,
            with_alpha(ink.outline, 0.8),
        );
        let Some(font) = font() else {
            return canvas;
        };
        let body = &font.faces[0];
        let label = font.label();
        let pt = super::pt();
        let at = |(x, y, w, h): (i32, i32, i32, i32)| {
            Rect::new(m + x as f32, m + y as f32, w as f32, h as f32)
        };
        let words =
            |pt_text: &'static str, en_text: &'static str| if pt { pt_text } else { en_text };
        for (target, part) in self.layout() {
            let rect = at(part);
            let state = self.state(target);
            match target {
                Target::Tile(_) | Target::Button(Button::Layout | Button::Wallpaper) => {
                    let on = match target {
                        Target::Tile(Toggle::Wifi) => self.status.wifi == Some(true),
                        Target::Tile(Toggle::Bluetooth) => self.status.bluetooth == Some(true),
                        Target::Tile(Toggle::Quiet) => self.quiet,
                        Target::Tile(Toggle::Dark) => self.dark,
                        _ => false,
                    };
                    let button = Rect::new(rect.x, rect.y, rect.w, F_TILE as f32);
                    let mut fill = if on {
                        ink.accent
                    } else {
                        with_alpha(ink.text, 0.07)
                    };
                    if state.pressed {
                        fill = mix(fill, ink.surface, 0.18);
                    } else if state.hover {
                        fill = if on {
                            mix(fill, ink.on_accent, 0.12)
                        } else {
                            with_alpha(ink.text, 0.12)
                        };
                    }
                    fill_rounded(&mut canvas, button, radius::SMALL, fill);
                    if !on {
                        kit::stroke_rounded(
                            &mut canvas,
                            button,
                            radius::SMALL,
                            1.0,
                            with_alpha(ink.outline, 0.7),
                        );
                    }
                    let (mut cx, cy) = button.center();
                    let glyph = if on { ink.on_accent } else { ink.text };
                    if let Target::Tile(toggle @ (Toggle::Wifi | Toggle::Bluetooth)) = target {
                        // Split: the icon switches, the "›" opens the list.
                        let split = rect.x + rect.w - MORE_W as f32;
                        cx = (rect.x + split) / 2.0;
                        let line = with_alpha(glyph, 0.3);
                        fill_in(
                            &mut canvas,
                            (
                                split - 1.0,
                                rect.y + 9.0,
                                split + 1.0,
                                rect.y + F_TILE as f32 - 9.0,
                            ),
                            line,
                            |px, _| 0.5 - (px - split).abs() + 0.5,
                        );
                        let mx = split + MORE_W as f32 / 2.0;
                        if self.hover == Some(Target::More(toggle)) {
                            canvas.disc(mx, cy, 12.0, with_alpha(glyph, 0.16));
                        }
                        chevron(&mut canvas, mx, cy, glyph);
                    }
                    let name = match target {
                        Target::Tile(toggle) => {
                            toggle_icon(&mut canvas, toggle, cx, cy, glyph);
                            match toggle {
                                Toggle::Wifi => match (&self.status.network, self.status.wifi) {
                                    (Some(network), Some(true)) => network.as_str(),
                                    _ => "Wi-Fi",
                                },
                                Toggle::Bluetooth => "Bluetooth",
                                Toggle::Quiet => words("Não perturbe", "Do not disturb"),
                                Toggle::Dark => words("Modo escuro", "Dark mode"),
                            }
                        }
                        Target::Button(button) => {
                            button_icon(&mut canvas, button, cx, cy, glyph);
                            if button == Button::Layout {
                                "Layout"
                            } else {
                                words("Fundo", "Wallpaper")
                            }
                        }
                        _ => "",
                    };
                    let name = ellipsize(body, name, rect.w as i32 + 4);
                    let under = Rect::new(
                        rect.x - 2.0,
                        rect.y + F_TILE as f32,
                        rect.w + 4.0,
                        F_LABEL as f32,
                    );
                    kit::text_centered(&mut canvas, font, body, &name, under, ink.text);
                }
                Target::Brightness | Target::Volume => {
                    let value = if target == Target::Brightness {
                        self.status.brightness.unwrap_or(0.0)
                    } else {
                        self.status.volume.map_or(0.0, |(level, muted)| {
                            if muted {
                                0.0
                            } else {
                                f64::from(level) / 100.0
                            }
                        })
                    };
                    let value = match self.dragging {
                        Some((dragged, value)) if dragged == target => value,
                        _ => value,
                    };
                    let (_, cy) = rect.center();
                    let icon_x = rect.x + 16.0;
                    if target == Target::Brightness {
                        sun(&mut canvas, icon_x, cy, ink.text);
                    } else {
                        if self.hover == Some(Target::Mute) {
                            canvas.disc(icon_x, cy, 16.0, with_alpha(ink.text, 0.09));
                        }
                        let muted = self.status.volume.is_some_and(|(_, muted)| muted);
                        speaker(&mut canvas, icon_x, cy, muted, ink.text);
                    }
                    let track = Rect::new(
                        rect.x + F_SLIDER_END as f32,
                        rect.y,
                        rect.w - 2.0 * F_SLIDER_END as f32,
                        rect.h,
                    );
                    let dragging = self.dragging.is_some_and(|(dragged, _)| dragged == target);
                    let slide = Interaction {
                        pressed: dragging,
                        ..state
                    };
                    kit::slider(&mut canvas, track, value.min(1.0) as f32, slide, ink);
                    let number = format!("{}", (value * 100.0).round() as i64);
                    let room = Rect::new(rect.right() - 36.0, rect.y, 36.0, rect.h);
                    kit::text_centered(&mut canvas, font, label, &number, room, ink.text);
                }
                Target::Media(control) => {
                    let playing = self.feeds.media.as_ref().is_some_and(|media| media.playing);
                    let (cx, cy) = rect.center();
                    if state.hover {
                        canvas.disc(cx, cy, 18.0, with_alpha(ink.text, 0.09));
                    }
                    super::super::orb::media_glyph(&mut canvas, control, playing, cx, cy, ink.text);
                }
                Target::Button(button) => {
                    let fill = if state.pressed {
                        with_alpha(ink.text, 0.06)
                    } else if state.hover {
                        with_alpha(ink.text, 0.10)
                    } else {
                        [0.0; 4]
                    };
                    fill_rounded(&mut canvas, rect, radius::SMALL, fill);
                    let (cx, cy) = rect.center();
                    button_icon(&mut canvas, button, cx, cy, ink.text);
                }
                // Drawn with their tile.
                Target::Mute | Target::More(_) => {}
            }
        }
        // The music playing: a card with its words left of the buttons.
        if let (Some(media), Some(part)) = (&self.feeds.media, self.media_box()) {
            let card = at(part);
            fill_rounded(
                &mut canvas,
                card,
                radius::MEDIUM,
                with_alpha(ink.text, 0.05),
            );
            let room = card.w as i32 - 3 * 40 - 32;
            let title = ellipsize(label, &media.title, room);
            let x = (card.x + 14.0) as i32;
            let (_, cy) = card.center();
            canvas.text(label, &title, x, cy as i32 - 4, ink.text, font.coverage);
            let artist = ellipsize(body, &media.artist, room);
            canvas.text(
                body,
                &artist,
                x,
                cy as i32 + body.ascent,
                ink.muted,
                font.coverage,
            );
        }
        // The footer: the battery at the left.
        if let Some((percent, charging)) = self.battery {
            let row = Rect::new(panel.x + F_PAD as f32, footer, 200.0, F_FOOTER as f32);
            let (_, cy) = row.center();
            super::taskbar::battery(&mut canvas, row.x, cy, percent, charging, ink);
            let text = if charging {
                format!("{percent}% · {}", words("carregando", "charging"))
            } else {
                format!("{percent}%")
            };
            canvas.text(
                body,
                &text,
                (row.x + 32.0) as i32,
                kit::baseline_in(body, row),
                ink.text,
                font.coverage,
            );
        }
        canvas
    }
}

fn faint(colors: &Colors, alpha: f32) -> [f32; 4] {
    let mut color = colors.text;
    color[3] = alpha;
    color
}

fn hover(canvas: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), colors: &Colors) {
    let (a, b) = (x as f32, y as f32);
    let (c, d) = (a + w as f32, b + h as f32);
    fill_in(canvas, (a, b, c, d), faint(colors, 0.07), |px, py| {
        0.5 - rounded_rect(px, py, a, b, c, d, RADIUS - 4.0)
    });
}

fn segment(px: f32, py: f32, (ax, ay): (f32, f32), (bx, by): (f32, f32), width: f32) -> f32 {
    let (vx, vy, wx, wy) = (bx - ax, by - ay, px - ax, py - ay);
    let t = ((wx * vx + wy * vy) / (vx * vx + vy * vy).max(0.001)).clamp(0.0, 1.0);
    (wx - vx * t).hypot(wy - vy * t) - width / 2.0
}

/// A small "›": the tile opens a list.
fn chevron(canvas: &mut Canvas, cx: f32, cy: f32, ink: [f32; 4]) {
    let near = (cx - 6.0, cy - 8.0, cx + 6.0, cy + 8.0);
    fill_in(canvas, near, ink, |px, py| {
        let upper = segment(px, py, (cx - 2.0, cy - 5.0), (cx + 2.5, cy), 1.8);
        let lower = segment(px, py, (cx + 2.5, cy), (cx - 2.0, cy + 5.0), 1.8);
        0.5 - upper.min(lower)
    });
}

fn ring(px: f32, py: f32, cx: f32, cy: f32, r: f32, width: f32) -> f32 {
    ((px - cx).hypot(py - cy) - r).abs() - width / 2.0
}

fn toggle_icon(canvas: &mut Canvas, toggle: Toggle, cx: f32, cy: f32, ink: [f32; 4]) {
    let near = (cx - 12.0, cy - 12.0, cx + 12.0, cy + 12.0);
    match toggle {
        Toggle::Wifi => fill_in(canvas, near, ink, |px, py| {
            // Three arcs over a dot, opening upwards.
            let (dx, dy) = (px - cx, py - (cy + 6.0));
            let up = dy < 0.0 && dx.abs() < -dy * 1.05;
            let mut d = (dx.hypot(dy) - 1.9).min(f32::MAX);
            for r in [5.5f32, 9.5] {
                if up {
                    d = d.min(ring(px, py, cx, cy + 6.0, r, 2.2));
                }
            }
            0.5 - d
        }),
        Toggle::Bluetooth => fill_in(canvas, near, ink, |px, py| {
            let points = [
                ((cx - 4.5, cy - 4.0), (cx + 4.5, cy + 4.0)),
                ((cx + 4.5, cy + 4.0), (cx, cy + 8.0)),
                ((cx, cy + 8.0), (cx, cy - 8.0)),
                ((cx, cy - 8.0), (cx + 4.5, cy - 4.0)),
                ((cx + 4.5, cy - 4.0), (cx - 4.5, cy + 4.0)),
            ];
            let d = points
                .iter()
                .map(|(a, b)| segment(px, py, *a, *b, 1.8))
                .fold(f32::MAX, f32::min);
            0.5 - d
        }),
        Toggle::Quiet => fill_in(canvas, near, ink, |px, py| {
            // A crescent moon.
            let outer = (px - cx).hypot(py - cy) - 7.5;
            let bite = 6.5 - (px - (cx + 4.0)).hypot(py - (cy - 3.0));
            0.5 - outer.max(bite)
        }),
        Toggle::Dark => {
            fill_in(canvas, near, ink, |px, py| {
                0.5 - ring(px, py, cx, cy, 7.0, 1.8)
            });
            fill_in(canvas, near, ink, |px, py| {
                let inside = 7.0 - (px - cx).hypot(py - cy);
                0.5 - (-inside).max(cx - px)
            });
        }
    }
}

fn sun(canvas: &mut Canvas, cx: f32, cy: f32, ink: [f32; 4]) {
    fill_in(
        canvas,
        (cx - 10.0, cy - 10.0, cx + 10.0, cy + 10.0),
        ink,
        |px, py| {
            let mut d = (px - cx).hypot(py - cy) - 3.2;
            for step in 0..8 {
                let a = step as f32 * std::f32::consts::FRAC_PI_4;
                let (dx, dy) = (a.cos(), a.sin());
                d = d.min(segment(
                    px,
                    py,
                    (cx + dx * 5.5, cy + dy * 5.5),
                    (cx + dx * 7.5, cy + dy * 7.5),
                    1.6,
                ));
            }
            0.5 - d
        },
    );
}

fn speaker(canvas: &mut Canvas, cx: f32, cy: f32, muted: bool, ink: [f32; 4]) {
    fill_in(
        canvas,
        (cx - 10.0, cy - 10.0, cx + 10.0, cy + 10.0),
        ink,
        |px, py| {
            let body = rounded_rect(px, py, cx - 7.0, cy - 2.5, cx - 3.0, cy + 2.5, 0.8);
            // The cone: a trapezoid opening to the right.
            let t = ((px - (cx - 3.5)) / 5.0).clamp(0.0, 1.0);
            let half = 2.5 + 3.5 * t;
            let cone = if (cx - 3.5..=cx + 1.5).contains(&px) {
                (py - cy).abs() - half
            } else {
                f32::MAX
            };
            let mut d = body.min(cone);
            if muted {
                d = d
                    .min(segment(
                        px,
                        py,
                        (cx + 3.5, cy - 3.0),
                        (cx + 7.5, cy + 3.0),
                        1.5,
                    ))
                    .min(segment(
                        px,
                        py,
                        (cx + 3.5, cy + 3.0),
                        (cx + 7.5, cy - 3.0),
                        1.5,
                    ));
            } else {
                let (dx, dy) = (px - (cx + 1.0), py - cy);
                if dx > 0.0 && dy.abs() < dx * 1.1 {
                    d = d.min(ring(px, py, cx + 1.0, cy, 5.0, 1.5));
                }
            }
            0.5 - d
        },
    );
}

fn button_icon(canvas: &mut Canvas, button: Button, cx: f32, cy: f32, ink: [f32; 4]) {
    let near = (cx - 14.0, cy - 14.0, cx + 14.0, cy + 14.0);
    match button {
        Button::Layout => fill_in(canvas, near, ink, |px, py| {
            // Three tiles: one tall on the left, two on the right.
            let a = rounded_rect(px, py, cx - 11.0, cy - 9.0, cx - 1.5, cy + 9.0, 2.5);
            let b = rounded_rect(px, py, cx + 1.5, cy - 9.0, cx + 11.0, cy - 1.5, 2.5);
            let c = rounded_rect(px, py, cx + 1.5, cy + 1.5, cx + 11.0, cy + 9.0, 2.5);
            0.5 - a.min(b).min(c)
        }),
        Button::Wallpaper => fill_in(canvas, near, ink, |px, py| {
            // A frame with a mountain and a sun.
            let frame =
                rounded_rect(px, py, cx - 11.0, cy - 8.5, cx + 11.0, cy + 8.5, 3.0).abs() - 0.9;
            let hill = if py > cy - 1.0 + (px - (cx - 2.0)).abs() * 0.9
                && py < cy + 8.0
                && (px - cx).abs() < 10.0
            {
                -1.0
            } else {
                1.0
            };
            let sun = (px - (cx + 5.0)).hypot(py - (cy - 3.5)) - 2.2;
            0.5 - frame.min(hill).min(sun)
        }),
        Button::Lock => fill_in(canvas, near, ink, |px, py| {
            let body = rounded_rect(px, py, cx - 8.0, cy - 2.0, cx + 8.0, cy + 9.0, 2.5);
            let shackle = if py < cy - 1.0 {
                ring(px, py, cx, cy - 4.0, 5.0, 2.2)
            } else {
                f32::MAX
            };
            let legs = segment(px, py, (cx - 5.0, cy - 4.0), (cx - 5.0, cy - 1.0), 2.2).min(
                segment(px, py, (cx + 5.0, cy - 4.0), (cx + 5.0, cy - 1.0), 2.2),
            );
            0.5 - body.min(shackle).min(legs)
        }),
        Button::Settings => fill_in(canvas, near, ink, |px, py| {
            // A gear: a ring with eight teeth.
            let (dx, dy) = (px - cx, py - cy);
            let r = dx.hypot(dy);
            let angle = dy.atan2(dx);
            let tooth = (((angle * 8.0).cos() - 0.1) * 2.5).clamp(0.0, 1.0) * 2.4;
            let outer = r - (7.5 + tooth);
            let hole = 3.4 - r;
            0.5 - outer.max(hole)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_active_connection_is_found() {
        let text = "lo:loopback\nMuniz:802-11-wireless\n";
        assert_eq!(parse_connection(text), Some("Muniz".into()));
        assert_eq!(parse_connection("lo:loopback\n"), None);
        assert_eq!(
            parse_connection("Casa\\:5G:802-11-wireless\n"),
            Some("Casa:5G".into())
        );
    }

    #[test]
    fn the_wifi_chevron_opens_the_list_and_leaves_the_switch_alone() {
        for fluent in [false, true] {
            let mut centre = ControlCentre {
                fluent,
                ..Default::default()
            };
            centre.status.wifi = Some(true);
            let (_, (x, y, w, _)) = *centre
                .layout()
                .iter()
                .find(|(target, _)| *target == Target::Tile(Toggle::Wifi))
                .expect("wifi tile");
            let point = (f64::from(x + w - MORE_W / 2), f64::from(y + 10));
            assert_eq!(centre.target_at(point), Some(Target::More(Toggle::Wifi)));
            assert!(centre.press(point));
            assert_eq!(
                centre.release(point),
                Some(ControlOutput::Open(Toggle::Wifi))
            );
            assert_eq!(centre.status.wifi, Some(true), "fluent: {fluent}");
            // The tiles without a list have no chevron.
            let (_, (x, y, w, _)) = *centre
                .layout()
                .iter()
                .find(|(target, _)| *target == Target::Tile(Toggle::Quiet))
                .expect("quiet tile");
            let point = (f64::from(x + w - MORE_W / 2), f64::from(y + 10));
            assert_eq!(centre.target_at(point), Some(Target::Tile(Toggle::Quiet)));
        }
    }

    #[test]
    fn toggles_answer_at_once_and_buttons_go_out() {
        let mut centre = ControlCentre::default();
        centre.status.wifi = Some(true);
        let tile = |centre: &ControlCentre, wanted: Target| {
            let (_, (x, y, w, h)) = *centre
                .layout()
                .iter()
                .find(|(target, _)| *target == wanted)
                .expect("part");
            (f64::from(x + w / 2), f64::from(y + h / 2))
        };
        let wifi = tile(&centre, Target::Tile(Toggle::Wifi));
        assert!(centre.press(wifi));
        assert_eq!(centre.release(wifi), None);
        assert_eq!(centre.status.wifi, Some(false));
        let quiet = tile(&centre, Target::Tile(Toggle::Quiet));
        centre.press(quiet);
        assert_eq!(centre.release(quiet), Some(ControlOutput::Quiet(true)));
        let lock = tile(&centre, Target::Button(Button::Lock));
        centre.press(lock);
        assert_eq!(
            centre.release(lock),
            Some(ControlOutput::Button(Button::Lock))
        );
    }

    #[test]
    fn dragging_the_sound_slider_sets_the_level() {
        let mut centre = ControlCentre::default();
        centre.status.volume = Some((20, false));
        let (_, (x, y, w, h)) = *centre
            .layout()
            .iter()
            .find(|(target, _)| *target == Target::Volume)
            .expect("slider");
        let row = f64::from(y + h - 22);
        assert!(centre.press((f64::from(x + 60), row)));
        centre.pointer_moved((f64::from(x + w - 16), row));
        assert_eq!(centre.release((f64::from(x + w - 16), row)), None);
        assert_eq!(centre.status.volume, Some((100, false)));
    }
}

#[cfg(test)]
mod fluent_tests {
    use super::*;

    fn centre() -> ControlCentre {
        ControlCentre {
            status: Status {
                wifi: Some(true),
                bluetooth: Some(false),
                brightness: Some(0.5),
                volume: Some((20, false)),
                ..Status::default()
            },
            fluent: true,
            ..ControlCentre::default()
        }
    }

    fn part(centre: &ControlCentre, wanted: Target) -> (i32, i32, i32, i32) {
        centre
            .layout()
            .into_iter()
            .find(|(target, _)| *target == wanted)
            .map(|(_, part)| part)
            .expect("part")
    }

    #[test]
    fn the_grid_has_three_columns_with_layout_and_wallpaper() {
        let centre = centre();
        let wifi = part(&centre, Target::Tile(Toggle::Wifi));
        let quiet = part(&centre, Target::Tile(Toggle::Quiet));
        let dark = part(&centre, Target::Tile(Toggle::Dark));
        let wallpaper = part(&centre, Target::Button(Button::Wallpaper));
        assert_eq!(wifi.1, quiet.1, "first row");
        assert!(quiet.0 > wifi.0);
        assert_eq!(dark.0, wifi.0, "fourth starts the second row");
        assert_eq!(dark.1, wallpaper.1);
        let (w, h) = centre.size();
        assert_eq!(w, FLUENT_WIDTH);
        let lock = part(&centre, Target::Button(Button::Lock));
        assert!(lock.1 + lock.3 < h && lock.0 + lock.2 <= w);
    }

    #[test]
    fn the_speaker_mutes_and_the_track_sets_the_level() {
        let mut centre = centre();
        let (x, y, w, h) = part(&centre, Target::Volume);
        let cy = f64::from(y + h / 2);
        assert_eq!(
            centre.target_at((f64::from(x + 16), cy)),
            Some(Target::Mute)
        );
        let end = f64::from(x + w - F_SLIDER_END);
        assert!(centre.press((f64::from(x + F_SLIDER_END + 10), cy)));
        centre.pointer_moved((end, cy));
        centre.release((end, cy));
        assert_eq!(centre.status.volume, Some((100, false)));
    }

    #[test]
    fn grid_buttons_still_go_out() {
        let mut centre = centre();
        let (x, y, w, h) = part(&centre, Target::Button(Button::Layout));
        let point = (f64::from(x + w / 2), f64::from(y + h / 2));
        centre.press(point);
        assert_eq!(
            centre.release(point),
            Some(ControlOutput::Button(Button::Layout))
        );
    }
}

#[cfg(test)]
mod preview {
    use super::*;
    use crate::state::orb::feeds::Media;

    /// Writes the panel to `$VERYON_PREVIEW/glass-control.png`.
    #[test]
    #[ignore = "writes a picture; run with VERYON_PREVIEW=<dir>"]
    fn preview() {
        let Some(dir) = std::env::var_os("VERYON_PREVIEW") else {
            return;
        };
        let mut centre = ControlCentre {
            status: Status {
                wifi: Some(true),
                network: Some("Casa".into()),
                bluetooth: Some(false),
                brightness: Some(0.7),
                volume: Some((45, false)),
            },
            quiet: true,
            ..ControlCentre::default()
        };
        centre.feeds.media = Some(Media {
            player: "org.mpris.MediaPlayer2.preview".into(),
            title: "Clair de Lune".into(),
            artist: "Claude Debussy".into(),
            playing: true,
        });
        centre.hover = Some(Target::Button(Button::Layout));
        let palette = veryon_core::ThemeConfig::default().palette();
        let colors = Colors::from_palette(Some(&palette));
        let panel = centre.draw(&colors, None);
        let (w, h) = (panel.width + 40, panel.height + 40);
        let mut scene = Canvas::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let (t, s) = (x as f32 / w as f32, y as f32 / h as f32);
                scene.blend(
                    x,
                    y,
                    [0.18 + 0.5 * t, 0.22 + 0.2 * s, 0.55 - 0.2 * t, 1.0],
                    1.0,
                );
            }
        }
        for y in 0..panel.height {
            for x in 0..panel.width {
                let i = ((y * panel.width + x) * 4) as usize;
                let alpha = f32::from(panel.pixels[i + 3]) / 255.0;
                if alpha > 0.0 {
                    let color = [
                        f32::from(panel.pixels[i + 2]) / 255.0 / alpha,
                        f32::from(panel.pixels[i + 1]) / 255.0 / alpha,
                        f32::from(panel.pixels[i]) / 255.0 / alpha,
                        1.0,
                    ];
                    scene.blend(20 + x, 20 + y, color, alpha);
                }
            }
        }
        let rgba: Vec<u8> = scene
            .pixels
            .chunks(4)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
            .collect();
        image::save_buffer(
            std::path::PathBuf::from(dir).join("glass-control.png"),
            &rgba,
            w as u32,
            h as u32,
            image::ExtendedColorType::Rgba8,
        )
        .expect("save");
    }

    /// Writes Fluent's panel, dark and light, to
    /// `$VERYON_PREVIEW/fluent-control.png`.
    #[test]
    #[ignore = "writes a picture; run with VERYON_PREVIEW=<dir>"]
    fn fluent() {
        let Some(dir) = std::env::var_os("VERYON_PREVIEW") else {
            return;
        };
        let mut centre = ControlCentre {
            status: Status {
                wifi: Some(true),
                network: Some("Casa".into()),
                bluetooth: Some(false),
                brightness: Some(0.7),
                volume: Some((45, false)),
            },
            quiet: true,
            fluent: true,
            battery: Some((76, true)),
            ..ControlCentre::default()
        };
        centre.feeds.media = Some(Media {
            player: "org.mpris.MediaPlayer2.preview".into(),
            title: "Clair de Lune".into(),
            artist: "Claude Debussy".into(),
            playing: true,
        });
        centre.hover = Some(Target::Tile(Toggle::Bluetooth));
        let mut panels = Vec::new();
        for mode in [veryon_core::ThemeMode::Dark, veryon_core::ThemeMode::Light] {
            let theme = veryon_core::ThemeConfig {
                seed: "#0067c0".into(),
                mode,
                ..veryon_core::ThemeConfig::default()
            };
            let ink = Ink::from_palette(Some(&theme.palette()));
            centre.dark = mode == veryon_core::ThemeMode::Dark;
            panels.push(centre.draw_fluent(&ink, None));
        }
        let (pw, ph) = (panels[0].width, panels[0].height);
        let (w, h) = (2 * pw + 60, ph + 40);
        let mut scene = Canvas::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let (t, s) = (x as f32 / w as f32, y as f32 / h as f32);
                scene.blend(
                    x,
                    y,
                    [0.10 + 0.35 * t, 0.25 + 0.25 * s, 0.55 - 0.15 * t, 1.0],
                    1.0,
                );
            }
        }
        for (index, panel) in panels.iter().enumerate() {
            let x0 = 20 + index as i32 * (pw + 20);
            for y in 0..panel.height {
                for x in 0..panel.width {
                    let i = ((y * panel.width + x) * 4) as usize;
                    let alpha = f32::from(panel.pixels[i + 3]) / 255.0;
                    if alpha > 0.0 {
                        let color = [
                            f32::from(panel.pixels[i + 2]) / 255.0 / alpha,
                            f32::from(panel.pixels[i + 1]) / 255.0 / alpha,
                            f32::from(panel.pixels[i]) / 255.0 / alpha,
                            1.0,
                        ];
                        scene.blend(x0 + x, 20 + y, color, alpha);
                    }
                }
            }
        }
        let rgba: Vec<u8> = scene
            .pixels
            .chunks(4)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
            .collect();
        image::save_buffer(
            std::path::PathBuf::from(dir).join("fluent-control.png"),
            &rgba,
            w as u32,
            h as u32,
            image::ExtendedColorType::Rgba8,
        )
        .expect("save");
    }
}
