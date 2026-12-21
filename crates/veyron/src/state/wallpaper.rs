//! The wallpaper: a picture drawn behind the windows, a picker (a deck of
//! tall, slanted cards across the screen, after hyprquickpaper), and a wave
//! that sweeps the new picture in from the top-right corner to the
//! bottom-left one.
//!
//! Pictures are decoded and scaled on worker threads, so a large PNG never
//! stalls a frame. Picker thumbnails are cached under
//! `$XDG_CACHE_HOME/veyron/thumbs`, so the picker fills instantly after the
//! first time. Decoding needs the `wallpaper` feature (the lite edition
//! leaves it out and draws the plain background colour).

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::mpsc::{channel, Receiver, Sender},
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::{SolidColorBuffer, SolidColorRenderElement},
                Element, Id, Kind, RenderElement, UnderlyingStorage,
            },
            gles::{GlesError, GlesFrame, GlesRenderer},
            utils::{CommitCounter, DamageSet, OpaqueRegions},
        },
    },
    utils::{Buffer as BufferCoords, Logical, Physical, Point, Rectangle, Scale, Size, Transform},
};
use veyron_core::{motion::Spring, motion::SpringConfig, Palette, WallpaperConfig};

use super::{SceneElement, ZoomElement};
use crate::ui::{ellipsize, font, rounded_rect, Canvas};

/// How many cards the deck shows across the screen.
const ACROSS: i32 = 6;
/// Each card leans: its top edge sits this part of its height to the right
/// of its bottom edge.
const SHEAR: f64 = 0.25;
/// The deck's height, as a part of the screen's.
const DECK_HEIGHT: f64 = 0.42;
const GAP: i32 = 6;
const PAD: i32 = 24;
/// Space between the deck and the bottom of the screen (when it is not in
/// the middle).
const BOTTOM: i32 = 18;
/// How far the deck rises while it opens.
const RISE: f64 = 36.0;
/// A press that moved less than this is a click.
const CLICK_SLOP: f64 = 6.0;
/// How dark the screen gets behind the open deck.
const SCRIM: f32 = 0.35;

/// The wave: duration, height of each strip, how far the top row leads the
/// bottom one, and how much the front ripples (fractions of the width).
const WAVE: Duration = Duration::from_millis(1300);
const STRIP: i32 = 4;
const SLANT: f64 = 0.65;
const RIPPLE: f64 = 0.035;
/// Width of the bright crest that rides on the wave front.
const CREST: i32 = 16;

/// Whether this build decodes pictures (the lite edition does not: it keeps
/// the plain background colour and has no picker).
const SUPPORTED: bool = cfg!(feature = "wallpaper");

const FRAME: Duration = Duration::from_millis(16);
/// While pictures load on other threads, look for results this often.
const POLL: Duration = Duration::from_millis(40);
/// While the + button's file chooser is open.
const ADD_POLL: Duration = Duration::from_millis(250);

const OPEN: SpringConfig = SpringConfig {
    stiffness: 260.0,
    damping: 24.0,
    mass: 1.0,
};
const SCROLL: SpringConfig = SpringConfig {
    stiffness: 320.0,
    damping: 34.0,
    mass: 1.0,
};

/// A decoded picture, B G R A in memory, premultiplied.
#[derive(Debug)]
struct Pixels {
    width: i32,
    height: i32,
    data: Vec<u8>,
}

impl Pixels {
    fn buffer(&self) -> MemoryRenderBuffer {
        MemoryRenderBuffer::from_slice(
            &self.data,
            Fourcc::Argb8888,
            (self.width, self.height),
            1,
            Transform::Normal,
            None,
        )
    }
}

/// What the worker threads send back.
#[derive(Debug)]
enum Loaded {
    Wallpaper {
        path: PathBuf,
        size: (i32, i32),
        result: Result<Pixels, String>,
        /// The glass shell's frosted copy.
        #[cfg(feature = "orb-shell")]
        backdrop: Option<Backdrop>,
    },
    Thumb {
        scan: u64,
        index: usize,
        pixels: Option<Pixels>,
    },
    /// Pictures picked with the + button, copied into the first folder.
    Added {
        copied: Vec<PathBuf>,
        error: Option<String>,
    },
}

/// A wallpaper ready to draw, scaled to the output.
#[derive(Debug)]
struct Picture {
    buffer: MemoryRenderBuffer,
}

#[derive(Debug)]
struct Entry {
    path: PathBuf,
    thumb: Option<MemoryRenderBuffer>,
}

/// The wallpaper and its picker.
#[derive(Debug)]
pub struct Wallpaper {
    output: (i32, i32),
    folders: Vec<PathBuf>,
    /// The picture asked for (from the config or the picker).
    want: Option<PathBuf>,
    /// The video playing behind everything (`[wallpaper] video` or picked
    /// here): its card is the one marked in the picker.
    video: Option<PathBuf>,
    current: Option<Picture>,
    incoming: Option<(Picture, Instant)>,
    loads: usize,
    sender: Sender<Loaded>,
    receiver: Receiver<Loaded>,
    errors: Vec<String>,
    /// Stable ids for the wave's strips and crests, so damage tracking can
    /// follow each one between frames.
    strip_ids: Vec<(Id, Id)>,
    colors: Colors,
    // The picker.
    open: bool,
    rise: Spring,
    entries: Vec<Entry>,
    scan: u64,
    scanned: bool,
    scroll: Spring,
    scroll_target: f64,
    hovered: Option<usize>,
    pressed: Option<(Point<f64, Logical>, f64, bool)>,
    panel: MemoryRenderBuffer,
    panel_size: (i32, i32),
    panel_dirty: bool,
    ring: MemoryRenderBuffer,
    hover_ring: MemoryRenderBuffer,
    /// The + card at the end of the deck.
    add_tile: MemoryRenderBuffer,
    /// The darkened screen behind the deck.
    scrim: SolidColorBuffer,
    /// A card whose picture is still loading (or could not be read).
    blank: MemoryRenderBuffer,
    /// The size the cards were made for: (width, height, slant).
    made_for: (i32, i32, i32),
    /// The file chooser of the + button is open.
    adding: bool,
    /// Open in the middle of the screen (the glass shell keeps its dock
    /// along the bottom, where the picker would cover it).
    centered: bool,
    last_tick: Instant,
    /// The frosted copy of the picture, and how many times it changed.
    #[cfg(feature = "orb-shell")]
    backdrop: Option<Backdrop>,
    #[cfg(feature = "orb-shell")]
    backdrop_generation: u64,
}

#[cfg(feature = "orb-shell")]
impl Wallpaper {
    /// The frosted copy of the wallpaper on screen, and a number that
    /// changes with it.
    pub fn backdrop(&self) -> (u64, Option<&Backdrop>) {
        (self.backdrop_generation, self.backdrop.as_ref())
    }
}

impl Default for Wallpaper {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Self {
            output: (1920, 1080),
            folders: WallpaperConfig::default().folder_paths(),
            want: None,
            video: None,
            current: None,
            incoming: None,
            loads: 0,
            sender,
            receiver,
            errors: Vec::new(),
            strip_ids: Vec::new(),
            colors: Colors::from_palette(None),
            open: false,
            rise: Spring::new(0.0),
            entries: Vec::new(),
            scan: 0,
            scanned: false,
            scroll: Spring::new(0.0),
            scroll_target: 0.0,
            hovered: None,
            pressed: None,
            panel: empty_buffer(),
            panel_size: (1, 1),
            panel_dirty: true,
            ring: empty_buffer(),
            hover_ring: empty_buffer(),
            add_tile: empty_buffer(),
            scrim: SolidColorBuffer::new((1, 1), [0.0; 4]),
            blank: empty_buffer(),
            made_for: (0, 0, 0),
            adding: false,
            centered: false,
            last_tick: Instant::now(),
            #[cfg(feature = "orb-shell")]
            backdrop: None,
            #[cfg(feature = "orb-shell")]
            backdrop_generation: 0,
        }
    }
}

