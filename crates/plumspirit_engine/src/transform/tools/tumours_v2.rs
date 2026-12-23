//! Tumours V2 — Line / Curve Growth (v1.2 contract §020, `tumours_v2`; Iterations): bumps grown **along the selected
//! line**, distinct from the area Tumours (`tumours`, c01 – c25), on the pinned upstream algorithm — Spiderweb's
//! `tumour.py` as ported in [`crate::spiderweb::tumour`] (Kanade Tachibana, MIT; the idea credited there to Mapping
//! Tools by OliBomby). With the same settings the grown path is exactly Spiderweb's.
//!
//! Each track slot's selected notes make a path (beats × keys): through the notes' starts (the mean key of notes
//! starting together) and the last note's end, or through every note's start and end. The path grows bumps (triangles
//! by default: Size keys high, Length beats long, one every Distance beats, alternating sides, the aspect Beats Per
//! Key) and is drawn back as notes on the Resolution grid with the generators' pen (a horizontal run is one note, a
//! slope a staircase), the line's velocity and Subchannel. Keep keeps the selected line as it is.
//!
//! Functions (ids `n01` – `n21`), applied in this order:
//!
//! * the path: n09 a custom contour (points in ‰ of the selection's box);
//! * the bumps (Spiderweb's settings): n01 shape family, n02 amplitude / slant / profile exponent, n03 spacing, range
//!   and fit, n04 a length envelope, n05 side policy, n06 mirrored normals and wrap along the curve, n07 rotation
//!   (start → end), n08 easing at both ends, n12 a size curve and n19 a key-aware size taper (multiplied into
//!   Spiderweb's size graph), n13 a distance curve, n16 the collision policy (bumps never longer than their spacing, or
//!   spaced as long as they are);
//! * PlumSpirit's extensions of the port (inert when absent): n10 a bump profile from a formula h(u), n11 a motif of
//!   heights, n14 an apex asymmetry curve, n15 seeded height / length jitter;
//! * growth: n18 recursion (the grown outline grows smaller bumps), n17 layered copies (smaller bumps, each its own
//!   Subchannel step), n21 stages (the bumps growing from a share to full, one stage after another in time; every stage
//!   or only the last);
//! * notes: n20 Subchannels stepping along the line or by layer / stage.

use super::super::generator::COUNT_CAP;
use super::super::generator::pen::{Band, Brush, Counter, Draw, Emitter, Pen, Sink};
use super::super::param::*;
use super::super::preflight::Estimate;
use super::super::preflight::Growth;
use super::super::registry::{BuildCtx, Family, FunctionSpec, ToolDef, ToolSpec};
use super::super::{Kernel, Output, Source, TNote, TransformError};
use super::xgrid::by_slot;
use super::{NOTE_VALUES, boxed, note_value};
use crate::editor::expr::Expr;
use crate::json::Value;
use crate::spiderweb::paths::P;
use crate::spiderweb::tumour::{clean_tumour, tumour_path};

pub const TUMOURS_V2: ToolDef = ToolDef { id: "tumours_v2", spec, build };

/// Most points one grown path may have (each costs a pen segment).
pub const POINT_CAP: usize = 2_000_000;

pub fn functions() -> Vec<FunctionSpec> {
    let f = |id, name, order| FunctionSpec { id, name, order };
    vec![
        f("n01", "Bump shape family", 110),
        f("n02", "Bump amplitude and profile", 120),
        f("n03", "Bump spacing and distribution", 130),
        f("n04", "Bump length envelope", 140),
        f("n05", "Side policy", 150),
        f("n06", "Curve normal orientation", 160),
        f("n07", "Per-bump rotation", 170),
        f("n08", "Leading / trailing taper", 180),
        f("n09", "Custom contour path", 190),
        f("n10", "Bump formula", 200),
        f("n11", "Motif along the path", 210),
        f("n12", "Size along the line", 220),
        f("n13", "Distance along the line", 230),
        f("n14", "Asymmetry along the line", 240),
        f("n15", "Per-bump seeded randomness", 250),
        f("n16", "Bump collision policy", 260),
        f("n17", "Layered growth copies", 270),
        f("n18", "Recursive growth", 280),
        f("n19", "Key-aware growth taper", 290),
        f("n20", "Subchannel progression", 300),
        f("n21", "Stage evolution", 310),
        f("n22", "Spiderweb note raster", 320),
    ]
}

const PATHS: &[&str] = &["Through the note starts", "Through every note's start and end"];
const SHAPES: &[&str] = &["Triangle", "Square", "Circle", "Parabola"];
const SHAPE_KEYS: [&str; 4] = ["triangle", "square", "circle", "parabola"];
const CURVES: &[&str] = &["Rise", "Fall", "Hill", "Valley"];
const SIDES: &[&str] = &["Alternate", "Left", "Right", "Random (seed)"];
const SIDE_KEYS: [&str; 4] = ["alt", "left", "right", "random"];
const WRAPS: &[&str] = &["Straight (on the chord)", "Wrapped along the curve"];
const COLLIDE: &[&str] = &["Shrink the bumps to their spacing", "Space the bumps by their length"];
const SUB_BY: &[&str] = &["Along the line", "By layer and stage"];
const RETAIN: &[&str] = &["Every stage", "Only the last stage"];

