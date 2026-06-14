//! Decode tests for `newstroke`, mirroring the spec's Testing section.
//!
//! Codepoints align with Unicode through Latin-1 (so `'A'`, `'('`, `'Ç'` work directly);
//! deeper composition entries are located *by their composition* in the font's own
//! contiguous codepoint space, never by assuming a Unicode position.

use glyph::{GlyphProvider, Point};
use newstroke::charlist::{Entry, GlyphSpec, Op, Ref};
use newstroke::StrokeFont;

fn font() -> &'static StrokeFont {
    StrokeFont::shared()
}

/// Find the lowest font-space codepoint of a *single* entry matching `pred`.
///
/// Deterministic (lowest codepoint) so tests don't depend on `HashMap`'s randomized order.
fn codepoint_of(pred: impl Fn(&Entry) -> bool) -> u32 {
    font()
        .composition_map()
        .iter()
        .filter_map(|(cp, spec)| match spec {
            GlyphSpec::Single(e) if pred(e) => Some(*cp),
            _ => None,
        })
        .min()
        .expect("an entry matching the predicate should exist")
}

/// The single composed entry at `cp` (panics if it is a ligature / absent).
fn entry_at(cp: u32) -> Entry {
    match font().composition_map().get(&cp) {
        Some(GlyphSpec::Single(e)) => e.clone(),
        _ => panic!("no single entry at U+{cp:04X}"),
    }
}

// ── Every real glyph decodes without panic ────────────────────────────────────

#[test]
fn every_resolvable_entry_decodes_without_panic() {
    let f = font();
    let mut rendered = 0usize;
    for &cp in f.composition_map().keys() {
        if let Some(g) = f.glyph_by_codepoint(cp) {
            // Touch the data so a bad stroke would surface.
            let _ = g.advance;
            if !g.strokes.is_empty() {
                rendered += 1;
            }
        }
    }
    assert!(rendered > 0, "some glyphs should render");
}

// ── A known base glyph ────────────────────────────────────────────────────────

#[test]
fn base_glyph_a_has_expected_strokes_and_plausible_advance() {
    let a = font().glyph('A').expect("'A' resolves");
    // A_CAP is the crossbar (P2) plus the two legs (P3).
    assert_eq!(a.strokes.len(), 2, "A_CAP has two strokes");
    // Cell edges are ±450 → advance 900.
    assert_eq!(a.advance, 900, "A_CAP advance from its ±450 cell-edge markers");
    assert!(a.advance > 0 && a.advance < 2000, "advance is plausible");
}

// ── Mirror: ')' is the x-negation of '(' ──────────────────────────────────────

#[test]
fn mirror_paren_is_x_negation_of_paren() {
    let f = font();
    let open = f.glyph('(').expect("'(' resolves");
    let close = f.glyph(')').expect("')' resolves");

    assert_eq!(open.strokes.len(), close.strokes.len());
    for (so, sc) in open.strokes.iter().zip(&close.strokes) {
        assert_eq!(so.len(), sc.len());
        for (po, pc) in so.iter().zip(sc) {
            assert_eq!(pc.x, -po.x, "x is negated");
            assert_eq!(pc.y, po.y, "y is unchanged");
        }
    }
    // Mirroring is width-preserving → same advance.
    assert_eq!(open.advance, close.advance);
}

// ── Advance from cell-edge markers (hand-checked sample) ──────────────────────

#[test]
fn advance_from_markers_matches_hand_checked_values() {
    // A_CAP ±450 → 900 ; PAREN ±350 → 700.
    assert_eq!(font().glyph('A').unwrap().advance, 900);
    assert_eq!(font().glyph('(').unwrap().advance, 700);
}

// ── Advance fallback: marker-less glyph derives from stroke x-extent ──────────

#[test]
fn advance_fallback_for_markerless_glyph_e_cap() {
    // E_CAP carries no unnamed `~` markers (its edge anchors are named P/S), so the
    // advance is derived from the stroke x-extent (−250..250 = 500) + 2×default bearing.
    let e = font().glyph('E').expect("'E' resolves");
    assert_eq!(e.advance, 700, "E_CAP advance from stroke extent + bearing");
}

