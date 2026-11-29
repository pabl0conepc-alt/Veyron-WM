//! `[input]`: keyboard layout and repeat, pointer and touchpad settings.
//!
//! The keyboard part applies to every backend: Veyron compiles the keymap
//! itself, so the nested window and a standalone session use the same layout.
//! The pointer and touchpad part is applied to libinput devices, which only a
//! standalone (DRM) session opens.

use serde::{Deserialize, Serialize};

/// Input device configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InputConfig {
    /// XKB layouts, comma separated (`"br"`, `"us,br"`). When all keymap
    /// fields are empty: the `XKB_DEFAULT_*` environment, else the system
    /// layout set with `localectl`, else `us`.
    pub keyboard_layout: String,
    /// XKB variants, one per layout (`"abnt2"`, `",intl"`).
    pub keyboard_variant: String,
    /// XKB model (`"pc105"`, `"abnt2"`). Empty: the XKB default.
    pub keyboard_model: String,
    /// XKB options, comma separated (`"grp:alt_shift_toggle,caps:escape"`).
    pub keyboard_options: String,
    /// Milliseconds a key is held before it repeats.
    pub repeat_delay: u32,
    /// Repeats per second while a key is held (0: no repeat).
    pub repeat_rate: u32,
    /// Tap the touchpad to click.
    pub tap_to_click: bool,
    /// Content follows the fingers (touchpads) or the wheel is reversed.
    pub natural_scroll: bool,
    /// Disable the touchpad while typing.
    pub disable_while_typing: bool,
    /// Pointer acceleration speed, from -1.0 (slowest) to 1.0 (fastest).
    pub pointer_speed: f64,
    /// Use libinput's flat acceleration profile (no acceleration curve).
    pub flat_acceleration: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            keyboard_layout: String::new(),
            keyboard_variant: String::new(),
            keyboard_model: String::new(),
            keyboard_options: String::new(),
            repeat_delay: 200,
            repeat_rate: 25,
            tap_to_click: true,
            natural_scroll: false,
            disable_while_typing: true,
            pointer_speed: 0.0,
            flat_acceleration: false,
        }
    }
}

impl InputConfig {
    /// Check value ranges. Layout names are checked when the keymap is
    /// compiled, because only libxkbcommon knows which ones exist.
    pub fn validate(&self) -> Result<(), String> {
        if !(-1.0..=1.0).contains(&self.pointer_speed) {
            return Err(format!(
                "input.pointer_speed must be between -1.0 and 1.0, got {}",
                self.pointer_speed
            ));
        }
        if !(1..=5000).contains(&self.repeat_delay) {
            return Err(format!(
                "input.repeat_delay is in milliseconds, from 1 to 5000, got {}",
                self.repeat_delay
            ));
        }
        if self.repeat_rate > 200 {
            return Err(format!(
                "input.repeat_rate is in repeats per second, at most 200, got {}",
                self.repeat_rate
            ));
        }
        for (name, value) in [
            ("keyboard_layout", &self.keyboard_layout),
            ("keyboard_variant", &self.keyboard_variant),
            ("keyboard_model", &self.keyboard_model),
            ("keyboard_options", &self.keyboard_options),
        ] {
            if value.len() > 256 || value.chars().any(char::is_control) {
                return Err(format!(
                    "input.{name} must be at most 256 printable characters"
                ));
            }
        }
        Ok(())
    }

    /// Whether the keymap settings differ, so a reload must recompile it.
    pub fn keymap_differs(&self, other: &InputConfig) -> bool {
        self.keyboard_layout != other.keyboard_layout
            || self.keyboard_variant != other.keyboard_variant
            || self.keyboard_model != other.keyboard_model
            || self.keyboard_options != other.keyboard_options
    }

    /// `keyboard_options`, or `None` so XKB falls back to its default.
    pub fn options(&self) -> Option<String> {
        (!self.keyboard_options.is_empty()).then(|| self.keyboard_options.clone())
    }
}

/// Where systemd-localed (`localectl set-x11-keymap`) stores the system
/// keyboard layout. KWin and Mutter read it too.
pub const SYSTEM_KEYMAP_FILE: &str = "/etc/X11/xorg.conf.d/00-keyboard.conf";

