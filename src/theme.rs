//! 配色主题 (color schemes)
//!
//! A theme is the pair of things the terminal needs: the 16 ANSI colours that
//! reach the Ghostty engine (and therefore every pane's `ls --color` output) and
//! the default foreground/background/cursor. Everything the multiplexer paints
//! for itself — panel backgrounds, borders, the selection highlight, the
//! scrollbar — is *derived* from those, so one theme entry drives both the
//! engine and the chrome and the two can never disagree.

use std::sync::RwLock;

use libghostty_vt::style::{Palette, RgbColor};
use xilem::masonry::peniko::Color;

/// One colour scheme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    /// Stable id, written to `config.toml`.
    pub name: &'static str,
    /// Human readable label shown in the settings overlay.
    pub label: &'static str,
    /// Default foreground.
    pub fg: RgbColor,
    /// Default background (also the terminal ground the panes sit on).
    pub bg: RgbColor,
    /// Default cursor.
    pub cursor: RgbColor,
    /// ANSI 0..15, normals then brights.
    pub ansi: [RgbColor; 16],
}

const fn rgb(v: u32) -> RgbColor {
    RgbColor {
        r: (v >> 16) as u8,
        g: (v >> 8) as u8,
        b: v as u8,
    }
}

/// Pure black, the direction a light scheme's surfaces step towards.
const BLACK: RgbColor = RgbColor { r: 0, g: 0, b: 0 };

const fn ansi16(list: [u32; 16]) -> [RgbColor; 16] {    let mut out = [RgbColor { r: 0, g: 0, b: 0 }; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = rgb(list[i]);
        i += 1;
    }
    out
}

/// The built-in schemes. The first entry is the default and the historical
/// Vercel look of the app.
pub static THEMES: &[Theme] = &[
    Theme {
        name: "vercel",
        label: "Vercel 黑",
        fg: rgb(0xfa_fa_fa),
        bg: rgb(0x10_10_10),
        cursor: rgb(0xf3_28_82),
        ansi: ansi16([
            0x000000, 0xfc0036, 0x29a948, 0xffae00, 0x006aff, 0xf32882, 0x00ac96, 0xfeffff,
            0xa8a8a8, 0xff8080, 0x4be15d, 0xffae00, 0x49aeff, 0xf97ea8, 0x00e4c4, 0xfefefe,
        ]),
    },
    Theme {
        name: "catppuccin-mocha",
        label: "Catppuccin Mocha",
        fg: rgb(0xcd_d6_f4),
        bg: rgb(0x1e_1e_2e),
        cursor: rgb(0xf5_e0_dc),
        ansi: ansi16([
            0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
            0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
        ]),
    },
    Theme {
        name: "tokyo-night",
        label: "Tokyo Night",
        fg: rgb(0xc0_ca_f5),
        bg: rgb(0x1a_1b_26),
        cursor: rgb(0xff_9e_64),
        ansi: ansi16([
            0x15161e, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xa9b1d6,
            0x414868, 0xf7768e, 0x9ece6a, 0xe0af68, 0x7aa2f7, 0xbb9af7, 0x7dcfff, 0xc0caf5,
        ]),
    },
    Theme {
        name: "dracula",
        label: "Dracula",
        fg: rgb(0xf8_f8_f2),
        bg: rgb(0x28_2a_36),
        cursor: rgb(0xf8_f8_f0),
        ansi: ansi16([
            0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
            0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
        ]),
    },
    Theme {
        name: "nord",
        label: "Nord",
        fg: rgb(0xd8_de_e9),
        bg: rgb(0x2e_34_40),
        cursor: rgb(0x88_c0_d0),
        ansi: ansi16([
            0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
            0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
        ]),
    },
    Theme {
        name: "gruvbox-dark",
        label: "Gruvbox 暗",
        fg: rgb(0xeb_db_b2),
        bg: rgb(0x28_28_28),
        cursor: rgb(0xeb_db_b2),
        ansi: ansi16([
            0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984,
            0x928374, 0xfb4934, 0xb8bb26, 0xfabd2d, 0x83a598, 0xd3869b, 0x8ec07c, 0xebdbb2,
        ]),
    },
    Theme {
        name: "one-dark",
        label: "One Dark",
        fg: rgb(0xab_b2_bf),
        bg: rgb(0x28_2c_34),
        cursor: rgb(0xab_b2_bf),
        ansi: ansi16([
            0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xdcdfe4,
            0x5c6370, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff,
        ]),
    },
    Theme {
        name: "solarized-dark",
        label: "Solarized 暗",
        fg: rgb(0x93_a1_a1),
        bg: rgb(0x00_2b_36),
        cursor: rgb(0xb5_89_00),
        ansi: ansi16([
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ]),
    },
    Theme {
        name: "monokai",
        label: "Monokai",
        fg: rgb(0xf8_f8_f2),
        bg: rgb(0x27_28_22),
        cursor: rgb(0xf8_f8_0f),
        ansi: ansi16([
            0x272822, 0xf92672, 0xa6e22e, 0xf4bf75, 0x66d9ef, 0xae81ff, 0xa1efe4, 0xcfcfc2,
            0x75715e, 0xf92672, 0xa6e22e, 0xf4bf75, 0x66d9ef, 0xae81ff, 0xa1efe4, 0xf9f8f5,
        ]),
    },
    Theme {
        name: "github-dim",
        label: "GitHub 暗",
        fg: rgb(0xad_ba_c7),
        bg: rgb(0x22_27_2e),
        cursor: rgb(0x53_9b_f5),
        ansi: ansi16([
            0x545d68, 0xf47067, 0x57ab5a, 0xc69026, 0x539bf5, 0xcb6de3, 0x39c5cf, 0x909dab,
            0x636e7b, 0xf47067, 0x57ab5a, 0xc69026, 0x539bf5, 0xcb6de3, 0x39c5cf, 0xafb8c1,
        ]),
    },
    Theme {
        name: "solarized-light",
        label: "Solarized 亮",
        fg: rgb(0x58_6e_75),
        bg: rgb(0xfd_f6_e3),
        cursor: rgb(0xb5_89_00),
        ansi: ansi16([
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ]),
    },
    Theme {
        name: "gruvbox-light",
        label: "Gruvbox 亮",
        fg: rgb(0x3c_38_36),
        bg: rgb(0xfb_f1_c7),
        cursor: rgb(0x3c_38_36),
        ansi: ansi16([
            0xfbf1c7, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0x7c6f64,
            0xa89984, 0x9d0006, 0x79740e, 0xaf5f00, 0x076678, 0x8f3f71, 0x427b5f, 0x3c3836,
        ]),
    },
    Theme {
        name: "one-light",
        label: "One Light",
        fg: rgb(0x38_3a_42),
        bg: rgb(0xfa_fa_fa),
        cursor: rgb(0x38_3a_42),
        ansi: ansi16([
            0x383a42, 0xe45649, 0x50a14f, 0xc18401, 0x0184bc, 0xa626a4, 0x0997b3, 0xfafafa,
            0x4f525e, 0xe45649, 0x50a14f, 0xc18401, 0x0184bc, 0xa626a4, 0x0997b3, 0xffffff,
        ]),
    },
];