fn empty_buffer() -> MemoryRenderBuffer {
    MemoryRenderBuffer::new(Fourcc::Argb8888, (1, 1), 1, Transform::Normal, None)
}

impl Wallpaper {
    /// Apply `[wallpaper]`.
    /// Open the picker in the middle of the screen instead of along the
    /// bottom edge.
    #[cfg_attr(not(feature = "orb-shell"), allow(dead_code))]
    pub fn set_centered(&mut self, centered: bool) {
        self.centered = centered;
    }

    pub fn configure(&mut self, config: &WallpaperConfig) {
        let folders = config.folder_paths();
        if folders != self.folders {
            self.folders = folders;
            self.scanned = false;
        }
        let video = config.video_path();
        if video != self.video {
            self.video = video;
            self.panel_dirty = true;
        }
        let want = config.image_path();
        if !SUPPORTED {
            if want.is_some() && self.want.is_none() {
                tracing::info!("[wallpaper] image ignored: this build has no wallpaper support");
            }
            self.want = want;
            return;
        }
        if want != self.want {
            self.want = want;
            match self.want.clone() {
                Some(path) => self.load(path),
                None => {
                    self.current = None;
                    self.incoming = None;
                }
            }
        }
    }

    pub fn restyle(&mut self, palette: &Palette) {
        self.colors = Colors::from_palette(Some(palette));
        self.panel_dirty = true;
    }

    pub fn set_output(&mut self, width: i32, height: i32) {
        let output = (width.max(1), height.max(1));
        if output == self.output {
            return;
        }
        self.output = output;
        self.panel_dirty = true;
        // The cards are cut for the screen: a new size needs new ones.
        if self.made_for != self.card() {
            self.scanned = false;
            if self.open {
                self.rescan();
            }
        }
        if let Some(path) = self.want.clone() {
            self.load(path);
        }
    }

    /// Show the picker (with the menu) or hide it.
    pub fn set_picker(&mut self, open: bool) {
        let open = open && SUPPORTED;
        if open == self.open {
            return;
        }
        self.open = open;
        self.pressed = None;
        self.hovered = None;
        if open && !self.scanned {
            self.rescan();
        }
        // The deck opens on the picture in use, in the middle.
        if open {
            if let Some(index) = self.selected() {
                self.scroll_target = self.centred_on(index);
                self.scroll.set_position(self.scroll_target);
            }
        }
    }

    /// Whether the picker is open (it takes the arrows, Enter and Escape).
    /// The picture on the screen (or asked for), for the lock screen.
    pub fn image(&self) -> Option<&Path> {
        self.want.as_deref()
    }

    pub fn picker_open(&self) -> bool {
        self.open
    }

    /// The picture in use, among the cards.
    fn selected(&self) -> Option<usize> {
        let marked = self.video.as_ref().or(self.want.as_ref());
        self.entries
            .iter()
            .position(|entry| Some(&entry.path) == marked)
    }

    /// The arrows: use the picture `delta` cards away at once (the deck
    /// follows). Returns the picture to remember.
    pub fn step(&mut self, delta: i32) -> Option<PathBuf> {
        if !self.open || self.entries.is_empty() {
            return None;
        }
        let last = self.entries.len() as i32 - 1;
        let index = match self.selected() {
            Some(index) => (index as i32 + delta).clamp(0, last),
            None if delta < 0 => last,
            None => 0,
        } as usize;
        let path = self.entries.get(index)?.path.clone();
        self.scroll_target = self.centred_on(index);
        self.select(path.clone());
        Some(path)
    }

    /// A picture could not be loaded: the message, once.
    pub fn take_error(&mut self) -> Option<String> {
        self.errors.pop()
    }

    /// Use `path` now (the picker's choice). A video is played by the
    /// caller (`LiveWall`); here its card is only marked.
    pub fn select(&mut self, path: PathBuf) {
        if is_video(&path) {
            if self.video.as_ref() != Some(&path) {
                self.video = Some(path);
                self.panel_dirty = true;
            }
            return;
        }
        if self.video.take().is_some() {
            self.panel_dirty = true;
        }
        if !SUPPORTED || self.want.as_ref() == Some(&path) {
            return;
        }
        self.want = Some(path.clone());
        self.panel_dirty = true;
        self.load(path);
    }

    fn load(&mut self, path: PathBuf) {
        let sender = self.sender.clone();
        let size = self.output;
        self.loads += 1;
        let spawned = std::thread::Builder::new()
            .name("veyron-wallpaper".into())
            .spawn(move || {
                let result = decode_cover(&path, size);
                #[cfg(feature = "orb-shell")]
                let backdrop = result.as_ref().ok().map(frost);
                let _ = sender.send(Loaded::Wallpaper {
                    path,
                    size,
                    result,
                    #[cfg(feature = "orb-shell")]
                    backdrop,
                });
            });
        if spawned.is_err() {
            self.loads -= 1;
        }
    }

