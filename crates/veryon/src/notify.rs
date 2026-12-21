//! Veryon's own notifications: small rectangular cards in the top-left corner
//! of the screen that tell what just changed (the colours, the layout, the
//! infinite canvas, a configuration error).
//!
//! A card has a title, an optional description and a close button (×). It
//! slides in, stays for `behavior.notification_timeout` seconds (longer while
//! the pointer rests on it), then rises while it fades away; the cards below
//! move up into its place. Clicking × closes it at once.
//!
//! Text is drawn by the compositor itself from a small glyph atlas
//! (`assets/notify-font.bin`, Noto Sans, regenerated with `contrib/fontgen`),
//! so this works the same in the lite edition and needs no font library or
//! notification daemon. Cards are rendered once on the CPU into a memory
//! buffer; the animation only moves and fades that buffer, and the event loop
//! wakes up for it only while a card is moving.

use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                Kind,
            },
            gles::GlesRenderer,
        },
    },
    utils::{Logical, Point, Transform},
};
use veryon_core::Palette;

use crate::ui::{ellipsize, font, rounded_rect, wrap, Canvas, Font};

/// Distance from the top-left corner of the usable area.
const MARGIN: i32 = 4;
/// Vertical space between two cards.
const SPACING: i32 = 8;
const PADDING: i32 = 12;
/// Width of the accent stripe on the left edge of a card.
const ACCENT: i32 = 4;
/// Space kept on the right of the text for the close button.
const CLOSE_AREA: i32 = 22;
const MIN_WIDTH: i32 = 220;
const MAX_WIDTH: i32 = 360;
const RADIUS: f32 = 10.0;
const BODY_LINES: usize = 4;
/// Cards on screen at once; older ones leave when a new one arrives.
const MAX_CARDS: usize = 4;

const ENTER: Duration = Duration::from_millis(180);
const EXIT: Duration = Duration::from_millis(450);
/// How far a card rises while it fades out.
const RISE: f64 = 28.0;
/// How far left of its place a card starts when it slides in.
const SLIDE: f64 = 16.0;
/// Extra time on screen for a card with a description.
const BODY_EXTRA: Duration = Duration::from_secs(2);
/// A card under the pointer stays at least this long after it leaves.
const HOVER_GRACE: Duration = Duration::from_secs(1);
const FRAME: Duration = Duration::from_millis(16);

/// What the user sees, in their language (Portuguese or English, from the
/// locale environment).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Message {
    ColorsChanged,
    DesignChanged,
    CanvasOn,
    CanvasOnHelp,
    CanvasOff,
    Layout,
    Profile,
    ConfigReloaded,
    ConfigError,
    ConfigPartial,
    ProgramMissing,
    NoTerminal,
    NoTerminalHelp,
    NoLauncher,
    NoLauncherHelp,
}

