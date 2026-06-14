//! Parser for the vendored `.lib` glyph-library text format
//! (`Stroke-Glyph-Library Version 2.3`).
//!
//! A library is a header line followed by a sequence of `DEF … ENDDEF` glyph blocks:
//!
//! ```text
//! DEF A_CAP U 0 40 Y Y 1 F N
//! F0 "U" 0 -250 60 H V C CNN     <- field line: component metadata, SKIPPED
//! F1 "A_CAP" 0 -350 60 H V C CNN <- field line: SKIPPED
//! DRAW
//!   P 2 0 1 0  -250 300  250 300 N         <- a pen-down polyline (a stroke)
//!   X ABOVE ~ 0 1300 100 R 50 50 1 1 I     <- a NAMED anchor (name != "~")
//!   X ~ ~ -450 0 300 U 50 50 1 1 I         <- an UNNAMED cell-edge marker (name == "~")
//! ENDDRAW
//! ENDDEF
//! ```
//!
//! Coordinates are integer glyph units, `y`-up. Glyph names are **arbitrary tokens**
//! (`DEF 0`, `DEF A_CAP`, `DEF PAREN`) — never assumed to be identifier-shaped.

use glyph::Point;
use std::collections::HashMap;

/// The one library-format version this decoder is pinned to.
pub const SUPPORTED_VERSION: &str = "Stroke-Glyph-Library Version 2.3";

/// One decoded glyph straight from a `.lib` block — geometry, anchors, and cell edges,
/// before any composition or advance derivation.
#[derive(Clone, Debug, Default)]
pub struct RawGlyph {
    /// The glyph's library name (the `DEF <name>` token).
    pub name: String,
    /// Pen-down polylines (`P` records).
    pub strokes: Vec<Vec<Point>>,
    /// Named anchors (`X <name> …` with `name != "~"`) → point. Used by composition.
    /// Includes the literal `"X"` anchor that components expose for binding.
    pub anchors: HashMap<String, Point>,
    /// `x` of each unnamed cell-edge marker (`X ~ …`). Usually two (left/right edge);
    /// may be zero (~24 glyphs carry none — see the advance fallback).
    pub edges: Vec<i32>,
}

impl RawGlyph {
    /// `true` when this glyph has no drawable strokes (e.g. `.notdef` `DEF 0`, or `SPACE`).
    pub fn is_empty_strokes(&self) -> bool {
        self.strokes.is_empty()
    }
}

/// Parse a whole `.lib` source into its glyph blocks.
///
/// Returns `Err` if the header is missing/unsupported or a record is malformed — the
/// vendored data is known-good, so an error here means a decoder bug or a data swap.
pub fn parse_lib(src: &str) -> Result<Vec<RawGlyph>, String> {
    let mut lines = src.lines();
    match lines.next() {
        Some(h) if h.trim() == SUPPORTED_VERSION => {}
        Some(h) => return Err(format!("unsupported library header: {h:?}")),
        None => return Err("empty library source".to_string()),
    }

    let mut out = Vec::new();
    let mut cur: Option<RawGlyph> = None;
    let mut in_draw = false;

    for (lineno, line) in lines.enumerate() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let tok: Vec<&str> = t.split_whitespace().collect();
        match tok[0] {
            "DEF" => {
                let name = tok
                    .get(1)
                    .ok_or_else(|| format!("line {}: DEF without a name", lineno + 2))?;
                cur = Some(RawGlyph {
                    name: (*name).to_string(),
                    ..Default::default()
                });
                in_draw = false;
            }
            "DRAW" => in_draw = true,
            "ENDDRAW" => in_draw = false,
            "ENDDEF" => {
                let g = cur
                    .take()
                    .ok_or_else(|| format!("line {}: ENDDEF without DEF", lineno + 2))?;
                out.push(g);
            }
            "P" if in_draw => {
                let g = cur
                    .as_mut()
                    .ok_or_else(|| format!("line {}: P outside a glyph", lineno + 2))?;
                g.strokes.push(parse_p(&tok, lineno + 2)?);
            }
            "X" if in_draw => {
                let g = cur
                    .as_mut()
                    .ok_or_else(|| format!("line {}: X outside a glyph", lineno + 2))?;
                parse_x(g, &tok, lineno + 2)?;
            }
            // `F0`/`F1` field lines (and anything else outside DRAW) are skipped.
            _ => {}
        }
    }
    Ok(out)
}

/// Parse a `P <count> 0 1 0  x1 y1 … N` polyline record.
///
/// The three fixed fields after `<count>` (`0 1 0`) are component metadata; the
/// `<count>` coordinate pairs begin at token index 5, with a trailing `N` flag.
fn parse_p(tok: &[&str], lineno: usize) -> Result<Vec<Point>, String> {
    let count: usize = tok
        .get(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("line {lineno}: P with bad point count"))?;
    let mut pts = Vec::with_capacity(count);
    for i in 0..count {
        let xi = 5 + 2 * i;
        let yi = 6 + 2 * i;
        let x = tok
            .get(xi)
            .and_then(|s| s.parse::<i32>().ok())
            .ok_or_else(|| format!("line {lineno}: P missing x for point {i}"))?;
        let y = tok
            .get(yi)
            .and_then(|s| s.parse::<i32>().ok())
            .ok_or_else(|| format!("line {lineno}: P missing y for point {i}"))?;
        pts.push(Point::new(x, y));
    }
    Ok(pts)
}

/// Parse an `X <name> <f3> x y …` record, sorting it into a named anchor or a
/// cell-edge marker by whether `<name>` is the literal `~`.
fn parse_x(g: &mut RawGlyph, tok: &[&str], lineno: usize) -> Result<(), String> {
    let name = *tok
        .get(1)
        .ok_or_else(|| format!("line {lineno}: X without a name field"))?;
    let x = tok
        .get(3)
        .and_then(|s| s.parse::<i32>().ok())
        .ok_or_else(|| format!("line {lineno}: X missing x"))?;
    if name == "~" {
        // Unnamed cell-edge marker: only its x (the left/right edge) matters here.
        g.edges.push(x);
    } else {
        let y = tok
            .get(4)
            .and_then(|s| s.parse::<i32>().ok())
            .ok_or_else(|| format!("line {lineno}: X named anchor missing y"))?;
        g.anchors.insert(name.to_string(), Point::new(x, y));
    }
    Ok(())
}
