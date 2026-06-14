//! # newstroke — a generic stroke (vector) font, decoded into the [`glyph`] contract.
//!
//! This crate embeds a vendored, **public-domain** `Stroke-Glyph-Library` (the only data
//! source — see `vendor/`) and decodes it into the [`glyph::GlyphProvider`] contract, so
//! any text or graphics consumer can ask for a `char`'s strokes and the font's metrics.
//!
//! ```
//! use glyph::GlyphProvider;
//! use newstroke::StrokeFont;
//!
//! let font = StrokeFont::shared();           // built once, lazily
//! let a = font.glyph('A').unwrap();          // a base glyph
//! assert_eq!(a.strokes.len(), 2);            // the bar + the two legs
//! let m = font.metrics();
//! assert_eq!(m.ascent, 1050);                // cap height
//! ```
//!
//! ## What the decoder does
//!
//! 1. **`.lib` parse** — [`lib_parser`] turns each `DEF…ENDDEF` block into strokes (`P`),
//!    named anchors and cell-edge markers (`X`).
//! 2. **`charlist.txt` parse** — [`charlist`] turns each `+` line into a codepoint →
//!    composition [`Entry`](charlist::Entry) (a base + optionally `!`-mirrored, optionally
//!    anchor-bound components).
//! 3. **Resolution** — [`StrokeFont::glyph`] mirrors/overlays/translates components onto
//!    the base and derives the advance.
//!
//! ## Composition & the stacked-diacritic rule
//!
//! For a bound component `baseAnchor=componentAnchor`, the component is translated by
//! `base.anchor[baseAnchor] − component.anchor[componentAnchor]`. **Every `baseAnchor`
//! resolves against the *original base's* anchors** — never the running composite — so a
//! component that happens to define an anchor of the same name (e.g. `DIAERESIS` also has
//! a `HIGH`) cannot shadow the base's stacking slot. See `tests/composition.rs`.

pub mod charlist;
pub mod lib_parser;

use charlist::{Component, Entry, GlyphSpec, Op, Ref, Width};
use glyph::{FontMetrics, Glyph, GlyphProvider, Point};
use lib_parser::RawGlyph;
use std::collections::HashMap;
use std::sync::OnceLock;

// ── Vendored source (the ONLY data; embedded directly) ────────────────────────
const FONT_LIB: &str = include_str!("../vendor/font.lib");
const SYMBOL_LIB: &str = include_str!("../vendor/symbol.lib");
const KANA_LIB: &str = include_str!("../vendor/kana.lib");
const CHARLIST: &str = include_str!("../vendor/charlist.txt");

// ── Metrics, derived first-principles from the coordinate grid (baseline y=0) ──
//
// Cap height: `A_CAP`'s apex sits at y=1050 → `ascent = 1050`. Lowercase ascenders
// (`b d h k l`) reach the same height. Descenders (`p q g y` small) bottom out at
// y=-250 → `descent = -250`. The em square is the full text extent, ascent + |descent|
// = 1300 → `units_per_em = 1300` (cap/em ≈ 0.81, typical for real fonts). `line_gap`
// is chosen so the line pitch `ascent + |descent| + line_gap = 1550` exactly clears the
// `HIGH` accent zone (y=1550), preventing stacked accents from colliding across lines.
const UNITS_PER_EM: i32 = 1300;
const ASCENT: i32 = 1050;
const DESCENT: i32 = -250;
const LINE_GAP: i32 = 250;

// Reference heights for the flip (`-`/`=`/`~`) and rotate (`+`/`%`/`*`) operators, measured from
// the vendored glyphs: lowercase x-height (every x-height small letter tops at 700), uppercase
// cap height (1050), and the symbol band (symbols center on the math axis y=400 → height 800).
// The vertical transform reflects about `H/2`, keeping a glyph of that class within its own band.
const LOWERCASE_HEIGHT: i32 = 700;
const UPPERCASE_HEIGHT: i32 = ASCENT; // 1050
const SYMBOL_HEIGHT: i32 = 800;

/// Default per-side bearing (glyph units) used when a glyph carries no cell-edge markers,
/// matching the common `±100` margin between stroke extent and cell edge (e.g. `A_CAP`'s
/// strokes span ±350 inside its ±450 cell).
const DEFAULT_BEARING: i32 = 100;

/// The `.notdef` glyph name: `DEF 0` has an empty `DRAW`; codepoints mapping to it are absent.
const NOTDEF: &str = "0";