    fn rescan(&mut self) {
        self.scanned = true;
        self.scan += 1;
        let paths = scan_folders(&self.folders, self.output);
        self.entries = paths
            .iter()
            .map(|path| Entry {
                path: path.clone(),
                thumb: None,
            })
            .collect();
        self.scroll_target = 0.0;
        self.scroll.set_position(0.0);
        self.panel_dirty = true;
        if paths.is_empty() {
            return;
        }
        let sender = self.sender.clone();
        let scan = self.scan;
        let card = self.card();
        self.made_for = card;
        self.loads += 1;
        let spawned = std::thread::Builder::new()
            .name("veyron-thumbs".into())
            .spawn(move || {
                for (index, path) in paths.iter().enumerate() {
                    let pixels =
                        thumbnail(path, (card.0, card.1)).map(|pixels| shear(&pixels, card.2));
                    if sender
                        .send(Loaded::Thumb {
                            scan,
                            index,
                            pixels,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            });
        if spawned.is_err() {
            self.loads -= 1;
        }
    }

    fn receive(&mut self, now: Instant) -> bool {
        let mut changed = false;
        while let Ok(loaded) = self.receiver.try_recv() {
            changed = true;
            match loaded {
                Loaded::Wallpaper {
                    path,
                    size,
                    result,
                    #[cfg(feature = "orb-shell")]
                    backdrop,
                } => {
                    self.loads = self.loads.saturating_sub(1);
                    if self.want.as_ref() != Some(&path) || size != self.output {
                        continue;
                    }
                    match result {
                        Ok(pixels) => {
                            let picture = Picture {
                                buffer: pixels.buffer(),
                            };
                            // A wave already running finishes at once.
                            if let Some((previous, _)) = self.incoming.take() {
                                self.current = Some(previous);
                            }
                            #[cfg(feature = "orb-shell")]
                            {
                                self.backdrop = backdrop;
                                self.backdrop_generation += 1;
                            }
                            self.incoming = Some((picture, now));
                        }
                        Err(error) => self.errors.push(error),
                    }
                }
                Loaded::Thumb {
                    scan,
                    index,
                    pixels,
                } => {
                    let last = index + 1 == self.entries.len();
                    if last || scan != self.scan {
                        self.loads = self.loads.saturating_sub(1);
                    }
                    if scan != self.scan {
                        continue;
                    }
                    if let (Some(entry), Some(pixels)) = (self.entries.get_mut(index), pixels) {
                        entry.thumb = Some(pixels.buffer());
                    }
                }
                Loaded::Added { copied, error } => {
                    self.adding = false;
                    if let Some(error) = error {
                        self.errors.push(error);
                    }
                    if !copied.is_empty() {
                        self.rescan();
                        // Show the first new picture.
                        if let Some(index) = self
                            .entries
                            .iter()
                            .position(|entry| copied.contains(&entry.path))
                        {
                            self.scroll_target = self.centred_on(index);
                        }
                    }
                }
            }
        }
        changed
    }

    /// A card's width, height and slant (how far its top edge leans right).
    fn card(&self) -> (i32, i32, i32) {
        let (width, height) = self.output;
        let h = ((f64::from(height) * DECK_HEIGHT).round() as i32).clamp(120, 520);
        let w = ((width - 2 * PAD) / ACROSS - GAP).clamp(60, h);
        let slant = (f64::from(h) * SHEAR).round() as i32;
        (w, h, slant)
    }

    /// From one card to the next.
    fn pitch(&self) -> f64 {
        f64::from(self.card().0 + GAP)
    }

    /// The cards and the + card after them, slant included.
    fn content_width(&self) -> f64 {
        let (w, _, slant) = self.card();
        let count = self.entries.len() as i32 + 1;
        f64::from((count * (w + GAP) - GAP + slant).max(0))
    }

    fn max_scroll(&self) -> f64 {
        (self.content_width() - f64::from(self.output.0 - 2 * PAD)).max(0.0)
    }

    /// The scroll that puts card `index` in the middle of the screen.
    fn centred_on(&self, index: usize) -> f64 {
        let (w, _, slant) = self.card();
        let middle = index as f64 * self.pitch() + f64::from(w + slant) / 2.0;
        (middle - f64::from(self.output.0 - 2 * PAD) / 2.0).clamp(0.0, self.max_scroll())
    }

    fn progress(&self) -> f64 {
        (self.rise.position() / 100.0).clamp(0.0, 1.0)
    }

    /// Where the first card's box starts: centred when the deck fits, else
    /// scrolled.
    fn deck_left(&self) -> f64 {
        let content = self.content_width();
        let room = f64::from(self.output.0 - 2 * PAD);
        if content <= room {
            (f64::from(self.output.0) - content) / 2.0
        } else {
            f64::from(PAD) - self.scroll.position()
        }
    }

    /// The deck's top edge when fully open.
    fn deck_top(&self) -> f64 {
        let (_, h, _) = self.card();
        let height = self.output.1;
        f64::from(if self.centered {
            (height - h) / 2
        } else {
            height - BOTTOM - h
        })
    }

    fn on_panel(&self, point: Point<f64, Logical>) -> bool {
        if !self.open || self.progress() < 0.9 {
            return false;
        }
        let (_, h, _) = self.card();
        let top = self.deck_top();
        point.y >= top && point.y < top + f64::from(h)
    }

    /// The card under `point`: a picture, or (one past the last) the +.
    fn thumb_at(&self, point: Point<f64, Logical>) -> Option<usize> {
        if !self.on_panel(point) {
            return None;
        }
        let (w, h, slant) = self.card();
        let y = point.y - self.deck_top();
        // The card's left edge at this height.
        let lean = f64::from(slant) * (1.0 - y / f64::from(h));
        let x = point.x - self.deck_left() - lean;
        if x < 0.0 {
            return None;
        }
        let index = (x / self.pitch()).floor() as usize;
        (x - index as f64 * self.pitch() < f64::from(w) && index <= self.entries.len())
            .then_some(index)
    }

    /// A button went down. Returns whether the picker took it.
    pub fn press(&mut self, point: Point<f64, Logical>) -> bool {
        if !self.on_panel(point) {
            return false;
        }
        self.pressed = Some((point, self.scroll_target, false));
        true
    }

    /// The pointer moved. Returns whether a frame must be drawn.
    pub fn pointer_moved(&mut self, point: Point<f64, Logical>) -> bool {
        if !self.open {
            return false;
        }
        if let Some((start, from, dragged)) = self.pressed {
            // Dragging the strip scrolls it.
            let dx = point.x - start.x;
            let dragged = dragged || dx.abs() > CLICK_SLOP;
            self.pressed = Some((start, from, dragged));
            if dragged {
                self.scroll_target = (from - dx).clamp(0.0, self.max_scroll());
                self.scroll.set_position(self.scroll_target);
                return true;
            }
            return false;
        }
        let hovered = self.thumb_at(point);
        if hovered != self.hovered {
            self.hovered = hovered;
            return true;
        }
        false
    }

    /// A button came up. Returns the picture picked, if any.
    pub fn release(&mut self, point: Point<f64, Logical>) -> Option<PathBuf> {
        let (_, _, dragged) = self.pressed.take()?;
        if dragged {
            return None;
        }
        let index = self.thumb_at(point)?;
        if index == self.entries.len() {
            self.add_pictures();
            return None;
        }
        let path = self.entries.get(index)?.path.clone();
        self.select(path.clone());
        Some(path)
    }

    /// The + button: a file chooser (kdialog, else zenity) on a thread of its
    /// own; the pictures picked are copied into the first folder and the row
    /// is read again.
    fn add_pictures(&mut self) {
        if self.adding {
            return;
        }
        let Some(folder) = self.folders.first().cloned() else {
            return;
        };
        self.adding = true;
        let sender = self.sender.clone();
        let spawned = std::thread::Builder::new()
            .name("veyron-add-wallpapers".into())
            .spawn(move || {
                let (copied, error) = match choose_pictures() {
                    Ok(picked) => copy_into(&picked, &folder),
                    Err(error) => (Vec::new(), Some(error)),
                };
                let _ = sender.send(Loaded::Added { copied, error });
            });
        if spawned.is_err() {
            self.adding = false;
        }
    }

    /// Wheel over the picker scrolls it. Returns whether it took the wheel.
    pub fn scroll(&mut self, point: Point<f64, Logical>, notches: f64, pixels: f64) -> bool {
        if !self.on_panel(point) {
            return false;
        }
        let delta = if notches != 0.0 {
            notches * self.pitch()
        } else {
            pixels
        };
        self.scroll_target = (self.scroll_target + delta).clamp(0.0, self.max_scroll());
        true
    }

    /// Advance the animations and take finished loads. Returns whether a
    /// frame must be drawn.
    pub fn tick(&mut self, now: Instant) -> bool {
        let dt = now.duration_since(self.last_tick).as_secs_f64().min(0.05);
        self.last_tick = now;
        let mut redraw = self.receive(now);
        let target = if self.open { 100.0 } else { 0.0 };
        if !self.rise.is_settled(target, &OPEN) {
            self.rise.step(target, dt, &OPEN);
            if self.rise.is_settled(target, &OPEN) {
                self.rise.set_position(target);
            }
            redraw = true;
        }
        if !self.scroll.is_settled(self.scroll_target, &SCROLL) {
            self.scroll.step(self.scroll_target, dt, &SCROLL);
            if self.scroll.is_settled(self.scroll_target, &SCROLL) {
                self.scroll.set_position(self.scroll_target);
            }
            redraw = true;
        }
        if let Some((_, started)) = &self.incoming {
            if now.duration_since(*started) >= WAVE {
                self.current = self.incoming.take().map(|(picture, _)| picture);
            }
            redraw = true;
        }
        if self.panel_dirty && (self.open || self.progress() > 0.0) {
            self.redraw_panel();
            redraw = true;
        }
        redraw
    }

    /// How long the loop may sleep before the wallpaper needs a frame.
    pub fn next_wake(&self) -> Option<Duration> {
        let target = if self.open { 100.0 } else { 0.0 };
        if self.incoming.is_some()
            || !self.rise.is_settled(target, &OPEN)
            || !self.scroll.is_settled(self.scroll_target, &SCROLL)
        {
            return Some(FRAME);
        }
        if self.loads > 0 {
            return Some(POLL);
        }
        // The file chooser is open: someone is picking, a slow look is enough.
        self.adding.then_some(ADD_POLL)
    }

    /// The picker, front to back, for the top of the frame.
    pub fn picker_elements(&mut self, renderer: &mut GlesRenderer) -> Vec<ZoomElement> {
        let progress = self.progress();
        if progress <= 0.01 {
            return Vec::new();
        }
        let alpha = progress as f32;
        let (w, h, slant) = self.card();
        let size = (w + slant, h);
        let top = self.deck_top() + RISE * (1.0 - progress);
        let left = self.deck_left();
        let (right_edge, mut elements) = (f64::from(self.output.0), Vec::new());
        let selected = self.selected();
        let x_of = |index: usize| left + index as f64 * f64::from(w + GAP);
        // The + card, and the words beside it while there are no pictures.
        {
            let index = self.entries.len();
            let at = Point::from((x_of(index), top));
            if self.hovered == Some(index) {
                if let Some(element) =
                    clipped(renderer, &self.hover_ring, size, at, 0.0, right_edge, alpha)
                {
                    elements.push(element);
                }
            }
            if let Some(element) =
                clipped(renderer, &self.add_tile, size, at, 0.0, right_edge, alpha)
            {
                elements.push(element);
            }
            if self.entries.is_empty() {
                let at = Point::from((
                    x_of(index) + f64::from(w + slant + 16),
                    top + f64::from(h - self.panel_size.1) / 2.0,
                ));
                if let Some(element) = clipped(
                    renderer,
                    &self.panel,
                    self.panel_size,
                    at,
                    0.0,
                    right_edge,
                    alpha,
                ) {
                    elements.push(element);
                }
            }
        }
        for (index, entry) in self.entries.iter().enumerate() {
            let at = Point::from((x_of(index), top));
            if at.x > right_edge || at.x + f64::from(size.0) < 0.0 {
                continue;
            }
            let ring = if selected == Some(index) {
                Some(&self.ring)
            } else if self.hovered == Some(index) {
                Some(&self.hover_ring)
            } else {
                None
            };
            if let Some(ring) = ring {
                if let Some(element) = clipped(renderer, ring, size, at, 0.0, right_edge, alpha) {
                    elements.push(element);
                }
            }
            // The other cards dim a little, so the chosen one stands out.
            let dim = if selected.is_none() || selected == Some(index) {
                1.0
            } else {
                0.82
            };
            let thumb = entry.thumb.as_ref().unwrap_or(&self.blank);
            if let Some(element) = clipped(renderer, thumb, size, at, 0.0, right_edge, alpha * dim)
            {
                elements.push(element);
            }
        }
        // The screen darkens behind the deck.
        self.scrim
            .update(self.output, [0.0, 0.0, 0.0, SCRIM * alpha]);
        elements.push(ZoomElement::from(SceneElement::from(
            SolidColorRenderElement::from_buffer(
                &self.scrim,
                Point::<i32, Physical>::from((0, 0)),
                1.0,
                1.0,
                Kind::Unspecified,
            ),
        )));
        elements
    }

    /// The wallpaper and the wave, front to back, for the back of the frame.
    pub fn background_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        now: Instant,
    ) -> Vec<ZoomElement> {
        let mut elements = Vec::new();
        let (width, height) = self.output;
        if let Some((picture, started)) = &self.incoming {
            let t = (now.duration_since(*started).as_secs_f64() / WAVE.as_secs_f64()).min(1.0);
            let rows = (height + STRIP - 1) / STRIP;
            while self.strip_ids.len() < rows as usize {
                self.strip_ids.push((Id::new(), Id::new()));
            }
            let crest_alpha = 0.3 * (1.0 - t).sqrt() as f32;
            let mut crest = self.colors.accent;
            crest[3] = crest_alpha;
            let commit = CommitCounter::default();
            for row in 0..rows {
                let y = row * STRIP;
                let h = STRIP.min(height - y);
                let revealed = wave_front(t, f64::from(y) + f64::from(h) / 2.0, height);
                let revealed_px = (revealed * f64::from(width)).round() as i32;
                let (strip_id, crest_id) = &self.strip_ids[row as usize];
                if revealed_px > 0 {
                    let x = width - revealed_px.min(width);
                    let src = Rectangle::<f64, Logical>::new(
                        (f64::from(x), f64::from(y)).into(),
                        (f64::from(width - x), f64::from(h)).into(),
                    );
                    if let Ok(inner) = MemoryRenderBufferRenderElement::from_buffer(
                        renderer,
                        Point::<f64, Physical>::from((f64::from(x), f64::from(y))),
                        &picture.buffer,
                        None,
                        Some(src),
                        Some(Size::from((width - x, h))),
                        Kind::Unspecified,
                    ) {
                        elements.push(ZoomElement::from(SceneElement::from(Strip {
                            id: strip_id.clone(),
                            inner,
                        })));
                    }
                }
                if revealed_px > 0 && revealed_px < width + CREST && crest_alpha > 0.01 {
                    let x = width - revealed_px - CREST / 2;
                    let geometry =
                        Rectangle::<i32, Physical>::new((x, y).into(), (CREST, h).into());
                    elements.push(ZoomElement::from(SceneElement::from(
                        SolidColorRenderElement::new(
                            crest_id.clone(),
                            geometry,
                            commit,
                            crest,
                            Kind::Unspecified,
                        ),
                    )));
                }
            }
            // Crests above the strips.
            elements.sort_by_key(|element| match element {
                ZoomElement::Scene(SceneElement::Solid(_)) => 0,
                _ => 1,
            });
        }
        if let Some(picture) = &self.current {
            if let Ok(element) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                Point::<f64, Physical>::from((0.0, 0.0)),
                &picture.buffer,
                None,
                None,
                None,
                Kind::Unspecified,
            ) {
                elements.push(ZoomElement::from(SceneElement::from(element)));
            }
        }
        elements
    }

    fn redraw_panel(&mut self) {
        self.panel_dirty = false;
        let colors = self.colors;
        let (w, h, slant) = self.card();
        // Beside the + card while there are no pictures.
        self.panel_size = (1, 1);
        self.panel = empty_buffer();
        if self.entries.is_empty() {
            if let Some(font) = font() {
                let face = &font.faces[0];
                let pt = crate::notify::portuguese();
                let text = if pt {
                    "Adicione imagens com +"
                } else {
                    "Add pictures with +"
                };
                let text = ellipsize(face, text, 360);
                let size = (face.measure(&text) + 24, face.line_height + 16);
                let mut canvas = Canvas::new(size.0, size.1);
                let (cw, ch) = (size.0 as f32, size.1 as f32);
                let mut back = colors.background;
                back[3] = 0.9;
                for y in 0..size.1 {
                    for x in 0..size.0 {
                        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                        let inside = (0.5 - rounded_rect(px, py, 0.0, 0.0, cw, ch, ch / 2.0))
                            .clamp(0.0, 1.0);
                        canvas.blend(x, y, back, inside);
                    }
                }
                let baseline = (size.1 - face.line_height) / 2 + face.ascent;
                canvas.text(face, &text, 12, baseline, colors.text, font.coverage);
                self.panel_size = size;
                self.panel = buffer_from(&canvas);
            }
        }
        self.add_tile = shear(&canvas_pixels(&add_tile(&colors, (w, h), true)), slant).buffer();
        self.blank = shear(&canvas_pixels(&add_tile(&colors, (w, h), false)), slant).buffer();
        self.ring = ring(colors.accent, (w, h, slant), 4.0);
        let mut hover = colors.text;
        hover[3] = 0.6;
        self.hover_ring = ring(hover, (w, h, slant), 2.0);
    }
}

/// The + card: a card-sized tile with a plus in the middle (or, without
/// it, the card of a picture still loading).
fn add_tile(colors: &Colors, (width, height): (i32, i32), plus_sign: bool) -> Canvas {
    let mut canvas = Canvas::new(width, height);
    let (cx, cy) = (width as f32 / 2.0, height as f32 / 2.0);
    let (arm, thick) = (18.0, 3.6);
    // A dark tile with a faint edge, so it reads over any wallpaper.
    let mut tile_color = colors.background;
    tile_color[3] = 0.82;
    let mut edge = colors.text;
    edge[3] = 0.25;
    for y in 0..height {
        for x in 0..width {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            canvas.blend(x, y, tile_color, 1.0);
            let border = x < 2 || y < 2 || x >= width - 2 || y >= height - 2;
            if border {
                canvas.blend(x, y, edge, 1.0);
            }
            let across = 0.5
                - rounded_rect(
                    px,
                    py,
                    cx - arm,
                    cy - thick / 2.0,
                    cx + arm,
                    cy + thick / 2.0,
                    1.8,
                );
            let down = 0.5
                - rounded_rect(
                    px,
                    py,
                    cx - thick / 2.0,
                    cy - arm,
                    cx + thick / 2.0,
                    cy + arm,
                    1.8,
                );
            let plus = across.max(down).clamp(0.0, 1.0);
            if plus_sign && plus > 0.0 {
                canvas.blend(x, y, colors.text, plus);
            }
        }
    }
    canvas
}

/// A canvas's pixels as a picture (both B G R A, premultiplied).
fn canvas_pixels(canvas: &Canvas) -> Pixels {
    Pixels {
        width: canvas.width,
        height: canvas.height,
        data: canvas.pixels.clone(),
    }
}

/// Lean a picture: each row moves right by `slant` × its height above the
/// bottom, so the rectangle becomes a parallelogram `slant` wider. Rows are
/// resampled, so the slanted edges stay smooth.
fn shear(source: &Pixels, slant: i32) -> Pixels {
    let (w, h) = (source.width, source.height.max(1));
    let width = w + slant.max(0);
    let mut data = vec![0u8; (width * h * 4) as usize];
    let pixel = |x: i64, y: i32| -> [f32; 4] {
        if x < 0 || x >= i64::from(w) {
            return [0.0; 4];
        }
        let index = ((i64::from(y) * i64::from(w) + x) * 4) as usize;
        std::array::from_fn(|c| f32::from(source.data[index + c]))
    };
    for y in 0..h {
        let lean = f64::from(slant) * (1.0 - (f64::from(y) + 0.5) / f64::from(h));
        for x in 0..width {
            let at = f64::from(x) - lean;
            let left = at.floor();
            let t = (at - left) as f32;
            let (a, b) = (pixel(left as i64, y), pixel(left as i64 + 1, y));
            let index = ((y * width + x) * 4) as usize;
            for c in 0..4 {
                data[index + c] = (a[c] * (1.0 - t) + b[c] * t).round() as u8;
            }
        }
    }
    Pixels {
        width,
        height: h,
        data,
    }
}

/// What the + button's file chooser offers: pictures and videos.
const PICKED_TYPES: &str = "*.png *.jpg *.jpeg *.webp *.mp4 *.webm *.mkv *.mov *.m4v \
     *.PNG *.JPG *.JPEG *.WEBP *.MP4 *.WEBM *.MKV *.MOV *.M4V";

/// Ask for pictures with the first file chooser installed. An empty list
/// when nothing was picked.
fn choose_pictures() -> Result<Vec<PathBuf>, String> {
    let pt = crate::notify::portuguese();
    let title = if pt {
        "Adicionar papéis de parede"
    } else {
        "Add wallpapers"
    };
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    let output = if super::on_path("kdialog") {
        super::child_command("kdialog")
            .arg("--title")
            .arg(title)
            .arg("--getopenfilename")
            .arg(&home)
            .arg(PICKED_TYPES)
            .args(["--multiple", "--separate-output"])
            .stdin(std::process::Stdio::null())
            .output()
    } else if super::on_path("zenity") {
        super::child_command("zenity")
            .args(["--file-selection", "--multiple", "--separator=\n"])
            .arg(format!("--title={title}"))
            .arg(format!("--file-filter={PICKED_TYPES}"))
            .stdin(std::process::Stdio::null())
            .output()
    } else {
        return Err(if pt {
            "Instale kdialog (ou zenity) para escolher imagens".to_string()
        } else {
            "Install kdialog (or zenity) to pick pictures".to_string()
        });
    }
    .map_err(|error| error.to_string())?;
    // Cancelled: nothing picked, nothing to report.
    if !output.status.success() {
        return Ok(Vec::new());
    }
    Ok(picked_paths(&String::from_utf8_lossy(&output.stdout)))
}

/// One path per line; only pictures the wallpaper can show.
fn picked_paths(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .filter(|path| is_picture(path) || is_video(path))
        .collect()
}

/// Copy `pictures` into `folder` (created when missing). A name already
/// taken by another file gets a number; the same file is not copied twice.
/// Returns where they are now, and the first failure.
fn copy_into(pictures: &[PathBuf], folder: &std::path::Path) -> (Vec<PathBuf>, Option<String>) {
    let mut copied = Vec::new();
    if pictures.is_empty() {
        return (copied, None);
    }
    if let Err(error) = std::fs::create_dir_all(folder) {
        return (copied, Some(format!("{}: {error}", folder.display())));
    }
    for picture in pictures {
        let Some(name) = picture.file_name() else {
            continue;
        };
        // Already in the folder: nothing to copy.
        if picture.parent() == Some(folder) {
            copied.push(picture.clone());
            continue;
        }
        let mut target = folder.join(name);
        let stem = picture
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let extension = picture
            .extension()
            .map(|ext| ext.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut number = 1;
        while target.exists() {
            if same_file(picture, &target) {
                break;
            }
            target = folder.join(format!("{stem}-{number}.{extension}"));
            number += 1;
        }
        if !target.exists() {
            if let Err(error) = std::fs::copy(picture, &target) {
                return (copied, Some(format!("{}: {error}", picture.display())));
            }
        }
        copied.push(target);
    }
    (copied, None)
}

/// Whether two files have the same size and contents.
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    ma.len() == mb.len() && std::fs::read(a).ok() == std::fs::read(b).ok()
}

/// How much of the row at height `y` the new picture covers (0 to 1, from
/// the right edge), `t` (0 to 1) into the wave. The top leads, so the front
/// runs from the top-right corner to the bottom-left one, rippling.
fn wave_front(t: f64, y: f64, height: i32) -> f64 {
    let eased = if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    };
    let row = (y / f64::from(height.max(1))).clamp(0.0, 1.0);
    let travel = 1.0 + SLANT + RIPPLE * 2.0;
    let ripple =
        RIPPLE * (row * std::f64::consts::TAU * 2.5 + t * std::f64::consts::TAU * 1.5).sin();
    let front = eased * travel - row * SLANT - RIPPLE + ripple;
    if t >= 1.0 {
        1.0
    } else {
        front.clamp(0.0, 1.0)
    }
}

