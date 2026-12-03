/// Terminal canvas rendering - renders terminal grid onto a canvas surface
///
/// This module renders libghostty-vt render-state snapshots using Xilem's
/// canvas pattern. Supports per-character foreground/background coloring
/// using parley's ranged_builder.

use libghostty_vt::screen::CellWide;
use libghostty_vt::style::{RgbColor, Underline};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use xilem::masonry::core::render_text;
use xilem::masonry::imaging::{NormalizedCoord, Painter, record::Glyph as RecordGlyph, record::Scene};
use xilem::masonry::kurbo::{Affine, Rect, RoundedRect, Size, Stroke};
use xilem::masonry::parley::style::{FontFamily, FontWeight, StyleProperty};
use xilem::masonry::parley::{FontContext, Layout, LayoutContext};
use xilem::masonry::core::BrushIndex;

use xilem::masonry::peniko::{Brush, Color};

use crate::app::App;
use crate::pane_tree::Rect as HitRect;
use crate::terminal::Terminal;

/// Faces compiled into the binary, registered into the font collection by
/// [`ensure_bundled_fonts`] so they resolve with nothing installed.
pub const BUNDLED_FONT_NAMES: [&str; 2] = ["JetBrains Mono", "Symbols Nerd Font Mono"];

/// Font fallback chain for terminal glyphs: the family the user picked, then
/// the fallbacks that keep symbols, box drawing and CJK covered.
///
/// See [`crate::fonts`] for the chain contents and for how the pickable
/// families are discovered.
pub fn term_font_family() -> FontFamily<'static> {
    crate::fonts::family()
}

/// The chain for the multiplexer's own labels, independent of the terminal
/// font so a broken or exotic choice cannot take the UI text with it.
pub fn ui_font_family() -> FontFamily<'static> {
    crate::fonts::ui_family()
}

static BUNDLED_FONTS_REGISTERED: AtomicBool = AtomicBool::new(false);

/// Add the bundled faces (JetBrains Mono and Symbols Nerd Font Mono) to this
/// collection. Call it once per context, not once per frame: fontique copies
/// and parses the font data.
fn register_bundled_fonts(fcx: &mut FontContext) {
    const REGULAR: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");
    const BOLD: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf");
    const SYMBOLS: &[u8] = include_bytes!("../assets/fonts/SymbolsNerdFontMono-Regular.ttf");
    for data in [REGULAR, BOLD, SYMBOLS] {
        let _ = fcx.collection.register_fonts(data.to_vec().into(), None);
    }
}

/// Register the bundled fonts into parley's font collection, so the default face
/// does not depend on what the user has installed. The collection lives in the
/// app-wide FontContext, so the work is done once and persists across frames.
pub fn ensure_bundled_fonts(fcx: &mut FontContext) {
    if BUNDLED_FONTS_REGISTERED.swap(true, Ordering::Relaxed) {
        return;
    }
    register_bundled_fonts(fcx);
    invalidate_font_caches();
}

/// Drop everything measured from a font.
///
/// A new face resolves differently and has different advances, so a cached
/// layout, cell metric or label is no longer trustworthy — the same reason the
/// bundled-font registration clears these.
pub fn invalidate_font_caches() {
    GLYPH_LAYOUTS.with(|cache| cache.borrow_mut().clear());
    CELL_METRICS.with(|slot| *slot.borrow_mut() = None);
    UI_TEXT.with(|cache| cache.borrow_mut().clear());
}

// Per-glyph cache.
//
// Terminals draw a few thousand cells per frame, and building a parley layout
// (bidi + itemisation + font fallback + shaping) for every single cell is what
// makes scrolling janky — the GPU itself is not the bottleneck. Terminal text
// repeats the same characters constantly, so everything that only depends on
// the text is computed once and cached by font size and text:
//
//   * the layout itself (for the per-cell `render_text` path),
//   * the glyph ids and their offsets inside the cell,
//   * the font and shaping identity a batched glyph run has to match.
//
// The cached runs always carry brush index 1, which lets the caller hand the
// cell's foreground colour to `render_text` at draw time.
// type CachedLayouts = ... is declared next to the overlay cache below; both
// map a cached text to its layout.
thread_local! {
    static GLYPH_LAYOUTS: RefCell<HashMap<u64, (Rc<str>, Rc<GlyphEntry>)>> =
        RefCell::new(HashMap::new());
}

/// One glyph of a cell, positioned relative to the cell's left edge and to the
/// row's shared baseline.
#[derive(Clone, Copy)]
struct CellGlyph {
    id: u32,
    dx: f32,
    dy: f32,
}

/// Everything the renderer needs to draw one cell's text.
struct GlyphEntry {
    layout: Rc<Layout<BrushIndex>>,
    /// Glyphs positioned relative to the cell origin; empty when the text has
    /// no drawable run.
    glyphs: Vec<CellGlyph>,
    /// Font identity: a batch may only absorb this entry's glyphs when its
    /// font, size and variable-axis coordinates match. `None` when the text
    /// has no drawable run.
    font: Option<xilem::masonry::peniko::FontData>,
    font_size: f32,
    coords: Vec<NormalizedCoord>,
    /// Set when the layout cannot be drawn inside a batched run — several runs,
    /// a synthesised skew, or nothing drawable at all.
    per_cell: bool,
}

/// Cached entries before the whole cache is dropped; a terminal's working set
/// of distinct glyphs is small, so this only guards against pathological input.
const GLYPH_CACHE_LIMIT: usize = 16_384;

// Cell metrics derived from font probes: `(font_size, cell_w, cell_h,
// latin_line_h, baseline_ascent)`.
//
// Probes build layouts too, so they are cached per font size instead of being
// rebuilt for every pane on every frame.
thread_local! {
    static CELL_METRICS: RefCell<Option<(f32, f64, f64, f64, f64)>> = const { RefCell::new(None) };
}

/// Hash of a glyph-layout key. The entry also keeps its text so a lookup can
/// reject the (astronomically unlikely) collision instead of mis-drawing it.
///
/// This is an FxHash-style mix rather than the default SipHash: the cache is
/// probed once per drawn glyph, i.e. thousands of times per frame, and the key
/// is never exposed to untrusted input (the stored text guards collisions).
fn glyph_key(font_size: f32, text: &str) -> u64 {
    const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

    let mut hash = (font_size.to_bits() as u64).wrapping_mul(SEED) ^ SEED;
    let mut bytes = text.as_bytes();
    while let Some((chunk, rest)) = bytes.split_first_chunk::<8>() {
        hash = (hash ^ u64::from_le_bytes(*chunk))
            .rotate_left(5)
            .wrapping_mul(SEED);
        bytes = rest;
    }
    if !bytes.is_empty() {
        let mut tail = [0u8; 8];
        tail[..bytes.len()].copy_from_slice(bytes);
        hash = (hash ^ u64::from_le_bytes(tail))
            .rotate_left(5)
            .wrapping_mul(SEED);
    }
    hash
}

/// Build (or reuse) everything needed to draw one cell's text.
fn glyph_entry(
    lcx: &mut LayoutContext<BrushIndex>,
    fcx: &mut FontContext,
    text: &str,
    font_size: f32,
) -> Rc<GlyphEntry> {
    let key = glyph_key(font_size, text);
    GLYPH_LAYOUTS.with(|cache| {
        {
            let cache = cache.borrow();
            if let Some((cached_text, entry)) = cache.get(&key) {
                if &**cached_text == text {
                    return Rc::clone(entry);
                }
            }
        }
        let mut builder = lcx.ranged_builder(fcx, text, 1.0, true);
        builder.push_default(StyleProperty::FontFamily(term_font_family()));
        builder.push_default(StyleProperty::FontSize(font_size));
        builder.push(StyleProperty::Brush(BrushIndex(1)), 0..text.len());
        let mut layout = builder.build(text);
        layout.break_all_lines(None);
        let entry = Rc::new(glyph_entry_of(Rc::new(layout)));
        let mut cache = cache.borrow_mut();
        if cache.len() >= GLYPH_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, (Rc::<str>::from(text), Rc::clone(&entry)));
        entry
    })
}

/// Pull the drawable glyphs and shaping identity out of a freshly built layout.
///
/// A layout that shapes into several runs, or that needs a synthesised skew,
/// cannot share a batched run and is marked for the per-cell path.
fn glyph_entry_of(layout: Rc<Layout<BrushIndex>>) -> GlyphEntry {
    let mut entry = GlyphEntry {
        layout: Rc::clone(&layout),
        glyphs: Vec::new(),
        font: None,
        font_size: 0.0,
        coords: Vec::new(),
        per_cell: true,
    };

    let mut runs = 0usize;
    for line in layout.lines() {
        for item in line.items() {
            let xilem::masonry::parley::layout::PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            runs += 1;
            if runs > 1 || run.run().synthesis().skew().is_some() {
                return entry;
            }
            // The row's baseline is shared by every cell, so a glyph is stored
            // relative to it: `run.baseline()` minus the layout's own baseline.
            let baseline_shift = -line.metrics().baseline;
            let mut pen_x = run.offset();
            let pen_y = run.baseline() + baseline_shift;
            for glyph in run.glyphs() {
                entry.glyphs.push(CellGlyph {
                    id: glyph.id,
                    dx: pen_x + glyph.x,
                    dy: pen_y + glyph.y,
                });
                pen_x += glyph.advance;
            }
            entry.font = Some(run.run().font().clone());
            entry.font_size = run.run().font_size();
            entry.coords = run.run().normalized_coords().to_vec();
        }
    }

    entry.per_cell = runs != 1;
    entry
}

/// Cell metrics derived from font probes: `(cell_w, cell_h, line_height)`.
///
/// Probes build layouts too, so they are cached per font size instead of being
/// rebuilt for every pane on every frame. `line_height` is the Latin line
/// height used to detect the CJK-metric case; the baseline is derived from it.
pub(crate) fn cell_metrics_full(
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<BrushIndex>,
    font_size: f32,
) -> (f64, f64, f64, f64) {
    CELL_METRICS.with(|slot| {
        if let Some(cached) = *slot.borrow() {
            if cached.0 == font_size {
                return (cached.1, cached.2, cached.3, cached.4);
            }
        }
        // Use a Latin-only probe for cell_w: it is the advance every monospace
        // glyph in the primary font shares, so cells line up.
        let (cell_w, latin_line_h) = {
            let probe = "MMMMMMMMMM";
            let mut mb = lcx.ranged_builder(fcx, probe, 1.0, true);
            mb.push_default(StyleProperty::FontFamily(term_font_family()));
            mb.push_default(StyleProperty::FontSize(font_size));
            let mut ml = mb.build(probe);
            ml.break_all_lines(None);
            (ml.width() as f64 / 10.0, ml.height() as f64)
        };
        // Use a mixed Latin+CJK probe for cell_h so fonts with taller CJK
        // metrics (e.g. PingFang on macOS) do not overflow the cell.
        let (cell_h, baseline_ascent) = {
            let probe = "MMMMMMMMMM你好";
            let mut mb = lcx.ranged_builder(fcx, probe, 1.0, true);
            mb.push_default(StyleProperty::FontFamily(term_font_family()));
            mb.push_default(StyleProperty::FontSize(font_size));
            let mut ml = mb.build(probe);
            ml.break_all_lines(None);
            let h = ml.height() as f64;
            let ascent = ml.lines().next().map_or(h * 0.8, |l| l.metrics().baseline as f64);
            (h, ascent)
        };
        let metrics = (font_size, cell_w, cell_h, latin_line_h, baseline_ascent);
        *slot.borrow_mut() = Some(metrics);
        (cell_w, cell_h, latin_line_h, baseline_ascent)
    })
}

/// Snap a row's vertical span to device pixels.
///
/// Cell heights are fractional once CJK metrics are in play, so filling rows
/// with their raw float bounds leaves 1px seams between every few rows (the
/// dark pane background shows through as black lines). Flooring the top and
/// ceiling the bottom makes consecutive rows abut or overlap instead.
fn row_span(y: f64, cell_h: f64) -> (f64, f64) {
    (y.floor(), (y + cell_h).ceil())
}

// ─── Frame-time profile (AMUX_FRAME_LOG) ───
//
// Recording the scene is the expensive half of a frame and the terminal's own
// scanning is the rest, so knowing how long each phase takes is the difference
// between guessing and knowing whether scrolling is GPU-bound or CPU-bound.
// Profiling is off unless `AMUX_FRAME_LOG` is set, and reports every 120 frames.

/// Whether `AMUX_FRAME_LOG` is set (resolved once).
pub(crate) fn profiling_enabled() -> bool {
    use std::sync::atomic::{AtomicU8, Ordering};
    static ENABLED: AtomicU8 = AtomicU8::new(0);
    match ENABLED.load(Ordering::Relaxed) {
        0 => {
            let on = std::env::var_os("AMUX_FRAME_LOG").is_some() as u8 + 1;
            ENABLED.store(on, Ordering::Relaxed);
            on == 2
        }
        2 => true,
        _ => false,
    }
}

/// Accumulates one frame's totals across all panes of that frame.
#[derive(Clone, Copy, Default)]
struct Profile {
    frames: u64,
    frame_ns: u128,
    max_frame_ns: u128,
    snapshot_ns: u128,
    scan_ns: u128,
    glyph_ns: u128,
    cells: u64,
    glyphs: u64,
    /// Glyph runs recorded: one per batch, not one per character.
    batches: u64,
}

thread_local! {
    static PROFILE: RefCell<Profile> = const { RefCell::new(Profile {
        frames: 0,
        frame_ns: 0,
        max_frame_ns: 0,
        snapshot_ns: 0,
        scan_ns: 0,
        glyph_ns: 0,
        cells: 0,
        glyphs: 0,
        batches: 0,
    }) };
}

const PROFILE_REPORT_EVERY: u64 = 120;

/// Fold one pane's pass into the frame profile.
fn profile_grid(stats: GridStats) {
    if !profiling_enabled() {
        return;
    }
    PROFILE.with(|p| {
        let mut p = p.borrow_mut();
        p.snapshot_ns += stats.snapshot_ns;
        p.scan_ns += stats.scan_ns;
        p.glyph_ns += stats.glyph_ns;
        p.cells += stats.cells;
        p.glyphs += stats.glyphs;
        p.batches += stats.batches;
    });
}

/// Close the frame: record its total and report once the window is full.
pub(crate) fn profile_frame(frame_ns: u128) {
    if !profiling_enabled() {
        return;
    }
    PROFILE.with(|p| {
        let mut p = p.borrow_mut();
        p.frames += 1;
        p.frame_ns += frame_ns;
        p.max_frame_ns = p.max_frame_ns.max(frame_ns);
        if p.frames < PROFILE_REPORT_EVERY {
            return;
        }
        let n = p.frames as f64;
        let ms = |ns: u128| ns as f64 / 1e6 / n;
        eprintln!(
            "[amux frame] n={} avg={:.2}ms max={:.2}ms | snapshot={:.2}ms scan={:.2}ms \
             glyphs={:.2}ms | {:.0} cells {:.0} glyphs in {:.0} runs",
            p.frames,
            ms(p.frame_ns),
            p.max_frame_ns as f64 / 1e6,
            ms(p.snapshot_ns),
            ms(p.scan_ns),
            ms(p.glyph_ns),
            p.cells as f64 / n,
            p.glyphs as f64 / n,
            p.batches as f64 / n,
        );
        *p = Profile {
            frames: 0,
            frame_ns: 0,
            max_frame_ns: 0,
            snapshot_ns: 0,
            scan_ns: 0,
            glyph_ns: 0,
            cells: 0,
            glyphs: 0,
            batches: 0,
        };
    });
}