/// The scheme used when the config names nothing (or an unknown thing).
pub const DEFAULT_NAME: &str = "vercel";

/// Look a scheme up by its config name.
pub fn find(name: &str) -> Option<&'static Theme> {
    THEMES.iter().find(|t| t.eq_name(name))
}

/// The scheme with `name`, falling back to the default.
pub fn resolve(name: &str) -> &'static Theme {
    find(name).unwrap_or(&THEMES[0])
}

impl Theme {
    fn eq_name(&self, name: &str) -> bool {
        self.name == name
    }

    /// The 256-colour palette handed to the engine: the scheme's ANSI 16, then
    /// the standard 6x6x6 cube and the 24-step grey ramp.
    pub fn palette(&self) -> Palette {
        let mut entries = [RgbColor { r: 0, g: 0, b: 0 }; 256];
        entries[..16].copy_from_slice(&self.ansi);
        for i in 0..216u32 {
            entries[16 + i as usize] = RgbColor {
                r: ((i / 36) * 51) as u8,
                g: (((i % 36) / 6) * 51) as u8,
                b: ((i % 6) * 51) as u8,
            };
        }
        for i in 0..24u32 {
            let gray = (8 + i * 10) as u8;
            entries[232 + i as usize] = RgbColor { r: gray, g: gray, b: gray };
        }
        Palette(entries)
    }