// ── SPACE: markers present, strokes empty → advance from markers ──────────────

#[test]
fn space_advances_from_markers_not_empty_strokes() {
    let sp = font().glyph(' ').expect("SPACE resolves");
    assert!(sp.strokes.is_empty(), "SPACE has no strokes");
    assert_eq!(sp.advance, 800, "±400 markers → 800, not a stroke-extent value");
}

// ── Composition: anchored binding places the component by base − component ────

#[test]
fn anchored_composition_places_grave_above_cap() {
    // À = A_CAP GRAVE ABOVE=X (Latin-1, so this is U+00C0).
    let g = font().glyph('\u{00C0}').expect("À resolves");
    assert_eq!(g.strokes.len(), 3, "A_CAP (2) + GRAVE (1)");

    // GRAVE native stroke is [(-100,1100),(50,950)]; binding ABOVE=X shifts by
    // A_CAP.ABOVE(0,1300) − GRAVE.X(0,950) = (0, +350).
    let grave = g.strokes.last().unwrap();
    assert_eq!(grave[0], Point::new(-100, 1100 + 350));
    assert_eq!(grave[1], Point::new(50, 950 + 350));
}

// ── Composition: unbound component overlays at native coordinates ─────────────

#[test]
fn unbound_composition_overlays_at_native_coords() {
    // Ç = C_CAP CEDILLA (Latin-1, U+00C7), no `=` binding.
    let g = font().glyph('\u{00C7}').expect("Ç resolves");
    // The cedilla's native stroke starts at (0,-50) and dips to negative y, untranslated.
    let cedilla = g.strokes.last().unwrap();
    assert_eq!(cedilla[0], Point::new(0, -50), "overlaid at native coordinates");
    assert!(cedilla.iter().any(|p| p.y < 0), "cedilla hangs below the baseline");
}

// ── Stacked diacritics + collision (the trap) ─────────────────────────────────

#[test]
fn stacked_diacritics_resolve_base_anchor_against_original_base() {
    // U_CAP DIAERESIS ABOVE=X  MACRON HIGH=X.
    // The MACRON binds base.HIGH; U_CAP.HIGH = 1550. DIAERESIS *also* defines a HIGH
    // anchor (1300) which must NOT shadow the base. MACRON.X = 950, stroke y = 1000, so:
    //   macron y = base.HIGH(1550) − MACRON.X(950) + 1000 = 1600.
    // Resolving against the running composite (DIAERESIS.HIGH=1300) would give 1350.
    let cp = codepoint_of(|e| {
        e.base.name == "U_CAP"
            && e.components.len() == 2
            && e.components[0].glyph.name == "DIAERESIS"
            && e.components[1].glyph.name == "MACRON"
    });
    let g = font().glyph_by_codepoint(cp).expect("Ǖ entry resolves");

    // strokes: U_CAP(1 polyline) + DIAERESIS(2 dots) + MACRON(1) = 4; the macron is last.
    assert_eq!(g.strokes.len(), 4);
    let macron = g.strokes.last().unwrap();
    assert!(
        macron.iter().all(|p| p.y == 1600),
        "macron lands on U_CAP's HIGH slot (1600), not DIAERESIS's HIGH (would be 1350); got {:?}",
        macron.iter().map(|p| p.y).collect::<Vec<_>>()
    );
}

// ── Width variants (+w / +p): advance measured across a protruding component ──────

#[test]
fn width_variant_p_widens_advance_to_the_left() {
    // Ά = +p A_CAP ACUTE TONOS=X (U+0386): the tonos binds A_CAP.TONOS (an upper-left anchor),
    // so ACUTE's left cell edge (P) protrudes past A_CAP's −450 to −550. Advance = 450 − (−550)
    // = 1000, wider than plain A_CAP's 900.
    let f = font();
    assert_eq!(
        entry_at(0x0386).width,
        newstroke::charlist::Width::Left
    );
    assert_eq!(f.glyph('\u{0386}').expect("Ά resolves").advance, 1000);
    assert_eq!(f.glyph('A').unwrap().advance, 900, "plain base is narrower");
}