/// The paints of the active colour scheme.
///
/// Every non-terminal rect in this module comes from the same derived struct,
/// so panels, borders and the selection cannot drift away from the ground the
/// panes sit on. `render_*` functions bind it once (`let ch = chrome()`) rather
/// than reading it per cell.
fn chrome() -> crate::theme::Chrome {
    crate::theme::chrome()
}

/// Bottom inset below the last text row. Top/left/right are flush. Shared by
/// the renderer, the grid-resize math and click/selection coordinate mapping.
pub const PANE_MARGIN: f64 = 6.0;

/// Width of the scrollbar track, in pixels. Shared by the renderer and the
/// mouse hit-testing so both agree on the draggable area.
const SCROLLBAR_WIDTH: f64 = 8.0;

/// Geometry of one pane's scrollbar for the current frame.
///
/// Rebuilt on every render pass so `App` can hit-test thumb presses and drags
/// against exactly what is on screen.
#[derive(Clone, Copy, Debug)]
pub struct ScrollbarGeometry {
    pub pane_id: crate::pane_tree::PaneId,
    /// Full track area (the wider of the two shapes users can grab).
    pub track_x: f64,
    pub track_y: f64,
    pub track_h: f64,
    /// Thumb position inside the track.
    pub thumb_y: f64,
    pub thumb_h: f64,
    /// Scrollable rows above the viewport (total - visible), in lines.
    pub max_scroll: f64,
}

impl ScrollbarGeometry {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.track_x
            && x <= self.track_x + SCROLLBAR_WIDTH
            && y >= self.track_y
            && y <= self.track_y + self.track_h
    }

    pub fn thumb_contains(&self, y: f64) -> bool {
        y >= self.thumb_y && y <= self.thumb_y + self.thumb_h
    }
}

/// Compute the scrollbar geometry for a pane, or `None` when there is no
/// scrollback to show (the scrollbar is only drawn in that case).
pub fn scrollbar_geometry(
    pane_id: crate::pane_tree::PaneId,
    offset_x: f64,
    offset_y: f64,
    size: Size,
    total: usize,
    offset: usize,
    len: usize,
) -> Option<ScrollbarGeometry> {
    if total <= len {
        return None;
    }
    let track_h = (size.height - PANE_MARGIN).max(1.0);
    let viewport_ratio = (len as f64 / total as f64).min(1.0);
    let thumb_h = (track_h * viewport_ratio).max(20.0).min(track_h);
    let max_scroll = (total - len) as f64;
    let progress = (offset as f64 / max_scroll).clamp(0.0, 1.0);
    Some(ScrollbarGeometry {
        pane_id,
        track_x: offset_x + size.width - SCROLLBAR_WIDTH,
        track_y: offset_y,
        track_h,
        thumb_y: offset_y + (track_h - thumb_h) * progress,
        thumb_h,
        max_scroll,
    })
}

fn rgb_to_color(c: RgbColor) -> Color {
    Color::from_rgba8(c.r, c.g, c.b, 0xff)
}

/// Characters that must tile seamlessly across rows (box drawing, block
/// elements, braille). These get stretched to the full cell height when CJK
/// metrics inflate `cell_h` beyond the primary font's line height.
fn is_cell_filler(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|ch| {
            matches!(ch,
                '\u{2500}'..='\u{259F}' | // box drawing + block elements
                '\u{2800}'..='\u{28FF}')  // braille patterns
        })
}

/// Position a glyph layout at its cell, sharing the row baseline. For
/// cell-filling glyphs with `stretch`, scale vertically about the baseline so
/// consecutive rows meet exactly.
fn glyph_transform(
    s: &str,
    x: f64,
    y: f64,
    baseline_ascent: f64,
    layout: &xilem::masonry::parley::Layout<xilem::masonry::core::BrushIndex>,
    stretch: bool,
    ratio: f64,
) -> Affine {
    let char_ascent = layout
        .lines()
        .next()
        .map_or(baseline_ascent, |l| l.metrics().baseline as f64);
    if stretch && is_cell_filler(s) {
        Affine::translate((x, y + baseline_ascent))
            * Affine::scale_non_uniform(1.0, ratio)
            * Affine::translate((0.0, -char_ascent))
    } else {
        Affine::translate((x, y + baseline_ascent - char_ascent))
    }
}

/// Terminal pane state (maintained separately from the terminal itself).
/// Scrolling is now owned by the ghostty engine, so there is no app-side
/// scroll offset anymore.
#[derive(Clone)]
pub struct TerminalPaneState {
    _private: (),
}

impl TerminalPaneState {
    pub fn new() -> Self {
        Self { _private: () }
    }
}

/// Per-cell data collected for one viewport row.
struct CellDraw {
    x: usize,
    /// Byte range of this cell's text inside the row text arena.
    text: std::ops::Range<usize>,
    fg: Color,
    bg: Option<Color>,
    wide: bool,
    is_spacer: bool,
    selected: bool,
    underline: bool,
    strikethrough: bool,
}

/// Reusable buffers for scanning a pane's rows.
///
/// Every query against a cell of the render snapshot crosses the FFI boundary,
/// so the per-frame work is kept to the fewest calls that still carry all the
/// information the renderer needs. These buffers are reused across rows and
/// frames: cell texts are appended back to back into `text` and each cell only
/// records its own slice, which removes the per-cell `String`/`Vec<char>`
/// allocation the renderer used to make for every cell of every frame.
struct RowScratch {
    cells: Vec<CellDraw>,
    /// Every cell's text of the current row, back to back.
    text: String,
    /// The engine's UTF-8 encoder *replaces* the buffer's contents rather than
    /// appending, so each cell's text lands here first and is then copied into
    /// the row arena. Cleared, not reallocated, so it costs nothing per cell.
    glyph: String,
}

impl RowScratch {
    const fn new() -> Self {
        Self {
            cells: Vec::new(),
            text: String::new(),
            glyph: String::new(),
        }
    }
}

thread_local! {
    static ROW_SCRATCH: RefCell<RowScratch> = const { RefCell::new(RowScratch::new()) };
}

/// A half-open run of adjacent cells that share a fill colour.
type FillRun = Option<(f64, f64, Color)>;

/// Emit a pending run as a single fill, if one is open.
fn flush_run(painter: &mut Painter<'_, Scene>, run: &mut FillRun, top: f64, bottom: f64) {
    if let Some((x0, x1, color)) = run.take() {
        painter.fill(&Rect::new(x0, top, x1, bottom), color).draw();
    }
}

/// Whether a cell's text contains anything that never renders as a glyph.
///
/// C0 controls, DEL and the C1 range are all `char::is_control`, so this is
/// the same rule as before — just asked without allocating.
fn has_control_char(text: &str) -> bool {
    text.chars().any(char::is_control)
}

// ─── Batched glyph runs ───
//
// A row is typically a long stretch of one colour, but drawing cell by cell
// records one glyph run per character — and each of those runs owns a `Vec` of
// glyphs. A 120x40 grid of text is therefore ~2 300 heap allocations and ~2 300
// scene draw ops per frame, which is where the remaining frame time goes.
// Adjacent cells that resolve to the same font and colour are emitted as one
// glyph run instead, which leaves the picture identical while collapsing a row
// into a couple of ops.

/// Cells accumulated into one glyph run, positioned in absolute pixels.
struct GlyphBatch {
    font: xilem::masonry::peniko::FontData,
    coords: Vec<NormalizedCoord>,
    font_size: f32,
    brush: Color,
    glyphs: Vec<RecordGlyph>,
}

impl GlyphBatch {
    fn flush(self, painter: &mut Painter<'_, Scene>, transform: Affine) {
        painter
            .glyphs(&self.font, self.brush)
            .hint(true)
            .transform(transform)
            .font_size(self.font_size)
            .normalized_coords(&self.coords)
            .draw(&peniko::Style::Fill(peniko::Fill::NonZero), &self.glyphs);
    }
}

/// Draw a batched run and clear the slot, if one is open.
fn flush_glyph_batch(painter: &mut Painter<'_, Scene>, batch: &mut Option<GlyphBatch>, transform: Affine) {
    if let Some(batch) = batch.take() {
        batch.flush(painter, transform);
    }
}

/// Add one cell's glyphs to the open batch, opening a new run when the cell
/// changes font, colour or shaping parameters.
///
/// Returns `false` when the cell cannot join a batch — a layout marked
/// `per_cell`, i.e. several runs, a synthesised skew or nothing drawable — and
/// the caller then draws it with `render_text` on its own.
fn batch_entry(
    painter: &mut Painter<'_, Scene>,
    transform: Affine,
    entry: &GlyphEntry,
    cell_x: f32,
    brush: Color,
    batch: &mut Option<GlyphBatch>,
    stats: &mut GridStats,
) -> bool {
    if entry.per_cell {
        return false;
    }
    let Some(font) = &entry.font else {
        return false;
    };
    let joins = batch.as_ref().is_some_and(|b| {
        b.font == *font
            && b.brush == brush
            && b.font_size == entry.font_size
            && b.coords == entry.coords
    });
    if !joins {
        // The open run has to be recorded before it is replaced.
        flush_glyph_batch(painter, batch, transform);
        *batch = Some(GlyphBatch {
            font: font.clone(),
            coords: entry.coords.clone(),
            font_size: entry.font_size,
            brush,
            glyphs: Vec::new(),
        });
        stats.batches += 1;
    }

    // The batch's transform carries the row and the shared baseline; a glyph
    // only adds its cell x.
    let batch = batch.as_mut().expect("batch opened above");
    batch.glyphs.reserve(entry.glyphs.len());
    for glyph in &entry.glyphs {
        batch.glyphs.push(RecordGlyph {
            id: glyph.id,
            x: cell_x + glyph.dx,
            y: glyph.dy,
        });
    }
    true
}

/// Render a terminal onto a canvas with an offset
///
/// This function renders a terminal at a specific position within the canvas,
/// allowing multiple panes to be rendered in their layout positions.
///
/// Returns the scrollbar geometry of this frame (when the pane has scrollback),
/// which the caller caches for mouse hit testing.
pub fn render_terminal_with_offset(
    painter: &mut Painter<'_, Scene>,
    terminal: &Terminal,
    _pane_state: &TerminalPaneState,
    is_active: bool,
    size: Size,
    offset_x: f64,
    offset_y: f64,
    font_size: f32,
    fcx: &mut xilem::masonry::parley::FontContext,
    lcx: &mut xilem::masonry::parley::LayoutContext<xilem::masonry::core::BrushIndex>,
    pane_id: crate::pane_tree::PaneId,
) -> Option<ScrollbarGeometry> {
    ensure_bundled_fonts(fcx);
    let ch = chrome();

    // Background for this pane
    let rect = Rect::new(offset_x, offset_y, offset_x + size.width, offset_y + size.height);
    painter.fill(&rect, ch.crust).draw();

    // Cell metrics come from font probes; caching them keeps every pane from
    // re-running the probe layouts on every frame.
    let (cell_w, cell_h, latin_line_h, baseline_ascent) =
        cell_metrics_full(fcx, lcx, font_size);

    // Grab the engine (UI thread owns it).
    let mut guard = terminal.engine();
    let (scrollbar, stats) = render_grid(
        painter,
        &mut guard,
        pane_id,
        is_active,
        size,
        offset_x,
        offset_y,
        font_size,
        cell_w,
        cell_h,
        latin_line_h,
        baseline_ascent,
        fcx,
        lcx,
    );
    drop(guard);
    profile_grid(stats);

    // Scrollbar — drawn from the shared geometry so what is painted is exactly
    // what `App` hit-tests for clicks and drags.
    if let Some(sb) = scrollbar {
        // Track background (semi-transparent)
        let track_rect = Rect::new(sb.track_x, sb.track_y, sb.track_x + SCROLLBAR_WIDTH, sb.track_y + sb.track_h);
        painter.fill(&track_rect, ch.track).draw();

        // Thumb — size proportional to viewport/total, position from engine scrollbar offset
        let thumb_rect = Rect::new(sb.track_x + 1.0, sb.thumb_y, sb.track_x + SCROLLBAR_WIDTH - 1.0, sb.thumb_y + sb.thumb_h);
        painter.fill(&thumb_rect, ch.surface1).draw();
    }

    scrollbar
}

/// Counters for one pane's render pass, folded into the frame profile.
#[derive(Clone, Copy, Default)]
struct GridStats {
    cells: u64,
    glyphs: u64,
    batches: u64,
    scan_ns: u128,
    glyph_ns: u128,
    snapshot_ns: u128,
}

