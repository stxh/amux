//! 终端字体 (monospace font discovery and selection)
//!
//! Two jobs. [`list`] answers "which monospace faces can this terminal use?" by
//! walking the system font collection and keeping the families whose basic
//! Latin actually has a uniform advance — which is what a grid of cells needs,
//! and the only property fontique itself exposes without lying. [`family`]
//! answers "what does the grid draw with?": the chosen family plus the
//! fallbacks that keep icons, box drawing and CJK readable when the chosen face
//! does not cover them.

use std::borrow::Cow;
use std::sync::RwLock;

use skrifa::prelude::*;
use xilem::masonry::parley::FontContext;
use xilem::masonry::parley::style::FontFamily;

use crate::terminal_render::BUNDLED_FONT_NAMES;

/// Faces that ship with amux, so they resolve with nothing installed.
///
/// The first entry is also the default choice and the last resort of every
/// fallback chain.
pub const DEFAULT_FONT: &str = "JetBrains Mono";

/// Everything after the chosen family: symbol coverage first (the bundled Nerd
/// font, then a dingbat face), then the generic monospace faces, then the CJK
/// families.
///
/// CJK is named explicitly rather than left to system fallback: Chinese
/// punctuation is mostly `Common` script, so fontique's script-keyed fallback
/// does not route it to a CJK font and it renders as tofu even though Han
/// ideographs resolve fine. Uninstalled names are ignored by fontique, so the
/// Windows, macOS and Linux families can all be listed together.
const FALLBACKS: &str = "Symbols Nerd Font Mono, Segoe UI Symbol, Cascadia Mono, Consolas, \
                         Microsoft YaHei, PingFang SC, Noto Sans CJK SC, monospace";

/// The chain the multiplexer paints its own labels with: the bundled face and
/// the symbol/CJK fallbacks, never the user's terminal font. A pickled or
/// missing choice must not take the settings panel's text with it.
const UI_FONT: &str = "JetBrains Mono, Symbols Nerd Font Mono, Segoe UI Symbol, \
                       Microsoft YaHei, PingFang SC, Noto Sans CJK SC, monospace";

/// The fallback chain for one family, as a CSS style string.
///
/// Also what the font picker paints its row previews with, so a row shows the
/// face the grid would use.
pub fn chain_for(name: &str) -> String {
    if name.eq_ignore_ascii_case(DEFAULT_FONT) {
        format!("{}, {}", DEFAULT_FONT, FALLBACKS)
    } else {
        // The bundled face closes the chain, so a family that is named but has
        // no usable coverage still ends up drawing something.
        format!("{}, {}, {}", name, DEFAULT_FONT, FALLBACKS)
    }
}

static ACTIVE: RwLock<String> = RwLock::new(String::new());

fn active_locked() -> String {
    let guard = ACTIVE.read().expect("font lock");
    if guard.is_empty() {
        DEFAULT_FONT.to_string()
    } else {
        guard.clone()
    }
}

/// The chosen terminal family.
pub fn active() -> String {
    active_locked()
}

/// Choose the terminal family; returns whether anything actually changed.
///
/// An empty name falls back to the bundled default, which keeps a missing
/// config entry from producing an empty chain.
pub fn set_active(name: &str) -> bool {
    let name = if name.trim().is_empty() {
        DEFAULT_FONT
    } else {
        name.trim()
    };
    let mut guard = ACTIVE.write().expect("font lock");
    if *guard == name {
        return false;
    }
    *guard = name.to_string();
    true
}

/// The family list for terminal cells.
pub fn family() -> FontFamily<'static> {
    FontFamily::Source(Cow::Owned(chain_for(&active_locked())))
}

/// The family list for the multiplexer's own labels.
pub fn ui_family() -> FontFamily<'static> {
    FontFamily::Source(Cow::Borrowed(UI_FONT))
}

/// One entry of the font picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontChoice {
    /// Family name, exactly as the style list must spell it.
    pub name: String,
    /// Ships with amux, so it works even when nothing is installed.
    pub builtin: bool,
    /// Found in the system collection as well (only meaningful for `builtin`).
    pub installed: bool,
}

impl FontChoice {
    /// The label shown in the picker.
    pub fn label(&self) -> String {
        match (self.builtin, self.installed) {
            (true, true) => format!("{} · 内置", self.name),
            (true, false) => format!("{} · 随 amux 分发", self.name),
            _ => self.name.clone(),
        }
    }
}

/// Character probes used to decide whether a family is worth putting in front
/// of a shell: if these share an advance the face is fixed pitch.
const PROBES: [char; 6] = ['i', 'l', 'W', '@', '0', 'n'];

