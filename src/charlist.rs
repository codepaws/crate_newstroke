//! Parser for the vendored `charlist.txt` — the codepoint → glyph **composition** map.
//!
//! Structure: a `# symbol list` comment, a `startchar 32` directive (the first
//! codepoint), a `font <name>` directive (ignored), `//`-comment lines (ignored),
//! then `+ <entry>` lines. **Each `+` line advances the codepoint by one** (a single
//! `startchar`, contiguous run).
//!
//! Inline `#` comments must be stripped before tokenizing — entries carry them:
//! `+ 0 # (soft hyphen)`, `+ I_CAP TILDE ABOVE=X # !!!`.
//!
//! ### Entry grammar
//!
//! ```text
//! entry      := [!]NAME component*
//! component  := [!]NAME  [ baseAnchor '=' componentAnchor ]
//! ```
//!
//! * The **first** `[!]NAME` is the base.
//! * Each later bare `[!]NAME` is a component overlaid on the base.
//! * A `baseAnchor=componentAnchor` token binds the **preceding** component: translate
//!   it so its own anchor (RHS) lands on the base's anchor (LHS). **LHS = base anchor,
//!   RHS = component anchor.**
//! * `!NAME` = horizontally mirrored (negate every x).
//!
//! Tokens are classified by **position/syntax, never by a `DEF`-table lookup** — names
//! are reused as both glyphs and anchors, so the grammar is self-disambiguating.
//!
//! ### Beyond the documented grammar
//!
//! The vendored file carries things the spec under-described, all confirmed from the data:
//!
//! * A **`skipcodes <n> [glyph]`** directive advances the running codepoint by `n` (padding
//!   notdef gaps so the contiguous run stays aligned to Unicode blocks). The optional second
//!   field is always `0` (notdef) or absent, so skipped codepoints simply have no entry.
//! * **Operator prefixes** beyond `!`. Their semantics are given by the vendored
//!   `transformations.md` (observable transforms only): mirror/rotate about a lowercase,
//!   uppercase, or symbol reference height, plus super/subscript — see [`Op`]. Since every real
//!   glyph name is `[A-Za-z0-9_]+` (only `0`, the notdef, is non-word-shaped; there are no
//!   bare-symbol `DEF`s), any token whose name part carries punctuation is an operator.
//! * **Width-variant directives** `+w` / `+p`. Like the leading `+`, the `w`/`p` qualifies the
//!   whole line (it is *not* the base name); a normal glyph reference follows. The glyph is an
//!   ordinary composed glyph whose advance must be measured across a component that protrudes past
//!   the base's cell — `+w` widens to the right, `+p` to the left (see [`Width`]). They advance
//!   the codepoint once per line, so mis-reading `w`/`p` as a glyph name loses the glyph but does
//!   not shift the map.
//! * **Multi-line constructs.** A few glyphs are built-up horizontal ligatures spanning several
//!   lines: an opening `+(` line, zero or more continuation `+|` lines, and a closing `+)` line —
//!   all *one glyph at one codepoint*. Codepoints advance once per glyph **entry**, so the
//!   continuation/closing lines must NOT advance (counting per line drifts every codepoint after
//!   the first construct). v1 does not assemble these ligatures, so they resolve to `None`, but
//!   their one-codepoint accounting is still honoured.

use std::collections::HashMap;

/// A reference-height class for the flip/rotate operators. The renderer resolves each to a
/// glyph-unit height (see `StrokeFont`): `Lower` = lowercase x-height, `Upper` = uppercase cap
/// height, `Symbol` = the symbol band. The vertical operators reflect/rotate about `H/2`, which
/// keeps a glyph of that class within its own band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ref {
    /// Lowercase x-height (operators `-`, `+`).
    Lower,
    /// Uppercase cap height (operators `=`, `%`).
    Upper,
    /// Symbol band (operators `~`, `*`).
    Symbol,
}

/// A per-token transform operator (the punctuation prefix on a charlist glyph reference).
///
/// Semantics follow the vendored `transformations.md` (observable transforms only). Two
/// independent choices compose every operator: whether x is negated, and a vertical operation
/// (none / mirror about a reference height / super- or sub-script). A 180° rotation is exactly
/// `MirrorV` plus a horizontal flip about the same reference height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// No prefix — use the glyph at its native coordinates.
    None,
    /// `!` — mirror about the vertical axis: negate every x (reflection across x = 0).
    MirrorV,
    /// `-`/`=`/`~` — mirror about the horizontal axis at the lower/upper/symbol reference height
    /// (`y → H − y`, x unchanged).
    FlipH(Ref),
    /// `+`/`%`/`*` — rotate 180° at the lower/upper/symbol reference height
    /// (`(x, y) → (−x, H − y)`).
    Rotate180(Ref),
    /// `^` (and `` ` `` with `mirror` = true) — superscript: **vertical positioning only** (no
    /// scaling) — translate the top to the ascent; `` ` `` mirrors about the vertical axis first.
    Superscript { mirror: bool },
    /// `.` (and `,` with `mirror` = true) — subscript: **vertical positioning only** (no scaling)
    /// — translate the bottom to the descent; `,` mirrors about the vertical axis first.
    Subscript { mirror: bool },
    /// A genuinely unknown operator prefix — resolve to `None`. (All operators in
    /// `transformations.md` are modelled, and the `(`/`|`/`)` multi-line construct markers are
    /// handled during parsing, so this is a defensive fallback that the vendored data never hits.)
    Unsupported(char),
}