fn spec() -> ToolSpec {
    let mut p = vec![
        choice("res", "Resolution", NOTE_VALUES, 6),
        ticks("res.ticks", "Custom resolution (ticks)", 1, 1 << 24, 15),
        choice("path", "Path", PATHS, 0),
        float("size", "Size (keys)", -128.0, 128.0, 4.0, ""),
        float("length", "Length (beats)", 0.0, 64.0, 0.5, ""),
        float("dist", "Distance (beats)", 0.01, 64.0, 0.5, ""),
        float("aspect", "Beats per key", 0.01, 16.0, 0.25, ""),
        int("vel", "Velocity (0 = the line's)", 0, 127, 0),
        flag("keep", "Keep the selected line", false),
        flag("n01", "Bump shape family", false),
        choice("n01.shape", "Shape", SHAPES, 2),
        flag("n02", "Bump amplitude and profile", false),
        float("n02.scale", "Amplitude", -400.0, 400.0, 150.0, "%"),
        float("n02.slant", "Square slant", -1.0, 1.0, 0.5, ""),
        float("n02.power", "Profile exponent", 0.1, 8.0, 1.0, ""),
        flag("n03", "Bump spacing and distribution", false),
        float("n03.dist", "Distance (beats)", 0.01, 64.0, 1.0, ""),
        flag("n03.fit", "Whole bumps (stretch the distance)", true),
        float("n03.start", "Start along the line", 0.0, 100.0, 10.0, "%"),
        float("n03.end", "End along the line", 0.0, 100.0, 90.0, "%"),
        flag("n04", "Bump length envelope", false),
        float("n04.from", "Length at the low point", 0.0, 1000.0, 50.0, "%"),
        float("n04.to", "Length at the high point", 0.0, 1000.0, 150.0, "%"),
        choice("n04.shape", "Curve", CURVES, 2),
        flag("n05", "Side policy", false),
        choice("n05.side", "Side", SIDES, 1),
        seed("n05.seed"),
        flag("n06", "Curve normal orientation", false),
        flag("n06.mirror", "Mirror the normals", true),
        choice("n06.wrap", "Bumps", WRAPS, 1),
        flag("n07", "Per-bump rotation", false),
        float("n07.from", "Rotation at the start (degrees)", -180.0, 180.0, 30.0, ""),
        float("n07.to", "Rotation at the end (degrees)", -180.0, 180.0, -30.0, ""),
        flag("n08", "Leading / trailing taper", false),
        float("n08.ease", "Taper length (beats)", 0.0, 64.0, 2.0, ""),
        flag("n09", "Custom contour path", false),
        list(
            "n09.points",
            "Path points (‰ of the selection's box)",
            -1000,
            2000,
            256,
            &[0, 500, 250, 900, 500, 500, 750, 100, 1000, 500],
        ),
        flag("n10", "Bump formula", false),
        text("n10.h", "Height h(u)", 1000, "sin(pi*u)^3"),
        flag("n11", "Motif along the path", false),
        list("n11.motif", "Heights (%)", -400, 400, 32, &[100, 50, 150]),
        flag("n12", "Size along the line", false),
        float("n12.from", "Size at the low point", -1000.0, 1000.0, 30.0, "%"),
        float("n12.to", "Size at the high point", -1000.0, 1000.0, 160.0, "%"),
        choice("n12.shape", "Curve", CURVES, 0),
        flag("n13", "Distance along the line", false),
        float("n13.from", "Distance at the low point", 1.0, 1000.0, 200.0, "%"),
        float("n13.to", "Distance at the high point", 1.0, 1000.0, 50.0, "%"),
        choice("n13.shape", "Curve", CURVES, 0),
        flag("n14", "Asymmetry along the line", false),
        float("n14.from", "Apex shift at the low point", -90.0, 90.0, -60.0, "%"),
        float("n14.to", "Apex shift at the high point", -90.0, 90.0, 60.0, "%"),
        choice("n14.shape", "Curve", CURVES, 0),
        flag("n15", "Per-bump seeded randomness", false),
        float("n15.height", "Height jitter", 0.0, 100.0, 40.0, "%"),
        float("n15.length", "Length jitter", 0.0, 100.0, 30.0, "%"),
        seed("n15.seed"),
        flag("n16", "Bump collision policy", false),
        choice("n16.policy", "Policy", COLLIDE, 0),
        flag("n17", "Layered growth copies", false),
        int("n17.layers", "Copies", 1, 8, 2),
        float("n17.ratio", "Size of each next copy", 5.0, 100.0, 60.0, "%"),
        int("n17.sub", "Subchannel step per copy", -64, 64, 1),
        flag("n18", "Recursive growth", false),
        int("n18.depth", "Levels", 1, 3, 1),
        float("n18.ratio", "Scale per level", 5.0, 90.0, 35.0, "%"),
        flag("n19", "Key-aware growth taper", false),
        float("n19.low", "Size at the lowest key", 0.0, 400.0, 150.0, "%"),
        float("n19.high", "Size at the highest key", 0.0, 400.0, 50.0, "%"),
        flag("n20", "Subchannel progression", false),
        choice("n20.by", "Step", SUB_BY, 0),
        int("n20.count", "Subchannels", 1, 64, 4),
        int("n20.step", "Subchannel step", -64, 64, 1),
        flag("n21", "Stage evolution", false),
        int("n21.stages", "Stages", 2, 16, 4),
        float("n21.from", "Size of the first stage", 0.0, 100.0, 25.0, "%"),
        float("n21.gap", "Gap between stages (beats)", 0.0, 64.0, 1.0, ""),
        choice("n21.retain", "Stages kept", RETAIN, 0),
        flag("n22", "Spiderweb note raster", false),
    ];
    with_help(&mut p, HELP);
    ToolSpec {
        id: "tumours_v2",
        name: "Tumours V2 — Line / Curve Growth",
        family: Family::Iterations,
        summary: "Grows bumps along the selected line (Spiderweb's tumours: shape, size, length, distance and side), drawn back as notes on the grid.",
        params: p,
        advanced: Vec::new(),
        functions: functions(),
        needs_selection: true,
        context: false,
    }
}