/// Monospace, terminal-usable families, bundled ones first.
///
/// Loading every family's regular face is not free, so this is called when the
/// picker opens rather than at startup, and the caller keeps the result.
pub fn list(fcx: &mut FontContext) -> Vec<FontChoice> {
    let names: Vec<String> = fcx
        .collection
        .family_names()
        .map(str::to_owned)
        .collect();

    let mut out: Vec<FontChoice> = Vec::new();
    for name in names {
        let Some(family) = fcx.collection.family_by_name(&name) else {
            continue;
        };
        let Some(font) = family.default_font() else {
            continue;
        };
        let index = font.index();
        let installed = !matches!(
            font.source().kind,
            fontique::SourceKind::Memory(_)
        );
        let Some(blob) = font.load(Some(&mut fcx.source_cache)) else {
            continue;
        };
        if !is_fixed_pitch(blob.data(), index) {
            continue;
        }
        out.push(FontChoice {
            builtin: BUNDLED_FONT_NAMES
                .iter()
                .any(|bundled| bundled.eq_ignore_ascii_case(&name)),
            installed,
            name,
        });
    }

    // A headless or font-less system still has to be able to offer the faces
    // that are compiled into the binary.
    for bundled in BUNDLED_FONT_NAMES {
        if !out
            .iter()
            .any(|choice| choice.name.eq_ignore_ascii_case(bundled))
        {
            out.push(FontChoice {
                name: (*bundled).to_string(),
                builtin: true,
                installed: false,
            });
        }
    }

    let chosen = active();
    if !out
        .iter()
        .any(|choice| choice.name.eq_ignore_ascii_case(&chosen))
    {
        out.push(FontChoice {
            name: chosen.clone(),
            builtin: false,
            installed: false,
        });
    }

    out.sort_by(|a, b| {
        // Bundled and current first, then alphabetically, case-insensitively.
        let rank = |c: &FontChoice| match (c.builtin, c.name.eq_ignore_ascii_case(&chosen)) {
            (true, true) => 0,
            (_, true) => 1,
            (true, false) => 2,
            _ => 3,
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// Whether `face` is fixed pitch and covers basic Latin.
fn is_fixed_pitch(data: &[u8], index: u32) -> bool {
    let Ok(font) = FontRef::from_index(data, index) else {
        return false;
    };
    let charmap = font.charmap();
    let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
    let mut advance: Option<f32> = None;
    for ch in PROBES {
        let glyph = match charmap.map(ch) {
            Some(glyph) if glyph.to_u32() != 0 => glyph,
            _ => return false,
        };
        let width = match metrics.advance_width(glyph) {
            Some(width) => width,
            None => return false,
        };
        match advance {
            // Variable fonts are measured at their default location, which is
            // where they are monospaced or not; tolerate the rounding the
            // integer units go through on the way to `f32`.
            Some(seen) if (seen - width).abs() > 0.01 => return false,
            Some(_) => {}
            None => advance = Some(width),
        }
    }
    advance.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_family_leaves_the_chain_as_it_was() {
        let chain = chain_for(DEFAULT_FONT);
        assert!(chain.starts_with("JetBrains Mono, "));
        // The faces the old hard coded list relied on are still there.
        for needed in [
            "Cascadia Mono",
            "Consolas",
            "Symbols Nerd Font Mono",
            "Microsoft YaHei",
            "monospace",
        ] {
            assert!(chain.contains(needed), "{needed} dropped from {chain}");
        }
    }

    #[test]
    fn a_chosen_family_falls_back_through_the_bundled_one() {
        let chain = chain_for("Fira Code");
        assert!(chain.starts_with("Fira Code, JetBrains Mono, "));
        assert!(chain.ends_with("monospace"));
    }

    #[test]
    fn selecting_a_family_reports_change_only_once() {
        let _style = crate::theme::lock_for_tests();
        let original = active();

        assert!(set_active("Cascadia Mono"));
        assert_eq!(active(), "Cascadia Mono");
        assert!(!set_active("Cascadia Mono"), "no change, no invalidation");

        // An empty name is not a family: it has to land on the bundled default.
        set_active("  ");
        assert_eq!(active(), DEFAULT_FONT);

        set_active(&original);
        assert_eq!(active(), original);
    }

    #[test]
    fn the_bundled_jetbrains_mono_is_detected_as_fixed_pitch() {
        const REGULAR: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");
        assert!(is_fixed_pitch(REGULAR, 0));
    }

    #[test]
    fn junk_is_not_a_font() {
        assert!(!is_fixed_pitch(b"not a font at all", 0));
    }
}