/// `buffer` (`size` pixels) at `at`, cut to the columns between `left` and
/// `right`.
fn clipped(
    renderer: &mut GlesRenderer,
    buffer: &MemoryRenderBuffer,
    size: (i32, i32),
    at: Point<f64, Logical>,
    left: f64,
    right: f64,
    alpha: f32,
) -> Option<ZoomElement> {
    let start = at.x.max(left);
    let end = (at.x + f64::from(size.0)).min(right);
    if end - start < 1.0 {
        return None;
    }
    let src = Rectangle::<f64, Logical>::new(
        (start - at.x, 0.0).into(),
        (end - start, f64::from(size.1)).into(),
    );
    let element = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        Point::<f64, Logical>::from((start, at.y)).to_physical(1.0),
        buffer,
        Some(alpha),
        Some(src),
        Some(Size::from(((end - start).round() as i32, size.1))),
        Kind::Unspecified,
    )
    .ok()?;
    Some(ZoomElement::from(SceneElement::from(element)))
}

fn buffer_from(canvas: &Canvas) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(
        &canvas.pixels,
        Fourcc::Argb8888,
        (canvas.width, canvas.height),
        1,
        Transform::Normal,
        None,
    )
}

/// The outline drawn over a chosen (or hovered) card, slanted like it.
fn ring(color: [f32; 4], (w, h, slant): (i32, i32, i32), stroke: f32) -> MemoryRenderBuffer {
    let mut canvas = Canvas::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let edge = px.min(py).min(w as f32 - px).min(h as f32 - py);
            let amount = (stroke + 0.5 - edge).clamp(0.0, 1.0);
            if amount > 0.0 {
                canvas.blend(x, y, color, amount);
            }
        }
    }
    shear(&canvas_pixels(&canvas), slant).buffer()
}