/// Scan one pane's snapshot and record it into the scene.
///
/// Split out of [`render_terminal_with_offset`] so the engine borrow, the row
/// scratch and the phase timers live in one place. Returns the frame's
/// scrollbar geometry (computed before the snapshot, so hit testing keeps
/// working even when the snapshot fails) plus the per-frame counters.
#[allow(clippy::too_many_arguments)]
fn render_grid(
    painter: &mut Painter<'_, Scene>,
    eng: &mut crate::terminal::Engine,
    pane_id: crate::pane_tree::PaneId,
    is_active: bool,
    size: Size,
    offset_x: f64,
    offset_y: f64,
    font_size: f32,
    cell_w: f64,
    cell_h: f64,
    latin_line_h: f64,
    baseline_ascent: f64,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<BrushIndex>,
) -> (Option<ScrollbarGeometry>, GridStats) {
    const MARGIN: f64 = PANE_MARGIN;

    let ch = chrome();
    let mut stats = GridStats::default();
    let max_displayable_rows = ((size.height - MARGIN).max(0.0) / cell_h).floor() as usize;
    // Vertical stretch for cell-filling glyphs (box drawing / blocks) so they
    // stay contiguous when CJK metrics make cell_h taller than the font line.
    let stretch_ratio = (cell_h / latin_line_h).max(1.0);

    // Geometry first: it only needs the scrollbar state, so the hit-test rect
    // stays valid even if the render snapshot below fails.
    let scrollbar = match eng.term.scrollbar() {
        Ok(s) => scrollbar_geometry(
            pane_id,
            offset_x,
            offset_y,
            size,
            s.total as usize,
            s.offset as usize,
            s.len as usize,
        ),
        Err(_) => None,
    };

    let snapshot_t = profiling_enabled().then(std::time::Instant::now);
    let Ok(snapshot) = eng.render.update(&eng.term) else {
        return (scrollbar, stats);
    };
    let cols = snapshot.cols().unwrap_or(0) as usize;
    let rows = snapshot.rows().unwrap_or(0) as usize;
    let display_lines = rows.min(max_displayable_rows);

    let term_colors = snapshot.colors().ok();
    let default_fg = term_colors
        .as_ref()
        .map(|c| rgb_to_color(c.foreground))
        .unwrap_or(ch.text);
    let cursor_visible = snapshot.cursor_visible().unwrap_or(false);
    let cursor_vp = snapshot.cursor_viewport().ok().flatten();
    let cursor_brush = snapshot
        .cursor_color()
        .ok()
        .flatten()
        .map(rgb_to_color)
        .or_else(|| term_colors.as_ref().and_then(|c| c.cursor).map(rgb_to_color))
        .unwrap_or(ch.text);
    // Column of the cursor block, hoisted out of the row loop. The cursor only
    // shows on the active pane, and it lives on the row it is reported for.
    let cursor_cell_x: Option<usize> = if is_active && cursor_visible {
        cursor_vp.map(|c| {
            let cx = c.x as usize;
            if c.at_wide_tail && cx > 0 {
                cx - 1
            } else {
                cx
            }
        })
    } else {
        None
    };
    let cursor_row = if is_active && cursor_visible {
        cursor_vp.map(|c| c.y as usize)
    } else {
        None
    };

    let Ok(mut row_iter) = eng.rows.update(&snapshot) else {
        return (scrollbar, stats);
    };
    if let Some(t) = snapshot_t {
        stats.snapshot_ns = t.elapsed().as_nanos();
    }

    let profiling = profiling_enabled();

    ROW_SCRATCH.with(|slot| {
        let scratch = &mut *slot.borrow_mut();
        // The arena is reused across rows: only the current row's slice has to
        // stay valid, and the cells are re-collected from the top of it each
        // row, so one clear per row is enough.
        scratch.text.clear();

        let mut row_idx: usize = 0;
        while let Some(row) = row_iter.next() {
            if row_idx >= display_lines {
                break;
            }
            let y = offset_y + row_idx as f64 * cell_h;
            let bg_row_y = y;

            let row_sel = row.selection().ok().flatten();
            let row_cursor_x = if cursor_row == Some(row_idx) {
                cursor_cell_x
            } else {
                None
            };

            // Collect this row's cells.
            let scan_t = profiling.then(std::time::Instant::now);
            scratch.cells.clear();
            let row_text_start = scratch.text.len();
            if let Ok(mut cell_iter) = eng.cells.update(row) {
                let mut x: usize = 0;
                while let Some(c) = cell_iter.next() {
                    if x >= cols {
                        break;
                    }
                    // One `raw_cell` fetch feeds the wide flag: every cell
                    // accessor is its own FFI call, and asking twice for the
                    // same cell was pure overhead.
                    let raw = c.raw_cell().ok();
                    let wide_kind = raw
                        .and_then(|r| r.wide().ok())
                        .unwrap_or(CellWide::Narrow);
                    let is_spacer = matches!(wide_kind, CellWide::SpacerTail | CellWide::SpacerHead);
                    let wide = matches!(wide_kind, CellWide::Wide);

                    // `graphemes_utf8` answers an empty string for cells without
                    // text, so the separate `has_text` query — another FFI call
                    // per cell — is not needed to decide whether to ask for the
                    // text at all.
                    let text_start = scratch.text.len();
                    scratch.glyph.clear();
                    let _ = c.graphemes_utf8(&mut scratch.glyph);
                    // Control codepoints never render as glyphs. The common case
                    // is text without any, so only rebuild the cell's text when
                    // the scan finds something to drop.
                    if has_control_char(&scratch.glyph) {
                        scratch.glyph = scratch
                            .glyph
                            .chars()
                            .filter(|g| !g.is_control())
                            .collect();
                    }
                    scratch.text.push_str(&scratch.glyph);
                    let text_end = scratch.text.len();

                    let mut underline = false;
                    let mut strikethrough = false;
                    if c.has_styling().unwrap_or(false) {
                        if let Ok(style) = c.style() {
                            underline = style.underline != Underline::None;
                            strikethrough = style.strikethrough;
                        }
                    }

                    // The foreground only shows up in glyphs and decorations,
                    // so a cell with neither never needs to resolve it.
                    let fg = if text_end > text_start || underline || strikethrough {
                        c.fg_color()
                            .ok()
                            .flatten()
                            .map(rgb_to_color)
                            .unwrap_or(default_fg)
                    } else {
                        default_fg
                    };
                    let bg = c.bg_color().ok().flatten().map(rgb_to_color);

                    let selected = row_sel
                        .map(|s| x as u16 >= s.start_x && x as u16 <= s.end_x)
                        .unwrap_or(false);

                    scratch.cells.push(CellDraw {
                        x,
                        text: text_start..text_end,
                        fg,
                        bg,
                        wide,
                        is_spacer,
                        selected,
                        underline,
                        strikethrough,
                    });
                    x += 1;
                }
            }
            stats.cells += scratch.cells.len() as u64;
            if let Some(t) = scan_t {
                stats.scan_ns += t.elapsed().as_nanos();
            }
            let RowScratch { cells, text, .. } = &*scratch;

            // Cell backgrounds: cells sharing a colour in a row collapse into
            // one rect, so a full-width colour band costs a single draw op
            // instead of one per cell. Selected cells and wide-char spacers
            // keep their previous behaviour of not painting a background.
            let (row_top, row_bottom) = row_span(y, cell_h);
            let mut run: FillRun = None;
            for cell in cells {
                let color = match cell.bg {
                    Some(color) if !cell.is_spacer && !cell.selected => color,
                    _ => {
                        flush_run(painter, &mut run, row_top, row_bottom);
                        continue;
                    }
                };
                let x0 = offset_x + cell.x as f64 * cell_w;
                let x1 = x0 + if cell.wide { cell_w * 2.0 } else { cell_w };
                match run {
                    Some((start, end, prev)) if prev == color && end == x0 => {
                        run = Some((start, x1, color));
                    }
                    _ => {
                        flush_run(painter, &mut run, row_top, row_bottom);
                        run = Some((x0, x1, color));
                    }
                }
            }
            flush_run(painter, &mut run, row_top, row_bottom);

            // Selection: one merged rect per row-local range to avoid seams.
            if cols > 0 {
                if let Some(sel) = row_sel {
                    let start = (sel.start_x as usize).min(cols - 1);
                    let end = (sel.end_x as usize).min(cols - 1);
                    let bx = offset_x + start as f64 * cell_w;
                    let ex = offset_x + (end + 1) as f64 * cell_w;
                    let sel_rect = Rect::new(bx, row_top, ex, row_bottom);
                    painter.fill(&sel_rect, ch.selection).draw();
                }
            }

            // Underline / strikethrough, merged per colour like the backgrounds.
            for underline_pass in [true, false] {
                let top = if underline_pass {
                    bg_row_y + cell_h - 2.0
                } else {
                    bg_row_y + cell_h / 2.0 - 1.0
                };
                let bottom = top + 2.0;
                let mut run: FillRun = None;
                for cell in cells {
                    let decorated = if underline_pass {
                        cell.underline
                    } else {
                        cell.strikethrough
                    };
                    if !decorated || cell.is_spacer {
                        flush_run(painter, &mut run, top, bottom);
                        continue;
                    }
                    let x0 = offset_x + cell.x as f64 * cell_w;
                    let x1 = x0 + if cell.wide { cell_w * 2.0 } else { cell_w };
                    match run {
                        Some((start, end, prev)) if prev == cell.fg && end == x0 => {
                            run = Some((start, x1, cell.fg));
                        }
                        _ => {
                            flush_run(painter, &mut run, top, bottom);
                            run = Some((x0, x1, cell.fg));
                        }
                    }
                }
                flush_run(painter, &mut run, top, bottom);
            }

            // Cursor block (viewport-relative position from the snapshot).
            if let Some(cx) = row_cursor_x {
                if cx < cols {
                    // Cells are collected in column order, so index == x.
                    let cursor_w = cells
                        .get(cx)
                        .map(|c| if c.wide { cell_w * 2.0 } else { cell_w })
                        .unwrap_or(cell_w);
                    let cursor_x = offset_x + cx as f64 * cell_w;
                    let cursor_rect = Rect::new(cursor_x, row_top, cursor_x + cursor_w, row_bottom);
                    painter.fill(&cursor_rect, cursor_brush).draw();
                }
            }

            // Render each character at its fixed cell position.
            // All characters share the same baseline (baseline_ascent from the
            // mixed-script probe) so Latin and CJK glyphs align correctly.
            //
            // Cells that resolve to the same font and colour are batched into a
            // single glyph run; see `GlyphBatch`.
            let glyph_t = profiling.then(std::time::Instant::now);
            let batch_transform = Affine::translate((0.0, y + baseline_ascent));
            let mut batch: Option<GlyphBatch> = None;
            for cell in cells {
                if cell.is_spacer {
                    continue;
                }
                let s = &text[cell.text.start..cell.text.end];
                // A plain space draws nothing, so it can skip the whole
                // layout lookup and text pass.
                if s.is_empty() || s.as_bytes() == b" " {
                    continue;
                }
                stats.glyphs += 1;

                let fg_color = if row_cursor_x == Some(cell.x) || cell.selected {
                    ch.crust
                } else {
                    cell.fg
                };
                let x = offset_x + cell.x as f64 * cell_w;

                let stretch = stretch_ratio > 1.005 && is_cell_filler(s);
                // Cached per text: rebuilding a layout per cell is what made
                // scrolling janky, and the cached run always carries brush
                // index 1 so the cell's foreground can be supplied here.
                let entry = glyph_entry(lcx, fcx, s, font_size);

                // Cell fillers can be scaled to the cell height, which is a
                // per-cell transform, so they never join a batch.
                if !stretch
                    && batch_entry(
                        painter,
                        batch_transform,
                        &entry,
                        x as f32,
                        fg_color,
                        &mut batch,
                        &mut stats,
                    )
                {
                    continue;
                }

                flush_glyph_batch(painter, &mut batch, batch_transform);
                let transform =
                    glyph_transform(s, x, y, baseline_ascent, &entry.layout, stretch, stretch_ratio);
                render_text(
                    painter,
                    transform,
                    &entry.layout,
                    &[Brush::Solid(ch.text), Brush::Solid(fg_color)],
                    true,
                );
            }
            flush_glyph_batch(painter, &mut batch, batch_transform);
            if let Some(t) = glyph_t {
                stats.glyph_ns += t.elapsed().as_nanos();
            }

            // Drop this row's text before the next one appends its own.
            scratch.text.truncate(row_text_start);
            row_idx += 1;
        }
    });

    (scrollbar, stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::{Terminal, TerminalConfig};
    use xilem::masonry::imaging::record::Command;

    /// A terminal fed `text`, with no PTY attached: the renderer only needs the
    /// engine, so the cell-scan path can be exercised headlessly.
    fn terminal_with(text: &[u8]) -> Terminal {
        let terminal = Terminal::new(&TerminalConfig::default());
        terminal.engine().term.vt_write(text);
        terminal
    }

    #[test]
    fn slash_commands_filter_by_their_first_word() {
        let names = |query: &str| {
            command_matches(query)
                .iter()
                .map(|entry| entry.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(""), vec!["help", "version", "ssh", "new"]);
        assert_eq!(names("s"), vec!["ssh"]);
        assert_eq!(names("SSH"), vec!["ssh"]);
        // The host is an argument, not part of the match.
        assert_eq!(names("ssh user@example.com"), vec!["ssh"]);
        assert!(names("nope").is_empty());

        assert_eq!(command_args("ssh user@example.com"), "user@example.com");
        assert_eq!(command_args("  ssh   host  "), "host");
        assert_eq!(command_args("ssh"), "");
    }

    /// Render one frame and report the grid pass's counters along with the
    /// number of draw commands the scene ended up with.
    fn render(terminal: &Terminal) -> (GridStats, usize) {
        let mut fcx = FontContext::new();
        let mut lcx = LayoutContext::new();
        let mut scene = Scene::new();
        let mut painter = Painter::new(&mut scene);

        let mut guard = terminal.engine();
        let (_, stats) = render_grid(
            &mut painter,
            &mut guard,
            1,
            true,
            Size::new(800.0, 600.0),
            0.0,
            0.0,
            14.0,
            8.0,
            16.0,
            16.0,
            12.0,
            &mut fcx,
            &mut lcx,
        );
        drop(guard);

        let draws = scene
            .commands()
            .iter()
            .filter(|cmd| matches!(cmd, Command::Draw(_)))
            .count();
        (stats, draws)
    }

    /// The renderer takes foreground, cursor and palette back out of the engine,
    /// so whatever the theme installs is what a pane actually paints with.
    #[test]
    fn theme_colors_reach_the_engine() {
        let _guard = crate::theme::lock_for_tests();
        let theme = crate::theme::set_active(crate::theme::DEFAULT_NAME);
        let terminal = terminal_with(b"\r\n");
        let mut guard = terminal.engine();
        let eng = &mut *guard;
        let snapshot = eng.render.update(&eng.term).expect("snapshot");
        let colors = snapshot.colors().expect("colors");

        assert_eq!(colors.foreground, theme.fg);
        assert_eq!(colors.background, theme.bg);
        assert_eq!(
            colors.cursor.expect("the scheme sets a cursor colour"),
            theme.cursor
        );

        let palette = eng.term.color_palette().expect("palette");
        assert_eq!(palette.0[..16], theme.ansi[..], "the ANSI block is the scheme's");
        assert_eq!(palette.0[4], theme.ansi[4]);
        assert_eq!(palette.0[12], theme.ansi[12]);
    }

    /// Switching schemes has to reach the panes that are already running, not
    /// only the ones created afterwards.
    #[test]
    fn a_scheme_switch_reaches_a_running_pane() {
        let _guard = crate::theme::lock_for_tests();
        crate::theme::set_active(crate::theme::DEFAULT_NAME);
        let terminal = terminal_with(b"\r\n");
        let dracula = crate::theme::resolve("dracula");

        terminal.set_theme(dracula);

        let mut guard = terminal.engine();
        let eng = &mut *guard;
        let colors = eng.render.update(&eng.term).expect("snapshot").colors().expect("colors");
        assert_eq!(colors.background, dracula.bg);
        assert_eq!(colors.foreground, dracula.fg);
        let palette = eng.term.color_palette().expect("palette");
        assert_eq!(palette.0[..16], dracula.ansi[..]);
        crate::theme::set_active(crate::theme::DEFAULT_NAME);
    }

    #[test]
    fn blank_cells_and_spaces_produce_no_glyphs() {
        let terminal = terminal_with(b"hi\r\n\r\n");
        let (stats, _) = render(&terminal);
        assert!(stats.cells > 0, "the grid should still be scanned");
        assert_eq!(stats.glyphs, 2, "only the two letters are drawn");
    }

    #[test]
    fn control_bytes_are_not_drawn() {
        // A BEL is not text: it must not become a glyph run.
        let terminal = terminal_with(b"a\x07\r\n");
        let (stats, _) = render(&terminal);
        assert_eq!(stats.glyphs, 1);
    }

    #[test]
    fn wide_glyphs_and_trailing_blank_area_render() {
        let terminal = terminal_with("你好ab\r\n".as_bytes());
        let (stats, _) = render(&terminal);
        assert_eq!(stats.glyphs, 4, "two wide and two narrow glyphs");
    }

    #[test]
    fn background_bands_merge_into_one_fill() {
        // A whole row of one background colour is 80 cells but a single band,
        // so the frame must not record a fill per cell.
        let terminal = terminal_with(b"\x1b[41m\x1b[K");
        let (_, draws) = render(&terminal);
        assert!(
            draws < 20,
            "expected the coloured row to merge into one fill, got {draws} draws"
        );
    }

    /// Every glyph the scene ends up drawing, in device space: glyph id,
    /// absolute x/y and brush. Runs are flattened so that batching several
    /// cells into one run is indistinguishable from drawing them one by one.
    fn drawn_glyphs(scene: &Scene) -> Vec<(u32, f64, f64, Color)> {
        use xilem::masonry::imaging::record::{Command, Draw};
        let mut out = Vec::new();
        for command in scene.commands() {
            let Command::Draw(id) = command else { continue };
            let Draw::GlyphRun(run) = scene.draw_op(*id) else {
                continue;
            };
            let color = match run.brush {
                Brush::Solid(color) => color,
                _ => continue,
            };
            for glyph in &run.glyphs {
                let p = run.transform * xilem::masonry::kurbo::Point::new(glyph.x as f64, glyph.y as f64);
                out.push((glyph.id, p.x, p.y, color));
            }
        }
        out
    }

    #[test]
    fn batched_glyph_runs_match_per_cell_drawing() {
        // The two passes below have to see the same font and scheme, and both
        // are process-wide globals another test may be switching.
        let _style = crate::theme::lock_for_tests();
        // Mixed content: several colours, a wide cell, CJK, spacing and a
        // selection, all of which split batches at different points.
        let terminal = terminal_with(
            b"\x1b[1;32mgreen\x1b[0m plain \x1b[31mred\x1b[0m \
              \xe4\xbd\xa0\xe5\xa5\xbd\x1b[4munder\x1b[0m |\xe2\x94\x82|\r\n\r\nsecond row\r\n",
        );

        let mut fcx = FontContext::new();
        register_bundled_fonts(&mut fcx);
        let mut lcx = LayoutContext::new();
        let ch = chrome();
        let size = Size::new(800.0, 600.0);
        const CELL_W: f64 = 8.0;
        const CELL_H: f64 = 16.0;
        const FONT_SIZE: f32 = 14.0;

        let mut batched = Scene::new();
        {
            let mut painter = Painter::new(&mut batched);
            let mut guard = terminal.engine();
            let _ = render_grid(
                &mut painter, &mut guard, 1, true, size, 0.0, 0.0, FONT_SIZE, CELL_W, CELL_H,
                CELL_H, 12.0, &mut fcx, &mut lcx,
            );
        }

        // Reference: the same content drawn one cell at a time, through
        // masonry's `render_text`, at the same cell positions.
        let mut reference = Scene::new();
        {
            let mut painter = Painter::new(&mut reference);
            let mut guard = terminal.engine();
            let crate::terminal::Engine {
                render,
                term,
                rows: row_iter_ref,
                cells: cell_iter_ref,
            } = &mut *guard;
            let snapshot = render.update(term).expect("snapshot");
            let cols = snapshot.cols().unwrap_or(0) as usize;
            let mut rows_iter = row_iter_ref.update(&snapshot).expect("rows");
            let mut row_idx = 0usize;
            while let Some(row) = rows_iter.next() {
                let y = row_idx as f64 * CELL_H;
                let mut x = 0usize;
                if let Ok(mut cells) = cell_iter_ref.update(row) {
                    while let Some(cell) = cells.next() {
                        if x >= cols {
                            break;
                        }
                        let raw = cell.raw_cell().ok();
                        let is_spacer = raw
                            .and_then(|r| r.wide().ok())
                            .is_some_and(|w| {
                                matches!(w, CellWide::SpacerTail | CellWide::SpacerHead)
                            });
                        if raw.map(|r| r.has_text().unwrap_or(false)).unwrap_or(false) && !is_spacer {
                            let mut text = String::new();
                            let _ = cell.graphemes_utf8(&mut text);
                            // Same skips as the batched path: nothing to draw
                            // for an empty cell or a plain space.
                            if !text.is_empty() && text.as_bytes() != b" " {
                                let fg = cell
                                    .fg_color()
                                    .ok()
                                    .flatten()
                                    .map(rgb_to_color)
                                    .unwrap_or(ch.text);
                                let layout = glyph_entry(&mut lcx, &mut fcx, &text, FONT_SIZE);
                                let transform = glyph_transform(
                                    &text,
                                    x as f64 * CELL_W,
                                    y,
                                    12.0,
                                    &layout.layout,
                                    false,
                                    1.0,
                                );
                                render_text(
                                    &mut painter,
                                    transform,
                                    &layout.layout,
                                    &[Brush::Solid(ch.text), Brush::Solid(fg)],
                                    true,
                                );
                            }
                        }
                        x += 1;
                    }
                }
                row_idx += 1;
            }
        }

        let batched_glyphs = drawn_glyphs(&batched);
        let reference_glyphs = drawn_glyphs(&reference);
        assert!(
            !batched_glyphs.is_empty(),
            "the probe screen should draw something"
        );
        assert_eq!(batched_glyphs.len(), reference_glyphs.len());
        for (batched, reference) in batched_glyphs.iter().zip(&reference_glyphs) {
            assert_eq!(batched.0, reference.0, "glyph id");
            assert_eq!(batched.3, reference.3, "brush");
            assert!(
                (batched.1 - reference.1).abs() < 1e-3 && (batched.2 - reference.2).abs() < 1e-3,
                "position: batched ({}, {}) vs per-cell ({}, {})",
                batched.1,
                batched.2,
                reference.1,
                reference.2
            );
        }
    }

    /// Blob identity of the font a family value actually resolves to.
    fn resolved_font(
        fcx: &mut FontContext,
        lcx: &mut LayoutContext<BrushIndex>,
        family: FontFamily<'static>,
    ) -> u64 {
        let mut builder = lcx.ranged_builder(fcx, "A", 1.0, true);
        builder.push_default(StyleProperty::FontFamily(family));
        builder.push_default(StyleProperty::FontSize(14.0));
        let mut layout = builder.build("A");
        layout.break_all_lines(None);
        let run = layout
            .lines()
            .next()
            .and_then(|line| line.items().next())
            .and_then(|item| match item {
                xilem::masonry::parley::layout::PositionedLayoutItem::GlyphRun(run) => Some(run),
                _ => None,
            })
            .expect("the probe should shape a glyph run");
        run.run().font().data.id()
    }

    #[test]
    fn bundled_fonts_supply_the_default_family() {
        // The head of `term_font_family` is only the default face if the bundled
        // copy really lands in the collection: a machine without JetBrains Mono
        // installed would otherwise keep rendering with Cascadia.
        let mut fcx = FontContext::new();
        register_bundled_fonts(&mut fcx);
        assert!(fcx.collection.family_by_name("JetBrains Mono").is_some());
        assert!(fcx.collection.family_by_name("Symbols Nerd Font Mono").is_some());

        // Listing the name is not enough; the chain has to resolve to that face.
        let mut lcx = LayoutContext::new();
        assert_eq!(
            resolved_font(&mut fcx, &mut lcx, term_font_family()),
            resolved_font(&mut fcx, &mut lcx, FontFamily::named("JetBrains Mono")),
            "the terminal fallback chain should resolve to the bundled JetBrains Mono"
        );
    }

    #[test]
    fn activity_bar_icons_stack_under_the_gear() {
        // One slot for the settings gear, then one per workspace, inside the
        // bar's padding: the tooltip relies on this being exact.
        assert_eq!(
            sidebar_icon_center(0),
            SIDEBAR_PADDING + SIDEBAR_ICON * 1.5
        );
        assert_eq!(
            sidebar_icon_center(1) - sidebar_icon_center(0),
            SIDEBAR_ICON
        );
        assert_eq!(
            sidebar_icon_center(3) - sidebar_icon_center(2),
            SIDEBAR_ICON
        );
    }

    #[test]
    fn tooltip_stays_inside_the_canvas() {
        let area = Size::new(400.0, 200.0);
        const BOX_H: f64 = 60.0;

        // The first icon sits near the top: the box would start above the
        // canvas, so it is pushed down to the margin.
        let (x, y) = tooltip_origin(area, 0, BOX_H);
        assert_eq!(x, 6.0);
        assert!(y >= 4.0, "tooltip top must stay inside, got {y}");

        // A far-down icon pushes the box past the bottom edge: clamp it.
        let (_, y) = tooltip_origin(area, 40, BOX_H);
        assert!(
            y + BOX_H <= area.height,
            "tooltip must fit vertically: {y} + {BOX_H} > {}",
            area.height
        );

        // A middle icon: centred on the slot, offset by the tab bar.
        let (_, y) = tooltip_origin(area, 1, BOX_H);
        let icon_center = sidebar_icon_center(1) - TAB_BAR_HEIGHT;
        assert!((y + BOX_H / 2.0 - icon_center).abs() < 1e-9);
    }

    #[test]
    fn long_paths_keep_their_tail() {
        let path = r"C:\Users\someone\projects\amux\src\terminal_render.rs";
        let short = shorten_path(path, 24);
        assert_eq!(short.chars().count(), 24);
        assert!(short.starts_with('…'));
        assert!(
            path.ends_with(&short['…'.len_utf8()..]),
            "{short} should be the tail of {path}"
        );
        // Short paths are untouched.
        assert_eq!(shorten_path(r"C:\tmp", 24), r"C:\tmp");
    }

    #[test]
    fn long_names_keep_their_head() {
        let name = "Windows PowerShell (Administrator)";
        let short = shorten(name, 16);
        assert_eq!(short.chars().count(), 16);
        assert!(short.ends_with('…'));
        assert!(name.starts_with(&short[..short.len() - '…'.len_utf8()]));
    }
}

// ─── System settings: gear entry button & modal overlay ───

/// Actions exposed by the system settings overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    FontMinus,
    FontPlus,
    ToggleSidebar,
    ToggleRightSidebar,
    ToggleSingleInstance,
    OpenConfigDir,
    /// The font list, built on demand because walking the system fonts is not
    /// something to do at startup.
    OpenFontPage,
    /// The colour scheme list.
    OpenThemePage,
    /// The wgpu backend list.
    OpenGpuPage,
    /// The shell list.
    OpenShellPage,
    /// Leave a picker and go back to the settings rows.
    Back,
    /// Choose the `n`th font of `App::font_choices`.
    PickFont(usize),
    /// Choose the `n`th entry of [`crate::theme::THEMES`].
    PickTheme(usize),
    /// Choose the `n`th entry of [`crate::gpu::BACKENDS`].
    PickGpu(usize),
    /// Choose the `n`th entry of [`crate::shell::Shell::choices`].
    PickShell(usize),
    Close,
    Quit,
}
/// Actions exposed by the `/` command palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandAction {
    /// Show the help overlay.
    Help,
    /// Show the version overlay.
    Version,
    /// Open an SSH session in a new pane (`ssh <host>`).
    Ssh,
    /// New tab (in the active group's tab bar).
    New,
}