const HELP: &[(&str, &str)] = &[
    ("res", "The grid the grown line is drawn on: each note starts and ends on it."),
    ("res.ticks", "The grid in ticks, used when Resolution is set to Custom Ticks."),
    (
        "path",
        "Which points of the selected notes the line goes through: each start (notes starting together count as one point at their middle key) and the last end, or every start and end.",
    ),
    ("size", "How many keys high a bump is (negative grows to the other side)."),
    ("length", "How long a bump is along the line, in beats (0 makes spikes)."),
    ("dist", "How far apart bumps start along the line, in beats."),
    ("aspect", "How many beats one key counts as when lengths are measured along a sloped line (Spiderweb's k)."),
    ("vel", "The grown line's velocity; 0 takes the first selected note's."),
    ("keep", "Keeps the selected line as it is (the grown line is added); off replaces it."),
    ("n01", "Chooses the bump's shape family instead of the triangle."),
    ("n01.shape", "Triangle, square (with the slant), circle arc or parabola."),
    (
        "n02",
        "Changes how high the bumps are and how they rise: an amplitude, the square's slant and a profile exponent.",
    ),
    ("n02.scale", "The bumps' height as a share of the size (negative grows inward)."),
    ("n02.slant", "How far a square bump's sides lean (−1 – 1)."),
    ("n02.power", "Raises the bump's outline to this power: above 1 sharper, below 1 rounder."),
    ("n03", "Sets where along the line bumps grow and how they are spaced."),
    ("n03.dist", "The distance between bump starts, in beats (instead of the base Distance)."),
    ("n03.fit", "Stretches the distance a little so a whole number of bumps fills the range."),
    ("n03.start", "Where along the line the first bump may start."),
    ("n03.end", "Where along the line the last bump must end."),
    ("n04", "Makes the bumps' length follow a curve along the line."),
    ("n04.from", "The length at the curve's low point, as a share."),
    ("n04.to", "The length at the curve's high point, as a share."),
    (
        "n04.shape",
        "The curve along the line, by distance from its first point (the curve's left end) to its last (its right end): rising, falling, a hill or a valley.",
    ),
    ("n05", "Chooses which side of the line the bumps grow on."),
    ("n05.side", "Alternating sides, always left, always right, or a random side for each bump."),
    ("n05.seed", "The seed of the random sides."),
    ("n06", "Sets how bumps sit on a curved line: mirrored normals and whether a bump bends with the curve."),
    ("n06.mirror", "Turns every bump to the other side of the line."),
    (
        "n06.wrap",
        "Straight bumps stand on the chord between their ends; wrapped bumps follow the curve point by point.",
    ),
    ("n07", "Tilts every bump, from a start angle to an end angle along the line."),
    ("n07.from", "The tilt at the start of the line, in degrees."),
    ("n07.to", "The tilt at the end of the line, in degrees."),
    ("n08", "Grows the bumps in from nothing at the start of the range and back to nothing at its end."),
    ("n08.ease", "Over how many beats the bumps grow in and out."),
    ("n09", "Grows the bumps on a path you draw instead of the selected line (points in ‰ of the selection's box)."),
    ("n09.points", "The path's points, x and y in ‰ of the selection's box (time and keys)."),
    ("n10", "Draws each bump's outline from a formula instead of the shape."),
    ("n10.h", "The height (a share of the size) at u, from 0 at the bump's start to 1 at its end."),
    ("n11", "Gives the bumps heights from a motif, one after another."),
    ("n11.motif", "The heights in turn, as shares of the size."),
    ("n12", "Makes the bumps' size follow a curve along the line."),
    ("n12.from", "The size at the curve's low point, as a share."),
    ("n12.to", "The size at the curve's high point, as a share."),
    ("n12.shape", "The curve along the line, by distance from its first point (left end) to its last (right end)."),
    ("n13", "Makes the distance between bumps follow a curve along the line."),
    ("n13.from", "The distance at the curve's low point, as a share."),
    ("n13.to", "The distance at the curve's high point, as a share."),
    ("n13.shape", "The curve along the line, by distance from its first point (left end) to its last (right end)."),
    ("n14", "Leans each bump's top forward or back, along a curve over the line."),
    ("n14.from", "The top's shift at the curve's low point, as a share of half the bump."),
    ("n14.to", "The top's shift at the curve's high point, as a share of half the bump."),
    ("n14.shape", "The curve along the line, by distance from its first point (left end) to its last (right end)."),
    ("n15", "Varies each bump's height and length at random (from the seed)."),
    ("n15.height", "How much a bump's height may vary, up or down."),
    ("n15.length", "How much a bump's length may vary, up or down."),
    ("n15.seed", "The seed of the variation."),
    ("n16", "Decides what happens when bumps are longer than their spacing."),
    ("n16.policy", "Shrink the bumps to the spacing, or space them as far apart as they are long."),
    ("n17", "Adds smaller copies of the growth inside it, each on its own Subchannel step."),
    ("n17.layers", "How many smaller copies are added."),
    ("n17.ratio", "Each copy's bump size as a share of the one before."),
    ("n17.sub", "How many Subchannel positions each copy moves."),
    ("n18", "Grows smaller bumps on the grown line itself, level after level."),
    ("n18.depth", "How many times the grown line grows again."),
    ("n18.ratio", "Each level's size, length and distance as a share of the level before."),
    ("n19", "Scales the bumps by the line's key: low parts of the line grow differently from high parts."),
    ("n19.low", "The size where the line is lowest, as a share."),
    ("n19.high", "The size where the line is highest, as a share."),
    ("n20", "Moves the grown line through several Subchannels."),
    ("n20.by", "Step through the Subchannels along the line, or one per copy and stage."),
    ("n20.count", "How many Subchannels are used."),
    ("n20.step", "How many Subchannel positions apart they are."),
    ("n21", "Draws the growth in stages, one after another in time, the bumps growing from a share to full size."),
    ("n21.stages", "How many stages are drawn."),
    ("n21.from", "The first stage's bump size, as a share (the last is full size)."),
    ("n21.gap", "The time between one stage's end and the next stage's start, in beats."),
    ("n21.retain", "Draw every stage, or only the last."),
    (
        "n22",
        "The grown line becomes notes as Spiderweb draws a line (each key row it crosses gets one note, as long as the line stays there) instead of PlumSpirit's step raster.",
    ),
];