/// One row of the wave: a slice of the new picture. Each row needs its own
/// id, while every slice comes from the same buffer.
#[derive(Debug)]
pub struct Strip {
    id: Id,
    inner: MemoryRenderBufferRenderElement<GlesRenderer>,
}

impl Element for Strip {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }
    fn location(&self, scale: Scale<f64>) -> Point<i32, Physical> {
        self.inner.location(scale)
    }
    fn src(&self) -> Rectangle<f64, BufferCoords> {
        self.inner.src()
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.inner.geometry(scale)
    }
    fn damage_since(
        &self,
        scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        self.inner.damage_since(scale, commit)
    }
    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.inner.opaque_regions(scale)
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl RenderElement<GlesRenderer> for Strip {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        self.inner.draw(frame, src, dst, damage, opaque_regions)
    }

    fn underlying_storage(&self, renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        self.inner.underlying_storage(renderer)
    }
}

/// Colours of the picker and the wave crest.
#[derive(Debug, Clone, Copy)]
struct Colors {
    background: [f32; 4],
    accent: [f32; 4],
    text: [f32; 4],
}

impl Colors {
    fn from_palette(palette: Option<&Palette>) -> Self {
        let role =
            |name: &str, fallback: [f32; 4]| palette.and_then(|p| p.rgba(name)).unwrap_or(fallback);
        let mut background = role("surface_container", [0.13, 0.12, 0.15, 1.0]);
        background[3] = 0.97;
        let text = role("on_surface", [0.9, 0.88, 0.91, 1.0]);
        Self {
            background,
            accent: role("primary", [0.81, 0.74, 1.0, 1.0]),
            text,
        }
    }
}

