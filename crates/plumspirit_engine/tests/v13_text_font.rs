//! V13-TEXT-FONT: Text MIDI Art in an installed font. The app reads the font files; here a small made-up outline font
//! stands in for one, so the engine's part (outlines scaled to the letter height, nonzero filling, kerning, the
//! substitution and its message, determinism) is checked exactly.

mod v12_support;
use plumspirit_engine::spiderweb::paths::P;
use plumspirit_engine::spiderweb::text::FontSource;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::generator::text::{self as gt, BUILT_IN_FONT, FONT_NAME_CAP, GlyphSet, TextFonts};
use plumspirit_engine::transform::param::{ParamKind, ParamValue};
use plumspirit_engine::transform::registry::BuildCtx;
use plumspirit_engine::transform::run::collect_in;
use plumspirit_engine::transform::{Ctx, Limits, TrackScope, run_kernel, tool};
use std::collections::BTreeSet;
use std::sync::{Arc, Once};
use v12_support::*;

const ID: &str = "gen.text";
const S: u64 = 60;

/// A closed straight-sided contour as cubic pieces (em units).
fn poly(pts: &[(f64, f64)]) -> Vec<P> {
    let mut out = vec![[pts[0].0, pts[0].1]];
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        out.push([a.0 + (b.0 - a.0) / 3.0, a.1 + (b.1 - a.1) / 3.0]);
        out.push([a.0 + 2.0 * (b.0 - a.0) / 3.0, a.1 + 2.0 * (b.1 - a.1) / 3.0]);
        out.push([b.0, b.1]);
    }
    out
}

/// Counter-clockwise rectangle (clockwise when `hole`).
fn rect(x0: f64, y0: f64, x1: f64, y1: f64, hole: bool) -> Vec<P> {
    let ccw = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    if hole {
        let mut v = ccw.to_vec();
        v.reverse();
        poly(&v)
    } else {
        poly(&ccw)
    }
}

/// "Boxy": capitals 0.7 em high. I a bar, O a ring (outer anticlockwise, hole clockwise), X two overlapping bars wound
/// the same way, anything else a box; I-O kerned by -0.1 em.
struct Boxy {
    kern: bool,
}

impl FontSource for Boxy {
    fn glyph(&self, ch: char) -> (f64, Vec<Vec<P>>) {
        match ch {
            ' ' => (0.25, vec![]),
            'I' => (0.3, vec![rect(0.1, 0.0, 0.2, 0.7, false)]),
            'O' => (0.7, vec![rect(0.05, 0.0, 0.65, 0.7, false), rect(0.2, 0.15, 0.5, 0.55, true)]),
            'X' => (0.7, vec![rect(0.05, 0.3, 0.65, 0.4, false), rect(0.3, 0.0, 0.4, 0.7, false)]),
            _ => (0.5, vec![rect(0.05, 0.0, 0.45, 0.7, false)]),
        }
    }
    fn kerning(&self, a: char, b: char) -> f64 {
        if self.kern && a == 'I' && b == 'O' { -0.1 } else { 0.0 }
    }
    fn line_height(&self) -> f64 {
        1.2
    }
    fn cap(&self) -> f64 {
        0.7
    }
}

/// Knows one family, "Boxy" (any case).
struct Fonts;
impl TextFonts for Fonts {
    fn open(&self, family: &str) -> Option<Box<dyn FontSource>> {
        family.eq_ignore_ascii_case("boxy").then(|| Box::new(Boxy { kern: true }) as Box<dyn FontSource>)
    }
}

fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| gt::set_text_fonts(Some(Arc::new(Fonts))));
}