/// Which page of the settings overlay is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    Main,
    Font,
    Theme,
    Gpu,
    Shell,
}

/// Draw one line of UI text in the interface font; returns its advance width.
fn draw_ui_text(
    painter: &mut Painter<'_, Scene>,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<xilem::masonry::core::BrushIndex>,
    text: &str,
    x: f64,
    baseline_y: f64,
    size: f32,
    color: Color,
    bold: bool,
) -> f64 {
    draw_ui_text_in(
        painter, fcx, lcx, text, x, baseline_y, size, color, bold, None,
    )
}

/// [`draw_ui_text`] with the labels drawn in `chain` instead of the interface
/// font — the font picker paints each row in the family it names, which is how
/// a user recognises a face without applying it first.
fn draw_ui_text_in(
    painter: &mut Painter<'_, Scene>,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<xilem::masonry::core::BrushIndex>,
    text: &str,
    x: f64,
    baseline_y: f64,
    size: f32,
    color: Color,
    bold: bool,
    chain: Option<&str>,
) -> f64 {
    let layout = ui_layout_in(lcx, fcx, text, size, bold, chain);
    let ch = chrome();

    let ascent = layout
        .lines()
        .next()
        .map_or(size as f64 * 0.8, |l| l.metrics().baseline as f64);
    render_text(
        painter,
        Affine::translate((x, baseline_y - ascent)),
        &layout,
        &[Brush::Solid(ch.text), Brush::Solid(color)],
        true,
    );
    layout.width() as f64
}

/// Horizontally centred variant of [`draw_ui_text`].
fn draw_ui_text_centered(
    painter: &mut Painter<'_, Scene>,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<xilem::masonry::core::BrushIndex>,
    text: &str,
    center_x: f64,
    baseline_y: f64,
    size: f32,
    color: Color,
    bold: bool,
) -> f64 {
    // Measure first, then draw at the computed origin.
    let width = measure_text(fcx, lcx, text, size, bold);
    draw_ui_text(painter, fcx, lcx, text, center_x - width / 2.0, baseline_y, size, color, bold)
}

/// Measure the advance width of `text` without painting it.
fn measure_text(
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<xilem::masonry::core::BrushIndex>,
    text: &str,
    size: f32,
    bold: bool,
) -> f64 {
    ui_layout(lcx, fcx, text, size, bold).width() as f64
}

// Cache of overlay label layouts, keyed by text, size, weight and the family
// chain they are drawn in (empty for the interface font).
//
// The settings panel paints a dozen labels per frame and repaints on every
// pointer move, but the strings never change; each cache hit also serves the
// measuring pass that centres a label. The picker pages add one chain per row,
// which is why the bound below is generous.
type UiTextCache = HashMap<(Rc<str>, u32, bool, Rc<str>), Rc<Layout<BrushIndex>>>;

thread_local! {
    static UI_TEXT: RefCell<UiTextCache> = RefCell::new(HashMap::new());
}

/// Build (or reuse) the layout of one overlay label in the interface font.
fn ui_layout(
    lcx: &mut LayoutContext<BrushIndex>,
    fcx: &mut FontContext,
    text: &str,
    size: f32,
    bold: bool,
) -> Rc<Layout<BrushIndex>> {
    ui_layout_in(lcx, fcx, text, size, bold, None)
}

/// Build (or reuse) the layout of one overlay label, in `chain` when given.
fn ui_layout_in(
    lcx: &mut LayoutContext<BrushIndex>,
    fcx: &mut FontContext,
    text: &str,
    size: f32,
    bold: bool,
    chain: Option<&str>,
) -> Rc<Layout<BrushIndex>> {
    let key = (
        Rc::<str>::from(text),
        size.to_bits(),
        bold,
        Rc::<str>::from(chain.unwrap_or_default()),
    );
    if let Some(layout) = UI_TEXT.with(|cache| cache.borrow().get(&key).map(Rc::clone)) {
        return layout;
    }
    let family = match chain {
        Some(chain) => FontFamily::Source(Cow::Owned(chain.to_string())),
        None => ui_font_family(),
    };
    let mut builder = lcx.ranged_builder(fcx, text, 1.0, true);
    builder.push_default(StyleProperty::FontFamily(family));
    builder.push_default(StyleProperty::FontSize(size));
    if bold {
        builder.push_default(StyleProperty::FontWeight(FontWeight::BOLD));
    }
    builder.push(StyleProperty::Brush(BrushIndex(1)), 0..text.len());
    let mut layout = builder.build(text);
    layout.break_all_lines(None);
    let layout = Rc::new(layout);
    UI_TEXT.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= UI_TEXT_LIMIT {
            cache.clear();
        }
        cache.insert(key, Rc::clone(&layout));
    });
    layout
}

/// Cache bound for overlay labels: a fixed set of panel strings plus one
/// preview per picker row.
const UI_TEXT_LIMIT: usize = 1_024;

/// Expand a hit rect by `margin` on all sides for easier clicking.
fn inflate(rect: &HitRect, margin: f64) -> HitRect {
    HitRect::new(
        rect.x - margin,
        rect.y - margin,
        rect.width + margin * 2.0,
        rect.height + margin * 2.0,
    )
}

/// Paint a clickable chip and return the rect its text should be centred on.
fn draw_chip(
    painter: &mut Painter<'_, Scene>,
    rect: &HitRect,
    hovered: bool,
) {
    let chip = RoundedRect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height, 6.0);
    let ch = chrome();
    let fill = if hovered { ch.surface2 } else { ch.surface0 };
    painter.fill(&chip, fill).draw();
    painter.stroke(&chip, &Stroke::new(1.0), ch.surface1).draw();
}

/// One row of the settings overlay.
struct SettingsRow {
    label: &'static str,
    control: SettingsControl,
}