/// One glyph reference: a library name plus the transform operator applied to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlyphRef {
    /// The referenced library glyph name (with any single leading operator char stripped).
    pub name: String,
    /// The transform operator parsed from the token's prefix.
    pub op: Op,
}

impl GlyphRef {
    /// `true` when the token used an operator this decoder does not model.
    pub fn is_unsupported(&self) -> bool {
        matches!(self.op, Op::Unsupported(_))
    }

    fn parse(token: &str) -> GlyphRef {
        // Operators are single ASCII punctuation bytes, so byte-slicing `&token[1..]` is safe.
        let first = token.chars().next();
        let (op, rest) = match first {
            Some('!') => (Op::MirrorV, &token[1..]),
            Some('-') => (Op::FlipH(Ref::Lower), &token[1..]),
            Some('=') => (Op::FlipH(Ref::Upper), &token[1..]),
            Some('~') => (Op::FlipH(Ref::Symbol), &token[1..]),
            Some('+') => (Op::Rotate180(Ref::Lower), &token[1..]),
            Some('%') => (Op::Rotate180(Ref::Upper), &token[1..]),
            Some('*') => (Op::Rotate180(Ref::Symbol), &token[1..]),
            Some('^') => (Op::Superscript { mirror: false }, &token[1..]),
            Some('`') => (Op::Superscript { mirror: true }, &token[1..]),
            Some('.') => (Op::Subscript { mirror: false }, &token[1..]),
            Some(',') => (Op::Subscript { mirror: true }, &token[1..]),
            Some(c) if !(c.is_ascii_alphanumeric() || c == '_') => (Op::Unsupported(c), &token[1..]),
            _ => (Op::None, token),
        };
        // A real glyph name is `[A-Za-z0-9_]+`; anything left over means a malformed/stacked op.
        let valid = !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let op = if valid { op } else { Op::Unsupported(first.unwrap_or('?')) };
        GlyphRef {
            name: rest.to_string(),
            op,
        }
    }
}

/// A component overlaid on the base, with an optional anchor binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    /// The component glyph (possibly mirrored).
    pub glyph: GlyphRef,
    /// `Some((base_anchor, component_anchor))` if bound: translate this component so its
    /// `component_anchor` lands on the **original base's** `base_anchor`. `None` = overlay
    /// at native coordinates.
    pub binding: Option<(String, String)>,
}

/// A width-variant directive (`+w` / `+p`): a component protrudes past the base's cell, so the
/// advance is measured across both rather than from the base alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Width {
    /// Plain entry — advance from the base's own cell.
    #[default]
    Base,
    /// `+w` — widens to the right: the advance runs out to the protruding component's right edge.
    Right,
    /// `+p` — widens to the left: the advance starts at the protruding component's left edge.
    Left,
}

/// A fully parsed composition entry: a base glyph plus zero or more components.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The base glyph (possibly mirrored).
    pub base: GlyphRef,
    /// Components overlaid on the base, in order.
    pub components: Vec<Component>,
    /// Whether a `+w`/`+p` directive widens the advance to a protruding component.
    pub width: Width,
}

/// What a codepoint maps to: a single composed glyph, or a built-up ligature.
///
/// A built-up glyph (a fraction, a digraph) is several whole glyphs placed side-by-side
/// horizontally — a different mechanism from accent composition (which overlays components onto
/// one base). It is expressed as a multi-line construct (`+(` open / `+|` continue / `+)` close)
/// and occupies one codepoint; each piece is itself an ordinary [`Entry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlyphSpec {
    /// One composed glyph (base + overlaid components, possibly width-varied).
    Single(Entry),
    /// A built-up ligature: pieces laid out left-to-right, each an ordinary [`Entry`].
    Ligature(Vec<Entry>),
}