/// (notes, the run's message).
fn go_msg(set: &[(&str, ParamValue)]) -> (Notes, Option<String>) {
    install();
    let mut all = vec![("gen.length", int(15_360)), ("gen.step", ch(6))];
    all.extend(set.iter().cloned());
    let ps = values(ID, &all);
    let d = doc(&[]);
    let t = tool(ID).unwrap();
    let sc = [TrackScope { index: 0, all: false, content: None }];
    let ctx = Ctx::simple(960);
    let src = collect_in(t, &d, &sc, &ps, 1 << 24, Some(&ctx)).unwrap();
    let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
    let k = t.kernel(&ps, &b).unwrap();
    let r = run_kernel(k.as_ref(), &src, t.boundary(&ps), &Limits::preview(Some(1 << 30)), None).unwrap();
    let mut v: Notes = r.notes.iter().map(|n| (n.start, n.dur, n.pitch, n.vel, n.sub, n.group)).collect();
    v.sort_unstable();
    (v, r.message)
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    go_msg(set).0
}

fn cells(n: &Notes) -> BTreeSet<(u64, u8)> {
    n.iter().flat_map(|x| (x.0 / S..(x.0 + x.1).div_ceil(S)).map(move |c| (c, x.2))).collect()
}

fn at(p: &gt::Preview, col: usize, row: usize) -> bool {
    p.cells[row * p.cols + col]
}

#[test]
fn the_font_setting_is_a_family_name_that_defaults_to_the_built_in_font() {
    let def = definition::find(ID).unwrap();
    let specs = def.specs();
    let s = specs.iter().find(|s| s.key == "text.font").unwrap();
    assert!(matches!(s.kind, ParamKind::Text { max_len, .. } if max_len == FONT_NAME_CAP));
    assert_eq!(s.default, ParamValue::Text(String::new()));
    assert!(!s.help.is_empty());
    assert_eq!(gt::font_family(""), None);
    assert_eq!(gt::font_family(" PlumSpirit Line "), None);
    assert_eq!(gt::font_family(BUILT_IN_FONT), None);
    assert_eq!(gt::font_family(" Arial "), Some("Arial"));
}

#[test]
fn an_installed_font_is_drawn_filled_and_keeps_its_holes() {
    let p = gt::preview("O", GlyphSet::from_source("Boxy", &Boxy { kern: false }, "O"), 48, 1000).unwrap();
    // 6 units a capital, 48 rows: 8 rows a unit, 68.57 cells an em.
    let per_em = 48.0 / 6.0 * 6.0 / 0.7;
    assert!((p.rows as f64 - 0.7 * per_em).abs() < 12.0, "{} rows", p.rows);
    let filled = p.cells.iter().filter(|c| **c).count() as f64;
    let ring = (0.6 * 0.7 - 0.3 * 0.4) * per_em * per_em;
    assert!(filled > ring * 0.97 && filled < ring * 1.2, "{filled} vs {ring}");
    // The hole's middle is empty; the ring's left side is drawn.
    let (cx, cy) = (p.cols / 2, p.rows / 2);
    assert!(!at(&p, cx, cy));
    let left = (0..p.cols).find(|&c| at(&p, c, cy)).unwrap();
    assert!(at(&p, left + 3, cy) && !at(&p, left + 14, cy));
}

#[test]
fn overlapping_outlines_wound_the_same_way_fill_their_overlap() {
    let p = gt::preview("X", GlyphSet::from_source("Boxy", &Boxy { kern: false }, "X"), 48, 1000).unwrap();
    // The centre of the cross is covered twice: still filled.
    let row = (0..p.rows).max_by_key(|&r| (0..p.cols).filter(|&c| at(&p, c, r)).count()).unwrap();
    let span: Vec<usize> = (0..p.cols).filter(|&c| at(&p, c, row)).collect();
    assert_eq!(span.len(), span.last().unwrap() - span[0] + 1, "a gap in {span:?}");
}

#[test]
fn kerning_moves_the_pair_together() {
    let width = |kern: bool| {
        let f = Boxy { kern };
        gt::preview("IO", GlyphSet::from_source("Boxy", &f, "IO"), 48, 1000).unwrap().cols as f64
    };
    let d = width(false) - width(true);
    // 0.1 em = 6.9 cells.
    assert!((d - 6.86).abs() <= 1.5, "{d}");
}

