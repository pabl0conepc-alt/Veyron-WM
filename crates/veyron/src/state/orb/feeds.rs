//! What the dashboard's second row shows: the music playing (MPRIS, read
//! with `busctl`, which ships with systemd), the month and the weather
//! (wttr.in through `curl`). Reading runs on short-lived threads; the
//! compositor only ever takes finished answers from a channel.

use std::{
    sync::mpsc::{channel, Receiver, Sender},
    time::{Duration, Instant},
};

/// How often the music is read while the dashboard is open.
pub const MEDIA_EVERY: Duration = Duration::from_secs(2);
/// How often the weather is fetched (only while the dashboard opens).
pub const WEATHER_EVERY: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Media {
    /// The MPRIS bus name, for the buttons.
    pub player: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Weather {
    /// A short sky word or glyph, the temperature and the condition.
    pub icon: String,
    pub temperature: String,
    pub condition: String,
}

#[derive(Debug)]
enum Answer {
    Media(Option<Media>),
    Weather(Option<Weather>),
}

/// Media buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Previous,
    PlayPause,
    Next,
}

impl Control {
    fn method(self) -> &'static str {
        match self {
            Control::Previous => "Previous",
            Control::PlayPause => "PlayPause",
            Control::Next => "Next",
        }
    }
}

#[derive(Debug)]
pub struct Feeds {
    sender: Sender<Answer>,
    answers: Receiver<Answer>,
    pub media: Option<Media>,
    pub weather: Option<Weather>,
    media_asked: Option<Instant>,
    weather_asked: Option<Instant>,
    /// A weather answer arrived at least once (else "loading").
    pub weather_known: bool,
}

impl Default for Feeds {
    fn default() -> Self {
        let (sender, answers) = channel();
        Self {
            sender,
            answers,
            media: None,
            weather: None,
            media_asked: None,
            weather_asked: None,
            weather_known: false,
        }
    }
}

impl Feeds {
    /// Ask for what is due. `media`/`weather` say which cards show.
    pub fn ask(&mut self, now: Instant, media: bool, weather: bool) {
        // Tests never reach the network or the session bus.
        if cfg!(test) {
            return;
        }
        let due = |asked: Option<Instant>, every: Duration| {
            asked.is_none_or(|at| now.duration_since(at) >= every)
        };
        if media && due(self.media_asked, MEDIA_EVERY) {
            self.media_asked = Some(now);
            let sender = self.sender.clone();
            let _ = std::thread::Builder::new()
                .name("veyron-media".into())
                .spawn(move || {
                    let _ = sender.send(Answer::Media(read_media()));
                });
        }
        if weather && due(self.weather_asked, WEATHER_EVERY) {
            self.weather_asked = Some(now);
            let sender = self.sender.clone();
            let _ = std::thread::Builder::new()
                .name("veyron-weather".into())
                .spawn(move || {
                    let _ = sender.send(Answer::Weather(read_weather()));
                });
        }
    }

    /// Take the answers that came in. Returns whether anything changed.
    pub fn receive(&mut self) -> bool {
        let mut changed = false;
        while let Ok(answer) = self.answers.try_recv() {
            match answer {
                Answer::Media(media) => {
                    if media != self.media {
                        self.media = media;
                        changed = true;
                    }
                }
                Answer::Weather(weather) => {
                    // A failed fetch keeps the last good one.
                    if weather.is_some() {
                        changed |= weather != self.weather;
                        self.weather = weather;
                    }
                    changed |= !self.weather_known;
                    self.weather_known = true;
                }
            }
        }
        changed
    }

    /// When the music is due again.
    pub fn next_wake(&self, now: Instant) -> Duration {
        self.media_asked.map_or(Duration::ZERO, |at| {
            MEDIA_EVERY.saturating_sub(now.duration_since(at))
        })
    }

    /// Press a media button; the next reading shows the result soon.
    pub fn control(&mut self, control: Control) {
        let Some(player) = self.media.as_ref().map(|media| media.player.clone()) else {
            return;
        };
        if let Some(media) = self
            .media
            .as_mut()
            .filter(|_| control == Control::PlayPause)
        {
            media.playing = !media.playing;
        }
        // Read again shortly after, so a new song shows.
        self.media_asked = Some(Instant::now() - MEDIA_EVERY + Duration::from_millis(400));
        let _ = std::thread::Builder::new()
            .name("veyron-media".into())
            .spawn(move || {
                let _ = crate::state::child_command("busctl")
                    .args([
                        "--user",
                        "call",
                        &player,
                        "/org/mpris/MediaPlayer2",
                        "org.mpris.MediaPlayer2.Player",
                        control.method(),
                    ])
                    .status();
            });
    }
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = crate::state::child_command(program)
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The player to show: the first one playing, else the first one.
fn read_media() -> Option<Media> {
    let names = run("busctl", &["--user", "list", "--no-legend", "--acquired"])?;
    let players: Vec<&str> = names
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| name.starts_with("org.mpris.MediaPlayer2."))
        .collect();
    let mut first = None;
    for player in players {
        let property = |name: &str| {
            run(
                "busctl",
                &[
                    "--user",
                    "get-property",
                    player,
                    "/org/mpris/MediaPlayer2",
                    "org.mpris.MediaPlayer2.Player",
                    name,
                ],
            )
        };
        let status = property("PlaybackStatus").unwrap_or_default();
        let metadata = property("Metadata").unwrap_or_default();
        let (title, artist) = parse_metadata(&metadata);
        if title.is_empty() {
            continue;
        }
        let media = Media {
            player: player.to_string(),
            title,
            artist,
            playing: status.contains("\"Playing\""),
        };
        if media.playing {
            return Some(media);
        }
        first.get_or_insert(media);
    }
    first
}