#[test]
fn width_variant_w_widens_advance_to_the_right() {
    // ľ = +w L_SMALL APOSTROPHE SAPOS=P (U+013E): the apostrophe protrudes right to x=600,
    // so the advance runs out to it: 600 − (−250) = 850.
    let f = font();
    assert_eq!(
        entry_at(0x013E).width,
        newstroke::charlist::Width::Right
    );
    assert_eq!(f.glyph('\u{013E}').expect("ľ resolves").advance, 850);
}

// ── Multi-line constructs: codepoint accounting (one glyph = one codepoint) ───────

#[test]
fn multiline_constructs_do_not_drift_codepoints() {
    // `charlist.txt` assigns codepoints positionally — one per glyph *entry*. A small number of
    // glyphs are multi-line constructs (`+(` open / `+|` continue / `+)` close) that occupy ONE
    // codepoint across several lines. Counting per-line instead of per-entry over-advances and
    // drifts every codepoint after the first construct (line 218, in Latin Extended-A).
    //
    // The `U_CAP DIAERESIS ABOVE=X MACRON HIGH=X` entry is Unicode Ǖ = U+01D5; it sits past the
    // first construct, so it pins that the drift is gone.
    let cp = codepoint_of(|e| {
        e.base.name == "U_CAP"
            && e.components.len() == 2
            && e.components[0].glyph.name == "DIAERESIS"
            && e.components[1].glyph.name == "MACRON"
    });
    assert_eq!(cp, 0x01D5, "Ǖ must align to its true Unicode codepoint (not a drifted one)");
    assert!(font().glyph('\u{01D5}').is_some(), "reachable via the Unicode char");

    // Latin-1 (before any construct) was always aligned and must stay so.
    assert!(font().glyph('\u{00C0}').is_some(), "À still resolves");
}

// ── Built-up ligatures: pieces laid out horizontally into one glyph ───────────────

#[test]
fn ligature_assembles_pieces_horizontally() {
    let f = font();
    // Find a multi-line construct and the entries of its pieces.
    let (&cp, pieces) = f
        .composition_map()
        .iter()
        .filter_map(|(cp, spec)| match spec {
            GlyphSpec::Ligature(pieces) => Some((cp, pieces)),
            _ => None,
        })
        .min_by_key(|(cp, _)| **cp)
        .expect("at least one ligature exists");

    let g = f.glyph_by_codepoint(cp).expect("ligature resolves to a glyph");
    assert!(!g.strokes.is_empty(), "ligature is non-empty");

    // Its stroke count is the sum of its pieces' strokes (pure concatenation, nothing dropped).
    let piece_strokes: usize = pieces
        .iter()
        .map(|p| f.resolve_entry(p).unwrap().strokes.len())
        .sum();
    assert_eq!(g.strokes.len(), piece_strokes, "all piece strokes are kept");

    // The advance spans first-left → last-right, i.e. the sum of the pieces' widths.
    let piece_widths: i32 = pieces
        .iter()
        .map(|p| f.resolve_entry(p).unwrap().advance)
        .sum();
    assert_eq!(g.advance, piece_widths, "advance spans all pieces");
    assert!(g.advance > 0);
}

// ── .notdef / absent ──────────────────────────────────────────────────────────

#[test]
fn notdef_and_unmapped_resolve_to_none() {
    let f = font();
    // Soft hyphen (U+00AD) maps to glyph 0 (notdef) in this font.
    assert!(f.glyph('\u{00AD}').is_none(), "soft hyphen → notdef → None");
    // A codepoint far beyond the font's range is simply unmapped.
    assert!(f.glyph('\u{10FFFF}').is_none(), "unmapped codepoint → None");
}