/// Parse `charlist.txt` into a `codepoint → GlyphSpec` map.
///
/// Returns `Err` if a `startchar` directive is malformed or a `+` line is empty after
/// comment stripping.
pub fn parse_charlist(src: &str) -> Result<HashMap<u32, GlyphSpec>, String> {
    let mut map = HashMap::new();
    let mut codepoint: Option<u32> = None;
    // Pieces of the multi-line construct currently being read, plus its (single) codepoint.
    let mut construct: Option<(u32, Vec<Entry>)> = None;

    for (lineno, raw) in src.lines().enumerate() {
        // Strip inline `#` comments first — entries carry them.
        let line = match raw.find('#') {
            Some(i) => &raw[..i],
            None => raw,
        };
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }

        if let Some(rest) = line.strip_prefix("startchar") {
            let cp: u32 = rest
                .trim()
                .parse()
                .map_err(|_| format!("line {}: bad startchar {rest:?}", lineno + 1))?;
            codepoint = Some(cp);
            continue;
        }
        if let Some(rest) = line.strip_prefix("skipcodes") {
            // `skipcodes <n> [glyph]`: advance the codepoint by n (notdef padding for
            // Unicode-block alignment). The optional glyph field is always 0/absent.
            let n: u32 = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| format!("line {}: bad skipcodes {rest:?}", lineno + 1))?;
            let cp = codepoint
                .as_mut()
                .ok_or_else(|| format!("line {}: skipcodes before startchar", lineno + 1))?;
            *cp += n;
            continue;
        }
        if line.starts_with("font") {
            continue;
        }

        if let Some(rest) = line.strip_prefix('+') {
            let cp = codepoint
                .ok_or_else(|| format!("line {}: '+' entry before startchar", lineno + 1))?;
            let body = rest.trim();
            // Codepoints advance once per glyph *entry*, not per line. Most entries are a single
            // line, but a few glyphs are multi-line constructs (built-up ligatures): an opening
            // `+(` line, zero or more continuation `+|` lines, and a closing `+)` line — all one
            // glyph at one codepoint. Counting per line would over-advance and drift every
            // codepoint after the first construct (everything before it stays aligned, which is
            // why basic/ASCII text looked correct).
            // A piece body strips the leading directive char (`(`/`|`/`)`/`w`/`p`).
            let piece = |b: &str| {
                parse_entry(b[1..].trim())
                    .ok_or_else(|| format!("line {}: empty '+' construct piece", lineno + 1))
            };
            match body.split_whitespace().next() {
                Some("(") => {
                    // Opening line of a multi-line construct: one glyph at one codepoint. Start
                    // accumulating pieces; advance the codepoint exactly once, here.
                    construct = Some((cp, vec![piece(body)?]));
                    codepoint = Some(cp + 1);
                }
                Some("|") => {
                    // Continuation line — another piece of the current construct, no advance.
                    if let Some((_, pieces)) = construct.as_mut() {
                        pieces.push(piece(body)?);
                    }
                }
                Some(")") => {
                    // Closing line — final piece; finish the construct (no advance).
                    if let Some((ccp, mut pieces)) = construct.take() {
                        pieces.push(piece(body)?);
                        map.insert(ccp, GlyphSpec::Ligature(pieces));
                    }
                }
                Some(d @ ("w" | "p")) => {
                    // Width-variant directive: `w`/`p` qualifies the line like the leading `+`
                    // (it is NOT the base name). The glyph reference follows; advance once.
                    let width = if d == "w" { Width::Right } else { Width::Left };
                    let mut entry = parse_entry(body[1..].trim())
                        .ok_or_else(|| format!("line {}: empty '+{d}' entry", lineno + 1))?;
                    entry.width = width;
                    map.insert(cp, GlyphSpec::Single(entry));
                    codepoint = Some(cp + 1);
                }
                _ => {
                    let entry = parse_entry(body)
                        .ok_or_else(|| format!("line {}: empty '+' entry", lineno + 1))?;
                    map.insert(cp, GlyphSpec::Single(entry));
                    codepoint = Some(cp + 1);
                }
            }
            continue;
        }
        // Any other directive line is ignored (no codepoint advance).
    }
    Ok(map)
}

/// Parse one entry body (after the leading `+`) per the grammar.
fn parse_entry(body: &str) -> Option<Entry> {
    let mut tokens = body.split_whitespace();
    let base = GlyphRef::parse(tokens.next()?);
    let mut components: Vec<Component> = Vec::new();

    for tok in tokens {
        // A binding is `baseAnchor=componentAnchor` (non-empty left side). A leading `=` is the
        // `=` flip operator on a component name, not a binding — require the `=` past index 0.
        if let Some(eq) = tok.find('=').filter(|&i| i > 0) {
            // A `baseAnchor=componentAnchor` token binds the preceding component.
            // (If it appears with no preceding component, it is malformed; ignore it.)
            if let Some(last) = components.last_mut() {
                let base_anchor = tok[..eq].to_string();
                let comp_anchor = tok[eq + 1..].to_string();
                last.binding = Some((base_anchor, comp_anchor));
            }
        } else {
            components.push(Component {
                glyph: GlyphRef::parse(tok),
                binding: None,
            });
        }
    }
    Some(Entry {
        base,
        components,
        width: Width::Base,
    })
}