/// The interactive control rendered on the right side of a settings row.
enum SettingsControl {
    /// Font size stepper: minus / value / plus.
    FontStepper,
    /// Toggle whose label reflects the current state.
    Toggle { on: bool, action: SettingsAction },
    /// Plain action button.
    Button { text: &'static str, action: SettingsAction },
    /// Opens a picker page; the chip shows the value in use.
    Picker { text: String, action: SettingsAction },
}

// Geometry shared by the settings pages.
const PAD: f64 = 18.0;
const TITLE_H: f64 = 36.0;
const ROW_H: f64 = 34.0;
const FOOTER_H: f64 = 30.0;
const CHIP_H: f64 = 22.0;
/// Width of the rows page.
const MAIN_W: f64 = 400.0;
/// Width of a picker page. Family names such as
/// `SauceCodePowerline Nerd Font Mono` need the room.
const PICKER_W: f64 = 470.0;
/// Rows a picker paints before the list starts scrolling. Also what the app
/// clamps its scroll offset against.
pub const PICKER_VISIBLE: usize = 9;

/// The frame of one settings page: every page paints the same scrim, panel and
/// header and only fills the middle differently.
struct Panel {
    left: f64,
    right: f64,
    /// Top edge of the first row.
    y: f64,
    /// Top edge of the footer line.
    footer_y: f64,
    ch: crate::theme::Chrome,
}

/// Whether `rect` is under the pointer.
fn hovered(hover: Option<(f64, f64)>, rect: &HitRect) -> bool {
    hover.is_some_and(|(x, y)| {
        x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height
    })
}

/// Paint the modal chrome, the header and the close (plus optional back) chip;
/// `row_count` is the number of row slots the page is about to draw.
///
/// The hit rects land in `app.settings_items` so a click is tested against
/// exactly what was painted.
fn begin_panel(
    painter: &mut Painter<'_, Scene>,
    app: &mut App,
    area: Size,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<xilem::masonry::core::BrushIndex>,
    title: &str,
    subtitle: &str,
    width: f64,
    row_count: usize,
    back: bool,
) -> Panel {
    let ch = chrome();
    let hover = app.hover_pos;

    let panel_h = PAD + TITLE_H + row_count as f64 * ROW_H + FOOTER_H + PAD;
    let panel_w = width.min((area.width - 16.0).max(280.0));
    let px = ((area.width - panel_w) / 2.0).max(8.0);
    let py = ((area.height - panel_h) / 2.0).max(8.0);
    app.settings_panel = Some(HitRect::new(px, py, panel_w, panel_h));

    // Scrim: dim the terminal behind the modal.
    painter
        .fill(&Rect::new(0.0, 0.0, area.width, area.height), ch.scrim)
        .draw();

    // Panel background + border.
    let panel = RoundedRect::new(px, py, px + panel_w, py + panel_h, 10.0);
    painter.fill(&panel, ch.base).draw();
    painter.stroke(&panel, &Stroke::new(1.0), ch.surface1).draw();

    let left = px + PAD;
    let right = px + panel_w - PAD;

    let title_baseline = py + PAD + 17.0;
    let title_w = draw_ui_text(painter, fcx, lcx, title, left, title_baseline, 15.0, ch.text, true);
    if !subtitle.is_empty() {
        draw_ui_text(
            painter,
            fcx,
            lcx,
            subtitle,
            left + title_w + 10.0,
            title_baseline,
            10.0,
            ch.subtext,
            false,
        );
    }

    let chip_y = py + PAD;
    let close_rect = HitRect::new(right - 28.0, chip_y, 28.0, CHIP_H);
    draw_chip(painter, &close_rect, hovered(hover, &close_rect));
    draw_ui_text_centered(
        painter,
        fcx,
        lcx,
        "×",
        close_rect.x + close_rect.width / 2.0,
        chip_y + CHIP_H / 2.0 + 4.5,
        13.0,
        ch.text,
        false,
    );
    app.settings_items
        .push((SettingsAction::Close, inflate(&close_rect, 2.0)));

    if back {
        let back_rect = HitRect::new(close_rect.x - 34.0, chip_y, 28.0, CHIP_H);
        draw_chip(painter, &back_rect, hovered(hover, &back_rect));
        draw_ui_text_centered(
            painter,
            fcx,
            lcx,
            "‹",
            back_rect.x + back_rect.width / 2.0,
            chip_y + CHIP_H / 2.0 + 4.5,
            14.0,
            ch.text,
            false,
        );
        app.settings_items
            .push((SettingsAction::Back, inflate(&back_rect, 2.0)));
    }

    Panel {
        left,
        right,
        y: py + PAD + TITLE_H,
        footer_y: py + PAD + TITLE_H + row_count as f64 * ROW_H,
        ch,
    }
}

/// The footer hint at the bottom of a page.
fn end_panel(
    painter: &mut Painter<'_, Scene>,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<xilem::masonry::core::BrushIndex>,
    panel: &Panel,
    hint: &str,
) {
    draw_ui_text(
        painter,
        fcx,
        lcx,
        hint,
        panel.left,
        panel.footer_y + FOOTER_H / 2.0 + 4.0,
        11.0,
        panel.ch.subtext,
        false,
    );
}

/// One row of a picker page, with whatever preview the page wants to carry.
struct PickerItem {
    /// The label, already the display form (a theme's name, a font's annotated
    /// family).
    text: String,
    /// Whether this row is the value in use.
    selected: bool,
    /// Row ground override: the scheme page previews its own background.
    bg: Option<Color>,
    /// Label colour override, so a light scheme stays readable on a light row.
    ink: Option<Color>,
    /// Draw the label in this font chain instead of the interface font.
    preview: Option<String>,
    /// Small squares at the right edge (a scheme's ANSI block).
    chips: Vec<Color>,
}

/// Paint a scrollable list of `items`, starting at `app.picker_scroll`, and
/// register a `pick(index)` rect per visible row.
fn render_picker_page(
    painter: &mut Painter<'_, Scene>,
    app: &mut App,
    area: Size,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<xilem::masonry::core::BrushIndex>,
    title: &str,
    subtitle: &str,
    items: &[PickerItem],
    pick: fn(usize) -> SettingsAction,
    hint: &str,
) {
    let visible = PICKER_VISIBLE.min(items.len().max(1));
    let panel = begin_panel(
        painter, app, area, fcx, lcx, title, subtitle, PICKER_W, visible, true,
    );
    let hover = app.hover_pos;
    let ch = panel.ch;

    // The offset is clamped here, so a list that shrank (a picker rebuilt after
    // fonts were installed) cannot leave the view past its end.
    let max_scroll = items.len().saturating_sub(visible);
    if app.picker_scroll > max_scroll {
        app.picker_scroll = max_scroll;
    }
    let start = app.picker_scroll;
    let row_w = panel.right - panel.left;

    // The keyboard selection starts on the entry in use, so the list opens with
    // Enter meaning "keep this one" and the arrows have somewhere to walk from.
    // The window follows, because the entry in use is often past the first page.
    let cursor = app
        .picker_cursor
        .unwrap_or_else(|| items.iter().position(|item| item.selected).unwrap_or(0))
        .min(items.len().saturating_sub(1));
    app.picker_cursor = Some(cursor);
    let start = if cursor < start {
        cursor
    } else if cursor >= start + visible {
        cursor + 1 - visible
    } else {
        start
    };
    app.picker_scroll = start;

    for (slot, index) in (start..(start + visible)).take(items.len().min(visible)).enumerate() {
        let item = &items[index];
        let y = panel.y + slot as f64 * ROW_H;
        let rect = HitRect::new(panel.left, y, row_w, ROW_H);
        let is_hover = hovered(hover, &rect);
        let is_cursor = app.picker_cursor == Some(index);

        // The row ground is the preview on the scheme page, the hover wash
        // otherwise.
        let ground = item
            .bg
            .or(if is_hover || is_cursor { Some(ch.surface0) } else { None });
        if let Some(ground) = ground {
            let card = RoundedRect::new(rect.x, rect.y + 2.0, rect.x + rect.width, rect.y + ROW_H - 2.0, 6.0);
            painter.fill(&card, ground).draw();
        }
        if is_cursor {
            // A caret at the row's edge, so the selection is visible even where
            // the row paints its own ground.
            let bar = RoundedRect::new(rect.x + 4.0, rect.y + 8.0, rect.x + 7.0, rect.y + ROW_H - 8.0, 1.5);
            painter.fill(&bar, ch.accent).draw();
        }
        if item.selected {
            let card = RoundedRect::new(rect.x, rect.y + 2.0, rect.x + rect.width, rect.y + ROW_H - 2.0, 6.0);
            painter.stroke(&card, &Stroke::new(1.5), ch.accent).draw();
        }

        let ink = item.ink.unwrap_or(if item.selected { ch.accent } else { ch.text });
        let label_x = rect.x + 10.0;
        let baseline = y + ROW_H / 2.0 + 4.5;
        let used = draw_ui_text_in(
            painter,
            fcx,
            lcx,
            &item.text,
            label_x,
            baseline,
            13.0,
            ink,
            item.selected,
            item.preview.as_deref(),
        );

        if !item.chips.is_empty() {
            let side = 9.0;
            let gap = 3.0;
            let block = item.chips.len() as f64 * (side + gap) - gap;
            let mut x = (rect.x + rect.width - 12.0 - block).max(label_x + used + 12.0);
            for chip in item.chips.iter().take(8) {
                let square = Rect::new(x, baseline - side + 2.0, x + side, baseline + 2.0);
                painter.fill(&square, *chip).draw();
                x += side + gap;
            }
        } else if item.selected {
            draw_ui_text(
                painter,
                fcx,
                lcx,
                "使用中",
                rect.x + rect.width - 58.0,
                baseline,
                11.0,
                ch.accent,
                true,
            );
        }

        app.settings_items.push((pick(index), rect));
    }

    let footer = if items.len() > visible {
        format!(
            "{hint} · 第 {}–{} / {} 项",
            start + 1,
            (start + visible).min(items.len()),
            items.len()
        )
    } else {
        hint.to_string()
    };
    end_panel(painter, fcx, lcx, &panel, &footer);
}

/// Draw the settings modal over the whole terminal area.
///
/// Interactive rects are collected into `app.settings_items` and the panel
/// bounds into `app.settings_panel`, so `App::handle_mouse_down` can hit-test
/// them on the next click.
pub fn render_settings_overlay(
    painter: &mut Painter<'_, Scene>,
    app: &mut App,
    area: Size,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<xilem::masonry::core::BrushIndex>,
) {
    app.settings_items.clear();
    match app.settings_page {
        SettingsPage::Main => render_main_page(painter, app, area, fcx, lcx),
        SettingsPage::Font => {
            if app.font_choices.is_empty() {
                // Walking the system collection is not startup work: it is done
                // the first time the list is asked for and kept for the session.
                ensure_bundled_fonts(fcx);
                app.font_choices = crate::fonts::list(fcx);
            }
            let items: Vec<PickerItem> = app
                .font_choices
                .iter()
                .map(|choice| PickerItem {
                    text: choice.label(),
                    selected: choice.name == app.font_name,
                    bg: None,
                    ink: None,
                    preview: Some(crate::fonts::chain_for(&choice.name)),
                    chips: Vec::new(),
                })
                .collect();
            render_picker_page(
                painter,
                app,
                area,
                fcx,
                lcx,
                "终端字体",
                "MONOSPACE FONTS",
                &items,
                SettingsAction::PickFont,
                "↑↓ 选择 · 回车 应用 · 滚轮 滚动 · Esc 返回",
            );
        }
        SettingsPage::Theme => {
            let items: Vec<PickerItem> = crate::theme::THEMES
                .iter()
                .map(|theme| {
                    let chrome = theme.chrome();
                    PickerItem {
                        text: theme.label.to_string(),
                        selected: theme.name == app.theme_name,
                        bg: Some(chrome.crust),
                        ink: Some(chrome.text),
                        preview: None,
                        chips: theme.ansi[..8].iter().map(|c| rgb_to_color(*c)).collect(),
                    }
                })
                .collect();
            render_picker_page(
                painter,
                app,
                area,
                fcx,
                lcx,
                "配色主题",
                "COLOR SCHEMES",
                &items,
                SettingsAction::PickTheme,
                "↑↓ 选择 · 回车 应用 · 滚轮 滚动 · Esc 返回",
            );
        }
        SettingsPage::Gpu => {
            // An unknown value in the file behaves like `auto`, which is what
            // the selection should show.
            let current = crate::gpu::normalized(&app.user_config.wgpu_backend);
            let items: Vec<PickerItem> = crate::gpu::BACKENDS
                .iter()
                .map(|backend| PickerItem {
                    text: format!("{}  ·  {}", backend.label, backend.detail),
                    selected: backend.id == current,
                    bg: None,
                    ink: None,
                    preview: None,
                    chips: Vec::new(),
                })
                .collect();
            render_picker_page(
                painter,
                app,
                area,
                fcx,
                lcx,
                "GPU 后端",
                "RENDER BACKEND",
                &items,
                SettingsAction::PickGpu,
                "↑↓ 选择 · 回车 保存（下次启动生效） · 滚轮 滚动 · Esc 返回",
            );
        }
        SettingsPage::Shell => {
            let current = app.shell_id.clone();
            let items: Vec<PickerItem> = crate::shell::Shell::choices()
                .iter()
                .map(|shell| PickerItem {
                    text: shell.label().to_string(),
                    selected: shell.id() == current,
                    bg: None,
                    ink: None,
                    preview: None,
                    chips: Vec::new(),
                })
                .collect();
            render_picker_page(
                painter,
                app,
                area,
                fcx,
                lcx,
                "Shell",
                "SHELL",
                &items,
                SettingsAction::PickShell,
                "↑↓ 选择 · 回车 应用 · 滚轮 滚动 · Esc 返回",
            );
        }
    }
}

/// The rows page: font size and family, the colour scheme, the toggles.
fn render_main_page(
    painter: &mut Painter<'_, Scene>,
    app: &mut App,
    area: Size,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<xilem::masonry::core::BrushIndex>,
) {
    let scheme = crate::theme::resolve(&app.theme_name).label;
    let rows = vec![
        SettingsRow {
            label: "字体大小",
            control: SettingsControl::FontStepper,
        },
        SettingsRow {
            label: "终端字体",
            control: SettingsControl::Picker {
                text: app.font_name.clone(),
                action: SettingsAction::OpenFontPage,
            },
        },
        SettingsRow {
            label: "配色主题",
            control: SettingsControl::Picker {
                text: scheme.to_string(),
                action: SettingsAction::OpenThemePage,
            },
        },
        SettingsRow {
            label: "GPU 后端",
            control: SettingsControl::Picker {
                text: crate::gpu::label(&app.user_config.wgpu_backend).to_string(),
                action: SettingsAction::OpenGpuPage,
            },
        },
        SettingsRow {
            label: "Shell",
            control: SettingsControl::Picker {
                text: crate::shell::Shell::normalized(&app.shell_id).label().to_string(),
                action: SettingsAction::OpenShellPage,
            },
        },
        SettingsRow {
            label: "左侧边栏",
            control: SettingsControl::Toggle {
                on: app.show_sidebar,
                action: SettingsAction::ToggleSidebar,
            },
        },
        SettingsRow {
            label: "右侧状态栏",
            control: SettingsControl::Toggle {
                on: app.show_right_sidebar,
                action: SettingsAction::ToggleRightSidebar,
            },
        },
        SettingsRow {
            label: "单实例模式",
            control: SettingsControl::Toggle {
                on: app.user_config.single_instance,
                action: SettingsAction::ToggleSingleInstance,
            },
        },
        SettingsRow {
            label: "配置目录",
            control: SettingsControl::Button {
                text: "打开",
                action: SettingsAction::OpenConfigDir,
            },
        },
        SettingsRow {
            label: "退出应用",
            control: SettingsControl::Button {
                text: "退出",
                action: SettingsAction::Quit,
            },
        },
    ];

    let count = rows.len();
    let panel = begin_panel(
        painter, app, area, fcx, lcx, "系统设置", "SYSTEM SETTINGS", MAIN_W, count, false,
    );
    let hover = app.hover_pos;
    let ch = panel.ch;
    let row_w = panel.right - panel.left;

    for (slot, row) in rows.into_iter().enumerate() {
        let y = panel.y + slot as f64 * ROW_H;
        let rect = HitRect::new(panel.left, y, row_w, ROW_H);
        let row_center_y = y + ROW_H / 2.0;
        draw_ui_text(
            painter,
            fcx,
            lcx,
            row.label,
            rect.x + 10.0,
            row_center_y + 4.5,
            13.0,
            ch.text,
            false,
        );

        match row.control {
            SettingsControl::FontStepper => {
                let chip_w = 26.0;
                let value_w = 44.0;
                let gap = 6.0;
                let x0 = panel.right - (chip_w * 2.0 + value_w + gap * 2.0);
                let chip_y = row_center_y - CHIP_H / 2.0;

                let minus_rect = HitRect::new(x0, chip_y, chip_w, CHIP_H);
                draw_chip(painter, &minus_rect, hovered(hover, &minus_rect));
                draw_ui_text_centered(
                    painter, fcx, lcx, "−", minus_rect.x + chip_w / 2.0, chip_y + CHIP_H / 2.0 + 4.5,
                    13.0, ch.text, false,
                );
                app.settings_items.push((SettingsAction::FontMinus, inflate(&minus_rect, 2.0)));

                let value = format!("{}", app.font_size.round() as i64);
                draw_ui_text_centered(
                    painter, fcx, lcx, &value, x0 + chip_w + gap + value_w / 2.0,
                    chip_y + CHIP_H / 2.0 + 4.5, 13.0, ch.accent, true,
                );

                let plus_x = x0 + chip_w + gap + value_w + gap;
                let plus_rect = HitRect::new(plus_x, chip_y, chip_w, CHIP_H);
                draw_chip(painter, &plus_rect, hovered(hover, &plus_rect));
                draw_ui_text_centered(
                    painter, fcx, lcx, "+", plus_rect.x + chip_w / 2.0, chip_y + CHIP_H / 2.0 + 4.5,
                    13.0, ch.text, false,
                );
                app.settings_items.push((SettingsAction::FontPlus, inflate(&plus_rect, 2.0)));
            }
            SettingsControl::Toggle { on, action } => {
                let chip_w = if on { 52.0 } else { 44.0 };
                let chip_rect =
                    HitRect::new(panel.right - chip_w, row_center_y - CHIP_H / 2.0, chip_w, CHIP_H);
                draw_chip(painter, &chip_rect, hovered(hover, &chip_rect));
                let text = if on { "开启" } else { "关闭" };
                draw_ui_text_centered(
                    painter, fcx, lcx, text,
                    chip_rect.x + chip_rect.width / 2.0, row_center_y + 4.5, 12.0,
                    if on { ch.accent } else { ch.subtext }, false,
                );
                app.settings_items.push((action, inflate(&chip_rect, 2.0)));
            }
            SettingsControl::Button { text, action } => {
                let chip_w = 56.0;
                let chip_rect =
                    HitRect::new(panel.right - chip_w, row_center_y - CHIP_H / 2.0, chip_w, CHIP_H);
                draw_chip(painter, &chip_rect, hovered(hover, &chip_rect));
                draw_ui_text_centered(
                    painter, fcx, lcx, text,
                    chip_rect.x + chip_rect.width / 2.0, row_center_y + 4.5, 12.0,
                    ch.text, false,
                );
                app.settings_items.push((action, inflate(&chip_rect, 2.0)));
            }
            SettingsControl::Picker { text, action } => {
                // The chip is as wide as the panel allows: family names are long.
                let value_w = (row_w * 0.52).clamp(120.0, 260.0);
                let chip_rect =
                    HitRect::new(panel.right - value_w, row_center_y - CHIP_H / 2.0, value_w, CHIP_H);
                draw_chip(painter, &chip_rect, hovered(hover, &chip_rect));
                let shown = shorten(&text, 26);
                let label_w = measure_text(fcx, lcx, &shown, 12.0, false);
                let room = chip_rect.width - 20.0;
                let origin = if label_w > room {
                    chip_rect.x + 8.0
                } else {
                    chip_rect.x + (chip_rect.width - label_w) / 2.0
                };
                draw_ui_text(
                    painter, fcx, lcx, &shown, origin, row_center_y + 4.0, 12.0,
                    ch.accent, false,
                );
                draw_ui_text(
                    painter, fcx, lcx, "▾", chip_rect.x + chip_rect.width - 14.0,
                    row_center_y + 4.0, 11.0, ch.subtext, false,
                );
                app.settings_items.push((action, inflate(&chip_rect, 2.0)));
            }
        }
    }

    end_panel(painter, fcx, lcx, &panel, "Esc 关闭 · 点击面板外部关闭");
}

// ─── Activity bar: geometry, hover tooltip, close confirmation ───

/// Width of the left activity bar. The terminal canvas starts right after it,
/// so this is also the canvas' x origin in window coordinates.
pub const SIDEBAR_WIDTH: f64 = 40.0;
/// Padding between the activity bar's edge and its icons.
pub const SIDEBAR_PADDING: f64 = 2.0;
/// Edge length of one activity-bar slot, inner padding included.
pub const SIDEBAR_ICON: f64 = 32.0;
/// Height of the tab bar above the terminal canvas.
///
/// Fixed so the activity-bar tooltip can be placed at the hovered icon's
/// height: the tooltip is painted by the canvas, whose origin sits this far
/// below the window top.
pub const TAB_BAR_HEIGHT: f64 = 28.0;

/// Vertical centre of activity-bar icon `index`, in window coordinates.
///
/// The bar stacks one 32px slot per workspace under the settings gear, so the
/// offset is fully determined by the index (and the fixed gaps above).
pub fn sidebar_icon_center(index: usize) -> f64 {
    SIDEBAR_PADDING + SIDEBAR_ICON + index as f64 * SIDEBAR_ICON + SIDEBAR_ICON / 2.0
}

/// Top-left corner of the activity-bar tooltip, in canvas coordinates.
///
/// It sits just right of the bar, centred on the hovered icon's height, and is
/// clamped so it never leaves the canvas.
fn tooltip_origin(area: Size, icon_index: usize, box_h: f64) -> (f64, f64) {
    // The canvas starts at the bar's right edge, so a small inset from x = 0
    // is a small gap from the bar.
    const X: f64 = 6.0;
    let center = sidebar_icon_center(icon_index) - TAB_BAR_HEIGHT;
    let max_y = (area.height - box_h - 4.0).max(4.0);
    (X, (center - box_h / 2.0).clamp(4.0, max_y))
}

/// Buttons of the close-workspace confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    Confirm,
    Cancel,
}