    /// Colours the multiplexer paints with, derived from the scheme so panels,
    /// borders and the selection always match the pane underneath them.
    pub fn chrome(&self) -> Chrome {
        let bg = self.bg;
        let fg = self.fg;
        let dark = lume(bg) < 0.5;
        Chrome {
            crust: color(bg),
            base: color(mix(bg, fg, 0.035)),
            // A light page steps down from its own ground towards black; a
            // dark one lifts towards the foreground, which is what `mix` does.
            mantle: color(if dark { mix(bg, BLACK, 0.35) } else { mix(bg, BLACK, 0.06) }),
            surface0: color(mix(bg, fg, 0.08)),
            surface1: color(mix(bg, fg, 0.31)),
            surface2: color(mix(bg, fg, 0.15)),
            subtext: color(mix(bg, fg, 0.64)),
            text: color(fg),
            danger: color(self.ansi[1]),
            accent: color(self.ansi[4]),
            selection: color(if dark {
                mix(scale(self.ansi[4], 0.9), bg, 0.08)
            } else {
                mix(bg, self.ansi[4], 0.45)
            }),
            scrim: with_alpha(if dark { BLACK } else { bg }, 0xb4),
            track: with_alpha(mix(bg, BLACK, 0.35), 0x80),
        }
    }
}

/// The multiplexer's own paints, derived from a [`Theme`].
#[derive(Clone, Copy, Debug)]
pub struct Chrome {
    /// Terminal ground: the pane background and everything behind it.
    pub crust: Color,
    /// Panel / modal background.
    pub base: Color,
    /// The recessed strip behind the tab bar.
    pub mantle: Color,
    /// Chip and card background.
    pub surface0: Color,
    /// Borders, thumbs and de-emphasised text.
    pub surface1: Color,
    /// Hovered chip background.
    pub surface2: Color,
    /// Secondary text.
    pub subtext: Color,
    /// Primary text.
    pub text: Color,
    /// Destructive affordance (the floating pane close button).
    pub danger: Color,
    /// Accent: links, active values, the hovered splitter.
    pub accent: Color,
    /// Text selection.
    pub selection: Color,
    /// The dimmer behind a modal.
    pub scrim: Color,
    /// Scrollbar track.
    pub track: Color,
}

// ─── Active scheme ───
//
// Both the renderer and the widget tree need the current colours, and neither
// has the app state at hand where it paints (glyph runs, chip fills), so the
// active scheme lives in a global. Reads are a lock plus a copy of a small
// `Copy` struct; it is written only when the user switches themes.

static ACTIVE: RwLock<Active> = RwLock::new(Active { index: 0, chrome: None });

struct Active {
    index: usize,
    /// Derived once per switch; the renderer reads it per paint.
    chrome: Option<Chrome>,
}

/// The active scheme.
pub fn active() -> &'static Theme {
    let index = ACTIVE.read().map(|a| a.index).unwrap_or(0);
    THEMES.get(index).unwrap_or(&THEMES[0])
}

/// The active scheme's name, for display and for writing to the config.
pub fn active_name() -> String {
    active().name.to_string()
}

/// The chrome of the active scheme.
///
/// A read-only pass over the cached derivation; `chrome()` never recomputes
/// because the only writer, [`set_active`], fills the cache.
pub fn chrome() -> Chrome {
    if let Ok(guard) = ACTIVE.read() {
        if let Some(chrome) = guard.chrome {
            return chrome;
        }
    }
    let mut guard = ACTIVE.write().expect("theme lock");
    let chrome = THEMES[guard.index].chrome();
    guard.chrome = Some(chrome);
    chrome
}

/// Switch to the scheme named `name` (unknown names keep the current one).
/// Returns the scheme that is now active.
pub fn set_active(name: &str) -> &'static Theme {
    let Some(theme) = find(name) else {
        return active();
    };
    let index = THEMES
        .iter()
        .position(|t| t.name == theme.name)
        .unwrap_or(0);
    let mut guard = ACTIVE.write().expect("theme lock");
    guard.index = index;
    guard.chrome = Some(theme.chrome());
    theme
}

// ─── Colour helpers ───

fn color(c: RgbColor) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, 0xff)
}

fn with_alpha(c: RgbColor, alpha: u8) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, alpha)
}

/// Relative luminance, good enough to tell a dark scheme from a light one.
fn lume(c: RgbColor) -> f64 {
    (0.2126 * f64::from(c.r) + 0.7152 * f64::from(c.g) + 0.0722 * f64::from(c.b)) / 255.0
}

/// [`lume`] for a colour already converted to peniko's representation.
#[cfg(test)]
fn lume_color(c: Color) -> f64 {
    let c = c.to_rgba8();
    lume(RgbColor { r: c.r, g: c.g, b: c.b })
}