impl Message {
    pub fn text(self) -> &'static str {
        let pt = portuguese();
        match self {
            Message::ColorsChanged if pt => "O sistema mudou de cor",
            Message::ColorsChanged => "The system changed colour",
            Message::DesignChanged if pt => "O estilo das janelas mudou",
            Message::DesignChanged => "The window style changed",
            Message::CanvasOn if pt => "Canvas infinito ativado",
            Message::CanvasOn => "Infinite canvas on",
            Message::CanvasOnHelp if pt => {
                "Super + roda: zoom · arraste o fundo para mover · Super + 0: \
                 visão normal · Super + Alt + I: desativar"
            }
            Message::CanvasOnHelp => {
                "Super + wheel: zoom · drag the background to move · Super + 0: \
                 plain view · Super + Alt + I: turn off"
            }
            Message::CanvasOff if pt => "Canvas infinito desativado",
            Message::CanvasOff => "Infinite canvas off",
            Message::Layout if pt => "Layout",
            Message::Layout => "Layout",
            Message::Profile if pt => "Perfil",
            Message::Profile => "Profile",
            Message::ConfigReloaded if pt => "Configuração aplicada",
            Message::ConfigReloaded => "Configuration applied",
            Message::ConfigError if pt => "Erro na configuração",
            Message::ConfigError => "Configuration error",
            Message::ConfigPartial if pt => "Parte da configuração foi ignorada",
            Message::ConfigPartial => "Part of the configuration was skipped",
            Message::ProgramMissing if pt => "Programa não encontrado",
            Message::ProgramMissing => "Program not found",
            Message::NoTerminal if pt => "Nenhum terminal encontrado",
            Message::NoTerminal => "No terminal found",
            Message::NoTerminalHelp if pt => {
                "Instale foot, kitty ou alacritty, ou defina $TERMINAL."
            }
            Message::NoTerminalHelp => "Install foot, kitty or alacritty, or set $TERMINAL.",
            Message::NoLauncher if pt => "Nenhum lançador de apps encontrado",
            Message::NoLauncher => "No app launcher found",
            Message::NoLauncherHelp if pt => {
                "Instale fuzzel (ou wofi, rofi, bemenu) ou defina behavior.launcher."
            }
            Message::NoLauncherHelp => {
                "Install fuzzel (or wofi, rofi, bemenu) or set behavior.launcher."
            }
        }
    }
}

/// Whether messages should be in Portuguese: the first set of `LC_ALL`,
/// `LC_MESSAGES` and `LANG` names a Portuguese locale.
pub(crate) fn portuguese() -> bool {
    static PORTUGUESE: OnceLock<bool> = OnceLock::new();
    *PORTUGUESE.get_or_init(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty())
            .is_some_and(|value| value.starts_with("pt"))
    })
}

/// The notifications on screen, newest first.
#[derive(Debug, Default)]
pub struct Notifications {
    cards: Vec<Card>,
    /// Pointer position (output coordinates) while it is over a card.
    pointer: Option<Point<f64, Logical>>,
}

#[derive(Debug)]
struct Card {
    title: String,
    body: Option<String>,
    buffer: MemoryRenderBuffer,
    width: i32,
    height: i32,
    shown: Instant,
    deadline: Instant,
    closing: Option<Instant>,
    /// Current vertical offset in the stack, easing towards its slot.
    y: f64,
    last_tick: Instant,
    close_hovered: bool,
}

/// What a press on the notifications hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Close,
    Card,
}

impl Notifications {
    /// Show a card, or refresh the newest one if it says the same thing (so
    /// pressing a theme key repeatedly does not pile cards up).
    pub fn push(
        &mut self,
        title: &str,
        body: Option<&str>,
        palette: &Palette,
        timeout_secs: u32,
        now: Instant,
    ) {
        let Some(font) = font() else {
            tracing::warn!("notification font unavailable");
            return;
        };
        let mut timeout = Duration::from_secs(u64::from(timeout_secs.clamp(1, 60)));
        if body.is_some() {
            timeout += BODY_EXTRA;
        }
        let colors = Colors::from_palette(palette);
        if let Some(newest) = self
            .cards
            .first_mut()
            .filter(|card| card.closing.is_none() && card.title == title)
        {
            newest.body = body.map(str::to_string);
            newest.deadline = now + timeout;
            newest.redraw(font, &colors);
            return;
        }
        let mut card = Card {
            title: title.to_string(),
            body: body.map(str::to_string),
            buffer: MemoryRenderBuffer::new(Fourcc::Argb8888, (1, 1), 1, Transform::Normal, None),
            width: 1,
            height: 1,
            shown: now,
            deadline: now + timeout,
            closing: None,
            y: 0.0,
            last_tick: now,
            close_hovered: false,
        };
        card.redraw(font, &colors);
        self.cards.insert(0, card);
        // The others make room by sliding down, from where they are.
        let pushed = f64::from(self.cards[0].height + SPACING);
        for card in self.cards.iter_mut().skip(1) {
            card.y -= pushed;
        }
        for card in self.cards.iter_mut().skip(MAX_CARDS) {
            card.closing.get_or_insert(now);
        }
    }