/// A file the live wallpaper plays (mp4, webm, mkv…).
pub(super) fn is_video(path: &Path) -> bool {
    super::livewall::LiveWall::is_video(path)
}

fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp"
            )
        })
}

/// The pictures in `folders` (three levels deep), sorted. A KDE wallpaper
/// package (`Name/contents/images/WxH.png`) counts once, with the size
/// closest to the output's shape.
pub fn scan_folders(folders: &[PathBuf], output: (i32, i32)) -> Vec<PathBuf> {
    let mut plain = Vec::new();
    let mut packages: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    let mut stack: Vec<(PathBuf, usize)> = folders.iter().map(|f| (f.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < 3 {
                    stack.push((path, depth + 1));
                }
            } else if is_video(&path) {
                plain.push(path);
            } else if is_picture(&path) {
                match package_root(&path) {
                    Some(root) => packages.entry(root).or_default().push(path),
                    None => plain.push(path),
                }
            }
        }
    }
    let ratio = f64::from(output.0) / f64::from(output.1.max(1));
    for (_, mut candidates) in packages {
        candidates.sort_by(|a, b| {
            let score = |path: &PathBuf| {
                let dark = path.components().any(|c| c.as_os_str() == "images_dark");
                let shape = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .and_then(|stem| stem.split_once('x'))
                    .and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?)))
                    .map_or(9.0, |(w, h)| (w / h.max(1.0) - ratio).abs());
                (dark, (shape * 1000.0) as i64)
            };
            score(a).cmp(&score(b))
        });
        if let Some(best) = candidates.into_iter().next() {
            plain.push(best);
        }
    }
    plain.sort();
    plain.dedup();
    plain
}

/// `Name` for `Name/contents/images/file` and `Name/contents/images_dark/file`.
fn package_root(path: &Path) -> Option<PathBuf> {
    let images = path.parent()?;
    let name = images.file_name()?.to_str()?;
    if name != "images" && name != "images_dark" {
        return None;
    }
    let contents = images.parent()?;
    (contents.file_name()? == "contents").then(|| contents.parent().map(Path::to_path_buf))?
}

fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".cache"))
        })?;
    Some(base.join("veyron").join("thumbs"))
}

/// A thumbnail with rounded corners: from the cache, or decoded and cached.
fn thumbnail(path: &Path, size: (i32, i32)) -> Option<Pixels> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path).ok()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    meta.len().hash(&mut hasher);
    meta.modified().ok().hash(&mut hasher);
    size.hash(&mut hasher);
    let cached = cache_dir().map(|dir| dir.join(format!("{:016x}.bgra", hasher.finish())));
    let expected = (size.0 * size.1 * 4) as usize;
    let data = match cached
        .as_ref()
        .and_then(|file| std::fs::read(file).ok())
        .filter(|data| data.len() == expected)
    {
        Some(data) => data,
        None => {
            let pixels = if is_video(path) {
                video_frame(path, size)?
            } else {
                decode_cover(path, size).ok()?
            };
            if let Some(file) = &cached {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(file, &pixels.data);
            }
            pixels.data
        }
    };
    let mut pixels = Pixels {
        width: size.0,
        height: size.1,
        data,
    };
    if is_video(path) {
        play_badge(&mut pixels);
    }
    Some(pixels)
}

/// A frame from a second into `path` (the first, for shorter clips),
/// scaled to cover `size` and cropped evenly, by ffmpeg.
fn video_frame(path: &Path, (width, height): (i32, i32)) -> Option<Pixels> {
    let expected = (width * height * 4) as usize;
    let filter = format!(
        "scale={width}:{height}:force_original_aspect_ratio=increase,crop={width}:{height}"
    );
    for seek in ["1", "0"] {
        let output = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-ss", seek, "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-vf", &filter])
            .args(["-f", "rawvideo", "-pix_fmt", "bgra", "-"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if output.status.success() && output.stdout.len() == expected {
            return Some(Pixels {
                width,
                height,
                data: output.stdout,
            });
        }
    }
    tracing::debug!(path = %path.display(), "no frame for the video's card (is ffmpeg installed?)");
    None
}

/// A ▶ in a dark disc in the middle of a video's card.
fn play_badge(pixels: &mut Pixels) {
    let mut canvas = Canvas {
        width: pixels.width,
        height: pixels.height,
        pixels: std::mem::take(&mut pixels.data),
    };
    let (cx, cy) = (pixels.width as f32 / 2.0, pixels.height as f32 / 2.0);
    let radius = (pixels.height as f32 * 0.16).clamp(14.0, 30.0);
    canvas.disc(cx, cy, radius, [0.0, 0.0, 0.0, 0.55]);
    // The triangle, its weight a little right of centre as the eye wants.
    let size = radius * 0.62;
    let a = (cx - size * 0.45, cy - size * 0.75);
    let b = (cx - size * 0.45, cy + size * 0.75);
    let c = (cx + size * 0.85, cy);
    let edge = |p: (f32, f32), q: (f32, f32), x: f32, y: f32| {
        (q.0 - p.0) * (y - p.1) - (q.1 - p.1) * (x - p.0)
    };
    let (x0, x1) = (a.0.floor() as i32, c.0.ceil() as i32);
    let (y0, y1) = (a.1.floor() as i32, b.1.ceil() as i32);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let mut inside = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let (px, py) = (
                        x as f32 + (sx as f32 + 0.5) / 4.0,
                        y as f32 + (sy as f32 + 0.5) / 4.0,
                    );
                    let (e0, e1, e2) = (edge(a, b, px, py), edge(b, c, px, py), edge(c, a, px, py));
                    if (e0 <= 0.0 && e1 <= 0.0 && e2 <= 0.0)
                        || (e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0)
                    {
                        inside += 1;
                    }
                }
            }
            if inside > 0 {
                canvas.blend(x, y, [1.0, 1.0, 1.0, 0.95], inside as f32 / 16.0);
            }
        }
    }
    pixels.data = canvas.pixels;
}

#[cfg(feature = "orb-shell")]
struct FrostSource<'a> {
    width: i32,
    height: i32,
    data: &'a [u8],
}

/// A small, heavily blurred copy of the wallpaper: what the glass shell's
/// panels show through their glass. One pixel stands for `FROST` × `FROST`
/// of the screen.
#[cfg(feature = "orb-shell")]
#[derive(Debug, Clone)]
pub struct Backdrop {
    pub width: i32,
    pub height: i32,
    /// B G R A, opaque.
    pub data: std::sync::Arc<[u8]>,
}

#[cfg(feature = "orb-shell")]
pub const FROST: i32 = 8;

