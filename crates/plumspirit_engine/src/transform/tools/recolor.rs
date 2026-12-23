//! v1.4 Recolor (parity S24): Spiderweb 1.8.3's Recolour (`scripts/notes/recolour.py`, © 2026 Kanade Tachibana, MIT) on
//! the notes in scope — the notes keep their keys, starts and lengths; only which Subchannel (color) each one has
//! changes.
//!
//! * n01 **Shuffle** — the colors the notes already have go round them: Amount = how many notes get a new one, each
//!   picked among the track's colors by their Shares.
//! * n02 **Scatter** (Split: Scattered) — Amount of the notes torn off their
//!   color onto another one (never their own), by Shares.
//! * n03 **Clumps** (Split: Clumps) — the notes' box cut into color areas: Bands across the angle, Wedges round the
//!   center point or a Swirl; Shares are each area's size, Amount how rough their edges are.
//! * n04 **Stir** (`recolour.stir_from`: Turn, Twist, Squeeze, edges Escape / Wrap) — each note takes the color found
//!   where its place in the notes' box comes from when the colors are turned round the center point (Twist: more near
//!   it); the colors themselves are the notes' own.
//!
//! The first function switched on is the way (none: Shuffle). **Colors** sets how many each track uses — its own ones
//! first, then new Subchannels after its highest (0: its own only; Scatter and Clumps use at least 2). The dice come
//! from each note itself (start, end and key counted from the notes' first tick and lowest key, its color before) and
//! the seed, so the same notes always get the same colors (upstream `dice`). Per chord / per run: the notes of one
//! chord (one start) or one run (touching end to start on a key) share the first note's throw. Two notes on one key
//! sounding together never end up on one color (they would cut each other): the later one keeps its color then.

use super::super::param::*;
use super::super::registry::{BuildCtx, Family, FunctionSpec, ToolDef, ToolSpec};
use super::super::{Growth, Kernel, Output, Source, TransformError};
use super::boxed;
use std::collections::BTreeMap;

pub const RECOLOR: ToolDef = ToolDef { id: "recolor", spec, build };

const FUNCTIONS: &[(&str, &str, u16)] =
    &[("n01", "Shuffle", 110), ("n02", "Scatter", 120), ("n03", "Clumps", 130), ("n04", "Stir", 140)];

const BY: &[&str] = &["Per note", "Per chord", "Per run"];
const PATTERNS: &[&str] = &["Bands", "Swirl", "Wedges"];
/// Ripple's ways (upstream `RIPPLE_KINDS`).
const RIPPLE_KINDS: &[&str] = &["Sideways", "Up and down", "Rings"];
/// Where colors turned past the box come from (upstream `STIR_EDGES`' Escape and Wrap).
const STIR_EDGES: &[&str] = &["Escape (the edge's colors stretch in)", "Wrap (in from the other side)"];
/// v1.4 P48: the Stir area's shapes (upstream `STIR_AREAS` but Drawn).
const STIR_AREAS: &[&str] = &["Circle", "Square", "Diamond"];

/// v1.4 P48 (upstream `reach`, `area`, `hard`, `tilt`, `stretch`, `stretch_up`): the Stir works only inside an area
/// round its center point, fading to nothing at the area's edge (Hard edge: cut clean).
#[derive(Clone, Copy, Debug)]
struct StirArea {
    reach: f64,
    shape: usize,
    hard: bool,
    tilt: f64,
    stretch: f64,
    stretch_up: f64,
}

impl StirArea {
    /// `area_spot_q`: 0 in the area's middle, 1 on its outline and past it.
    fn q(&self, dx: f64, dy: f64) -> f64 {
        let r = self.reach / 200.0;
        let (mut x, mut y) = (dx / r, dy / r);
        if self.tilt != 0.0 {
            let (sa, ca) = self.tilt.to_radians().sin_cos();
            (x, y) = (x * ca + y * sa, y * ca - x * sa);
        }
        let (x, y) = (x / (self.stretch / 100.0), y / (self.stretch_up / 100.0));
        let d = match self.shape {
            1 => x.abs().max(y.abs()),
            2 => x.abs() + y.abs(),
            _ => x.hypot(y),
        };
        ((d * 1e9).round_ties_even() / 1e9).clamp(0.0, 1.0)
    }