    /// Draw every card again with the palette's colours (after a theme change).
    pub fn restyle(&mut self, palette: &Palette) {
        let Some(font) = font() else {
            return;
        };
        let colors = Colors::from_palette(palette);
        for card in &mut self.cards {
            card.redraw(font, &colors);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cards.is_empty()
    }

    /// Advance timers and animations. Returns whether the cards look
    /// different, so the frame must be redrawn.
    pub fn tick(&mut self, now: Instant, origin: Point<i32, Logical>) -> bool {
        if self.cards.is_empty() {
            return false;
        }
        let hovered = self.hovered(origin, now);
        let mut changed = false;
        for (index, card) in self.cards.iter_mut().enumerate() {
            if Some(index) == hovered && card.closing.is_none() {
                card.deadline = card.deadline.max(now + HOVER_GRACE);
            }
            if card.closing.is_none() && now >= card.deadline {
                card.closing = Some(now);
                changed = true;
            }
            if now.saturating_duration_since(card.shown) < ENTER + FRAME || card.closing.is_some() {
                changed = true;
            }
        }
        // Ease every card towards its slot (y = 0 is the slot itself).
        for card in &mut self.cards {
            let dt = now.saturating_duration_since(card.last_tick).as_secs_f64();
            card.last_tick = now;
            if card.y.abs() > 0.5 {
                card.y -= card.y * (dt * 14.0).min(1.0);
                changed = true;
            } else if card.y != 0.0 {
                card.y = 0.0;
                changed = true;
            }
        }
        // Finished cards leave; the ones below keep their place on screen and
        // then glide up into the freed slot.
        let mut freed = 0.0;
        let mut kept = Vec::with_capacity(self.cards.len());
        for mut card in std::mem::take(&mut self.cards) {
            let done = card
                .closing
                .is_some_and(|since| now.saturating_duration_since(since) >= EXIT);
            if done {
                freed += f64::from(card.height + SPACING);
                changed = true;
            } else {
                card.y += freed;
                kept.push(card);
            }
        }
        self.cards = kept;
        changed
    }

    /// How long the event loop may sleep before the cards need attention.
    pub fn next_wake(&self, now: Instant) -> Option<Duration> {
        self.cards
            .iter()
            .map(|card| {
                let moving = card.closing.is_some()
                    || card.y != 0.0
                    || now.saturating_duration_since(card.shown) < ENTER + FRAME;
                if moving {
                    FRAME
                } else {
                    card.deadline.saturating_duration_since(now).max(FRAME)
                }
            })
            .min()
    }

    /// Render elements, front to back, with the stack's top-left corner at
    /// `origin` (output coordinates).
    pub fn elements(
        &self,
        renderer: &mut GlesRenderer,
        origin: Point<i32, Logical>,
        now: Instant,
    ) -> Vec<MemoryRenderBufferRenderElement<GlesRenderer>> {
        self.layout(origin, now)
            .into_iter()
            .filter_map(|(card, location, alpha)| {
                MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    location.to_physical(1.0),
                    &card.buffer,
                    Some(alpha),
                    None,
                    None,
                    Kind::Unspecified,
                )
                .map_err(|error| tracing::warn!(?error, "could not upload a notification"))
                .ok()
            })
            .collect()
    }