/// The quoted strings of a `busctl` value, unescaped, in order.
fn strings(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut word = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(next) = chars.next() {
                        word.push(next);
                    }
                }
                '"' => break,
                c => word.push(c),
            }
        }
        out.push(word);
    }
    out
}

/// Title and artist out of `busctl get-property ... Metadata`, which prints
/// `a{sv} N "key" type value ...`.
pub fn parse_metadata(text: &str) -> (String, String) {
    let words = strings(text);
    let after = |key: &str| {
        words
            .iter()
            .position(|word| word == key)
            .and_then(|index| words.get(index + 1))
            .cloned()
            .unwrap_or_default()
    };
    (after("xesam:title"), after("xesam:artist"))
}

fn read_weather() -> Option<Weather> {
    let lang = if crate::notify::portuguese() {
        "pt"
    } else {
        "en"
    };
    let url = format!("https://wttr.in/?format=%c|%t|%C&lang={lang}");
    let text = run("curl", &["-sf", "--max-time", "8", &url])?;
    parse_weather(&text)
}

/// `☀️|+31°C|Sunny` as wttr.in answers it.
pub fn parse_weather(text: &str) -> Option<Weather> {
    let mut parts = text.trim().split('|');
    let icon = parts.next()?.trim().to_string();
    let temperature = parts.next()?.trim().trim_start_matches('+').to_string();
    let condition = parts.next()?.trim().to_string();
    if temperature.is_empty() || text.contains("Unknown location") || text.contains('<') {
        return None;
    }
    Some(Weather {
        icon,
        temperature,
        condition,
    })
}

/// The month to draw: its first weekday (0 = Monday), its length, and
/// today's day, read from `date`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Month {
    pub year: i32,
    pub month: u32,
    pub today: u32,
    pub first_weekday: u32,
    pub days: u32,
}

impl Month {
    pub fn current() -> Option<Month> {
        let text = run("date", &["+%Y %m %d"])?;
        let mut parts = text.split_whitespace().map(str::parse::<i64>);
        let (year, month, today) = (
            parts.next()?.ok()?,
            parts.next()?.ok()?,
            parts.next()?.ok()?,
        );
        Some(Month::of(year as i32, month as u32, today as u32))
    }

    pub fn of(year: i32, month: u32, today: u32) -> Month {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let days = match month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        Month {
            year,
            month,
            today,
            first_weekday: weekday(year, month, 1),
            days,
        }
    }
}

/// Day of the week, 0 = Monday (Sakamoto's method).
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    let sunday_first =
        (y + y / 4 - y / 100 + y / 400 + T[(month - 1) as usize] + day as i32).rem_euclid(7);
    ((sunday_first + 6) % 7) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_gives_the_title_and_artist() {
        let text = r#"a{sv} 4 "mpris:trackid" o "/org/mpris/1" "xesam:title" s "Clair de \"Lune\"" "xesam:artist" as 1 "Debussy" "mpris:length" x 300000000"#;
        assert_eq!(
            parse_metadata(text),
            ("Clair de \"Lune\"".to_string(), "Debussy".to_string())
        );
        assert_eq!(parse_metadata("a{sv} 0"), (String::new(), String::new()));
    }

    #[test]
    fn the_weather_line_is_read_and_errors_are_not() {
        let weather = parse_weather("⛅️  |+24°C|Parcialmente nublado\n").expect("weather");
        assert_eq!(weather.temperature, "24°C");
        assert_eq!(weather.condition, "Parcialmente nublado");
        assert!(parse_weather("Unknown location; please try ~-23,-46").is_none());
        assert!(parse_weather("<html>").is_none());
        assert!(parse_weather("").is_none());
    }

    #[test]
    fn months_start_on_the_right_weekday() {
        // 1 December 2026 is a Tuesday; 1 February 2024 a Thursday.
        assert_eq!(weekday(2026, 12, 1), 1);
        assert_eq!(weekday(2024, 2, 1), 3);
        assert_eq!(Month::of(2024, 2, 10).days, 29);
        assert_eq!(Month::of(2100, 2, 10).days, 28);
        assert_eq!(Month::of(2026, 12, 12).first_weekday, 1);
    }
}
