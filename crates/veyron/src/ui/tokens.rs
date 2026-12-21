//! Design tokens shared by every shell: spacing, corner radii, elevation and
//! the semantic colours ("ink") taken from the Material palette. A shell
//! that draws with these looks like the others without copying numbers.

use veyron_core::Palette;

/// Spacing steps, in pixels, on a 4-pixel grid.
pub(crate) mod space {
    pub(crate) const XS: f32 = 4.0;
    pub(crate) const S: f32 = 8.0;
    pub(crate) const M: f32 = 12.0;
    pub(crate) const L: f32 = 16.0;
    pub(crate) const XL: f32 = 24.0;
}

/// Corner radii, in pixels.
pub(crate) mod radius {
    /// Small controls: checkboxes, badges' corners, list rows.
    pub(crate) const SMALL: f32 = 6.0;
    /// Buttons, fields, tiles.
    pub(crate) const MEDIUM: f32 = 8.0;
    /// Cards and panels.
    pub(crate) const LARGE: f32 = 12.0;
}

/// Control sizes, in pixels. Text is never smaller than the 14-pixel faces
/// of the built-in font.
pub(crate) mod size {
    /// Height of buttons and fields.
    pub(crate) const CONTROL: f32 = 32.0;
    /// A switch's track.
    pub(crate) const TOGGLE_W: f32 = 40.0;
    pub(crate) const TOGGLE_H: f32 = 20.0;
    /// A slider's track thickness and knob radius.
    pub(crate) const TRACK: f32 = 4.0;
    pub(crate) const KNOB: f32 = 9.0;
}

/// How far a surface lifts off what is under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Elevation {
    /// Drawn flat, no shadow: tiles inside a panel.
    Flat,
    /// Cards and bars.
    Raised,
    /// Menus, popups and flyouts above everything.
    Overlay,
}

impl Elevation {
    /// Shadow reach in pixels, its strongest alpha and its downward offset.
    pub(crate) fn shadow(self) -> (f32, f32, f32) {
        match self {
            Elevation::Flat => (0.0, 0.0, 0.0),
            Elevation::Raised => (10.0, 0.22, 2.0),
            Elevation::Overlay => (22.0, 0.34, 6.0),
        }
    }
}

/// The semantic colours every component draws with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Ink {
    /// Panels and cards.
    pub(crate) surface: [f32; 4],
    /// Something lifted inside a surface: tiles, fields.
    pub(crate) raised: [f32; 4],
    pub(crate) outline: [f32; 4],
    pub(crate) text: [f32; 4],
    pub(crate) muted: [f32; 4],
    pub(crate) accent: [f32; 4],
    pub(crate) on_accent: [f32; 4],
    /// Laid over a control under the pointer.
    pub(crate) hover: [f32; 4],
    /// Laid over a control being pressed.
    pub(crate) pressed: [f32; 4],
    /// An empty slider or an off switch.
    pub(crate) track: [f32; 4],
    pub(crate) danger: [f32; 4],
    pub(crate) on_danger: [f32; 4],
    pub(crate) shadow: [f32; 4],
}

impl Ink {
    pub(crate) fn from_palette(palette: Option<&Palette>) -> Self {
        let role =
            |name: &str, fallback: [f32; 4]| palette.and_then(|p| p.rgba(name)).unwrap_or(fallback);
        let text = role("on_surface", [0.90, 0.88, 0.91, 1.0]);
        Self {
            surface: role("surface_container", [0.13, 0.12, 0.15, 1.0]),
            raised: role("surface_container_high", [0.17, 0.16, 0.19, 1.0]),
            outline: role("outline_variant", [0.30, 0.30, 0.33, 1.0]),
            text,
            muted: role("on_surface_variant", text),
            accent: role("primary", [0.81, 0.74, 1.0, 1.0]),
            on_accent: role("on_primary", [0.20, 0.12, 0.35, 1.0]),
            hover: with_alpha(text, 0.08),
            pressed: with_alpha(text, 0.14),
            track: role("surface_container_highest", [0.21, 0.20, 0.23, 1.0]),
            // One strong red in both modes: the palette's dark-mode error is
            // a pale pink that reads as disabled on a close button.
            danger: [0.77, 0.17, 0.11, 1.0],
            on_danger: [1.0, 1.0, 1.0, 1.0],
            shadow: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

/// `color` with its alpha replaced.
pub(crate) fn with_alpha(mut color: [f32; 4], alpha: f32) -> [f32; 4] {
    color[3] = alpha;
    color
}

/// `a` blended towards `b` by `t` (0–1), alpha included.
pub(crate) fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ink_without_a_palette_has_readable_contrast() {
        let ink = Ink::from_palette(None);
        let luminance = |c: [f32; 4]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        assert!(luminance(ink.text) - luminance(ink.surface) > 0.5);
        assert!(ink.hover[3] < ink.pressed[3]);
    }

    #[test]
    fn mix_goes_from_one_colour_to_the_other() {
        let (a, b) = ([0.0; 4], [1.0; 4]);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 2.0), b);
        assert_eq!(mix(a, b, 0.5), [0.5; 4]);
    }

    #[test]
    fn higher_surfaces_cast_longer_shadows() {
        assert_eq!(Elevation::Flat.shadow().0, 0.0);
        assert!(Elevation::Overlay.shadow().0 > Elevation::Raised.shadow().0);
    }
}