/// Truncate `text` so it fits `max_width` at `size`, marking the cut with a
/// ellipsis.
///
/// A line such as `Ctrl+B 前缀：c/% 下分屏 · d/"/n/p 切 pane · x 关 pane · r
/// 回写提示` is 530-700px wide at 12px while a panel is at most 440px plus two
/// paddings, so drawing it wide would spill the text past the box's right edge.
///
/// `measure_text` hits the cached overlay layouts, so repeated measuring of
/// shrinking prefixes costs almost nothing.
fn fit_text(
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<BrushIndex>,
    text: &str,
    max_width: f64,
    size: f32,
    bold: bool,
) -> String {
    if measure_text(fcx, lcx, text, size, bold) <= max_width {
        return text.to_string();
    }
    let ellipsis = "…".to_string();
    let ellipsis_w = measure_text(fcx, lcx, &ellipsis, size, bold);
    let target = max_width - ellipsis_w - 4.0;
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 0 && measure_text(fcx, lcx, &chars[..n].iter().collect::<String>(), size, bold) > target {
        n -= 1;
    }
    let mut out = chars[..n.min(chars.len())].iter().collect::<String>();
    out.push('…');
    out
}

/// Truncate `text` to `max` characters, marking the cut with an ellipsis.
fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept)
}

/// Shorten a filesystem path from the left: the tail — the directory the shell
/// is actually in — is the informative part.
fn shorten_path(path: &str, max: usize) -> String {
    let count = path.chars().count();
    if count <= max {
        return path.to_string();
    }
    let skip = count - max.saturating_sub(1);
    let tail: String = path.chars().skip(skip).collect();
    format!("…{}", tail)
}

/// Draw the activity-bar hover tooltip: workspace name, terminal title and the
/// shell's live directory.
///
/// The tooltip belongs to a 40px-wide bar, which cannot hold it, so it is
/// painted by the terminal canvas just right of the bar, centred on the
/// hovered icon's height.
pub fn render_sidebar_tooltip(
    painter: &mut Painter<'_, Scene>,
    app: &App,
    area: Size,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<BrushIndex>,
) {
    let Some(tip) = &app.hover_tooltip else {
        return;
    };
    // The modal overlays own the screen while they are open.
    if app.show_settings || app.pending_group_close.is_some() {
        return;
    }

    const PAD_X: f64 = 10.0;
    const PAD_Y: f64 = 7.0;
    const LINE_H: f64 = 16.0;
    const NAME_SIZE: f32 = 12.5;
    const BODY_SIZE: f32 = 11.0;
    const MAX_TEXT: usize = 56;

    let ch = chrome();
    let name = shorten(&tip.name, MAX_TEXT);
    let title = tip
        .title
        .as_deref()
        .filter(|title| !title.is_empty() && *title != tip.name.as_str())
        .map(|title| shorten(title, MAX_TEXT));
    let cwd = tip
        .cwd
        .as_deref()
        .map(|path| shorten_path(path, MAX_TEXT))
        .unwrap_or_else(|| "(未知路径)".to_string());

    let mut width = measure_text(fcx, lcx, &name, NAME_SIZE, true);
    width = width.max(measure_text(fcx, lcx, &cwd, BODY_SIZE, false));
    if let Some(title) = &title {
        width = width.max(measure_text(fcx, lcx, title, BODY_SIZE, false));
    }

    let lines = 2 + usize::from(title.is_some());
    // `area` is the canvas, which already starts right of the activity bar.
    let box_w = (width + PAD_X * 2.0).clamp(150.0, (area.width - 16.0).max(150.0));
    let box_h = PAD_Y * 2.0 + lines as f64 * LINE_H;

    // Canvas-local: just right of the activity bar, centred on the icon.
    let (x, y) = tooltip_origin(area, tip.group_index, box_h);

    let panel = RoundedRect::new(x, y, x + box_w, y + box_h, 6.0);
    painter.fill(&panel, ch.surface0).draw();
    painter.stroke(&panel, &Stroke::new(1.0), ch.surface1).draw();

    let mut baseline = y + PAD_Y + 11.0;
    draw_ui_text(painter, fcx, lcx, &name, x + PAD_X, baseline, NAME_SIZE, ch.text, true);
    baseline += LINE_H;
    if let Some(title) = &title {
        draw_ui_text(painter, fcx, lcx, title, x + PAD_X, baseline, BODY_SIZE, ch.subtext, false);
        baseline += LINE_H;
    }
    draw_ui_text(painter, fcx, lcx, &cwd, x + PAD_X, baseline, BODY_SIZE, ch.accent, false);
}

/// Draw the close-workspace confirmation over the terminal area.
///
/// Interactive rects are collected into `app.confirm_items` and are hit-tested
/// by `App::handle_mouse_down` on the next click.
pub fn render_confirm_overlay(
    painter: &mut Painter<'_, Scene>,
    app: &mut App,
    area: Size,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<BrushIndex>,
) {
    const PANEL_W: f64 = 360.0;
    const PAD: f64 = 18.0;
    const TITLE_H: f64 = 34.0;
    const BODY_H: f64 = 44.0;
    const FOOTER_H: f64 = 34.0;
    const CHIP_H: f64 = 24.0;
    const CHIP_W: f64 = 64.0;

    let ch = chrome();
    app.confirm_items.clear();
    let Some(index) = app.pending_group_close else {
        return;
    };
    let Some(group) = app.groups.get(index) else {
        return;
    };
    let name = group.name.clone();
    let tab_count = group.tabs.len();
    let pane_count: usize = group.tabs.iter().map(|tab| tab.pane_tree.pane_count()).sum();

    let hover = app.hover_pos;

    let panel_h = PAD + TITLE_H + BODY_H + FOOTER_H + PAD;
    // Shrink on narrow canvases so the dialog always fits horizontally.
    let panel_w = PANEL_W.min((area.width - 16.0).max(200.0));
    let px = ((area.width - panel_w) / 2.0).max(8.0);
    let py = ((area.height - panel_h) / 2.0).max(8.0);

    // Scrim: dim the terminal behind the modal.
    painter
        .fill(&Rect::new(0.0, 0.0, area.width, area.height), ch.scrim)
        .draw();

    let panel = RoundedRect::new(px, py, px + panel_w, py + panel_h, 10.0);
    painter.fill(&panel, ch.base).draw();
    painter.stroke(&panel, &Stroke::new(1.0), ch.surface1).draw();

    let content_left = px + PAD;
    let content_right = px + panel_w - PAD;

    // Header: title plus a close chip on the right (cancels).
    draw_ui_text(painter, fcx, lcx, "关闭工作区", content_left, py + PAD + 17.0, 15.0, ch.text, true);
    let title_w = measure_text(fcx, lcx, "关闭工作区", 15.0, true);
    draw_ui_text(
        painter,
        fcx,
        lcx,
        "CLOSE WORKSPACE",
        content_left + title_w + 10.0,
        py + PAD + 17.0,
        10.0,
        ch.subtext,
        false,
    );

    let close_rect = HitRect::new(content_right - 28.0, py + PAD, 28.0, 22.0);
    let close_hover = hover.map_or(false, |(hx, hy)| {
        hx >= close_rect.x && hx <= close_rect.x + close_rect.width
            && hy >= close_rect.y && hy <= close_rect.y + close_rect.height
    });
    draw_chip(painter, &close_rect, close_hover);
    draw_ui_text_centered(
        painter,
        fcx,
        lcx,
        "×",
        close_rect.x + close_rect.width / 2.0,
        py + PAD + 15.5,
        13.0,
        ch.text,
        false,
    );
    app.confirm_items.push((ConfirmAction::Cancel, inflate(&close_rect, 2.0)));

    // Body: what would be lost.
    let body_y = py + PAD + TITLE_H;
    let shown_name = shorten(&name, 32);
    draw_ui_text(
        painter,
        fcx,
        lcx,
        &format!("确定要关闭 “{}” 吗？", shown_name),
        content_left,
        body_y + 15.0,
        13.0,
        ch.text,
        false,
    );
    draw_ui_text(
        painter,
        fcx,
        lcx,
        &format!("{} 个标签页、{} 个终端将被结束。", tab_count, pane_count),
        content_left,
        body_y + 33.0,
        11.0,
        ch.subtext,
        false,
    );

    // Footer: cancel on the left of the destructive action.
    let chip_y = py + PAD + TITLE_H + BODY_H + (FOOTER_H - CHIP_H) / 2.0;
    let confirm_rect = HitRect::new(content_right - CHIP_W, chip_y, CHIP_W, CHIP_H);
    let cancel_rect = HitRect::new(content_right - CHIP_W * 2.0 - 8.0, chip_y, CHIP_W, CHIP_H);

    let cancel_hover = hover.map_or(false, |(hx, hy)| {
        hx >= cancel_rect.x && hx <= cancel_rect.x + cancel_rect.width
            && hy >= cancel_rect.y && hy <= cancel_rect.y + cancel_rect.height
    });
    draw_chip(painter, &cancel_rect, cancel_hover);
    draw_ui_text_centered(
        painter,
        fcx,
        lcx,
        "取消",
        cancel_rect.x + cancel_rect.width / 2.0,
        chip_y + CHIP_H / 2.0 + 4.5,
        12.0,
        ch.text,
        false,
    );
    app.confirm_items.push((ConfirmAction::Cancel, inflate(&cancel_rect, 2.0)));

    let confirm_hover = hover.map_or(false, |(hx, hy)| {
        hx >= confirm_rect.x && hx <= confirm_rect.x + confirm_rect.width
            && hy >= confirm_rect.y && hy <= confirm_rect.y + confirm_rect.height
    });
    let chip = RoundedRect::new(
        confirm_rect.x,
        confirm_rect.y,
        confirm_rect.x + confirm_rect.width,
        confirm_rect.y + confirm_rect.height,
        6.0,
    );
    let fill = if confirm_hover {
        Color::from_rgba8(0xe6, 0x4d, 0x4d, 0xff)
    } else {
        Color::from_rgba8(0xc9, 0x3d, 0x3d, 0xff)
    };
    painter.fill(&chip, fill).draw();
    draw_ui_text_centered(
        painter,
        fcx,
        lcx,
        "关闭",
        confirm_rect.x + confirm_rect.width / 2.0,
        chip_y + CHIP_H / 2.0 + 4.5,
        12.0,
        Color::WHITE,
        true,
    );
    app.confirm_items.push((ConfirmAction::Confirm, inflate(&confirm_rect, 2.0)));
}
// ─── Command palette (`/`) ───
//
// Typing `/` opens a small palette listing the built-in slash commands; the
// matched commands are filtered live as the user types. Enter runs the
// highlighted row, Esc closes. The palette is modal: while it is open every
// key and click is swallowed.
//
// One entry of the palette: its command text and the action it runs.
pub(crate) struct CommandEntry {
    pub(crate) name: &'static str,
    pub(crate) detail: &'static str,
    pub(crate) action: CommandAction,
}