#[cfg(feature = "orb-shell")]
impl Backdrop {
    /// The colour at screen point (`x`, `y`), smoothly in between pixels.
    pub fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        let fx = (x / FROST as f32 - 0.5).clamp(0.0, (self.width - 1) as f32);
        let fy = (y / FROST as f32 - 0.5).clamp(0.0, (self.height - 1) as f32);
        let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let at = |x: i32, y: i32, channel: usize| {
            f32::from(self.data[((y * self.width + x) * 4) as usize + channel]) / 255.0
        };
        let mut out = [0.0, 0.0, 0.0, 1.0];
        // B G R in the buffer; R G B out.
        for (index, channel) in [2usize, 1, 0].into_iter().enumerate() {
            let top = at(x0, y0, channel) * (1.0 - tx) + at(x1, y0, channel) * tx;
            let bottom = at(x0, y1, channel) * (1.0 - tx) + at(x1, y1, channel) * tx;
            out[index] = top * (1.0 - ty) + bottom * ty;
        }
        out
    }

    pub fn buffer(&self) -> MemoryRenderBuffer {
        MemoryRenderBuffer::from_slice(
            &self.data,
            Fourcc::Argb8888,
            (self.width, self.height),
            1,
            Transform::Normal,
            None,
        )
    }
}

/// The wallpaper, shrunk `FROST` times, blurred (three box passes, close
/// to a gaussian) and a little more saturated, like frosted glass.
#[cfg(feature = "orb-shell")]
fn frost(pixels: &Pixels) -> Backdrop {
    frost_bgra(pixels.width, pixels.height, &pixels.data)
}

/// [`frost`] of a B G R A picture `width` × `height` (a video's frame).
#[cfg(feature = "orb-shell")]
pub(super) fn frost_bgra(width: i32, height: i32, data: &[u8]) -> Backdrop {
    let pixels = FrostSource {
        width,
        height,
        data,
    };
    let (w, h) = (
        (pixels.width + FROST - 1) / FROST,
        (pixels.height + FROST - 1) / FROST,
    );
    let mut small = vec![[0.0f32; 3]; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0.0f32; 3];
            let mut count = 0.0f32;
            for sy in (y * FROST)..((y + 1) * FROST).min(pixels.height) {
                for sx in (x * FROST)..((x + 1) * FROST).min(pixels.width) {
                    let at = ((sy * pixels.width + sx) * 4) as usize;
                    for (channel, total) in sum.iter_mut().enumerate() {
                        *total += f32::from(pixels.data[at + channel]);
                    }
                    count += 1.0;
                }
            }
            small[(y * w + x) as usize] = sum.map(|total| total / count.max(1.0));
        }
    }
    let radius = 2i32;
    for _ in 0..3 {
        for horizontal in [true, false] {
            let source = small.clone();
            for y in 0..h {
                for x in 0..w {
                    let mut sum = [0.0f32; 3];
                    for step in -radius..=radius {
                        let (sx, sy) = if horizontal {
                            ((x + step).clamp(0, w - 1), y)
                        } else {
                            (x, (y + step).clamp(0, h - 1))
                        };
                        let pixel = source[(sy * w + sx) as usize];
                        for channel in 0..3 {
                            sum[channel] += pixel[channel];
                        }
                    }
                    small[(y * w + x) as usize] = sum.map(|total| total / (2 * radius + 1) as f32);
                }
            }
        }
    }
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for [b, g, r] in small {
        let grey = 0.299 * r + 0.587 * g + 0.114 * b;
        let saturate = |c: f32| (grey + (c - grey) * 1.25).clamp(0.0, 255.0) as u8;
        data.extend_from_slice(&[saturate(b), saturate(g), saturate(r), 255]);
    }
    Backdrop {
        width: w,
        height: h,
        data: data.into(),
    }
}

/// Decode `path` and scale it to cover `size`, cropping the overflow
/// evenly; B G R A, premultiplied.
#[cfg(feature = "wallpaper")]
fn decode_cover(path: &Path, size: (i32, i32)) -> Result<Pixels, String> {
    use image::imageops::FilterType;
    let error = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let picture = image::ImageReader::open(path)
        .map_err(|e| error(&e))?
        .with_guessed_format()
        .map_err(|e| error(&e))?
        .decode()
        .map_err(|e| error(&e))?
        .into_rgba8();
    let (width, height) = (size.0.max(1) as u32, size.1.max(1) as u32);
    let (pw, ph) = picture.dimensions();
    let scale = (f64::from(width) / f64::from(pw)).max(f64::from(height) / f64::from(ph));
    let scaled_w = ((f64::from(pw) * scale).ceil() as u32).max(width);
    let scaled_h = ((f64::from(ph) * scale).ceil() as u32).max(height);
    let scaled = if scale < 1.0 {
        image::imageops::thumbnail(&picture, scaled_w, scaled_h)
    } else {
        image::imageops::resize(&picture, scaled_w, scaled_h, FilterType::Triangle)
    };
    let (x0, y0) = ((scaled_w - width) / 2, (scaled_h - height) / 2);
    let mut data = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let [r, g, b, a] = scaled.get_pixel(x0 + x, y0 + y).0;
            let premultiply = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            data.extend_from_slice(&[premultiply(b), premultiply(g), premultiply(r), a]);
        }
    }
    Ok(Pixels {
        width: width as i32,
        height: height as i32,
        data,
    })
}