// ── Coverage = glyphs that actually render ────────────────────────────────────

#[test]
fn rendered_coverage_is_below_raw_entry_count() {
    let f = font();
    let entries = f.composition_map().len();
    let rendered = f.rendered_coverage();
    assert!(rendered > 0);
    assert!(
        rendered < entries,
        "rendered coverage ({rendered}) excludes notdef/strokeless entries (of {entries})"
    );
    // Pin the real number so a regression in the decoder is visible.
    assert_eq!(rendered, EXPECTED_RENDERED_COVERAGE);
}

/// The pinned count of codepoints that resolve to a non-empty glyph (see the test above).
const EXPECTED_RENDERED_COVERAGE: usize = 2500;

// ── Operators (per the vendored transformations.md; reference heights measured) ───

/// Reference heights resolved by the flip/rotate operators (must match `lib.rs`).
const LOWERCASE_H: i32 = 700;
const UPPERCASE_H: i32 = 1050;
const SYMBOL_H: i32 = 800;

#[test]
fn rotate_plus_is_180_about_lowercase_height() {
    let f = font();
    // ¡ = +EXCLAM: 180° rotation at the lowercase reference height → (x,y) → (−x, 700 − y).
    let cp = codepoint_of(|e| e.base.op == Op::Rotate180(Ref::Lower) && e.base.name == "EXCLAM");
    let inverted = f.glyph_by_codepoint(cp).expect("+EXCLAM resolves");
    let exclam = f.glyph('!').expect("'!' (EXCLAM) resolves at native");

    assert_eq!(inverted.strokes.len(), exclam.strokes.len());
    for (si, so) in inverted.strokes.iter().zip(&exclam.strokes) {
        for (pi, po) in si.iter().zip(so) {
            assert_eq!(pi.x, -po.x, "x negated");
            assert_eq!(pi.y, LOWERCASE_H - po.y, "y reflected about lowercase height/2");
        }
    }
}

#[test]
fn rotate_percent_is_180_about_uppercase_height() {
    let f = font();
    // `%X` rotates 180° at the uppercase (cap) reference height → (x,y) → (−x, 1050 − y).
    // Find one whose referenced glyph is reachable natively to compare against.
    let cp = codepoint_of(|e| {
        e.base.op == Op::Rotate180(Ref::Upper)
            && e.components.is_empty()
            && f.raw_glyph(&e.base.name).is_some()
    });
    let entry_name = entry_at(cp).base.name;
    let rotated = f.glyph_by_codepoint(cp).expect("%X resolves");
    let raw = f.raw_glyph(&entry_name).unwrap();

    for (sr, so) in rotated.strokes.iter().zip(&raw.strokes) {
        for (pr, po) in sr.iter().zip(so) {
            assert_eq!(pr.x, -po.x);
            assert_eq!(pr.y, UPPERCASE_H - po.y, "rotated about uppercase height/2");
        }
    }
}

#[test]
fn flip_tilde_is_horizontal_mirror_about_symbol_height() {
    let f = font();
    // ~ARROW_NE: mirror about the horizontal axis at the symbol height → (x,y) → (x, 800 − y).
    let cp = codepoint_of(|e| {
        e.base.op == Op::FlipH(Ref::Symbol)
            && e.base.name == "ARROW_NE"
            && e.components.is_empty()
    });
    let flipped = f.glyph_by_codepoint(cp).expect("~ARROW_NE resolves");
    let raw = f.raw_glyph("ARROW_NE").unwrap();

    for (sf, so) in flipped.strokes.iter().zip(&raw.strokes) {
        for (pf, po) in sf.iter().zip(so) {
            assert_eq!(pf.x, po.x, "x unchanged by a horizontal mirror");
            assert_eq!(pf.y, SYMBOL_H - po.y, "y reflected about symbol height/2");
        }
    }
}