pub(crate) const COMMANDS: [CommandEntry; 4] = [
    CommandEntry { name: "help", detail: "Show the shortcut reference", action: CommandAction::Help },
    CommandEntry { name: "version", detail: "Show the amux version", action: CommandAction::Version },
    CommandEntry { name: "ssh", detail: "Manage saved hosts and connect", action: CommandAction::Ssh },
    CommandEntry { name: "new", detail: "Open a new tab in this workspace", action: CommandAction::New },
];

/// The rows the palette currently shows, matching the typed prefix.
///
/// Only the first word selects the command, so `/ssh user@host` still matches
/// the `ssh` row and keeps `user@host` as the command's argument.
pub(crate) fn command_matches(input: &str) -> Vec<&'static CommandEntry> {
    let q = input
        .trim()
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    COMMANDS
        .iter()
        .filter(|c| q.is_empty() || c.name.starts_with(&q))
        .collect()
}

/// The argument text after the command word (`/ssh host` → `host`).
pub(crate) fn command_args(input: &str) -> &str {
    let trimmed = input.trim();
    match trimmed.split_once(char::is_whitespace) {
        Some((_, rest)) => rest.trim(),
        None => "",
    }
}

/// Draw the command palette over the whole terminal area.
///
/// `app.command_items` is filled with each visible row's action + rect so a
/// click can be hit-tested by `App::handle_mouse_down`.
pub fn render_command_overlay(
    painter: &mut Painter<'_, Scene>,
    app: &mut App,
    area: Size,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<BrushIndex>,
) {
    app.command_items.clear();
    app.settings_panel = None;

    // `/help` and `/version` open a read-only panel over the palette.
    if app.show_command_help {
        render_command_info_panel(painter, app, area, fcx, lcx, "帮助 · /help", &help_lines());
        return;
    }
    if app.show_command_version {
        render_command_info_panel(painter, app, area, fcx, lcx, "版本 · /version", &version_lines());
        return;
    }

    let ch = chrome();
    let _hover = app.hover_pos;
    let matches = command_matches(&app.command_input);
    if app.command_cursor >= matches.len() {
        app.command_cursor = 0;
    }

    // Query line + the listed rows + a footer hint.
    let list_h = matches.len() as f64 * ROW_H;
    let panel_h = PAD + TITLE_H + ROW_H + list_h + FOOTER_H + PAD;
    let panel_w = 460.0f64.min((area.width - 16.0).max(280.0));
    let px = ((area.width - panel_w) / 2.0).max(8.0);
    let py = ((area.height - panel_h) / 2.0).max(8.0);

    // Scrim: dim the terminal behind the modal.
    painter
        .fill(&Rect::new(0.0, 0.0, area.width, area.height), ch.scrim)
        .draw();

    // Panel background + border.
    let panel = RoundedRect::new(px, py, px + panel_w, py + panel_h, 10.0);
    painter.fill(&panel, ch.base).draw();
    painter.stroke(&panel, &Stroke::new(1.0), ch.surface1).draw();

    let left = px + PAD;

    // Title + the current query line.
    let title_baseline = py + PAD + 17.0;
    draw_ui_text(painter, fcx, lcx, "命令", left, title_baseline, 15.0, ch.text, true);
    draw_ui_text(
        painter, fcx, lcx, "COMMAND PALETTE", left + 46.0, title_baseline, 10.0, ch.subtext, false,
    );

    // The query field: a chip showing `/` + the typed text and a caret.
    let query_y = py + PAD + TITLE_H - 4.0;
    let query_rect = HitRect::new(left, query_y, panel_w - PAD * 2.0, CHIP_H + 6.0);
    draw_chip(painter, &query_rect, false);
    let shown = format!("/{}", app.command_input);
    let shown_w = draw_ui_text(
        painter, fcx, lcx, &shown, query_rect.x + 10.0,
        query_rect.y + CHIP_H / 2.0 + 8.0, 13.0, ch.text, false,
    );
    // A small caret block at the end of the query.
    let caret = RoundedRect::new(
        query_rect.x + 10.0 + shown_w + 2.0,
        query_rect.y + 7.0,
        query_rect.x + 10.0 + shown_w + 5.0,
        query_rect.y + CHIP_H - 1.0,
        1.5,
    );
    painter.fill(&caret, ch.accent).draw();

    // The matching command rows.
    let row_y0 = query_y + CHIP_H + 8.0;
    for (i, entry) in matches.iter().enumerate() {
        let y = row_y0 + i as f64 * ROW_H;
        let rect = HitRect::new(left, y, panel_w - PAD * 2.0, ROW_H - 4.0);
        let selected = i == app.command_cursor;
        if selected {
            let row = RoundedRect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height, 6.0);
            painter.fill(&row, ch.surface1).draw();
        }
        draw_ui_text(
            painter, fcx, lcx, entry.name, rect.x + 12.0,
            rect.y + rect.height / 2.0 + 5.0, 13.0,
            if selected { ch.accent } else { ch.text }, true,
        );
        let name_w = measure_text(fcx, lcx, entry.name, 13.0, true);
        draw_ui_text(
            painter, fcx, lcx, entry.detail, rect.x + 12.0 + name_w + 16.0,
            rect.y + rect.height / 2.0 + 5.0, 11.0, ch.subtext, false,
        );
        app.command_items.push((entry.action, inflate(&rect, 2.0)));
    }

    // Footer hint.
    let footer_y = py + PAD + TITLE_H + ROW_H + list_h + FOOTER_H * 0.4;
    draw_ui_text(
        painter, fcx, lcx, "输入过滤 · ↑↓ 选择 · 回车 执行 · Esc 关闭",
        left, footer_y, 10.0, ch.subtext, false,
    );
}

/// Rows of the `/help` panel: the shortcut reference.
fn help_lines() -> Vec<String> {
    [
        "Ctrl+B 前缀：c/% 下分屏 · d/\"/n/p 切 pane · x 关 pane · r 回写提示",
        "Ctrl+B，t 新建标签 · w 关标签 · b 收起边栏",
        "Ctrl+T / Ctrl+W 新建/关闭标签 · Ctrl+Tab 切换标签",
        "Ctrl+N 新建工作区 · Ctrl+1…9 切换工作区",
        "Ctrl+D / Ctrl+Shift+D 右分屏 / 下分屏",
        "Ctrl+Alt+方向键 按方向切换 pane",
        "Ctrl+= / Ctrl+- / Ctrl+0 字号加/减/复位",
        "Ctrl+, 设置 · Ctrl+V 粘贴 · Ctrl+K 回到实时提示符",
        "Ctrl+Click 打开链接 · Shift+PgUp/PgDn 翻页",
        "在空提示符输入 / 打开命令面板",
        "/ssh 管理主机（分组、端口、私钥、口令、导入） · /ssh user@host 直连",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Rows of the `/version` panel.
fn version_lines() -> Vec<String> {
    vec![
        format!("amux {}", env!("CARGO_PKG_VERSION")),
        "终端引擎: Ghostty (libghostty-vt 0.2.2)".to_string(),
        "渲染: Xilem + Vello (wgpu)".to_string(),
        "许可证: MIT".to_string(),
    ]
}

/// Height of one line in the `/help` and `/version` panels.
const INFO_ROW_H: f64 = 22.0;
/// Width of the text lines in the `/help` and `/version` panels.
const INFO_MAX_W: f64 = 404.0;

/// Draw a read-only text panel (help / version) over the terminal area.
fn render_command_info_panel(
    painter: &mut Painter<'_, Scene>,
    app: &mut App,
    area: Size,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<BrushIndex>,
    title: &str,
    lines: &[String],
) {
    let ch = chrome();
    let _hover = app.hover_pos;
    // The panel must stay inside the terminal area: the box is clipped to the
    // viewport and every line it draws is clipped to the box, so nothing
    // overflows either edge.
    let max_body_h = (area.height - 16.0 - PAD * 2.0 - TITLE_H - FOOTER_H).max(0.0);
    let visible = lines.len().min(max_body_h as usize / (INFO_ROW_H as usize)) as usize;
    let body_h = visible as f64 * INFO_ROW_H;
    let panel_h = PAD + TITLE_H + body_h + FOOTER_H + PAD;
    let panel_w = 440.0f64.min((area.width - 16.0).max(280.0));
    let px = ((area.width - panel_w) / 2.0).max(8.0);
    let py = ((area.height - panel_h) / 2.0).max(8.0);

    painter
        .fill(&Rect::new(0.0, 0.0, area.width, area.height), ch.scrim)
        .draw();
    let panel = RoundedRect::new(px, py, px + panel_w, py + panel_h, 10.0);
    painter.fill(&panel, ch.base).draw();
    painter.stroke(&panel, &Stroke::new(1.0), ch.surface1).draw();

    let title_baseline = py + PAD + 17.0;
    draw_ui_text(painter, fcx, lcx, title, px + PAD, title_baseline, 15.0, ch.text, true);

    // The rows of the panel are 500-700px wide at 12px but the dialog is at
    // most 440px wide, so a line that would run past the box is shortened
    // with an ellipsis instead.
    let max_line_w = (panel_w - PAD * 2.0).min(INFO_MAX_W);
    let mut y = py + PAD + TITLE_H + 6.0;
    for line in lines.iter().take(visible) {
        let fits = fit_text(fcx, lcx, line, max_line_w, 12.0, false);
        draw_ui_text(
            painter,
            fcx,
            lcx,
            &fits,
            px + PAD,
            y,
            12.0,
            ch.text,
            false,
        );
        y += INFO_ROW_H;
    }

    let footer_y = py + PAD + TITLE_H + body_h + FOOTER_H * 0.4;
    draw_ui_text(painter, fcx, lcx, "任意键关闭", px + PAD, footer_y, 10.0, ch.subtext, false);
}

// ─── SSH manager (`/ssh`) ───

/// Which screen of the SSH manager is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshMode {
    /// The host tree, with a live filter.
    Browse,
    /// Multi-field host form (name, host, port, user, private key).
    HostForm,
    /// Private-key picker opened from the host form.
    KeyPicker,
    /// Masked password / key-passphrase form for one host.
    Password,
    /// Master-password screen for the credential vault.
    Unlock,
}

impl SshMode {
    fn label(self) -> &'static str {
        match self {
            SshMode::Browse => "HOSTS",
            SshMode::HostForm => "HOST",
            SshMode::KeyPicker => "KEY",
            SshMode::Password => "PASSWORD",
            SshMode::Unlock => "VAULT",
        }
    }
}

/// Vertical step of one host-form field (label and chip on one line).
const FORM_ROW_H: f64 = CHIP_H + 12.0;
/// Width of the form's label column.
const FORM_LABEL_W: f64 = 46.0;

/// Mask a secret for display: one bullet per character.
fn masked(text: &str) -> String {
    "•".repeat(text.chars().count())
}