    /// The pointer moved to `point` (output coordinates). Returns whether a
    /// card must be redrawn (the close button lit up or went dark).
    pub fn pointer_moved(
        &mut self,
        point: Point<f64, Logical>,
        origin: Point<i32, Logical>,
        palette: &Palette,
        now: Instant,
    ) -> bool {
        if self.cards.is_empty() {
            self.pointer = None;
            return false;
        }
        self.pointer = Some(point);
        let hit = self.hit_card(point, origin, now);
        let Some(font) = font() else {
            return false;
        };
        let colors = Colors::from_palette(palette);
        let mut changed = false;
        for (index, card) in self.cards.iter_mut().enumerate() {
            let lit = hit == Some((index, Hit::Close));
            if card.close_hovered != lit {
                card.close_hovered = lit;
                card.redraw(font, &colors);
                changed = true;
            }
        }
        if hit.is_none() {
            self.pointer = None;
        }
        changed
    }

    /// A button press at `point`. Returns what it hit; the close button
    /// starts the card's exit at once. A hit must not reach the windows.
    pub fn press(
        &mut self,
        point: Point<f64, Logical>,
        origin: Point<i32, Logical>,
        now: Instant,
    ) -> Option<Hit> {
        let (index, hit) = self.hit_card(point, origin, now)?;
        if hit == Hit::Close {
            self.cards[index].closing.get_or_insert(now);
        }
        Some(hit)
    }

    fn hovered(&self, origin: Point<i32, Logical>, now: Instant) -> Option<usize> {
        let point = self.pointer?;
        self.hit_card(point, origin, now).map(|(index, _)| index)
    }

    fn hit_card(
        &self,
        point: Point<f64, Logical>,
        origin: Point<i32, Logical>,
        now: Instant,
    ) -> Option<(usize, Hit)> {
        self.layout(origin, now)
            .into_iter()
            .enumerate()
            .find_map(|(index, (card, location, _))| {
                let (x, y) = (point.x - location.x, point.y - location.y);
                if card.closing.is_some()
                    || x < 0.0
                    || y < 0.0
                    || x >= f64::from(card.width)
                    || y >= f64::from(card.height)
                {
                    return None;
                }
                let (cx, cy) = card.close_center();
                let near = (x - f64::from(cx)).abs() <= 11.0 && (y - f64::from(cy)).abs() <= 11.0;
                Some((index, if near { Hit::Close } else { Hit::Card }))
            })
    }

    /// Every card with its top-left corner and opacity for this moment.
    fn layout(
        &self,
        origin: Point<i32, Logical>,
        now: Instant,
    ) -> Vec<(&Card, Point<f64, Logical>, f32)> {
        let mut slot = f64::from(origin.y + MARGIN);
        let left = f64::from(origin.x + MARGIN);
        self.cards
            .iter()
            .map(|card| {
                let entering = (now.saturating_duration_since(card.shown).as_secs_f64()
                    / ENTER.as_secs_f64())
                .min(1.0);
                let enter = ease_out(entering);
                let (rise, fade) = match card.closing {
                    Some(since) => {
                        let t = (now.saturating_duration_since(since).as_secs_f64()
                            / EXIT.as_secs_f64())
                        .min(1.0);
                        (RISE * ease_out(t), 1.0 - t * t)
                    }
                    None => (0.0, 1.0),
                };
                let x = left - SLIDE * (1.0 - enter);
                let y = slot + card.y - rise;
                slot += f64::from(card.height + SPACING);
                (card, Point::from((x, y)), (enter * fade) as f32)
            })
            .collect()
    }
}

fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t).powi(3)
}

impl Card {
    fn close_center(&self) -> (i32, i32) {
        (self.width - PADDING - 5, PADDING + 9)
    }