    /// How much of the stir a spot at `q` gets.
    fn weight(&self, q: f64) -> f64 {
        if self.hard { f64::from(u8::from(q < 1.0)) } else { 1.0 - q * q * (3.0 - 2.0 * q) }
    }
}

/// Most colors a track may use (Subchannels).
const MOST_COLORS: i64 = 4096;

fn functions() -> Vec<FunctionSpec> {
    FUNCTIONS.iter().map(|&(id, name, order)| FunctionSpec { id, name, order }).collect()
}

fn spec() -> ToolSpec {
    let mut p = vec![
        int("colors", "Colors", 0, MOST_COLORS, 0),
        list("shares", "Shares (%)", 0, 1000, 64, &[]),
        float("amount", "Amount", 0.0, 100.0, 50.0, "%"),
        int("seed", "Seed", 0, 1 << 30, 1),
        choice("by", "Dice", BY, 0),
        flag("n01", "Shuffle", false),
        flag("n02", "Scatter", false),
        flag("n03", "Clumps", false),
        choice("n03.pattern", "Areas", PATTERNS, 0),
        float("n03.angle", "Angle", -360.0, 360.0, 0.0, "°"),
        int("n03.x", "Center x (%)", 0, 100, 50),
        int("n03.y", "Center y (%)", 0, 100, 50),
        float("n03.push_x", "Push across time", -10.0, 10.0, 0.0, ""),
        float("n03.push_y", "Push across keys", -10.0, 10.0, 0.0, ""),
        float("n03.tight", "Swirl tightness", 0.0, 50.0, 1.0, ""),
        flag("n04", "Stir", false),
        float("n04.turn", "Turn", -3600.0, 3600.0, 90.0, "°"),
        float("n04.twist", "Twist (turns)", -50.0, 50.0, 0.0, ""),
        int("n04.x", "Stir center x (%)", 0, 100, 50),
        int("n04.y", "Stir center y (%)", 0, 100, 50),
        choice("n04.edge", "Edges", STIR_EDGES, 0),
        flag("n04.squeeze", "Squeeze to the center", false),
        float("n04.reach", "Only inside an area (size)", 0.0, 1000.0, 0.0, "%"),
        choice("n04.area", "Area", STIR_AREAS, 0),
        flag("n04.hard", "Hard edge", false),
        float("n04.tilt", "Area angle", -360.0, 360.0, 0.0, "°"),
        float("n04.stretch", "Area width", 1.0, 1000.0, 100.0, "%"),
        float("n04.stretch_up", "Area height", 1.0, 1000.0, 100.0, "%"),
        float("n04.bulge", "Bulge", -1000.0, 1000.0, 0.0, "%"),
        int("n04.kaleido", "Kaleidoscope slices", 0, 32, 0),
        float("n04.kaleido_turn", "Kaleidoscope turn", -360.0, 360.0, 0.0, "°"),
        float("n04.ripple", "Ripple", -100.0, 100.0, 0.0, "%"),
        float("n04.ripple_len", "Ripple length", 0.5, 200.0, 10.0, "%"),
        choice("n04.ripple_kind", "Ripple way", RIPPLE_KINDS, 0),
        float("n04.wring", "Wring (turns)", -50.0, 50.0, 0.0, ""),
        float("n04.wring_angle", "Wring line", -360.0, 360.0, 0.0, "°"),
        float("n04.polar", "Straight to round", 0.0, 100.0, 0.0, "%"),
    ];
    with_help(&mut p, HELP);
    ToolSpec {
        id: "recolor",
        name: "Recolor",
        family: Family::Editor,
        summary: "The notes keep their keys and times; their Subchannel colors are shuffled, scattered or cut into clumps (Spiderweb's Recolor).",
        params: p,
        advanced: Vec::new(),
        functions: functions(),
        needs_selection: false,
        context: false,
    }
}