/// Draw the SSH manager over the terminal area.
///
/// `app.ssh_items` is filled with each visible host row's path + rect so a
/// click can be hit-tested by `App::handle_mouse_down`.
pub fn render_ssh_overlay(
    painter: &mut Painter<'_, Scene>,
    app: &mut App,
    area: Size,
    fcx: &mut FontContext,
    lcx: &mut LayoutContext<BrushIndex>,
) {
    app.ssh_items.clear();
    app.ssh_form_items.clear();
    app.ssh_key_items.clear();
    app.settings_panel = None;
    app.command_items.clear();

    let ch = chrome();
    let mode = app.ssh_mode;
    let filter = if mode == SshMode::Browse {
        app.ssh_input.clone()
    } else {
        String::new()
    };
    let entries = app.ssh_store.entries(&filter);
    let hosts = app.ssh_store.visible_hosts(&filter);
    if app.ssh_cursor >= hosts.len() {
        app.ssh_cursor = hosts.len().saturating_sub(1);
    }

    let visible = PICKER_VISIBLE.min(entries.len().max(1));
    let error_h = if app.ssh_error.is_some() { 20.0 } else { 0.0 };
    // Rows each screen's body needs.
    let key_rows = app.ssh_keys.len() + 1; // row 0 clears the key
    let panel_h = match mode {
        SshMode::Browse => {
            PAD + TITLE_H + CHIP_H + 10.0 + visible as f64 * ROW_H + error_h + FOOTER_H + PAD
        }
        SshMode::HostForm => {
            PAD
                + TITLE_H
                + 24.0
                + crate::ssh::HostField::ALL.len() as f64 * FORM_ROW_H
                + error_h
                + FOOTER_H
                + PAD
        }
        SshMode::KeyPicker => {
            PAD
                + TITLE_H
                + 24.0
                + PICKER_VISIBLE.min(key_rows) as f64 * ROW_H
                + error_h
                + FOOTER_H
                + PAD
        }
        SshMode::Password | SshMode::Unlock => {
            PAD + TITLE_H + 24.0 + CHIP_H + 12.0 + error_h + FOOTER_H + PAD
        }
    };
    let panel_w = 620.0f64.min((area.width - 16.0).max(300.0));
    let px = ((area.width - panel_w) / 2.0).max(8.0);
    let py = ((area.height - panel_h) / 2.0).max(8.0);

    painter
        .fill(&Rect::new(0.0, 0.0, area.width, area.height), ch.scrim)
        .draw();
    let panel = RoundedRect::new(px, py, px + panel_w, py + panel_h, 10.0);
    painter.fill(&panel, ch.base).draw();
    painter.stroke(&panel, &Stroke::new(1.0), ch.surface1).draw();

    let left = px + PAD;
    let right = px + panel_w - PAD;
    let title_baseline = py + PAD + 17.0;
    draw_ui_text(painter, fcx, lcx, "SSH", left, title_baseline, 15.0, ch.text, true);
    draw_ui_text(
        painter,
        fcx,
        lcx,
        mode.label(),
        left + 38.0,
        title_baseline,
        10.0,
        ch.subtext,
        false,
    );

    // Vault state, right-aligned in the title row.
    let vault_text = if app.ssh_key.is_some() {
        "🔓 已解锁"
    } else if app.ssh_store.has_vault() {
        "🔒 已锁定"
    } else {
        "🔒 未设置主密码"
    };
    let vault_w = measure_text(fcx, lcx, vault_text, 10.0, false);
    draw_ui_text(
        painter,
        fcx,
        lcx,
        vault_text,
        right - vault_w,
        title_baseline,
        10.0,
        if app.ssh_key.is_some() { ch.accent } else { ch.subtext },
        false,
    );

    let footer = match mode {
        SshMode::Browse => {
            "↑↓ 选择 · 回车 连接 · Ctrl+N 新增 · Ctrl+E 编辑 · Ctrl+P 口令 · Ctrl+D 删除 · Ctrl+I 导入 · Esc 关闭"
        }
        SshMode::HostForm => "Tab/↑↓ 切换字段 · Ctrl+A 全选 · Ctrl+C/X/V 复制剪切粘贴 · Ctrl+Z 撤销 · Ctrl+K 私钥 · 回车 保存 · Esc 返回",
        SshMode::KeyPicker => "↑↓ 选择 · 回车 应用 · Esc 返回",
        SshMode::Password => "回车 保存密码/私钥口令 · Esc 返回",
        SshMode::Unlock => "回车 解锁（首次使用则设置主密码） · Esc 返回",
    };
    let footer_y = py + panel_h - PAD - 4.0;
    draw_ui_text(painter, fcx, lcx, footer, left, footer_y, 10.0, ch.subtext, false);

    if let Some(error) = &app.ssh_error {
        let y = py + panel_h - PAD - FOOTER_H - 16.0;
        draw_ui_text(
            painter,
            fcx,
            lcx,
            &shorten(error, 78),
            left,
            y,
            10.0,
            Color::from_rgba8(0xe6, 0x6d, 0x6d, 0xff),
            false,
        );
    }

    if mode == SshMode::Browse {
        // The filter field.
        let query_y = py + PAD + TITLE_H - 2.0;
        let query_rect = HitRect::new(left, query_y, panel_w - PAD * 2.0, CHIP_H + 2.0);
        draw_chip(painter, &query_rect, false);
        let shown = if app.ssh_input.is_empty() {
            "筛选主机…".to_string()
        } else {
            app.ssh_input.clone()
        };
        draw_ui_text(
            painter,
            fcx,
            lcx,
            &shown,
            query_rect.x + 10.0,
            query_rect.y + CHIP_H / 2.0 + 8.0,
            12.0,
            if app.ssh_input.is_empty() { ch.subtext } else { ch.text },
            false,
        );

        // Keep the selected host on screen.
        let selected_entry = hosts
            .get(app.ssh_cursor)
            .and_then(|path| entries.iter().position(|entry| entry.path() == path));
        let max_scroll = entries.len().saturating_sub(visible);
        if let Some(index) = selected_entry {
            if index < app.ssh_scroll {
                app.ssh_scroll = index;
            } else if index >= app.ssh_scroll + visible {
                app.ssh_scroll = index + 1 - visible;
            }
        }
        app.ssh_scroll = app.ssh_scroll.min(max_scroll);

        let rows_y = query_y + CHIP_H + 8.0;
        for (slot, index) in (app.ssh_scroll..(app.ssh_scroll + visible))
            .take(entries.len().saturating_sub(app.ssh_scroll))
            .enumerate()
        {
            let entry = &entries[index];
            let y = rows_y + slot as f64 * ROW_H;
            let rect = HitRect::new(left, y, panel_w - PAD * 2.0, ROW_H - 3.0);
            let is_selected = !entry.is_group()
                && hosts.get(app.ssh_cursor).map(|p| p.as_str()) == Some(entry.path());

            if is_selected {
                let row = RoundedRect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height, 6.0);
                painter.fill(&row, ch.surface1).draw();
                let bar = RoundedRect::new(rect.x + 3.0, rect.y + 5.0, rect.x + 6.0, rect.y + rect.height - 5.0, 1.5);
                painter.fill(&bar, ch.accent).draw();
            }

            let indent = 8.0 + (crate::ssh::depth(entry.path()) as f64) * 16.0;
            let baseline = rect.y + rect.height / 2.0 + 4.5;
            if entry.is_group() {
                let name = format!("{}/", crate::ssh::leaf(entry.path()));
                draw_ui_text(
                    painter,
                    fcx,
                    lcx,
                    &name,
                    rect.x + indent,
                    baseline,
                    12.0,
                    ch.subtext,
                    true,
                );
            } else {
                let name = crate::ssh::leaf(entry.path());
                draw_ui_text(
                    painter,
                    fcx,
                    lcx,
                    name,
                    rect.x + indent,
                    baseline,
                    12.0,
                    if is_selected { ch.accent } else { ch.text },
                    is_selected,
                );
                let summary = app.ssh_store.summary(entry.path());
                let summary = shorten(&summary, 52);
                let summary_w = measure_text(fcx, lcx, &summary, 10.0, false);
                draw_ui_text(
                    painter,
                    fcx,
                    lcx,
                    &summary,
                    rect.x + rect.width - summary_w - 14.0,
                    baseline - 1.0,
                    10.0,
                    ch.subtext,
                    false,
                );
                app.ssh_items.push((entry.path().to_string(), inflate(&rect, 2.0)));
            }
        }

        if entries.is_empty() {
            let y = rows_y + ROW_H;
            let hint = if app.ssh_store.hosts.is_empty() {
                "还没有主机：Ctrl+N 新增，Ctrl+I 导入 ~/.ssh/config"
            } else {
                "没有匹配的主机"
            };
            draw_ui_text(painter, fcx, lcx, hint, left + 12.0, y, 12.0, ch.subtext, false);
        }
    } else if mode == SshMode::HostForm {
        // The field form: one label + chip per connection setting.
        let form = &app.ssh_form;
        let intro = match &form.editing {
            Some(path) => format!("编辑 {} · 名称固定，端口和私钥可留空", shorten(path, 44)),
            None => "新建主机 · 端口留空用 22，私钥留空用 agent/默认密钥".to_string(),
        };
        let intro_y = py + PAD + TITLE_H + 14.0;
        draw_ui_text(painter, fcx, lcx, &intro, left, intro_y, 11.0, ch.subtext, false);

        let fields_y = py + PAD + TITLE_H + 24.0;
        let focused = form.focused();
        let mut hits: Vec<(usize, HitRect)> = Vec::new();
        for (index, field) in crate::ssh::HostField::ALL.iter().enumerate() {
            let y = fields_y + index as f64 * FORM_ROW_H;
            let is_focused = *field == focused;
            draw_ui_text(
                painter,
                fcx,
                lcx,
                field.label(),
                left,
                y + CHIP_H / 2.0 + 4.0,
                11.0,
                if is_focused { ch.accent } else { ch.subtext },
                is_focused,
            );

            let chip = HitRect::new(
                left + FORM_LABEL_W,
                y,
                panel_w - PAD * 2.0 - FORM_LABEL_W,
                CHIP_H + 2.0,
            );
            draw_chip(painter, &chip, false);
            if is_focused {
                let ring =
                    RoundedRect::new(chip.x, chip.y, chip.x + chip.width, chip.y + chip.height, 6.0);
                painter.stroke(&ring, &Stroke::new(1.5), ch.accent).draw();
            }

            let value = form.field(*field);
            let editable = form.is_editable(*field);
            // A password is shown as bullets; the key path and empty fields get
            // a two-space pad so the caret never lands under the chip border.
            let is_password = *field == crate::ssh::HostField::Password;
            if is_focused && editable {
                if let Some((start, end)) = form.selection() {
                    // The key field is shortened to 66 chars on screen, so a
                    // selection past that point has no pixels to cover.
                    let limit = if *field == crate::ssh::HostField::Key {
                        value.chars().count().min(66)
                    } else {
                        value.chars().count()
                    };
                    let start = start.min(limit);
                    let end = end.min(limit);
                    if start < end {
                        let pad_w = measure_text(fcx, lcx, "  ", 12.0, false);
                        let has_pad = *field == crate::ssh::HostField::Key
                            || is_password
                            || value.is_empty();
                        let prefix = |n: usize| -> String {
                            let byte = value
                                .char_indices()
                                .nth(n)
                                .map(|(b, _)| b)
                                .unwrap_or(value.len());
                            let text = &value[..byte];
                            if is_password {
                                masked(text)
                            } else {
                                text.to_string()
                            }
                        };
                        let pad = chip.x + 8.0 + if has_pad { pad_w } else { 0.0 };
                        let x0 = pad + measure_text(fcx, lcx, &prefix(start), 12.0, false);
                        let x1 = pad + measure_text(fcx, lcx, &prefix(end), 12.0, false);
                        painter
                            .fill(
                                &Rect::new(x0, chip.y + 4.0, x1, chip.y + CHIP_H - 2.0),
                                ch.selection,
                            )
                            .draw();
                    }
                }
            }
            let shown = if value.is_empty() {
                if is_focused {
                    format!("  {}", field.placeholder())
                } else {
                    field.placeholder().to_string()
                }
            } else if *field == crate::ssh::HostField::Key {
                format!("  {}", shorten(value, 66))
            } else if is_password {
                format!("  {}", masked(value))
            } else {
                value.to_string()
            };
            let color = if !editable || value.is_empty() {
                ch.subtext
            } else {
                ch.text
            };
            draw_ui_text(
                painter,
                fcx,
                lcx,
                &shown,
                chip.x + 8.0,
                chip.y + CHIP_H / 2.0 + 8.0,
                12.0,
                color,
                false,
            );

            if is_focused && editable {
                let field = *field;
                let value = form.field(field);
                let cursor_pos = form.cursor(field);
                // Measure the same string the chip draws: for the key and
                // password fields that is the bullets/truncated text with a
                // two-space pad, so the caret stays under the drawn glyphs.
                let pad_w = measure_text(fcx, lcx, "  ", 12.0, false);
                let has_pad = field == crate::ssh::HostField::Key
                    || field == crate::ssh::HostField::Password
                    || value.is_empty();
                let byte = value
                    .char_indices()
                    .nth(cursor_pos)
                    .map(|(b, _)| b)
                    .unwrap_or(value.len());
                let prefix = &value[..byte];
                // For a password, every typed char shows as one bullet, so the
                // caret width scales with the masked prefix too.
                let prefix_text = if field == crate::ssh::HostField::Password {
                    masked(prefix)
                } else {
                    prefix.to_string()
                };
                let prefix_width = measure_text(fcx, lcx, &prefix_text, 12.0, false);
                let caret_x = chip.x + 8.0
                    + if has_pad { pad_w } else { 0.0 }
                    + prefix_width;
                let caret = RoundedRect::new(
                    caret_x,
                    chip.y + 5.0,
                    caret_x + 3.0,
                    chip.y + CHIP_H - 2.0,
                    1.5,
                );
                painter.fill(&caret, ch.accent).draw();
            }
            hits.push((index, inflate(&chip, 2.0)));
        }
        app.ssh_form_items.extend(hits);
    } else if mode == SshMode::KeyPicker {
        // Private keys found in ~/.ssh; row 0 clears the field.
        let intro = if app.ssh_keys.is_empty() {
            "~/.ssh 里没有找到私钥，可在表单里手动输入路径".to_string()
        } else {
            format!("~/.ssh 中找到 {} 个私钥", app.ssh_keys.len())
        };
        let intro_y = py + PAD + TITLE_H + 14.0;
        draw_ui_text(painter, fcx, lcx, &intro, left, intro_y, 11.0, ch.subtext, false);

        let rows_y = py + PAD + TITLE_H + 24.0;
        let rows_total = app.ssh_keys.len() + 1;
        let visible_keys = PICKER_VISIBLE.min(rows_total);
        let start = app
            .ssh_key_cursor
            .saturating_sub(visible_keys.saturating_sub(1));
        let end = (start + visible_keys).min(rows_total);
        let mut hits: Vec<(usize, HitRect)> = Vec::new();
        for index in start..end {
            let y = rows_y + (index - start) as f64 * ROW_H;
            let rect = HitRect::new(left, y, panel_w - PAD * 2.0, ROW_H - 3.0);
            let selected = index == app.ssh_key_cursor;
            if selected {
                let row =
                    RoundedRect::new(rect.x, rect.y, rect.x + rect.width, rect.y + rect.height, 6.0);
                painter.fill(&row, ch.surface1).draw();
                let bar = RoundedRect::new(
                    rect.x + 3.0,
                    rect.y + 5.0,
                    rect.x + 6.0,
                    rect.y + rect.height - 5.0,
                    1.5,
                );
                painter.fill(&bar, ch.accent).draw();
            }
            let baseline = rect.y + rect.height / 2.0 + 4.5;
            if let Some(key) = index.checked_sub(1).and_then(|i| app.ssh_keys.get(i)) {
                draw_ui_text(
                    painter,
                    fcx,
                    lcx,
                    crate::ssh::leaf(key),
                    rect.x + 12.0,
                    baseline,
                    12.0,
                    if selected { ch.accent } else { ch.text },
                    selected,
                );
                let detail = shorten(key, 46);
                let detail_w = measure_text(fcx, lcx, &detail, 10.0, false);
                draw_ui_text(
                    painter,
                    fcx,
                    lcx,
                    &detail,
                    rect.x + rect.width - detail_w - 14.0,
                    baseline - 1.0,
                    10.0,
                    ch.subtext,
                    false,
                );
            } else {
                draw_ui_text(
                    painter,
                    fcx,
                    lcx,
                    "不指定（使用 ssh 默认 / agent 密钥）",
                    rect.x + 12.0,
                    baseline,
                    12.0,
                    if selected { ch.accent } else { ch.subtext },
                    selected,
                );
            }
            hits.push((index, inflate(&rect, 2.0)));
        }
        app.ssh_key_items.extend(hits);
    } else {
        // One-line secret form: label, masked input, caret.
        let label = match mode {
            SshMode::Password => match &app.ssh_target {
                Some(target) => format!("为 {target} 设置密码/私钥口令"),
                None => "设置密码/私钥口令".to_string(),
            },
            SshMode::Unlock => {
                if app.ssh_store.has_vault() {
                    "输入主密码解锁存储".to_string()
                } else {
                    "首次使用：设置主密码（请牢记，无法找回）".to_string()
                }
            }
            _ => String::new(),
        };
        let label_y = py + PAD + TITLE_H + 14.0;
        draw_ui_text(painter, fcx, lcx, &label, left, label_y, 12.0, ch.text, false);

        let input_y = py + PAD + TITLE_H + 24.0;
        let input_rect = HitRect::new(left, input_y, panel_w - PAD * 2.0, CHIP_H + 2.0);
        draw_chip(painter, &input_rect, false);
        let shown = masked(&app.ssh_input);
        draw_ui_text(
            painter,
            fcx,
            lcx,
            &shown,
            input_rect.x + 10.0,
            input_rect.y + CHIP_H / 2.0 + 8.0,
            12.0,
            if app.ssh_input.is_empty() { ch.subtext } else { ch.text },
            false,
        );

        // A caret at the end of what was typed.
        let used = measure_text(fcx, lcx, &shown, 12.0, false);
        let caret = RoundedRect::new(
            input_rect.x + 10.0 + used + 2.0,
            input_rect.y + 6.0,
            input_rect.x + 10.0 + used + 5.0,
            input_rect.y + CHIP_H - 2.0,
            1.5,
        );
        painter.fill(&caret, ch.accent).draw();
    }
}

