/// A decoded stroke font: the vendored glyph library plus the codepoint composition map.
///
/// Construct once with [`StrokeFont::new`], or share a single lazily-built instance with
/// [`StrokeFont::shared`]. Implements [`GlyphProvider`].
pub struct StrokeFont {
    /// `glyph name → RawGlyph` merged across the three `.lib` files (font wins on collision).
    glyphs: HashMap<String, RawGlyph>,
    /// `codepoint → glyph spec` (a single composed glyph or a built-up ligature).
    charmap: HashMap<u32, GlyphSpec>,
}

impl StrokeFont {
    /// Decode the embedded vendored font. Panics only if the embedded data is malformed
    /// (a decoder bug or a bad data swap), since the vendored files are known-good.
    pub fn new() -> Self {
        Self::build().expect("vendored stroke-font data should decode")
    }

    /// A process-wide, lazily-built instance — the glyph lookup is built once.
    pub fn shared() -> &'static StrokeFont {
        static SHARED: OnceLock<StrokeFont> = OnceLock::new();
        SHARED.get_or_init(StrokeFont::new)
    }

    fn build() -> Result<Self, String> {
        let mut glyphs: HashMap<String, RawGlyph> = HashMap::new();
        // Merge order font → symbol → kana; first definition wins on a name collision.
        for src in [FONT_LIB, SYMBOL_LIB, KANA_LIB] {
            for g in lib_parser::parse_lib(src)? {
                glyphs.entry(g.name.clone()).or_insert(g);
            }
        }
        let charmap = charlist::parse_charlist(CHARLIST)?;
        Ok(StrokeFont { glyphs, charmap })
    }

    /// Resolve a glyph spec (single composed glyph or built-up ligature) into a concrete
    /// [`Glyph`], or `None` if it (or any piece) maps to absent.
    fn resolve_spec(&self, spec: &GlyphSpec) -> Option<Glyph> {
        match spec {
            GlyphSpec::Single(e) => self.resolve(e).map(|(g, _)| g),
            GlyphSpec::Ligature(pieces) => self.resolve_ligature(pieces),
        }
    }

    /// Assemble a built-up ligature: resolve each piece, lay them out left-to-right with adjacent
    /// cells, and span the advance from the first piece's left edge to the last's right edge.
    /// `None` if any piece fails to resolve (no partial glyphs).
    fn resolve_ligature(&self, pieces: &[Entry]) -> Option<Glyph> {
        let mut strokes: Vec<Vec<Point>> = Vec::new();
        let mut first_left: Option<i32> = None;
        let mut cursor = 0; // x of the right edge of the last placed piece
        for piece in pieces {
            let (g, left) = self.resolve(piece)?;
            // First piece as-is; each later piece shifts so its left edge meets the prior right.
            let dx = match first_left {
                None => {
                    first_left = Some(left);
                    0
                }
                Some(_) => cursor - left,
            };
            for s in &g.strokes {
                strokes.push(s.iter().map(|p| Point::new(p.x + dx, p.y)).collect());
            }
            cursor = left + dx + g.advance; // this piece's right edge
        }
        let first = first_left?;
        Some(Glyph { strokes, advance: cursor - first })
    }

    /// Resolve a single composed entry, returning the glyph and its left cell edge (the latter is
    /// what ligature layout butts the next piece against). Never emits a wrong or partial glyph.
    fn resolve(&self, entry: &Entry) -> Option<(Glyph, i32)> {
        // ── Base ──
        if entry.base.is_unsupported() || entry.base.name == NOTDEF {
            return None; // unmodelled operator, or .notdef → absent (never a wrong glyph)
        }
        let base_raw = self.glyphs.get(&entry.base.name)?;
        let base = place(base_raw, entry.base.op);

        // The base cell, by the advance logic (markers → stroke extent ± bearing).
        let (adv_left, adv_right) = advance_bounds(&base.edges, &base.strokes);
        // For width variants, track the base cell (markers → P/S → stroke) so a protruding
        // component can extend it (see `Width`).
        let (base_left, base_right) = cell_lr(&base);
        let (mut min_left, mut max_right) = (base_left, base_right);

        let mut strokes = base.strokes;
        // Binding `baseAnchor` ALWAYS resolves against the original base's anchors.
        let base_anchors = base.anchors;

        // ── Components ──
        for Component { glyph, binding } in &entry.components {
            if glyph.is_unsupported() || glyph.name == NOTDEF {
                return None; // unmodelled operator or notdef component → no partial glyph
            }
            let comp_raw = self.glyphs.get(&glyph.name)?;
            let comp = place(comp_raw, glyph.op);
            let (dx, dy) = match binding {
                Some((base_anchor, comp_anchor)) => {
                    let b = base_anchors.get(base_anchor)?; // base anchor must exist
                    let c = comp.anchors.get(comp_anchor)?; // component anchor must exist
                    (b.x - c.x, b.y - c.y)
                }
                None => (0, 0), // unbound: overlay at (operator-placed) native coordinates
            };
            if entry.width != Width::Base {
                // The component's own cell edge (P/S anchors or `~` markers), after placement.
                let (cl, cr) = cell_lr(&comp);
                min_left = min_left.min(cl + dx);
                max_right = max_right.max(cr + dx);
            }
            strokes.extend(translate_strokes(&comp.strokes, dx, dy));
        }

        // (advance, left edge) — left + advance == right edge in every case.
        let (advance, left_edge) = match entry.width {
            Width::Base => (adv_right - adv_left, adv_left),
            Width::Right => (max_right - base_left, base_left), // widen to the protruding right
            Width::Left => (base_right - min_left, min_left),   // start at the protruding left
        };
        Some((Glyph { strokes, advance }, left_edge))
    }

    /// Resolve by raw codepoint in this font's codepoint space.
    ///
    /// The font numbers glyphs contiguously from `startchar` (with `skipcodes` notdef
    /// padding), so it aligns with Unicode through Latin-1 but diverges in the dense
    /// extended blocks. Use this when you hold a font-space codepoint rather than a `char`.
    pub fn glyph_by_codepoint(&self, codepoint: u32) -> Option<Glyph> {
        self.resolve_spec(self.charmap.get(&codepoint)?)
    }

    /// Read-only view of the `codepoint → glyph spec` map (for introspection/tests).
    pub fn composition_map(&self) -> &HashMap<u32, GlyphSpec> {
        &self.charmap
    }

    /// The undecorated parsed glyph for a library `name` (for introspection/tests), or `None`
    /// if no such `DEF` exists. This is the raw geometry *before* any operator/composition.
    pub fn raw_glyph(&self, name: &str) -> Option<&RawGlyph> {
        self.glyphs.get(name)
    }

    /// Resolve a single composed [`Entry`] (e.g. one piece of a ligature) to a glyph, for
    /// introspection/tests.
    pub fn resolve_entry(&self, entry: &Entry) -> Option<Glyph> {
        self.resolve(entry).map(|(g, _)| g)
    }

    /// The number of codepoints that resolve to a **non-empty** (actually rendering) glyph.
    ///
    /// This is the true coverage — it excludes `.notdef`-mapped codepoints (which resolve to
    /// `None`) and strokeless glyphs like `SPACE`, so it is far below the raw `+`-line count.
    pub fn rendered_coverage(&self) -> usize {
        self.charmap
            .values()
            .filter_map(|spec| self.resolve_spec(spec))
            .filter(|g| !g.strokes.is_empty())
            .count()
    }
}