#[test]
fn the_tool_draws_the_installed_font() {
    let base = go(&[("text.text", text("OX"))]);
    let (boxy, msg) = go_msg(&[("text.text", text("OX")), ("text.font", text("Boxy"))]);
    assert_eq!(msg, None);
    assert!(!boxy.is_empty() && boxy != base);
    assert_eq!(boxy, go(&[("text.text", text("OX")), ("text.font", text("boxy"))]));
    assert!(boxy.iter().all(|n| (48..=84).contains(&n.2) && n.0 + n.1 <= 15_360));
    // Filled shapes: Filled Glyph Raster changes nothing; the outline is
    // the filled area's edge; the skeleton is drawn alone.
    let f = |extra: &[(&'static str, ParamValue)]| {
        let mut set = vec![("text.text", text("OX")), ("text.font", text("Boxy"))];
        set.extend(extra.iter().cloned());
        cells(&go(&set))
    };
    let filled = f(&[]);
    assert_eq!(f(&[("c02_filled", on())]), filled);
    let edge = f(&[("c01_outline", on())]);
    assert!(edge.is_subset(&filled) && edge.len() < filled.len() / 2, "{} {}", edge.len(), filled.len());
    let skel = f(&[("c03_skeleton", on())]);
    assert!(!skel.is_empty() && skel.len() < filled.len());
    // Decorations stay pen strokes.
    let under = f(&[("c06_under_over", on())]);
    assert!(under.len() > filled.len());
    // Copies: the front copy wins where they overlap.
    let layered = go(&[
        ("text.text", text("O")),
        ("text.font", text("Boxy")),
        ("text.fit", ch(2)),
        ("text.rows", int(24)),
        ("c17_layers", on()),
        ("c17_layers.dx", fl(1.0)),
        ("c17_layers.dy", fl(0.0)),
    ]);
    // (velocity fades per copy; the one-Subchannel track keeps one sub)
    let vels: BTreeSet<u8> = layered.iter().map(|n| n.3).collect();
    assert!(vels.len() >= 2, "{vels:?}");
    let front = layered.iter().map(|n| n.3).max().unwrap();
    // Every cell of the single copy is drawn by the front copy (full velocity).
    // (letter height fixed and copies offset only to the right: the same grid)
    let single = cells(&go(&[
        ("text.text", text("O")),
        ("text.font", text("Boxy")),
        ("text.fit", ch(2)),
        ("text.rows", int(24)),
    ]));
    let front_cells = cells(&layered.iter().filter(|n| n.3 == front).cloned().collect());
    assert!(single.is_subset(&front_cells), "{} of {}", single.difference(&front_cells).count(), single.len());
}

#[test]
fn a_font_that_is_not_installed_is_drawn_with_the_built_in_font_and_said() {
    let base = go(&[("text.text", text("Hi"))]);
    let (notes, msg) = go_msg(&[("text.text", text("Hi")), ("text.font", text("Nope Sans"))]);
    assert_eq!(notes, base);
    let m = msg.unwrap();
    assert!(m.contains("Nope Sans") && m.contains("not installed") && m.contains(BUILT_IN_FONT), "{m}");
    // The built-in font is never "substituted".
    assert_eq!(go_msg(&[("text.text", text("Hi")), ("text.font", text(""))]).1, None);
}

#[test]
fn previews_are_deterministic_and_bounded() {
    let a = gt::preview("Hi there", GlyphSet::built_in(), 24, 60).unwrap();
    assert_eq!(a, gt::preview("Hi there", GlyphSet::built_in(), 24, 60).unwrap());
    assert!(a.cols <= 60 && a.rows > 20 && a.cells.iter().any(|c| *c));
    let e = gt::preview("   ", GlyphSet::built_in(), 24, 60).unwrap();
    assert_eq!((e.cols, e.rows), (0, 0));
    // Resolving without the family installed says why.
    install();
    let g = GlyphSet::resolve("Nope Sans", "Hi");
    assert!(!g.outline() && g.substituted.is_some());
    let g = GlyphSet::resolve("BOXY", "Hi");
    assert!(g.outline() && g.substituted.is_none() && g.family.as_deref() == Some("BOXY"));
}