fn curve(shape: usize, u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    match shape {
        0 => u,
        1 => 1.0 - u,
        2 => 1.0 - (2.0 * u - 1.0).abs(),
        _ => (2.0 * u - 1.0).abs(),
    }
}

/// A graph `[[u, f], …]` of 33 points: `from + (to − from) · curve(u)`.
fn graph(from: f64, to: f64, shape: usize) -> Vec<P> {
    (0..=32)
        .map(|i| {
            let u = f64::from(i) / 32.0;
            [u, from + (to - from) * curve(shape, u)]
        })
        .collect()
}

fn pts_value(pts: &[P]) -> Value {
    Value::Arr(pts.iter().map(|p| Value::Arr(vec![Value::Num(p[0]), Value::Num(p[1])])).collect())
}

/// Everything the kernel needs, read once.
#[derive(Clone, Debug)]
struct Cfg {
    step: u64,
    ppq: f64,
    starts_only: bool,
    vel: u8,
    keep: bool,
    /// The cleaned Spiderweb settings with the extensions.
    tm: Value,
    custom: Option<Vec<i64>>,
    key_taper: Option<(f64, f64)>,
    size_graph: Option<Vec<P>>,
    layers: Option<(u32, f64, i64)>,
    depth: Option<(u32, f64)>,
    stages: Option<(u32, f64, f64, bool)>,
    subs: Option<(usize, u64, i64)>,
    /// v1.4 n22: Spiderweb's line raster (`paths.path_notes`).
    spw_raster: bool,
}

struct TumoursV2 {
    cfg: Cfg,
    keys: usize,
}

/// One drawn path: points (beats, key) and its layer / stage index.
struct Drawn {
    pts: Vec<P>,
    layer: u32,
}