impl Default for StrokeFont {
    fn default() -> Self {
        Self::new()
    }
}

impl GlyphProvider for StrokeFont {
    fn glyph(&self, c: char) -> Option<Glyph> {
        self.glyph_by_codepoint(c as u32)
    }

    fn metrics(&self) -> FontMetrics {
        FontMetrics {
            units_per_em: UNITS_PER_EM,
            ascent: ASCENT,
            descent: DESCENT,
            line_gap: LINE_GAP,
        }
    }
}

// ── Geometry helpers ──────────────────────────────────────────────────────────

/// A glyph after an operator has been applied: strokes, named anchors, and cell-edge `x`s, all
/// transformed consistently so binding math and advance derivation stay coherent.
struct Placed {
    strokes: Vec<Vec<Point>>,
    anchors: HashMap<String, Point>,
    edges: Vec<i32>,
}

/// The glyph-unit reference height for a flip/rotate [`Ref`] class.
fn ref_height(r: Ref) -> i32 {
    match r {
        Ref::Lower => LOWERCASE_HEIGHT,
        Ref::Upper => UPPERCASE_HEIGHT,
        Ref::Symbol => SYMBOL_HEIGHT,
    }
}

/// Apply an [`Op`] to a raw glyph, transforming strokes, anchors, and cell edges together.
///
/// * [`Op::None`] — identity.
/// * [`Op::MirrorV`] — `x → −x`.
/// * [`Op::FlipH`]`(r)` — mirror about the horizontal axis at height `H = ref_height(r)`:
///   `y → H − y`, x unchanged.
/// * [`Op::Rotate180`]`(r)` — 180° about `(0, H/2)`: `(x, y) → (−x, H − y)`.
/// * [`Op::Superscript`]/[`Op::Subscript`] — **vertical positioning only** (no scaling, per
///   `transformations.md`): translate a superscript's top to the ascent / a subscript's bottom to
///   the descent; `mirror` negates x first (operators `` ` `` and `,`).
///
/// [`Op::Unsupported`] never reaches here — the resolver rejects such entries first.
fn place(g: &RawGlyph, op: Op) -> Placed {
    match op {
        Op::Superscript { mirror } | Op::Subscript { mirror } => {
            let ys = || g.strokes.iter().flatten().map(|p| p.y);
            let top = ys().max().unwrap_or(0);
            let bot = ys().min().unwrap_or(0);
            // Pure vertical shift. Superscript: top → ascent. Subscript: bottom → descent.
            let dy = match op {
                Op::Subscript { .. } => DESCENT - bot,
                _ => ASCENT - top,
            };
            let sx = |x: i32| if mirror { -x } else { x };
            Placed {
                strokes: g
                    .strokes
                    .iter()
                    .map(|s| s.iter().map(|p| Point::new(sx(p.x), p.y + dy)).collect())
                    .collect(),
                anchors: g
                    .anchors
                    .iter()
                    .map(|(k, p)| (k.clone(), Point::new(sx(p.x), p.y + dy)))
                    .collect(),
                edges: g.edges.iter().map(|&x| sx(x)).collect(),
            }
        }
        _ => {
            // negate_x for the vertical mirror and all 180° rotations; flip y about `H` for a
            // horizontal mirror or a rotation.
            let (negate_x, axis) = match op {
                Op::MirrorV => (true, None),
                Op::FlipH(r) => (false, Some(ref_height(r))),
                Op::Rotate180(r) => (true, Some(ref_height(r))),
                _ => (false, None), // None
            };
            let pt = |p: &Point| {
                let x = if negate_x { -p.x } else { p.x };
                let y = axis.map_or(p.y, |h| h - p.y);
                Point::new(x, y)
            };
            Placed {
                strokes: g.strokes.iter().map(|s| s.iter().map(pt).collect()).collect(),
                anchors: g.anchors.iter().map(|(k, p)| (k.clone(), pt(p))).collect(),
                edges: g.edges.iter().map(|&x| if negate_x { -x } else { x }).collect(),
            }
        }
    }
}