const HELP: &[(&str, &str)] = &[
    (
        "colors",
        "How many colors each track uses: its own first, then new Subchannels after its highest. 0: its own only (Scatter and Clumps use at least 2).",
    ),
    (
        "shares",
        "How likely each color is, by its place among the track's colors (missing ones: the average). Clumps: each area's size.",
    ),
    ("amount", "Shuffle and Scatter: how many notes get another color. Clumps: how rough the areas' edges are."),
    ("seed", "Another seed throws other dice; the same notes and seed always give the same colors."),
    (
        "by",
        "Per chord: notes starting together share one throw. Per run: notes on a key touching end to start share one.",
    ),
    ("n01", "The colors the notes already have go round them; Amount says how many notes change."),
    ("n02", "Amount of the notes are torn off their color onto another one (never their own)."),
    ("n03", "The notes' box is cut into color areas: bands, a swirl or wedges round the center point."),
    ("n03.pattern", "Bands across the angle, a Swirl, or Wedges round the center point."),
    ("n03.angle", "Bands: their direction (0: upright, in time order). Wedges and Swirl: where they start."),
    ("n03.x", "The center point across the notes' time (percent of their box)."),
    ("n03.y", "The center point across the notes' keys (percent of their box)."),
    ("n03.push_x", "Bunches the areas toward the end (above 0) or the start (below 0)."),
    ("n03.push_y", "Bunches the areas toward the top (above 0) or the bottom (below 0)."),
    ("n03.tight", "How many turns the swirl makes from the center point to the edge."),
    ("n04", "The colors are turned round the center point; each note takes the color found where it comes from."),
    ("n04.turn", "How far the colors turn round the center point, in degrees."),
    ("n04.twist", "Extra turns, most near the center point and fewer toward the edge (a whirlpool)."),
    ("n04.x", "The stir's center across the notes' time (percent of their box)."),
    ("n04.y", "The stir's center across the notes' keys (percent of their box)."),
    ("n04.edge", "Colors turned past the box: Escape stretches the edge's colors in; Wrap brings the other side's in."),
    (
        "n04.bulge",
        "A lens round the stir's center: above 0 the middle's colors look bigger (+100 %: twice), below 0 smaller; the box's edge stays.",
    ),
    (
        "n04.kaleido",
        "The colors as a kaleidoscope of this many slices round the center (each other half-slice mirrored); 0 or 1: off.",
    ),
    ("n04.kaleido_turn", "Where the kaleidoscope's first slice starts, in degrees."),
    ("n04.ripple", "Waves through the colors: how far they shift (percent of the box)."),
    ("n04.ripple_len", "How long one wave is (percent of the box)."),
    ("n04.ripple_kind", "Sideways stripes wave, up and down, or rings out from the center."),
    (
        "n04.wring",
        "The colors wrung like a ribbon along a line through the center: the farther along, the more they turn.",
    ),
    ("n04.wring_angle", "The wring's line, in degrees."),
    ("n04.polar", "Straight stripes become rays and rings round the center (angle across, distance up)."),
    (
        "n04.reach",
        "Above 0: the Stir works only inside an area round its center point, this size (% of the notes' box), fading to nothing at its edge.",
    ),
    ("n04.area", "The area's shape: a circle, a square or a diamond."),
    ("n04.hard", "The area is cut clean at its edge instead of fading."),
    ("n04.tilt", "Turns the area's shape (degrees)."),
    ("n04.stretch", "The area's width in percent of its size."),
    ("n04.stretch_up", "The area's height in percent of its size."),
    (
        "n04.squeeze",
        "The center point's colors are taken to the middle of the box: squeezed on one side, stretched on the other.",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Shuffle,
    Scatter,
    Clumps,
    Stir,
}

#[derive(Clone, Debug)]
struct Recolor {
    way: Way,
    colors: i64,
    shares: Vec<i64>,
    amount: f64,
    seed: u64,
    by: usize,
    pattern: usize,
    angle: f64,
    center: (f64, f64),
    push: (f64, f64),
    tight: f64,
    stir: (f64, f64, (f64, f64), bool, bool),
    /// v1.4 P48: Only inside an area.
    area: Option<StirArea>,
    /// Bulge %, kaleidoscope (slices, turn °), ripple (%, length %, way), wring (turns, angle °), polar %.
    bends: Bends,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Bends {
    bulge: f64,
    kaleido: (u32, f64),
    ripple: (f64, f64, usize),
    wring: (f64, f64),
    polar: f64,
}

fn build(p: &Params, _: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let way = if p.flag("n01") {
        Way::Shuffle
    } else if p.flag("n02") {
        Way::Scatter
    } else if p.flag("n03") {
        Way::Clumps
    } else if p.flag("n04") {
        Way::Stir
    } else {
        Way::Shuffle
    };
    boxed(Recolor {
        way,
        colors: p.int("colors").clamp(0, MOST_COLORS),
        shares: p.list("shares"),
        amount: p.float("amount").clamp(0.0, 100.0) / 100.0,
        seed: p.int("seed").max(0) as u64,
        by: p.choice("by").min(2),
        pattern: p.choice("n03.pattern").min(2),
        angle: p.float("n03.angle").clamp(-360.0, 360.0),
        center: (p.int("n03.x").clamp(0, 100) as f64 / 100.0, p.int("n03.y").clamp(0, 100) as f64 / 100.0),
        push: (p.float("n03.push_x").clamp(-10.0, 10.0), p.float("n03.push_y").clamp(-10.0, 10.0)),
        tight: p.float("n03.tight").clamp(0.0, 50.0),
        stir: (
            p.float("n04.turn").clamp(-3600.0, 3600.0),
            p.float("n04.twist").clamp(-50.0, 50.0),
            (p.int("n04.x").clamp(0, 100) as f64 / 100.0, p.int("n04.y").clamp(0, 100) as f64 / 100.0),
            p.choice("n04.edge") == 1,
            p.flag("n04.squeeze"),
        ),
        area: (p.float("n04.reach") > 0.0).then(|| StirArea {
            reach: p.float("n04.reach").clamp(0.01, 1000.0),
            shape: p.choice("n04.area").min(2),
            hard: p.flag("n04.hard"),
            tilt: p.float("n04.tilt").clamp(-360.0, 360.0),
            stretch: p.float("n04.stretch").clamp(1.0, 1000.0),
            stretch_up: p.float("n04.stretch_up").clamp(1.0, 1000.0),
        }),
        bends: Bends {
            bulge: p.float("n04.bulge").clamp(-1000.0, 1000.0),
            kaleido: (p.int("n04.kaleido").clamp(0, 32) as u32, p.float("n04.kaleido_turn").clamp(-360.0, 360.0)),
            ripple: (
                p.float("n04.ripple").clamp(-100.0, 100.0),
                p.float("n04.ripple_len").clamp(0.5, 200.0),
                p.choice("n04.ripple_kind").min(2),
            ),
            wring: (p.float("n04.wring").clamp(-50.0, 50.0), p.float("n04.wring_angle").clamp(-360.0, 360.0)),
            polar: p.float("n04.polar").clamp(0.0, 100.0),
        },
    })
}

/// splitmix64 (upstream `_mixed`).
fn mixed(x: u64) -> u64 {
    let mut x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// One throw 0 ≤ u < 1 per note (upstream `dice`): from the note counted from
/// the corner, its color before and the seed.
fn dice(start: i64, end: i64, key: i64, low: u32, seed: u64, salt: u64) -> f64 {
    let mut x = seed.wrapping_mul(2).wrapping_add(salt);
    for c in [start as u64, end as u64, key as u64, u64::from(low)] {
        x ^= c;
        x = mixed(x);
    }
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// The chances of `n` colors (shares by place, missing ones the average).
fn weights(n: usize, shares: &[i64]) -> Vec<f64> {
    let avg = if shares.is_empty() { 1.0 } else { shares.iter().sum::<i64>() as f64 / shares.len() as f64 };
    let mut w: Vec<f64> = (0..n).map(|i| shares.get(i).map_or(avg, |&s| s as f64).max(0.0)).collect();
    let sum: f64 = w.iter().sum();
    if sum <= 0.0 {
        w = vec![1.0; n];
    }
    let sum: f64 = w.iter().sum();
    w.iter().map(|v| v / sum).collect()
}

/// The place a throw `u` lands on (upstream `picked`).
fn picked(w: &[f64], u: f64) -> usize {
    let mut acc = 0.0;
    for (i, &x) in w.iter().enumerate() {
        acc += x;
        if u < acc {
            return i;
        }
    }
    w.len().saturating_sub(1)
}

/// A smooth bumpy value 0–1 over the box (upstream `_noise`).
fn noise(x: f64, y: f64, seed: u64, cells: u64) -> f64 {
    let (gx, gy) = (x * cells as f64, y * cells as f64);
    let (ix, iy) = (gx.floor(), gy.floor());
    let (mut fx, mut fy) = (gx - ix, gy - iy);
    fx = fx * fx * (3.0 - 2.0 * fx);
    fy = fy * fy * (3.0 - 2.0 * fy);
    let at = |a: u64, b: u64| -> f64 {
        let v = mixed(mixed(seed.wrapping_mul(2).wrapping_add(7) ^ a) ^ b);
        (v >> 11) as f64 / (1u64 << 53) as f64
    };
    let (ix, iy) = ((ix.max(0.0) as u64).min(cells), (iy.max(0.0) as u64).min(cells));
    let top = at(ix, iy + 1) * (1.0 - fx) + at(ix + 1, iy + 1) * fx;
    let bottom = at(ix, iy) * (1.0 - fx) + at(ix + 1, iy) * fx;
    bottom * (1.0 - fy) + top * fy
}

impl Recolor {
    /// Stir: where a spot `(x, y)` of the box takes its color from (upstream `stir_from`: turned back round the center
    /// by Turn + Twist, the edges, then Squeeze).
    fn stirred(&self, x: f64, y: f64) -> (f64, f64) {
        let (turn, twist, (cx, cy), wrap, squeeze) = self.stir;
        let b = self.bends;
        let (mut x, mut y) = (x, y);
        // Bulge (upstream `bulged`): a lens inside the oval touching the box's sides round the center.
        if b.bulge != 0.0 {
            let m = 1.0 + b.bulge.abs() / 100.0;
            let m = if b.bulge > 0.0 { m } else { 1.0 / m };
            let (dx, dy) = (x - cx, y - cy);
            let q = (if dx > 0.0 { dx / (1.0 - cx).max(1e-12) } else { -dx / cx.max(1e-12) }).hypot(if dy > 0.0 {
                dy / (1.0 - cy).max(1e-12)
            } else {
                -dy / cy.max(1e-12)
            });
            if q < 1.0 && q > 1e-12 {
                let g = 1.0 / (m - (m - 1.0) * q);
                x = cx + dx * g;
                y = cy + dy * g;
            }
        }
        // (where the note is seen: the area's fade is measured there,
        // before the bends send spots far)
        let seen = (x - cx, y - cy);
        // The bends (upstream `bent`): Kaleidoscope, Ripple, Wring, Straight to round, each round the center.
        let far = [(0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (1.0, 1.0)]
            .iter()
            .map(|&(xx, yy): &(f64, f64)| (xx - cx).hypot(yy - cy))
            .fold(0.0, f64::max)
            .max(1e-12);
        if b.kaleido.0 >= 2 {
            let (xx, yy) = (x - cx, y - cy);
            let t = b.kaleido.1.to_radians();
            let wedge = std::f64::consts::TAU / f64::from(b.kaleido.0);
            let mut a = (yy.atan2(xx) - t).rem_euclid(wedge);
            if a > wedge / 2.0 {
                a = wedge - a;
            }
            let a = a + t;
            let r = xx.hypot(yy);
            x = cx + r * a.cos();
            y = cy + r * a.sin();
        }
        if b.ripple.0 != 0.0 {
            let (mut xx, mut yy) = (x - cx, y - cy);
            let (h, l) = (b.ripple.0 / 100.0, b.ripple.1 / 100.0);
            match b.ripple.2 {
                0 => xx += h * (std::f64::consts::TAU * yy / l).sin(),
                1 => yy += h * (std::f64::consts::TAU * xx / l).sin(),
                _ => {
                    let r = xx.hypot(yy);
                    if r > 1e-12 {
                        let g = (r + h * (std::f64::consts::TAU * r / l).sin()) / r;
                        xx *= g;
                        yy *= g;
                    }
                }
            }
            x = cx + xx;
            y = cy + yy;
        }
        if b.wring.0 != 0.0 {
            let (xx, yy) = (x - cx, y - cy);
            let a = b.wring.1.to_radians();
            let (sa, ca) = a.sin_cos();
            let (u, v) = (xx * ca + yy * sa, yy * ca - xx * sa);
            let phi = std::f64::consts::TAU * b.wring.0 * u / far;
            let (u, v) = (u + v * phi.sin(), v * phi.cos());
            x = cx + u * ca - v * sa;
            y = cy + u * sa + v * ca;
        }
        if b.polar > 0.0 {
            let (xx, yy) = (x - cx, y - cy);
            let across = (yy.atan2(xx) + std::f64::consts::PI) / std::f64::consts::TAU;
            let up = xx.hypot(yy) / far;
            let f = b.polar / 100.0;
            x += (across - x) * f;
            y += (up - y) * f;
        }
        let (dx, dy) = (x - cx, y - cy);
        let mut t = turn / 360.0;
        let w = self.area.map(|a| {
            let q = a.q(seen.0, seen.1);
            (a.weight(q), q)
        });
        if let Some((w, q)) = w {
            // (inside the area: Turn fades to its edge, Twist winds out to it)
            t *= w;
            t += twist * q.sqrt() * w;
        } else if twist != 0.0 {
            let far = [(0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (1.0, 1.0)]
                .iter()
                .map(|&(xx, yy): &(f64, f64)| (xx - cx).hypot(yy - cy))
                .fold(0.0, f64::max);
            t += twist * (dx.hypot(dy) / far.max(1e-12)).sqrt();
        }
        let a = -std::f64::consts::TAU * t;
        let (sa, ca) = a.sin_cos();
        let (mut x, mut y) = (cx + dx * ca - dy * sa, cy + dx * sa + dy * ca);
        if wrap {
            let out = |v: f64| !(-1e-9..=1.0 + 1e-9).contains(&v);
            if out(x) {
                x = x.rem_euclid(1.0);
            }
            if out(y) {
                y = y.rem_euclid(1.0);
            }
        }
        let (mut x, mut y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        if squeeze {
            let sx = if x < cx { 0.5 * x / cx.max(1e-12) } else { 0.5 + 0.5 * (x - cx) / (1.0 - cx).max(1e-12) };
            let sy = if y < cy { 0.5 * y / cy.max(1e-12) } else { 0.5 + 0.5 * (y - cy) / (1.0 - cy).max(1e-12) };
            // (the squeeze fades with the area too: outside it nothing moves)
            let k = w.map_or(1.0, |(w, _)| w);
            x += (sx - x) * k;
            y += (sy - y) * k;
        }
        (x, y)
    }

    /// Clumps: where a note's middle lands, 0 ≤ place < 1 across the color
    /// areas (upstream `areas`); `x`, `y` in the box (0–1).
    fn place(&self, x: f64, y: f64, u: f64, n: usize) -> f64 {
        let (gx, gy) = (2f64.powf(self.push.0 / 2.0), 2f64.powf(self.push.1 / 2.0));
        let (x, cx) = (x.clamp(0.0, 1.0).powf(gx), self.center.0.powf(gx));
        let (y, cy) = (y.clamp(0.0, 1.0).powf(gy), self.center.1.powf(gy));
        let turn = self.angle / 360.0;
        let (dx, dy) = (x - cx, y - cy);
        let mut place = if self.pattern == 0 {
            let a = turn * std::f64::consts::TAU;
            let r = |v: f64| (v * 1e12).round() / 1e12;
            let (ca, sa) = (r(a.cos()), r(a.sin()));
            let q = dx * ca + dy * sa;
            let ends: Vec<f64> = [(0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (1.0, 1.0)]
                .iter()
                .map(|&(xx, yy): &(f64, f64)| (xx - cx) * ca + (yy - cy) * sa)
                .collect();
            let lo = ends.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = ends.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            (q - lo) / (hi - lo).max(1e-12)
        } else {
            let mut p = dy.atan2(dx) / std::f64::consts::TAU - turn;
            if self.pattern == 1 {
                let far = [(0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (1.0, 1.0)]
                    .iter()
                    .map(|&(xx, yy): &(f64, f64)| (xx - cx).hypot(yy - cy))
                    .fold(0.0, f64::max);
                p += self.tight * (dx.hypot(dy) / far.max(1e-12)).sqrt();
            }
            p
        };
        if self.amount > 0.0 {
            let wobble = 0.65 * noise(x, y, self.seed, 6) + 0.35 * noise(x, y, self.seed + 1, 17);
            place += self.amount / n as f64 * (2.2 * (wobble - 0.5) + 0.4 * (u - 0.5));
        }
        if self.pattern == 0 { place.clamp(0.0, 1.0 - f64::EPSILON) } else { place.rem_euclid(1.0) }
    }
}

impl Kernel for Recolor {
    fn growth(&self) -> Growth {
        Growth::Map
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let notes = &src.notes;
        let n = notes.len();
        let mut new: Vec<u32> = notes.iter().map(|t| t.sub).collect();
        if n > 0 {
            // The corner: the notes' first tick and lowest key.
            let t0 = notes.iter().map(|t| t.start).min().unwrap_or(0);
            let t1 = notes.iter().map(|t| t.start.saturating_add(t.dur.max(1))).max().unwrap_or(1);
            let k0 = notes.iter().map(|t| t.pitch).min().unwrap_or(0);
            let k1 = notes.iter().map(|t| t.pitch).max().unwrap_or(0);
            // Each note's group leader (per chord / per run).
            let lead = leaders(notes, self.by);
            // Per track: its palette.
            let mut own: BTreeMap<u16, Vec<u32>> = BTreeMap::new();
            for t in notes.iter() {
                own.entry(t.track).or_default().push(t.sub);
            }
            let split = matches!(self.way, Way::Scatter | Way::Clumps);
            // Stir: the colors before, per track (each note takes a color of
            // its own track).
            let before: BTreeMap<u16, super::liquify::Colors> = if self.way == Way::Stir {
                let tracks: std::collections::BTreeSet<u16> = notes.iter().map(|t| t.track).collect();
                tracks
                    .into_iter()
                    .map(|tr| (tr, super::liquify::Colors::of(notes.iter().filter(move |t| t.track == tr))))
                    .collect()
            } else {
                BTreeMap::new()
            };
            let pal: BTreeMap<u16, Vec<u32>> = own
                .into_iter()
                .map(|(tr, mut v)| {
                    v.sort_unstable();
                    v.dedup();
                    let want = if self.colors > 0 {
                        self.colors as usize
                    } else if split {
                        2
                    } else {
                        v.len()
                    };
                    let mut next = v.last().map_or(0, |&s| s + 1);
                    while v.len() < want && next <= 4095 {
                        v.push(next);
                        next += 1;
                    }
                    (tr, v)
                })
                .collect();
            let throw = |i: usize, salt: u64| {
                let t = &notes[lead[i]];
                dice(
                    t.start as i64 - t0 as i64,
                    t.start.saturating_add(t.dur) as i64 - t0 as i64,
                    i64::from(t.pitch) - i64::from(k0),
                    t.sub,
                    self.seed,
                    salt,
                )
            };
            for (i, t) in notes.iter().enumerate() {
                if self.way == Way::Stir {
                    let x = (t.start as f64 + t.dur as f64 / 2.0 - t0 as f64) / (t1 - t0).max(1) as f64;
                    let y = if k1 > k0 { f64::from(t.pitch - k0) / f64::from(k1 - k0) } else { 0.5 };
                    let (sx, sy) = self.stirred(x, y);
                    let tick = t0 as f64 + sx * (t1 - t0).max(1) as f64;
                    let key = f64::from(k0) + sy * f64::from(k1 - k0);
                    new[i] = before[&t.track].at(tick, key);
                    continue;
                }
                let p = &pal[&t.track];
                if p.len() < 2 {
                    continue;
                }
                let w = weights(p.len(), &self.shares);
                match self.way {
                    Way::Shuffle => {
                        if throw(i, 0) < self.amount {
                            new[i] = p[picked(&w, throw(i, 1))];
                        }
                    }
                    Way::Scatter => {
                        if throw(i, 0) < self.amount {
                            // Never its own color: the others keep their
                            // chances to each other (upstream `torn`).
                            let mine = p.iter().position(|&s| s == t.sub);
                            let wo = mine.map_or(0.0, |m| w[m]);
                            if 1.0 - wo > 1e-9 {
                                let mut v = throw(i, 1) * (1.0 - wo);
                                if let Some(m) = mine {
                                    let before: f64 = w[..m].iter().sum();
                                    if v >= before {
                                        v += wo;
                                    }
                                }
                                let got = p[picked(&w, v.min(1.0 - f64::EPSILON))];
                                if got != t.sub {
                                    new[i] = got;
                                }
                            }
                        }
                    }
                    Way::Stir => {}
                    Way::Clumps => {
                        let x = (t.start as f64 + t.dur as f64 / 2.0 - t0 as f64) / (t1 - t0).max(1) as f64;
                        let y = if k1 > k0 { f64::from(t.pitch - k0) / f64::from(k1 - k0) } else { 0.5 };
                        let place = self.place(x, y, throw(i, 1), p.len());
                        new[i] = p[picked(&w, place)];
                    }
                }
            }
            keep_apart(notes, &mut new);
        }
        for (i, t) in notes.iter().enumerate() {
            let mut c = *t;
            c.sub = new[i];
            if !out.emit(i128::from(t.start), i128::from(t.dur), i64::from(t.pitch), i64::from(t.vel), &c) {
                break;
            }
        }
        out.check()
    }
}

/// Each note's group's first note: per note itself, per chord the lowest note starting at its start, per run the first
/// note of its chain on its key (each starting where the one before ends) — upstream `leaders`.
fn leaders(notes: &[super::super::TNote], by: usize) -> Vec<usize> {
    let n = notes.len();
    let mut lead: Vec<usize> = (0..n).collect();
    match by {
        1 => {
            let mut first: BTreeMap<(u16, u64), (u8, usize)> = BTreeMap::new();
            for (i, t) in notes.iter().enumerate() {
                let e = first.entry((t.track, t.start)).or_insert((t.pitch, i));
                if t.pitch < e.0 {
                    *e = (t.pitch, i);
                }
            }
            for (i, t) in notes.iter().enumerate() {
                lead[i] = first[&(t.track, t.start)].1;
            }
        }
        2 => {
            // A note whose start is another's end on its key follows it.
            let mut ends: BTreeMap<(u16, u8, u64), usize> = BTreeMap::new();
            for (i, t) in notes.iter().enumerate() {
                ends.entry((t.track, t.pitch, t.start.saturating_add(t.dur))).or_insert(i);
            }
            for (i, t) in notes.iter().enumerate() {
                if let Some(&j) = ends.get(&(t.track, t.pitch, t.start))
                    && notes[j].start < t.start
                {
                    lead[i] = j;
                }
            }
            loop {
                let next: Vec<usize> = lead.iter().map(|&l| lead[l]).collect();
                if next == lead {
                    break;
                }
                lead = next;
            }
        }
        _ => {}
    }
    lead
}

/// Two notes on one key of one track sounding together that had different
/// colors never end up on one: the later one keeps its color.
fn keep_apart(notes: &[super::super::TNote], new: &mut [u32]) {
    let mut by: BTreeMap<(u16, u8), Vec<usize>> = BTreeMap::new();
    for (i, t) in notes.iter().enumerate() {
        by.entry((t.track, t.pitch)).or_default().push(i);
    }
    for (_, mut v) in by {
        if v.len() < 2 {
            continue;
        }
        v.sort_by_key(|&i| (notes[i].start, i));
        // The notes still sounding, by end.
        let mut live: Vec<usize> = Vec::new();
        for &i in &v {
            let s = notes[i].start;
            live.retain(|&j| notes[j].start.saturating_add(notes[j].dur.max(1)) > s);
            if live.iter().any(|&j| new[j] == new[i] && notes[j].sub != notes[i].sub) {
                new[i] = notes[i].sub;
            }
            live.push(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_fill_missing_shares_with_the_average_and_never_pick_a_zero() {
        let w = weights(3, &[50, 0]);
        assert!((w[0] - 50.0 / 75.0).abs() < 1e-12);
        assert_eq!(w[1], 0.0);
        assert!((w[2] - 25.0 / 75.0).abs() < 1e-12);
        for k in 0..100 {
            assert_ne!(picked(&w, k as f64 / 100.0), 1);
        }
    }

    #[test]
    fn the_same_note_and_seed_throw_the_same_dice() {
        assert_eq!(dice(0, 480, 3, 1, 7, 0), dice(0, 480, 3, 1, 7, 0));
        assert_ne!(dice(0, 480, 3, 1, 7, 0), dice(0, 480, 3, 1, 8, 0));
        let u = dice(10, 20, 30, 0, 1, 1);
        assert!((0.0..1.0).contains(&u));
    }
}
