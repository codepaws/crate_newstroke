//! Render glyphs to an SVG sheet for visual sanity-checking — zero dependencies, opens in any
//! browser. This is the human "oracle" for the best-effort operators (`+`, `^`, `*`): there is
//! no documentation for them, so we eyeball the output.
//!
//! Usage:
//!   cargo run --example render_sheet -- [filter] [out.svg]
//!
//! `filter` selects which entries to draw:
//!   all        every rendering glyph (default)
//!   rotate     entries using a 180° rotation operator (`+`/`%`/`*`)
//!   flip       entries using a horizontal-flip operator (`-`/`=`/`~`)
//!   super      entries using a superscript operator (`^`/`` ` ``)
//!   sub        entries using a subscript operator (`.`/`,`)
//!   ascii      U+0020..U+007E (baseline sanity)
//!   rawop:X    raw referenced glyph for entries whose base uses unmodelled operator X
//!
//! Output defaults to `test_output/sheet_<filter>.svg` (the folder is created if absent).

use glyph::Point;
use std::fmt::Write as _;
use newstroke::charlist::{Entry, GlyphSpec, Op, Ref};
use newstroke::StrokeFont;

const CELL: i32 = 130; // px per glyph cell
const COLS: i32 = 16;
const PAD: i32 = 12; // inner padding within a cell (px)

/// Vertical glyph-unit window mapped into a cell: descenders to high accents.
const Y_MIN: i32 = -450;
const Y_MAX: i32 = 1650;

fn entry_uses(spec: &GlyphSpec, op: Op) -> bool {
    let same = |a: Op| std::mem::discriminant(&a) == std::mem::discriminant(&op);
    let uses = |e: &Entry| same(e.base.op) || e.components.iter().any(|c| same(c.glyph.op));
    match spec {
        GlyphSpec::Single(e) => uses(e),
        GlyphSpec::Ligature(pieces) => pieces.iter().any(uses),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let filter = args.first().map(String::as_str).unwrap_or("all");
    // Sheets are written into `test_output/` (created if absent). An explicit second arg overrides.
    let out_dir = "test_output";
    std::fs::create_dir_all(out_dir).expect("create test_output");
    let out = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| format!("{out_dir}/sheet_{filter}.svg"));

    let font = StrokeFont::shared();

    // `rawop:X` is a probe: draw the *referenced* base glyph at native coords for entries whose
    // base uses the (currently unmodelled) operator `X` — i.e. what identity-overlay would emit.
    let rawop = filter.strip_prefix("rawop:").and_then(|s| s.chars().next());

    // Collect (codepoint, glyph) pairs that both render and match the filter, sorted by codepoint.
    let mut items: Vec<(u32, glyph::Glyph)> = Vec::new();
    let mut cps: Vec<u32> = font.composition_map().keys().copied().collect();
    cps.sort_unstable();
    for cp in cps {
        let entry = &font.composition_map()[&cp];
        if let Some(opch) = rawop {
            if let GlyphSpec::Single(e) = entry {
                if e.base.op == Op::Unsupported(opch) {
                    if let Some(raw) = font.raw_glyph(&e.base.name) {
                        if !raw.strokes.is_empty() {
                            items.push((cp, glyph::Glyph { strokes: raw.strokes.clone(), advance: 0 }));
                        }
                    }
                }
            }
            continue;
        }
        let keep = match filter {
            "all" => true,
            "rotate" => entry_uses(entry, Op::Rotate180(Ref::Lower)),
            "flip" => entry_uses(entry, Op::FlipH(Ref::Lower)),
            "super" => entry_uses(entry, Op::Superscript { mirror: false }),
            "sub" => entry_uses(entry, Op::Subscript { mirror: false }),
            "lig" => matches!(entry, GlyphSpec::Ligature(_)),
            "ascii" => (0x20..=0x7E).contains(&cp),
            other => panic!("unknown filter {other:?}"),
        };
        if !keep {
            continue;
        }
        if let Some(g) = font.glyph_by_codepoint(cp) {
            if !g.strokes.is_empty() {
                items.push((cp, g));
            }
        }
    }

    let rows = (items.len() as i32 + COLS - 1) / COLS;
    let w = COLS * CELL;
    let h = rows.max(1) * CELL;

    // Map glyph-units → cell-local pixels. Glyph space is y-up; SVG is y-down → flip y.
    let span_y = (Y_MAX - Y_MIN) as f64;
    let inner = (CELL - 2 * PAD) as f64;
    let scale = inner / span_y; // uniform scale; x uses the same factor
    let to_px = |p: Point, ox: f64, oy: f64| -> (f64, f64) {
        // Center x within the cell around glyph x=0.
        let x = ox + (CELL as f64) / 2.0 + p.x as f64 * scale;
        // y-up → y-down, with Y_MAX at the top padding.
        let y = oy + PAD as f64 + (Y_MAX - p.y) as f64 * scale;
        (x, y)
    };

    let mut svg = String::new();
    let _ = writeln!(
        svg,
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' \
         font-family='monospace' font-size='9'>\n\
         <rect width='100%' height='100%' fill='white'/>"
    );

    for (i, (cp, g)) in items.iter().enumerate() {
        let col = (i as i32) % COLS;
        let row = (i as i32) / COLS;
        let ox = (col * CELL) as f64;
        let oy = (row * CELL) as f64;

        // Cell border + baseline (y=0) guide.
        let _ = writeln!(
            svg,
            "<rect x='{:.0}' y='{:.0}' width='{CELL}' height='{CELL}' fill='none' stroke='#eee'/>",
            ox, oy
        );
        let (_, baseline_y) = to_px(Point::new(0, 0), ox, oy);
        let _ = writeln!(
            svg,
            "<line x1='{ox:.0}' y1='{baseline_y:.1}' x2='{:.0}' y2='{baseline_y:.1}' stroke='#f0d0d0'/>",
            ox + CELL as f64
        );

        for stroke in &g.strokes {
            if stroke.is_empty() {
                continue;
            }
            let pts: Vec<String> = stroke
                .iter()
                .map(|p| {
                    let (x, y) = to_px(*p, ox, oy);
                    format!("{x:.1},{y:.1}")
                })
                .collect();
            let _ = writeln!(
                svg,
                "<polyline fill='none' stroke='black' stroke-width='1.5' \
                 stroke-linecap='round' stroke-linejoin='round' points='{}'/>",
                pts.join(" ")
            );
        }

        // Label: codepoint + char (if printable) + advance. XML-escape the char so glyphs like
        // `&`, `<`, `>` don't corrupt the SVG.
        let ch = char::from_u32(*cp).filter(|c| !c.is_control()).unwrap_or(' ');
        let ch = match ch {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            c => c.to_string(),
        };
        let _ = writeln!(
            svg,
            "<text x='{:.0}' y='{:.0}' fill='#0a7'>U+{cp:04X} {ch} a{}</text>",
            ox + 3.0,
            oy + 11.0,
            g.advance
        );
    }
    svg.push_str("</svg>\n");

    std::fs::write(&out, svg).expect("write svg");
    println!("wrote {} ({} glyphs) — open it in a browser", out, items.len());
}