#[cfg(not(feature = "wallpaper"))]
fn decode_cover(path: &Path, _size: (i32, i32)) -> Result<Pixels, String> {
    Err(format!(
        "{}: this build has no wallpaper support (the `wallpaper` feature)",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wave_starts_top_right_and_ends_bottom_left() {
        let height = 768;
        // Early on the top row is revealed, the bottom row not yet.
        assert!(wave_front(0.35, 0.0, height) > 0.0);
        assert_eq!(wave_front(0.05, f64::from(height), height), 0.0);
        // The front moves forward and covers everything at the end.
        let mut last = 0.0;
        for step in 0..=20 {
            let t = f64::from(step) / 20.0;
            let middle = wave_front(t, 384.0, height);
            assert!(middle + RIPPLE * 2.0 >= last, "front goes back at {t}");
            last = middle;
        }
        for y in [0.0, 384.0, 768.0] {
            assert_eq!(wave_front(1.0, y, height), 1.0);
        }
    }

    #[test]
    fn picked_pictures_are_copied_once_and_names_do_not_clash() {
        let root = std::env::temp_dir().join(format!("veyron-add-{}", std::process::id()));
        let from = root.join("Downloads");
        let folder = root.join("Wallpapers");
        std::fs::create_dir_all(&from).expect("dirs");
        std::fs::write(from.join("mar.jpg"), b"sea").expect("file");
        std::fs::write(from.join("notes.txt"), b"no").expect("file");
        let picked = picked_paths(&format!(
            "{}\n{}\n\n",
            from.join("mar.jpg").display(),
            from.join("notes.txt").display()
        ));
        assert_eq!(picked, vec![from.join("mar.jpg")], "only pictures");
        let (copied, error) = copy_into(&picked, &folder);
        assert_eq!(error, None);
        assert_eq!(copied, vec![folder.join("mar.jpg")]);
        // The same picture again: no second copy.
        let (again, _) = copy_into(&picked, &folder);
        assert_eq!(again, vec![folder.join("mar.jpg")]);
        // Another picture with the same name gets a number.
        let other = root.join("mar.jpg");
        std::fs::write(&other, b"other sea").expect("file");
        let (numbered, _) = copy_into(std::slice::from_ref(&other), &folder);
        assert_eq!(numbered, vec![folder.join("mar-1.jpg")]);
        let count = std::fs::read_dir(&folder).map_or(0, Iterator::count);
        std::fs::remove_dir_all(&root).ok();
        assert_eq!(count, 2);
    }

    #[test]
    fn the_plus_card_sits_after_the_last_picture_and_cards_lean() {
        let mut wallpaper = Wallpaper::default();
        wallpaper.set_output(1366, 768);
        wallpaper.entries = (0..3)
            .map(|i| Entry {
                path: PathBuf::from(format!("/w/{i}.png")),
                thumb: None,
            })
            .collect();
        wallpaper.open = true;
        wallpaper.rise.set_position(100.0);
        let (w, h, slant) = wallpaper.card();
        assert!(h > w, "tall cards");
        let pitch = wallpaper.pitch();
        let left = wallpaper.deck_left();
        let top = wallpaper.deck_top();
        // Near the bottom the card starts at its box; near the top, `slant`
        // further right.
        let bottom = top + f64::from(h) - 1.0;
        let high = top + 1.0;
        let x = |slot: f64| left + slot * pitch + 10.0;
        assert_eq!(wallpaper.thumb_at((x(2.0), bottom).into()), Some(2));
        assert_eq!(
            wallpaper.thumb_at((x(2.0), high).into()),
            Some(1),
            "leans right"
        );
        assert_eq!(
            wallpaper.thumb_at((x(3.0), bottom).into()),
            Some(3),
            "the + card"
        );
        assert_eq!(
            wallpaper.content_width(),
            4.0 * pitch - f64::from(GAP) + f64::from(slant)
        );
    }

    #[test]
    fn the_arrows_walk_the_deck_and_use_each_picture() {
        let mut wallpaper = Wallpaper::default();
        wallpaper.set_output(1366, 768);
        wallpaper.entries = (0..3)
            .map(|i| Entry {
                path: PathBuf::from(format!("/w/{i}.png")),
                thumb: None,
            })
            .collect();
        wallpaper.open = true;
        wallpaper.want = Some(PathBuf::from("/w/1.png"));
        assert_eq!(wallpaper.step(1), Some(PathBuf::from("/w/2.png")));
        assert_eq!(
            wallpaper.step(1),
            Some(PathBuf::from("/w/2.png")),
            "stops at the end"
        );
        assert_eq!(wallpaper.step(-2), Some(PathBuf::from("/w/0.png")));
    }

    #[test]
    fn a_video_card_plays_the_video_and_keeps_the_picture_underneath() {
        let mut wallpaper = Wallpaper::default();
        wallpaper.set_output(1366, 768);
        wallpaper.entries = ["/w/0.png", "/w/1.mp4", "/w/2.png"]
            .iter()
            .map(|path| Entry {
                path: PathBuf::from(path),
                thumb: None,
            })
            .collect();
        wallpaper.open = true;
        wallpaper.rise.set_position(100.0);
        wallpaper.want = Some(PathBuf::from("/w/0.png"));
        // A click on the video's card.
        let (_, h, _) = wallpaper.card();
        let point: Point<f64, Logical> = (
            wallpaper.deck_left() + wallpaper.pitch() + 10.0,
            wallpaper.deck_top() + f64::from(h) - 1.0,
        )
            .into();
        assert!(wallpaper.press(point));
        assert_eq!(wallpaper.release(point), Some(PathBuf::from("/w/1.mp4")));
        assert_eq!(wallpaper.selected(), Some(1), "the video's card is marked");
        assert_eq!(
            wallpaper.want,
            Some(PathBuf::from("/w/0.png")),
            "the picture stays"
        );
        // The arrows walk on to a picture: the video lets go.
        assert_eq!(wallpaper.step(1), Some(PathBuf::from("/w/2.png")));
        assert_eq!(wallpaper.video, None);
    }

    #[test]
    fn the_folders_list_videos_and_the_file_chooser_takes_them() {
        let dir = std::env::temp_dir().join(format!("veyron-video-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        for name in ["a.png", "b.mp4", "c.webm", "d.txt"] {
            std::fs::write(dir.join(name), b"").expect("a file");
        }
        let names: Vec<String> = scan_folders(std::slice::from_ref(&dir), (1366, 768))
            .iter()
            .map(|path| {
                path.file_name()
                    .expect("a name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, ["a.png", "b.mp4", "c.webm"]);
        assert_eq!(
            picked_paths("/x/a.MP4\n/x/b.txt\n/x/c.jpg\n").len(),
            2,
            "videos and pictures, nothing else"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The card of a video: its frame from ffmpeg, with a ▶ in the middle.
    /// Skipped where ffmpeg is not installed.
    #[test]
    fn a_video_card_shows_a_frame_and_a_play_sign() {
        let dir = std::env::temp_dir().join(format!("veyron-video-card-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a folder");
        let video = dir.join("red.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=320x180:d=2",
            ])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&video)
            .status();
        if !made.is_ok_and(|status| status.success()) {
            eprintln!("ffmpeg missing: skipped");
            return;
        }
        let pixels = video_frame(&video, (120, 200)).expect("a frame");
        let mut card = Pixels {
            width: pixels.width,
            height: pixels.height,
            data: pixels.data.clone(),
        };
        play_badge(&mut card);
        let at = |pixels: &Pixels, x: i32, y: i32| {
            let index = ((y * pixels.width + x) * 4) as usize;
            [
                pixels.data[index],
                pixels.data[index + 1],
                pixels.data[index + 2],
            ]
        };
        let corner = at(&card, 3, 3);
        assert!(
            corner[2] > 200 && corner[1] < 60 && corner[0] < 60,
            "red: {corner:?}"
        );
        let middle = at(&card, 60, 100);
        assert!(middle.iter().all(|c| *c > 200), "white ▶: {middle:?}");
        #[cfg(any(feature = "wallpaper", feature = "orb-shell"))]
        if let Some(dir) = std::env::var_os("VEYRON_PREVIEW") {
            let rgba: Vec<u8> = card
                .data
                .chunks(4)
                .flat_map(|p| [p[2], p[1], p[0], 255])
                .collect();
            image::save_buffer(
                PathBuf::from(dir).join("video-card.png"),
                &rgba,
                card.width as u32,
                card.height as u32,
                image::ExtendedColorType::Rgba8,
            )
            .expect("save");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_slanted_card_is_wider_by_its_slant_and_clear_in_the_corners() {
        let source = Pixels {
            width: 10,
            height: 8,
            data: vec![255; 10 * 8 * 4],
        };
        let leaned = shear(&source, 4);
        assert_eq!((leaned.width, leaned.height), (14, 8));
        // Top left is empty, bottom right is empty, the middle is full.
        assert_eq!(leaned.data[3], 0);
        let last = ((8 * 14) - 1) * 4;
        assert_eq!(leaned.data[last + 3], 0);
        let middle = ((4 * 14) + 7) * 4;
        assert_eq!(leaned.data[middle + 3], 255);
    }

    #[test]
    fn kde_packages_count_once_with_the_closest_shape() {
        let root = std::env::temp_dir().join(format!("veyron-walls-{}", std::process::id()));
        let images = root.join("Next/contents/images");
        let dark = root.join("Next/contents/images_dark");
        std::fs::create_dir_all(&images).expect("dirs");
        std::fs::create_dir_all(&dark).expect("dirs");
        for name in ["1440x2960.png", "5120x2880.png", "7680x2160.png"] {
            std::fs::write(images.join(name), b"").expect("file");
            std::fs::write(dark.join(name), b"").expect("file");
        }
        std::fs::write(root.join("beach.JPG"), b"").expect("file");
        std::fs::write(root.join("notes.txt"), b"").expect("file");
        let found = scan_folders(std::slice::from_ref(&root), (1366, 768));
        std::fs::remove_dir_all(&root).ok();
        assert_eq!(
            found,
            vec![images.join("5120x2880.png"), root.join("beach.JPG")]
        );
    }

    #[cfg(feature = "wallpaper")]
    #[test]
    fn pictures_are_scaled_to_cover_and_cropped_evenly() {
        let path = std::env::temp_dir().join(format!("veyron-wall-{}.png", std::process::id()));
        // 40x10: left half red, right half blue.
        let picture = image::RgbaImage::from_fn(40, 10, |x, _| {
            if x < 20 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            }
        });
        picture.save(&path).expect("png");
        let pixels = decode_cover(&path, (20, 20)).expect("decodes");
        std::fs::remove_file(&path).ok();
        assert_eq!((pixels.width, pixels.height), (20, 20));
        // B G R A: the left edge is red, the right edge blue.
        assert_eq!(&pixels.data[0..4], &[0, 0, 255, 255]);
        let last = ((20 * 20 - 1) * 4) as usize;
        assert_eq!(&pixels.data[last..last + 4], &[255, 0, 0, 255]);
    }
}