impl TumoursV2 {
    /// The slot's path (beats, keys).
    fn path(&self, src: &Source, idx: &[usize]) -> Vec<P> {
        let c = &self.cfg;
        let notes: Vec<&TNote> = idx.iter().map(|&i| &src.notes[i]).collect();
        let b = |t: u64| t as f64 / c.ppq;
        if let Some(pts) = &c.custom {
            let t0 = notes.iter().map(|n| n.start).min().unwrap_or(0);
            let t1 = notes.iter().map(|n| n.end()).max().unwrap_or(t0 + 1);
            let lo = notes.iter().map(|n| n.pitch).min().unwrap_or(60) as f64;
            let hi = notes.iter().map(|n| n.pitch).max().unwrap_or(60) as f64;
            let (lo, hi) = if hi - lo < 1.0 { (lo - 6.0, hi + 6.0) } else { (lo, hi) };
            return pts
                .chunks_exact(2)
                .map(|q| [b(t0) + (b(t1) - b(t0)) * q[0] as f64 / 1000.0, lo + (hi - lo) * q[1] as f64 / 1000.0])
                .collect();
        }
        let mut sorted = notes.clone();
        sorted.sort_by_key(|n| (n.start, n.pitch));
        let mut out: Vec<P> = Vec::new();
        if c.starts_only {
            let mut i = 0;
            while i < sorted.len() {
                let s = sorted[i].start;
                let mut j = i;
                let mut sum = 0.0;
                while j < sorted.len() && sorted[j].start == s {
                    sum += f64::from(sorted[j].pitch);
                    j += 1;
                }
                out.push([b(s), sum / (j - i) as f64]);
                i = j;
            }
            if let Some(last) = sorted.iter().max_by_key(|n| (n.end(), n.pitch)) {
                let e = [b(last.end()), f64::from(last.pitch)];
                if out.last() != Some(&e) {
                    out.push(e);
                }
            }
        } else {
            for n in &sorted {
                for p in [[b(n.start), f64::from(n.pitch)], [b(n.end()), f64::from(n.pitch)]] {
                    if out.last() != Some(&p) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }

    /// The settings with every size scaled by `f` (and length / distance by
    /// `g`), and the key-aware size graph of `path`.
    fn settings(&self, path: &[P], f: f64, g: f64) -> Value {
        let c = &self.cfg;
        let mut tm = c.tm.clone();
        let num = |tm: &Value, k: &str| tm.get(k).and_then(crate::spiderweb::fnum).unwrap_or(0.0);
        let size = num(&tm, "size");
        tm.set("size", Value::Num(size * f));
        let (len, dist, ease) = (num(&tm, "length"), num(&tm, "dist"), num(&tm, "ease"));
        tm.set("length", Value::Num(len * g));
        tm.set("dist", Value::Num((dist * g).max(1e-6)));
        tm.set("ease", Value::Num(ease * g));
        // Size graph: n12's curve times n19's key taper along this path.
        if c.size_graph.is_some() || c.key_taper.is_some() {
            let k = num(&tm, "k").max(1e-9);
            let mut cum = vec![0.0];
            for w in path.windows(2) {
                let d = (((w[1][0] - w[0][0]) / k).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt();
                cum.push(cum[cum.len() - 1] + d);
            }
            let total = *cum.last().unwrap_or(&0.0);
            let (plo, phi) = path.iter().fold((f64::MAX, f64::MIN), |a, p| (a.0.min(p[1]), a.1.max(p[1])));
            let key_at = |u: f64| {
                let d = u * total;
                let i = cum.partition_point(|&x| x <= d).clamp(1, path.len().max(2) - 1);
                let (a, b) = (path[i - 1], path[i.min(path.len() - 1)]);
                let span = cum[i.min(cum.len() - 1)] - cum[i - 1];
                let t = if span > 0.0 { ((d - cum[i - 1]) / span).clamp(0.0, 1.0) } else { 0.0 };
                a[1] + (b[1] - a[1]) * t
            };
            let pts: Vec<P> = (0..=32)
                .map(|i| {
                    let u = f64::from(i) / 32.0;
                    let mut v = c.size_graph.as_ref().map_or(1.0, |gr| gr[i as usize][1]);
                    if let Some((lo, hi)) = c.key_taper {
                        let t = if phi > plo { (key_at(u) - plo) / (phi - plo) } else { 0.0 };
                        v *= lo + (hi - lo) * t;
                    }
                    [u, v.clamp(-10.0, 10.0)]
                })
                .collect();
            let mut graphs = tm.get("graphs").cloned().unwrap_or_else(Value::obj);
            if !matches!(graphs, Value::Obj(_)) {
                graphs = Value::obj();
            }
            graphs.set("size", pts_value(&pts));
            tm.set("graphs", graphs);
        }
        tm
    }

    /// One growth of `path` with sizes scaled by `f`, lengths by `g` (the recursion grows the result again).
    fn grow(&self, path: &[P], f: f64, g: f64) -> Vec<P> {
        let mut p = tumour_path(path, &self.settings(path, f, g));
        if let Some((depth, ratio)) = self.cfg.depth {
            let mut s = 1.0;
            for _ in 0..depth {
                s *= ratio;
                if p.len() > POINT_CAP / 4 {
                    break;
                }
                p = tumour_path(&p, &self.settings(&p, f * s, g * s));
            }
        }
        p
    }

    /// Every path drawn for one slot.
    fn drawn(&self, src: &Source, idx: &[usize]) -> Vec<Drawn> {
        let c = &self.cfg;
        let path = self.path(src, idx);
        if path.len() < 2 {
            return Vec::new();
        }
        let mut out = Vec::new();
        match c.stages {
            Some((n, from, gap, last_only)) => {
                let span = path[path.len() - 1][0] - path[0][0];
                for i in 0..n {
                    if last_only && i + 1 < n {
                        continue;
                    }
                    let f = from + (1.0 - from) * f64::from(i) / f64::from(n - 1);
                    let dx = f64::from(i) * (span.max(0.0) + gap);
                    let moved: Vec<P> = path.iter().map(|p| [p[0] + dx, p[1]]).collect();
                    out.push(Drawn { pts: self.grow(&moved, f, 1.0), layer: i });
                }
            }
            None => out.push(Drawn { pts: self.grow(&path, 1.0, 1.0), layer: 0 }),
        }
        if let Some((layers, ratio, _)) = c.layers {
            let base: Vec<(Vec<P>, u32)> = if c.stages.is_some() {
                // Copies of every stage at the stage's place.
                let span = path[path.len() - 1][0] - path[0][0];
                out.iter()
                    .map(|d| {
                        let dx = f64::from(d.layer) * (span.max(0.0) + c.stages.map_or(0.0, |s| s.2));
                        (path.iter().map(|p| [p[0] + dx, p[1]]).collect(), d.layer)
                    })
                    .collect()
            } else {
                vec![(path.clone(), 0)]
            };
            let stage_f = |l: u32| match c.stages {
                Some((n, from, _, _)) => from + (1.0 - from) * f64::from(l) / f64::from(n - 1),
                None => 1.0,
            };
            for (p, l) in base {
                let mut s = 1.0;
                for k in 1..=layers {
                    s *= ratio;
                    out.push(Drawn { pts: self.grow(&p, stage_f(l) * s, 1.0), layer: l + k });
                }
            }
        }
        out
    }

    /// Every slot's (slot, first note, its Subchannel position, paths).
    fn plan(&self, src: &Source) -> Result<Vec<(u16, TNote, u32, Vec<Drawn>)>, TransformError> {
        let mut out = Vec::new();
        let mut total = 0usize;
        for (slot, idx) in by_slot(src) {
            let first =
                *idx.iter().map(|&i| &src.notes[i]).min_by_key(|n| (n.start, n.pitch)).unwrap_or(&src.notes[idx[0]]);
            let drawn = self.drawn(src, &idx);
            total = total.saturating_add(drawn.iter().map(|d| d.pts.len()).sum());
            if total > POINT_CAP {
                return Err(TransformError::TooLarge(format!(
                    "The grown line has more than {} points. Use larger distances or fewer copies.",
                    crate::midi::group_digits(POINT_CAP as u64)
                )));
            }
            out.push((slot, first, sub_pos(src, slot, &first), drawn));
        }
        Ok(out)
    }

    /// Draws one slot's paths with `pen`; false when the pen stopped.
    fn draw<S: Sink>(&self, pen: &mut Pen<S>, first: &TNote, base_sub: u32, drawn: &[Drawn]) -> bool {
        let c = &self.cfg;
        let vel = if c.vel == 0 { first.vel } else { c.vel };
        let brush = |sub: i64| Brush { vel, gate: 1.0, sub: (i64::from(base_sub) + sub).rem_euclid(4096) as u32 };
        for d in drawn {
            if c.spw_raster {
                // (Spiderweb's raster: the path in ticks and keys, one note
                // per key row it crosses; the layer's / stage's Subchannel)
                // (as the port prepares a line: repeated points dropped, the
                // earlier end first, then in ticks)
                let mut path = crate::spiderweb::paths::dedupe(&d.pts);
                if path.len() > 1 && path[path.len() - 1][0] < path[0][0] {
                    path.reverse();
                }
                let path: Vec<P> = path.iter().map(|p| [p[0] * c.ppq, p[1]]).collect();
                let k = match c.subs {
                    Some((_, count, step)) => (u64::from(d.layer) % count.max(1)) as i64 * step,
                    None => c.layers.map_or(0, |l| l.2 * i64::from(d.layer.min(64))),
                };
                // (as the port keeps them: on the keys, ending after tick 0,
                // started no earlier than 0; never merged with each other)
                let b = brush(k);
                for r in crate::spiderweb::paths::path_notes(&path, false) {
                    let s = r[0].max(0);
                    if r[1] > s
                        && r[2] >= 0
                        && (r[2] as usize) < self.keys
                        && !pen.sink_mut().note(i128::from(s), i128::from(r[1] - s), r[2], &b)
                    {
                        return false;
                    }
                }
                continue;
            }
            let pts: Vec<(f64, f64)> = d.pts.iter().map(|p| (p[0] * c.ppq, p[1] + 0.5)).collect();
            let ok = match c.subs {
                Some((0, count, step)) => {
                    let n = pts.len().saturating_sub(1).max(1);
                    let brushes: Vec<Brush> = (0..n)
                        .map(|i| {
                            let k = (i as u64 * count / n as u64).min(count - 1);
                            brush(k as i64 * step)
                        })
                        .collect();
                    pen.stroke_with(&pts, &brushes)
                }
                Some((_, count, step)) => pen.stroke(&pts, brush((u64::from(d.layer) % count.max(1)) as i64 * step)),
                None => {
                    let k = c.layers.map_or(0, |l| l.2 * i64::from(d.layer.min(64)));
                    pen.stroke(&pts, brush(k))
                }
            };
            if !ok {
                return false;
            }
        }
        true
    }
}

impl Kernel for TumoursV2 {
    fn growth(&self) -> Growth {
        Growth::Generate(u64::MAX / 4)
    }

    fn estimate_source(&self, src: &Source) -> Estimate {
        let n = src.notes.len() as u64;
        let Ok(plan) = self.plan(src) else {
            return Estimate::for_notes(n, n);
        };
        let mut count = if self.cfg.keep { n } else { 0 };
        for (_, first, sub, drawn) in &plan {
            let mut pen = Pen::new(
                Counter::capped(COUNT_CAP),
                if self.cfg.spw_raster { 1 } else { self.cfg.step },
                Band::around(self.keys),
            );
            self.draw(&mut pen, first, *sub, drawn);
            count = count.saturating_add(pen.finish().notes);
        }
        Estimate::for_notes(n, count)
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let plan = self.plan(src)?;
        if self.cfg.keep {
            for n in &src.notes {
                if !out.push(*n) {
                    return out.check();
                }
            }
        }
        for (slot, first, sub, drawn) in &plan {
            let subs = src.tracks.get(usize::from(*slot)).map(|t| t.subs.as_slice()).unwrap_or(&[]);
            let mut pen = Pen::new(
                Emitter { out: &mut *out, tpl: *first, subs },
                if self.cfg.spw_raster { 1 } else { self.cfg.step },
                Band::around(self.keys),
            );
            let ok = self.draw(&mut pen, first, *sub, drawn);
            pen.finish();
            if !ok {
                break;
            }
        }
        out.check()
    }
}

/// The position of note `n`'s Subchannel in its track's table.
fn sub_pos(src: &Source, slot: u16, n: &TNote) -> u32 {
    src.tracks.get(usize::from(slot)).and_then(|t| t.subs.iter().position(|s| s.0 == n.sub)).unwrap_or(0) as u32
}

fn build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let on = |k: &str| p.flag(k);
    let mut tm = Value::obj();
    tm.set("on", Value::Bool(true));
    let shape = if on("n01") { p.choice("n01.shape").min(3) } else { 0 };
    tm.set("shape", Value::Str(SHAPE_KEYS[shape].into()));
    let mut size = p.float("size");
    if on("n02") {
        size *= p.float("n02.scale") / 100.0;
        tm.set("slant", Value::Num(p.float("n02.slant").clamp(-1.0, 1.0)));
    }
    tm.set("size", Value::Num(size));
    let mut length = p.float("length").max(0.0);
    let mut dist = p.float("dist").max(0.01);
    if on("n03") {
        dist = p.float("n03.dist").max(0.01);
        tm.set("fit", Value::Bool(p.flag("n03.fit")));
        tm.set("start", Value::Num(p.float("n03.start").clamp(0.0, 100.0) / 100.0));
        tm.set("end", Value::Num(p.float("n03.end").clamp(0.0, 100.0) / 100.0));
    }
    if on("n16") {
        if p.choice("n16.policy") == 0 {
            length = length.min(dist);
        } else {
            dist = dist.max(length).max(0.01);
        }
    }
    tm.set("length", Value::Num(length));
    tm.set("dist", Value::Num(dist));
    tm.set("k", Value::Num(p.float("aspect").max(0.01)));
    if on("n05") {
        tm.set("side", Value::Str(SIDE_KEYS[p.choice("n05.side").min(3)].into()));
        tm.set("seed", Value::Num(p.seed("n05.seed") as f64));
    }
    if on("n06") {
        tm.set("mirror", Value::Bool(p.flag("n06.mirror")));
        tm.set("wrap", Value::Str(if p.choice("n06.wrap") == 1 { "wrap" } else { "simple" }.into()));
    }
    let mut graphs = Value::obj();
    if on("n07") {
        let (a, z) = (p.float("n07.from"), p.float("n07.to"));
        // Spiderweb's rotation times a graph: the start angle, then the graph's factor reaches the end angle.
        let base = if a.abs() > 1e-9 {
            a
        } else if z.abs() > 1e-9 {
            z
        } else {
            0.0
        };
        tm.set("rot", Value::Num(base));
        if base.abs() > 1e-9 && (a - z).abs() > 1e-9 {
            graphs.set("rot", pts_value(&[[0.0, a / base], [1.0, z / base]]));
        }
    }
    if on("n08") {
        tm.set("ease", Value::Num(p.float("n08.ease").max(0.0)));
    }
    if on("n04") {
        graphs.set(
            "length",
            pts_value(&graph(p.float("n04.from") / 100.0, p.float("n04.to") / 100.0, p.choice("n04.shape"))),
        );
    }
    if on("n13") {
        graphs.set(
            "dist",
            pts_value(&graph(p.float("n13.from") / 100.0, p.float("n13.to") / 100.0, p.choice("n13.shape"))),
        );
    }
    tm.set("graphs", graphs);
    let Some(mut tm) = clean_tumour(Some(&tm)) else {
        return Err(TransformError::Invalid("The tumour settings could not be read.".into()));
    };
    // The port's v1.2 extensions (after cleaning, which keeps only Spiderweb's keys).
    let mut profile: Option<Vec<P>> = None;
    if on("n10") {
        let e = Expr::parse_vars(&p.text("n10.h"), &["u"])
            .map_err(|e| TransformError::Invalid(format!("Height h(u): {e}.")))?;
        let mut pts = Vec::with_capacity(33);
        for i in 0..=32 {
            let u = f64::from(i) / 32.0;
            let v = e
                .eval_vars(&[u])
                .map_err(|e| TransformError::Invalid(format!("Height h(u): {}.", e.message.trim_end_matches('.'))))?;
            if !v.is_finite() {
                return Err(TransformError::Invalid(format!("Height h(u) has no value at u = {u:.3}.")));
            }
            pts.push([u, v.clamp(-10.0, 10.0)]);
        }
        profile = Some(pts);
    } else if on("n02") && (p.float("n02.power") - 1.0).abs() > 1e-9 {
        let pw = p.float("n02.power").clamp(0.1, 8.0);
        let sl = p.float("n02.slant").clamp(-1.0, 1.0);
        let h = |u: f64| -> f64 {
            match shape {
                0 => 1.0 - (2.0 * u - 1.0).abs(),
                1 => {
                    let m = (sl.abs() / 2.0).min(0.5);
                    if u < m {
                        u / m.max(1e-9)
                    } else if u > 1.0 - m {
                        (1.0 - u) / m.max(1e-9)
                    } else {
                        1.0
                    }
                }
                2 => (1.0 - (2.0 * u - 1.0).powi(2)).max(0.0).sqrt(),
                _ => 4.0 * u * (1.0 - u),
            }
        };
        profile = Some(
            (0..=32)
                .map(|i| {
                    let u = f64::from(i) / 32.0;
                    [u, h(u).max(0.0).powf(pw)]
                })
                .collect(),
        );
    }
    if let Some(pr) = profile {
        tm.set("profile", pts_value(&pr));
    }
    if on("n11") {
        let m = p.list("n11.motif");
        if !m.is_empty() {
            tm.set("motif", Value::Arr(m.iter().map(|&v| Value::Num(v as f64 / 100.0)).collect()));
        }
    }
    if on("n14") {
        tm.set(
            "asym",
            Value::Arr(vec![
                Value::Num(p.float("n14.from") / 100.0),
                Value::Num(p.float("n14.to") / 100.0),
                Value::Num(p.choice("n14.shape") as f64),
            ]),
        );
    }
    if on("n15") {
        tm.set(
            "jitter",
            Value::Arr(vec![
                Value::Num(p.float("n15.height") / 100.0),
                Value::Num(p.float("n15.length") / 100.0),
                Value::Num((p.seed("n15.seed") % (1 << 52)) as f64),
            ]),
        );
    }
    let cfg = Cfg {
        step: note_value(p.choice("res"), p.ticks("res.ticks"), b.ctx).max(1),
        ppq: b.ctx.ppq.max(1) as f64,
        starts_only: p.choice("path") == 0,
        vel: p.int("vel").clamp(0, 127) as u8,
        keep: p.flag("keep"),
        tm,
        custom: on("n09").then(|| p.list("n09.points")).filter(|v| v.len() >= 4),
        key_taper: on("n19").then(|| (p.float("n19.low") / 100.0, p.float("n19.high") / 100.0)),
        size_graph: on("n12")
            .then(|| graph(p.float("n12.from") / 100.0, p.float("n12.to") / 100.0, p.choice("n12.shape"))),
        layers: on("n17").then(|| {
            (
                p.int("n17.layers").clamp(1, 8) as u32,
                p.float("n17.ratio").clamp(5.0, 100.0) / 100.0,
                p.int("n17.sub").clamp(-64, 64),
            )
        }),
        depth: on("n18")
            .then(|| (p.int("n18.depth").clamp(1, 3) as u32, p.float("n18.ratio").clamp(5.0, 90.0) / 100.0)),
        stages: on("n21").then(|| {
            (
                p.int("n21.stages").clamp(2, 16) as u32,
                p.float("n21.from").clamp(0.0, 100.0) / 100.0,
                p.float("n21.gap").max(0.0),
                p.choice("n21.retain") == 1,
            )
        }),
        spw_raster: on("n22"),
        subs: on("n20").then(|| {
            (p.choice("n20.by").min(1), p.int("n20.count").clamp(1, 64) as u64, p.int("n20.step").clamp(-64, 64))
        }),
    };
    boxed(TumoursV2 { cfg, keys: b.ctx.keys.keys() })
}