    /// Lay the card out and draw it into its buffer.
    fn redraw(&mut self, font: &Font, colors: &Colors) {
        let title_face = &font.faces[font.faces.len() - 1];
        let body_face = &font.faces[0];
        let text_max = MAX_WIDTH - ACCENT - PADDING * 2 - CLOSE_AREA;
        let title = ellipsize(title_face, &self.title, text_max);
        let body = self
            .body
            .as_deref()
            .map(|body| wrap(body_face, body, text_max, BODY_LINES))
            .unwrap_or_default();
        let text_width = body
            .iter()
            .map(|line| body_face.measure(line))
            .chain([title_face.measure(&title)])
            .fold(0, i32::max);
        let width = (text_width + ACCENT + PADDING * 2 + CLOSE_AREA).clamp(MIN_WIDTH, MAX_WIDTH);
        let mut height = PADDING * 2 + title_face.line_height;
        if !body.is_empty() {
            height += 3 + body_face.line_height * body.len() as i32;
        }
        self.width = width;
        self.height = height;

        let mut canvas = Canvas::new(width, height);
        canvas.card(colors);
        let x = ACCENT + PADDING;
        canvas.text(
            title_face,
            &title,
            x,
            PADDING + title_face.ascent,
            colors.title,
            font.coverage,
        );
        let mut baseline = PADDING + title_face.line_height + 3 + body_face.ascent;
        for line in &body {
            canvas.text(body_face, line, x, baseline, colors.body, font.coverage);
            baseline += body_face.line_height;
        }
        let (cx, cy) = self.close_center();
        if self.close_hovered {
            canvas.disc(cx as f32, cy as f32, 10.0, colors.hover);
        }
        canvas.cross(cx as f32, cy as f32, 4.0, colors.body);
        self.buffer = MemoryRenderBuffer::from_slice(
            &canvas.pixels,
            Fourcc::Argb8888,
            (width, height),
            1,
            Transform::Normal,
            None,
        );
    }
}

/// Card colours from the Material palette, straight (not premultiplied) RGBA.
#[derive(Debug, Clone, Copy)]
struct Colors {
    background: [f32; 4],
    border: [f32; 4],
    accent: [f32; 4],
    title: [f32; 4],
    body: [f32; 4],
    hover: [f32; 4],
}

impl Colors {
    fn from_palette(palette: &Palette) -> Self {
        let role = |name: &str, fallback: [f32; 4]| palette.rgba(name).unwrap_or(fallback);
        let mut background = role(
            "surface_container_high",
            role("surface", [0.13, 0.12, 0.15, 1.0]),
        );
        background[3] = 0.96;
        let title = role("on_surface", [0.9, 0.88, 0.91, 1.0]);
        let mut hover = title;
        hover[3] = 0.14;
        Self {
            background,
            border: role("outline_variant", role("outline", [0.3, 0.3, 0.33, 1.0])),
            accent: role("primary", [0.81, 0.74, 1.0, 1.0]),
            title,
            body: role("on_surface_variant", title),
            hover,
        }
    }
}

impl Canvas {
    /// The rounded card: accent stripe, background and a 1 px border.
    fn card(&mut self, colors: &Colors) {
        let (w, h) = (self.width as f32, self.height as f32);
        for y in 0..self.height {
            for x in 0..self.width {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let outer = (0.5 - rounded_rect(px, py, 0.0, 0.0, w, h, RADIUS)).clamp(0.0, 1.0);
                if outer <= 0.0 {
                    continue;
                }
                let inner = (0.5 - rounded_rect(px, py, 1.0, 1.0, w - 1.0, h - 1.0, RADIUS - 1.0))
                    .clamp(0.0, 1.0);
                let fill = if x < ACCENT + 1 {
                    colors.accent
                } else {
                    colors.background
                };
                self.blend(x, y, colors.border, outer - inner);
                self.blend(x, y, fill, inner);
            }
        }
    }
}