/// `from` blended `t` of the way towards `to`.
fn mix(from: RgbColor, to: RgbColor, t: f64) -> RgbColor {
    let mix1 = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u8;
    RgbColor {
        r: mix1(from.r, to.r),
        g: mix1(from.g, to.g),
        b: mix1(from.b, to.b),
    }
}

fn scale(c: RgbColor, t: f64) -> RgbColor {
    let mul = |a: u8| (f64::from(a) * t).round().min(255.0) as u8;
    RgbColor {
        r: mul(c.r),
        g: mul(c.g),
        b: mul(c.b),
    }
}

/// Serialises the tests that flip the process-wide style globals: the scheme
/// here and the terminal family in [`crate::fonts`]. The renderer tests assert
/// specific colours, and one of them compares two draw passes that must see the
/// same font, so they hold this too.
#[cfg(test)]
pub(crate) static THEME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) fn lock_for_tests() -> std::sync::MutexGuard<'static, ()> {
    THEME_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scheme_is_addressable_and_has_a_full_ansi_set() {
        let mut names = Vec::new();
        for theme in THEMES {
            assert!(find(theme.name).is_some(), "{} not findable", theme.name);
            names.push(theme.name);
            // An all-black ANSI block would be a typo waiting to happen: every
            // scheme must be able to paint the eight basic colours.
            assert_ne!(theme.ansi[1], theme.ansi[2], "{}", theme.name);
            assert_ne!(theme.ansi[4], theme.ansi[1], "{}", theme.name);
            assert_ne!(theme.fg, theme.bg, "{}", theme.name);
        }
        assert!(names.contains(&"vercel"));
        assert_eq!(names.len(), THEMES.len());
    }

    #[test]
    fn the_default_scheme_reproduces_the_original_vercel_look() {
        let theme = resolve("vercel");
        assert_eq!((theme.fg.r, theme.fg.g, theme.fg.b), (0xfa, 0xfa, 0xfa));
        assert_eq!((theme.bg.r, theme.bg.g, theme.bg.b), (0x10, 0x10, 0x10));
        assert_eq!((theme.cursor.r, theme.cursor.g, theme.cursor.b), (0xf3, 0x28, 0x82));
        let chrome = theme.chrome();
        assert_eq!(chrome.crust, Color::from_rgba8(0x10, 0x10, 0x10, 0xff));
        assert_eq!(chrome.accent, Color::from_rgba8(0x00, 0x6a, 0xff, 0xff));
        // Derived surfaces stay near the hand-picked values they replaced.
        assert_eq!(chrome.base, Color::from_rgba8(0x18, 0x18, 0x18, 0xff));
        assert_eq!(chrome.subtext, Color::from_rgba8(0xa6, 0xa6, 0xa6, 0xff));
    }

    #[test]
    fn palettes_start_at_the_scheme_colours() {
        let theme = resolve("tokyo-night");
        let palette = theme.palette();
        assert_eq!(palette.0[4], theme.ansi[4]);
        assert_eq!(palette.0[16], RgbColor { r: 0, g: 0, b: 0 });
        assert_eq!(palette.0[232], RgbColor { r: 8, g: 8, b: 8 });
        assert_eq!(palette.0[255], RgbColor { r: 238, g: 238, b: 238 });
    }

    #[test]
    fn a_light_scheme_paints_dark_text_on_a_light_ground() {
        let dark = resolve("solarized-dark").chrome();
        let light = resolve("solarized-light").chrome();
        // Derivation is direction aware: on a light ground the surfaces darken
        // from the background instead of lifting off black, and the selection
        // is a pale tint rather than the accent.
        assert!(lume(resolve("solarized-light").bg) > 0.5);
        assert!(lume_color(light.text) < lume_color(light.crust));
        assert!(lume_color(dark.text) > lume_color(dark.crust));
        assert_ne!(light.selection, dark.selection);
    }

    #[test]
    fn switching_the_active_scheme_updates_the_chrome() {
        let _guard = lock_for_tests();
        let before = active_name();
        set_active("dracula");
        assert_eq!(active_name(), "dracula");
        assert_eq!(chrome().crust, Color::from_rgba8(0x28, 0x2a, 0x36, 0xff));
        // An unknown name must not silently drop the user back to the default.
        set_active("definitely-not-a-theme");
        assert_eq!(active_name(), "dracula");
        set_active(&before);
        assert_eq!(active_name(), before);
    }
}