impl InputConfig {
    /// Whether `[input]` leaves the whole keymap to defaults.
    pub fn keymap_unset(&self) -> bool {
        self.keyboard_layout.is_empty()
            && self.keyboard_variant.is_empty()
            && self.keyboard_model.is_empty()
            && self.keyboard_options.is_empty()
    }

    /// Fill an unset keymap from the system keyboard configuration (the
    /// `XkbLayout`, `XkbModel`, `XkbVariant` and `XkbOptions` options of an
    /// Xorg `InputClass` section, as systemd-localed writes them). A keymap
    /// set in `[input]` is never touched.
    pub fn with_system_keymap(&self, xorg_conf: &str) -> InputConfig {
        let mut config = self.clone();
        if !self.keymap_unset() {
            return config;
        }
        for line in xorg_conf.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let mut quoted = line.split('"').skip(1).step_by(2);
            let (Some("Option"), Some(key), Some(value)) =
                (line.split_whitespace().next(), quoted.next(), quoted.next())
            else {
                continue;
            };
            let field = match key {
                "XkbLayout" => &mut config.keyboard_layout,
                "XkbModel" => &mut config.keyboard_model,
                "XkbVariant" => &mut config.keyboard_variant,
                "XkbOptions" => &mut config.keyboard_options,
                _ => continue,
            };
            *field = value.to_string();
        }
        if config.validate().is_err() {
            // An unreadable system file must not break the keyboard.
            return self.clone();
        }
        config
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCALED: &str = r#"# Written by systemd-localed(8), read by systemd-localed and Xorg.
Section "InputClass"
        Identifier "system-keyboard"
        MatchIsKeyboard "on"
        Option "XkbLayout" "br"
        Option "XkbModel" "abnt2"
EndSection
"#;

    #[test]
    fn an_unset_keymap_follows_the_system_keyboard() {
        let config = InputConfig::default().with_system_keymap(LOCALED);
        assert_eq!(config.keyboard_layout, "br");
        assert_eq!(config.keyboard_model, "abnt2");
        assert_eq!(config.keyboard_variant, "");
        // Everything else is untouched.
        assert_eq!(config.repeat_rate, InputConfig::default().repeat_rate);
    }

    #[test]
    fn a_keymap_set_in_the_config_wins_over_the_system() {
        let mine = InputConfig {
            keyboard_layout: "us".to_string(),
            ..InputConfig::default()
        };
        assert_eq!(mine.with_system_keymap(LOCALED), mine);
        // No file, comments only, or other options: nothing changes.
        let default = InputConfig::default();
        assert_eq!(default.with_system_keymap(""), default);
        assert_eq!(
            default.with_system_keymap("# Option \"XkbLayout\" \"de\"\n"),
            default
        );
        assert_eq!(
            default.with_system_keymap("Option \"AutoRepeat\" \"200 30\"\n"),
            default
        );
    }

    #[test]
    fn defaults_are_valid_and_leave_the_layout_to_xkb() {
        let config = InputConfig::default();
        config.validate().expect("defaults are valid");
        assert!(config.keyboard_layout.is_empty());
        assert_eq!(config.options(), None);
        assert!(config.tap_to_click);
    }

    #[test]
    fn out_of_range_values_are_rejected() {
        let speed = InputConfig {
            pointer_speed: 1.5,
            ..InputConfig::default()
        };
        assert!(speed.validate().is_err());
        let delay = InputConfig {
            repeat_delay: 0,
            ..InputConfig::default()
        };
        assert!(delay.validate().is_err());
        let rate = InputConfig {
            repeat_rate: 500,
            ..InputConfig::default()
        };
        assert!(rate.validate().is_err());
        let layout = InputConfig {
            keyboard_layout: "br\nus".to_string(),
            ..InputConfig::default()
        };
        assert!(layout.validate().is_err());
    }

    #[test]
    fn only_keymap_fields_require_a_new_keymap() {
        let base = InputConfig::default();
        let faster = InputConfig {
            repeat_rate: 40,
            ..InputConfig::default()
        };
        assert!(!base.keymap_differs(&faster));
        let brazilian = InputConfig {
            keyboard_layout: "br".to_string(),
            ..InputConfig::default()
        };
        assert!(base.keymap_differs(&brazilian));
        let options = InputConfig {
            keyboard_options: "caps:escape".to_string(),
            ..InputConfig::default()
        };
        assert_eq!(options.options().as_deref(), Some("caps:escape"));
    }
}