#[test]
fn star_rotates_component_180_about_symbol_height() {
    let f = font();
    // ARROW_E *ARROWHEAD_E: the `*` component is rotated 180° at the symbol height (→ a west head),
    // turning the east arrow into a double-headed one.
    let cp = codepoint_of(|e| {
        e.base.name == "ARROW_E"
            && e.components.len() == 1
            && e.components[0].glyph.op == Op::Rotate180(Ref::Symbol)
            && e.components[0].glyph.name == "ARROWHEAD_E"
    });
    let g = f.glyph_by_codepoint(cp).expect("ARROW_E *ARROWHEAD_E resolves");
    let shaft = f.raw_glyph("ARROW_E").unwrap();
    let head = f.raw_glyph("ARROWHEAD_E").unwrap();

    assert_eq!(g.strokes.len(), shaft.strokes.len() + head.strokes.len());
    let tail = &g.strokes[shaft.strokes.len()..];
    for (st, so) in tail.iter().zip(&head.strokes) {
        for (pt, po) in st.iter().zip(so) {
            assert_eq!(pt.x, -po.x, "head x negated (180°)");
            assert_eq!(pt.y, SYMBOL_H - po.y, "head reflected about symbol height/2");
        }
    }
}

#[test]
fn superscript_is_pure_vertical_shift_top_to_ascent() {
    let f = font();
    let m = f.metrics();
    // Base-only (no bound accent component, whose mark could exceed the ascent).
    let cp =
        codepoint_of(|e| e.base.op == Op::Superscript { mirror: false } && e.components.is_empty());
    let name = entry_at(cp).base.name;
    let g = f.glyph_by_codepoint(cp).expect("superscript resolves");
    let raw = f.raw_glyph(&name).unwrap();

    // No scaling: every point is shifted by the same dy so the top lands on the ascent.
    let raw_top = raw.strokes.iter().flatten().map(|p| p.y).max().unwrap();
    let dy = m.ascent - raw_top;
    for (sr, so) in g.strokes.iter().zip(&raw.strokes) {
        for (pr, po) in sr.iter().zip(so) {
            assert_eq!(pr.x, po.x, "x unchanged (no scaling)");
            assert_eq!(pr.y, po.y + dy, "uniform vertical shift (no scaling)");
        }
    }
    assert_eq!(
        g.strokes.iter().flatten().map(|p| p.y).max().unwrap(),
        m.ascent,
        "superscript top positioned at the ascent"
    );
}

#[test]
fn subscript_is_pure_vertical_shift_bottom_to_descent() {
    let f = font();
    let m = f.metrics();
    let cp =
        codepoint_of(|e| e.base.op == Op::Subscript { mirror: false } && e.components.is_empty());
    let name = entry_at(cp).base.name;
    let g = f.glyph_by_codepoint(cp).expect("subscript resolves");
    let raw = f.raw_glyph(&name).unwrap();

    let raw_bot = raw.strokes.iter().flatten().map(|p| p.y).min().unwrap();
    let dy = m.descent - raw_bot;
    for (sr, so) in g.strokes.iter().zip(&raw.strokes) {
        for (pr, po) in sr.iter().zip(so) {
            assert_eq!(pr.x, po.x, "x unchanged (no scaling)");
            assert_eq!(pr.y, po.y + dy, "uniform vertical shift (no scaling)");
        }
    }
    assert_eq!(
        g.strokes.iter().flatten().map(|p| p.y).min().unwrap(),
        m.descent,
        "subscript bottom positioned at the descent"
    );
}

// ── metrics() ─────────────────────────────────────────────────────────────────

#[test]
fn metrics_are_sane_and_documented() {
    let m = font().metrics();
    assert_eq!(m.units_per_em, 1300);
    assert_eq!(m.ascent, 1050); // cap height (A_CAP apex)
    assert_eq!(m.descent, -250); // descender depth (p/q/g/y small)
    assert_eq!(m.line_gap, 250);
    assert!(m.ascent > 0 && m.descent < 0 && m.units_per_em > 0);
    // Line pitch clears the HIGH accent zone (1550).
    assert_eq!(m.ascent - m.descent + m.line_gap, 1550);
}