/// Copy strokes translated by `(dx, dy)`.
fn translate_strokes(strokes: &[Vec<Point>], dx: i32, dy: i32) -> Vec<Vec<Point>> {
    strokes
        .iter()
        .map(|s| s.iter().map(|p| Point::new(p.x + dx, p.y + dy)).collect())
        .collect()
}

/// The base cell `(left, right)` used for the advance (`advance = right − left`).
///
/// **Prefer the two unnamed `X ~` cell-edge markers** when present. **Fallback** (no markers —
/// ~24 glyphs incl. real letters like `E_CAP`): the stroke x-extent plus a default bearing each
/// side. The two signals are independent (`SPACE` has markers but no strokes), so the rule is
/// strictly *prefer markers, else stroke extent* — never bbox of an empty glyph. (Unlike
/// [`cell_lr`], this deliberately ignores `P`/`S` anchors, pinning e.g. `E_CAP`'s advance.)
fn advance_bounds(edges: &[i32], strokes: &[Vec<Point>]) -> (i32, i32) {
    if edges.len() >= 2 {
        return (*edges.iter().min().unwrap(), *edges.iter().max().unwrap());
    }
    match stroke_x_extent(strokes) {
        Some((min_x, max_x)) => (min_x - DEFAULT_BEARING, max_x + DEFAULT_BEARING),
        None => (0, 0), // no markers and no strokes — only `.notdef`, already resolved to None
    }
}

/// The `(left, right)` cell edges of a placed glyph, used by width variants to measure a
/// protruding component. Priority: the two unnamed `X ~` markers → the named `P`/`S` cell-edge
/// anchors (left/right, e.g. on `ACUTE`/`APOSTROPHE`) → the stroke x-extent plus a bearing.
fn cell_lr(g: &Placed) -> (i32, i32) {
    if g.edges.len() >= 2 {
        return (*g.edges.iter().min().unwrap(), *g.edges.iter().max().unwrap());
    }
    if let (Some(p), Some(s)) = (g.anchors.get("P"), g.anchors.get("S")) {
        return (p.x, s.x);
    }
    match stroke_x_extent(&g.strokes) {
        Some((lo, hi)) => (lo - DEFAULT_BEARING, hi + DEFAULT_BEARING),
        None => (0, 0),
    }
}

/// `(min_x, max_x)` over all stroke points, or `None` if there are no points.
fn stroke_x_extent(strokes: &[Vec<Point>]) -> Option<(i32, i32)> {
    let mut bounds: Option<(i32, i32)> = None;
    for s in strokes {
        for p in s {
            bounds = Some(match bounds {
                None => (p.x, p.x),
                Some((lo, hi)) => (lo.min(p.x), hi.max(p.x)),
            });
        }
    }
    bounds
}