/// The body of a notification listing configuration parts that were left
/// out: the first three, then how many more.
pub fn config_warnings_body(warnings: &[veryon_core::ConfigWarning]) -> String {
    let mut lines: Vec<String> = warnings.iter().take(3).map(ToString::to_string).collect();
    if warnings.len() > 3 {
        let more = warnings.len() - 3;
        lines.push(if portuguese() {
            format!("e mais {more} (veryon --check-config)")
        } else {
            format!("and {more} more (veryon --check-config)")
        });
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_atlas_parses_and_covers_portuguese_text() {
        let font = font().expect("atlas");
        assert_eq!(font.faces.len(), 4);
        for face in &font.faces {
            for c in "O sistema mudou de cor · Configuração ção ÁÉÍÓÚ ãõ … ×".chars()
            {
                assert!(face.glyphs.contains_key(&c), "missing {c:?}");
            }
            assert!(face.line_height > face.ascent && face.ascent > 0);
        }
    }

    #[test]
    fn long_text_is_wrapped_and_cut_with_an_ellipsis() {
        let font = font().expect("atlas");
        let face = &font.faces[0];
        let text = "palavra ".repeat(80);
        let lines = wrap(face, &text, 200, 3);
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|line| face.measure(line) <= 200));
        assert!(lines[2].ends_with('…'));
        assert_eq!(ellipsize(face, "curto", 200), "curto");
    }

    #[test]
    fn a_card_is_drawn_with_the_requested_text() {
        let font = font().expect("atlas");
        let palette = veryon_core::ThemeConfig::default().palette();
        let mut card = Card {
            title: "O sistema mudou de cor".into(),
            body: None,
            buffer: MemoryRenderBuffer::new(Fourcc::Argb8888, (1, 1), 1, Transform::Normal, None),
            width: 1,
            height: 1,
            shown: Instant::now(),
            deadline: Instant::now(),
            closing: None,
            y: 0.0,
            last_tick: Instant::now(),
            close_hovered: false,
        };
        card.redraw(font, &Colors::from_palette(&palette));
        assert!(card.width >= MIN_WIDTH && card.width <= MAX_WIDTH);
        let one_line = card.height;
        card.body = Some("Uma descrição mais longa que ocupa duas linhas do cartão".into());
        card.redraw(font, &Colors::from_palette(&palette));
        assert!(card.height > one_line);
    }

    #[test]
    fn cards_rise_and_fade_out_after_the_timeout_and_close_with_the_button() {
        let palette = veryon_core::ThemeConfig::default().palette();
        let start = Instant::now();
        let origin = Point::from((0, 0));
        let mut notes = Notifications::default();
        notes.push("Primeira", None, &palette, 1, start);
        notes.push("Segunda", Some("com descrição"), &palette, 1, start);
        assert_eq!(notes.cards.len(), 2);
        // Same title again refreshes instead of stacking.
        notes.push("Segunda", None, &palette, 1, start);
        assert_eq!(notes.cards.len(), 2);

        // The newest card is on top; its close button closes it.
        let top = notes.layout(origin, start + ENTER * 2)[0].1;
        let (cx, cy) = notes.cards[0].close_center();
        let button = Point::from((top.x + f64::from(cx), top.y + f64::from(cy)));
        assert_eq!(
            notes.press(button, origin, start + ENTER * 2),
            Some(Hit::Close)
        );
        assert!(notes.cards[0].closing.is_some());

        // Mid-exit the card has risen and faded.
        let mid = start + ENTER * 2 + EXIT / 2;
        notes.tick(mid, origin);
        let (_, location, alpha) = notes.layout(origin, mid)[0];
        assert!(location.y < top.y && alpha < 1.0 && alpha > 0.0);

        // When the top card is gone the one below starts where it was and
        // glides up.
        let below_before = notes.layout(origin, mid)[1].1.y;
        let gone = start + ENTER * 2 + EXIT + FRAME;
        notes.tick(gone, origin);
        assert_eq!(notes.cards.len(), 1);
        let below_after = notes.layout(origin, gone)[0].1.y;
        assert!(
            (below_after - below_before).abs() < 1.0,
            "{below_before} -> {below_after}"
        );
        notes.tick(gone + Duration::from_secs(1), origin);
        assert!(notes.layout(origin, gone + Duration::from_secs(1))[0].1.y < below_before);

        // After the timeout and the exit animation nothing is left.
        let later = start + Duration::from_secs(5);
        notes.tick(later, origin);
        assert!(notes.cards.iter().all(|card| card.closing.is_some()));
        notes.tick(later + EXIT, origin);
        assert!(notes.is_empty());
        assert_eq!(notes.next_wake(later + EXIT), None);
    }

    /// Write sample cards as raw BGRA files for a visual check:
    /// `VERYON_NOTIFY_DUMP=/tmp/dir cargo test -p veryon dump_cards -- --ignored`.
    #[test]
    #[ignore = "writes files; run by hand"]
    fn dump_cards() {
        let Some(dir) = std::env::var_os("VERYON_NOTIFY_DUMP") else {
            return;
        };
        let font = font().expect("atlas");
        for (name, mode, title, body, hovered) in [
            ("dark", "dark", "O sistema mudou de cor", None, false),
            ("light", "light", "O sistema mudou de cor", None, true),
            (
                "canvas",
                "dark",
                Message::CanvasOn.text(),
                Some(Message::CanvasOnHelp.text()),
                false,
            ),
        ] {
            let theme = veryon_core::ThemeConfig {
                mode: if mode == "dark" {
                    veryon_core::ThemeMode::Dark
                } else {
                    veryon_core::ThemeMode::Light
                },
                ..veryon_core::ThemeConfig::default()
            };
            let colors = Colors::from_palette(&theme.palette());
            let mut card = Card {
                title: title.into(),
                body: body.map(str::to_string),
                buffer: MemoryRenderBuffer::new(
                    Fourcc::Argb8888,
                    (1, 1),
                    1,
                    Transform::Normal,
                    None,
                ),
                width: 1,
                height: 1,
                shown: Instant::now(),
                deadline: Instant::now(),
                closing: None,
                y: 0.0,
                last_tick: Instant::now(),
                close_hovered: hovered,
            };
            card.redraw(font, &colors);
            let mut canvas = Canvas::new(card.width, card.height);
            canvas.card(&colors);
            // Re-render like `redraw` does, into a canvas we can read back.
            let title_face = &font.faces[font.faces.len() - 1];
            let body_face = &font.faces[0];
            let text_max = MAX_WIDTH - ACCENT - PADDING * 2 - CLOSE_AREA;
            let x = ACCENT + PADDING;
            canvas.text(
                title_face,
                &ellipsize(title_face, title, text_max),
                x,
                PADDING + title_face.ascent,
                colors.title,
                font.coverage,
            );
            let mut baseline = PADDING + title_face.line_height + 3 + body_face.ascent;
            for line in body
                .map(|body| wrap(body_face, body, text_max, BODY_LINES))
                .unwrap_or_default()
            {
                canvas.text(body_face, &line, x, baseline, colors.body, font.coverage);
                baseline += body_face.line_height;
            }
            let (cx, cy) = card.close_center();
            if hovered {
                canvas.disc(cx as f32, cy as f32, 10.0, colors.hover);
            }
            canvas.cross(cx as f32, cy as f32, 4.0, colors.body);
            let path = std::path::Path::new(&dir)
                .join(format!("{name}-{}x{}.bgra", card.width, card.height));
            std::fs::write(path, &canvas.pixels).expect("write");
        }
    }

    #[test]
    fn config_warnings_body_lists_three_and_counts_the_rest() {
        let warnings: Vec<_> = (0..5)
            .map(|index| veryon_core::ConfigWarning {
                key: format!("shell.k{index}"),
                message: "bad".to_string(),
            })
            .collect();
        let body = config_warnings_body(&warnings);
        let lines: Vec<_> = body.lines().collect();
        assert_eq!(lines.len(), 4, "{body}");
        assert_eq!(lines[0], "shell.k0: bad");
        assert!(
            lines[3].contains('2') && lines[3].contains("--check-config"),
            "{body}"
        );
        assert_eq!(config_warnings_body(&warnings[..1]), "shell.k0: bad");
    }
}
