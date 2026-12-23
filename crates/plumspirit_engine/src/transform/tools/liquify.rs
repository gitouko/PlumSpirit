//! v1.4 Liquify Colors (parity S25): Spiderweb 1.8.3's Recolour Liquify (`scripts/notes/liquify.py`, © 2026 Kanade
//! Tachibana, MIT) on the notes in scope — a brush dragged over the Piano Roll pushes the Subchannel colors around like
//! an image editor's Liquify. Notes never move or change length; only which Subchannel each one takes changes.
//!
//! As upstream, a **bend map** (a grid over the notes' box) says for each spot how far away the color it shows is
//! fetched from: a note at `p` takes the color found at `p + strength × map(p)` (between grid points: blended). The
//! colors are the notes' own Subchannels before the edit: the color at a spot is the one of the note sounding there on
//! that key (else the nearest note of that key, else of the nearest key). Each stroke sample is a **dab** changing the
//! map near the brush (an ellipse `radius keys` high and `radius beats` wide, softer toward its rim), on top of the
//! dabs before it:
//!
//! * n01 **Push** — the colors follow the brush (each spot fetches from behind the brush's motion);
//! * n02 **Twirl** — the colors turn round the brush (counterclockwise, or clockwise);
//! * n03 **Pinch** — the colors are drawn toward the brush's center;
//! * n04 **Bulge** — the colors swell out from the brush's center;
//! * n05 **Restore** — the bends under the brush fade back (colors return);
//! * n06 **Smooth** — the bends under the brush are evened out;
//! * n07 **Freeze** / n08 **Thaw** — paint / wipe a mask the other brushes
//!   leave alone (partly frozen = partly left alone).
//!
//! v1.4 P46: while the tool window stays open every drag is kept (with the brush and settings it was made with) and the
//! whole session is made again from the notes as they were, so later drags (Restore, Smooth, a frozen mask) work on the
//! bends of earlier ones; Apply bakes the result.
//!
//! The first function switched on is the brush (none: Push). Edges: a spot
//! fetched from outside the notes' box takes the nearest color inside it.

use super::super::param::*;
use super::super::registry::{BuildCtx, Family, FunctionSpec, ToolDef, ToolSpec};
use super::super::{Growth, Kernel, Output, Source, Stroke, TransformError};
use super::boxed;
use std::sync::Arc;

pub const LIQUIFY: ToolDef = ToolDef { id: "liquify_colors", spec, build };

const FUNCTIONS: &[(&str, &str, u16)] = &[
    ("n01", "Push", 110),
    ("n05", "Restore", 112),
    ("n06", "Smooth", 114),
    ("n02", "Twirl", 120),
    ("n03", "Pinch", 130),
    ("n04", "Bulge", 140),
    ("n07", "Freeze", 150),
    ("n08", "Thaw", 160),
];

/// Most grid points along the box's longer side (upstream `GRID_LONG`).
const GRID_LONG: usize = 256;
/// At least this many along the other side (upstream `GRID_SHORT`).
const GRID_SHORT: usize = 16;
/// Most dabs read from one stroke (longer strokes are thinned evenly).
const MOST_DABS: usize = 4096;

fn functions() -> Vec<FunctionSpec> {
    FUNCTIONS.iter().map(|&(id, name, order)| FunctionSpec { id, name, order }).collect()
}

fn spec() -> ToolSpec {
    let mut p = vec![
        float("radius_keys", "Brush radius (keys)", 0.5, 256.0, 6.0, ""),
        float("radius_beats", "Brush radius (beats)", 0.01, 1024.0, 1.0, ""),
        float("strength", "Strength", 0.0, 400.0, 100.0, "%"),
        flag("n01", "Push", false),
        flag("n02", "Twirl", false),
        float("n02.turn", "Turn per dab", 0.1, 90.0, 6.0, "°"),
        flag("n02.clockwise", "Clockwise", false),
        flag("n03", "Pinch", false),
        flag("n04", "Bulge", false),
        float("n03.amount", "Pinch / Bulge per dab", 0.1, 50.0, 5.0, "%"),
        flag("n05", "Restore", false),
        flag("n06", "Smooth", false),
        flag("n07", "Freeze", false),
        flag("n08", "Thaw", false),
        float("pressure", "Pressure", 1.0, 100.0, 50.0, "%"),
    ];
    with_help(&mut p, HELP);
    ToolSpec {
        id: "liquify_colors",
        name: "Liquify Colors",
        family: Family::Editor,
        summary: "Drag a brush over the notes to push their Subchannel colors around (Spiderweb's Liquify): push, twirl, pinch or bulge, restore or smooth, freeze or thaw; notes never move.",
        params: p,
        advanced: Vec::new(),
        functions: functions(),
        needs_selection: false,
        context: false,
    }
}

const HELP: &[(&str, &str)] = &[
    ("radius_keys", "How many keys the brush reaches above and below its center."),
    ("radius_beats", "How many beats the brush reaches before and after its center."),
    ("strength", "How far each dab moves the colors (100 %: as Spiderweb; up to 400 %)."),
    ("n01", "The colors follow the brush: drag through the notes and the colors under the brush go along."),
    ("n02", "The colors turn round the brush's center at every step of the drag."),
    (
        "n02.turn",
        "How many degrees the colors turn at each step of the drag (at the brush's center; less toward its rim).",
    ),
    ("n02.clockwise", "Turns clockwise instead of counterclockwise."),
    ("n03", "The colors are drawn toward the brush's center."),
    ("n04", "The colors swell out from the brush's center."),
    (
        "n03.amount",
        "How much Pinch or Bulge moves the colors at each step of the drag (a share of the brush's radius).",
    ),
    ("n05", "The bends of the drags before it fade back under the brush: the colors return to where they were."),
    ("n06", "The bends of the drags before it are evened out under the brush."),
    ("n07", "Paints a mask the other brushes leave alone (partly frozen spots move less); it changes no color itself."),
    ("n08", "Wipes the Freeze mask off under the brush."),
    ("pressure", "How much Restore, Smooth, Freeze and Thaw change at each step of the drag."),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Brush {
    Push,
    Twirl,
    Pinch,
    Bulge,
    Restore,
    Smooth,
    Freeze,
    Thaw,
}

impl Brush {
    const ALL: [Brush; 8] = [
        Brush::Push,
        Brush::Twirl,
        Brush::Pinch,
        Brush::Bulge,
        Brush::Restore,
        Brush::Smooth,
        Brush::Freeze,
        Brush::Thaw,
    ];

    fn code(self) -> u64 {
        Brush::ALL.iter().position(|b| *b == self).unwrap_or(0) as u64
    }

    fn of_code(c: u64) -> Brush {
        Brush::ALL.get(c as usize).copied().unwrap_or(Brush::Push)
    }
}

/// One drag's brush and settings.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DragSet {
    brush: Brush,
    rk: f64,
    rb: f64,
    strength: f64,
    turn: f64,
    amount: f64,
    pressure: f64,
}

fn brush_of(p: &Params) -> Brush {
    if p.flag("n05") {
        Brush::Restore
    } else if p.flag("n06") {
        Brush::Smooth
    } else if p.flag("n02") {
        Brush::Twirl
    } else if p.flag("n03") {
        Brush::Pinch
    } else if p.flag("n04") {
        Brush::Bulge
    } else if p.flag("n07") {
        Brush::Freeze
    } else if p.flag("n08") {
        Brush::Thaw
    } else {
        Brush::Push
    }
}

fn drag_set(p: &Params) -> DragSet {
    let turn = p.float("n02.turn").clamp(0.1, 90.0).to_radians();
    DragSet {
        brush: brush_of(p),
        rk: p.float("radius_keys").clamp(0.5, 256.0),
        rb: p.float("radius_beats").clamp(0.01, 1024.0),
        strength: p.float("strength").clamp(0.0, 400.0) / 100.0,
        turn: if p.flag("n02.clockwise") { -turn } else { turn },
        amount: p.float("n03.amount").clamp(0.1, 50.0) / 100.0,
        pressure: p.float("pressure").clamp(1.0, 100.0) / 100.0,
    }
}

/// Header points of one drag in a Liquify session stroke: points with a NaN
/// pitch carrying the brush (tick) and its settings (t), in this order.
pub fn drag_header(values: &ParamSet) -> Vec<super::super::StrokePoint> {
    let specs = spec().params;
    let p = Params::new(&specs, values);
    let d = drag_set(&p);
    let mut out = Vec::new();
    for (i, v) in [d.rk, d.rb, d.strength, d.turn, d.amount, d.pressure].into_iter().enumerate() {
        out.push(super::super::StrokePoint { tick: if i == 0 { d.brush.code() } else { 0 }, pitch: f64::NAN, t: v });
    }
    out
}

/// The stroke as drags: (settings, points); a stroke without headers is one drag with `fallback`.
fn drags(points: &[super::super::StrokePoint], fallback: DragSet) -> Vec<(DragSet, Vec<(f64, f64)>)> {
    let mut out: Vec<(DragSet, Vec<(f64, f64)>)> = Vec::new();
    let mut i = 0;
    while i < points.len() {
        if points[i].pitch.is_nan() {
            let h: Vec<&super::super::StrokePoint> = points[i..].iter().take_while(|q| q.pitch.is_nan()).collect();
            let n = h.len();
            let g = |j: usize, d: f64| h.get(j).map_or(d, |q| q.t);
            let mut set = DragSet {
                brush: Brush::of_code(h[0].tick),
                rk: g(0, fallback.rk),
                rb: g(1, fallback.rb),
                strength: g(2, fallback.strength),
                turn: g(3, fallback.turn),
                amount: g(4, fallback.amount),
                pressure: g(5, fallback.pressure),
            };
            set.rk = set.rk.clamp(0.5, 256.0);
            set.rb = set.rb.clamp(0.01, 1024.0);
            out.push((set, Vec::new()));
            i += n;
            continue;
        }
        if out.is_empty() {
            out.push((fallback, Vec::new()));
        }
        let q = points[i];
        out.last_mut().expect("a drag").1.push((q.tick as f64, q.pitch));
        i += 1;
    }
    out.retain(|d| !d.1.is_empty());
    out
}

struct Liquify {
    set: DragSet,
    stroke: Option<Arc<Stroke>>,
    ppq: f64,
}

fn build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    boxed(Liquify { set: drag_set(p), stroke: b.ctx.stroke.clone(), ppq: b.ctx.ppq.max(1) as f64 })
}

/// The bend map: `(across, up)` grid points over the box `[0, 1]²`, each a fetch offset in box units.
struct Map {
    nx: usize,
    ny: usize,
    d: Vec<(f64, f64)>,
    /// The freeze mask 0 … 1 per grid point (empty: nothing frozen).
    frozen: Vec<f64>,
}

impl Map {
    fn new(nx: usize, ny: usize) -> Map {
        Map { nx, ny, d: vec![(0.0, 0.0); nx * ny], frozen: Vec::new() }
    }

    fn at_grid(&self, i: usize, j: usize) -> (f64, f64) {
        self.d[j * self.nx + i]
    }

    /// The offset at `(u, v)` (bilinear between grid points; clamped).
    fn at(&self, u: f64, v: f64) -> (f64, f64) {
        let x = (u.clamp(0.0, 1.0) * (self.nx - 1) as f64).min((self.nx - 1) as f64);
        let y = (v.clamp(0.0, 1.0) * (self.ny - 1) as f64).min((self.ny - 1) as f64);
        let (i, j) = (x.floor() as usize, y.floor() as usize);
        let (i1, j1) = ((i + 1).min(self.nx - 1), (j + 1).min(self.ny - 1));
        let (fx, fy) = (x - i as f64, y - j as f64);
        let lerp = |a: (f64, f64), b: (f64, f64), t: f64| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        let top = lerp(self.at_grid(i, j), self.at_grid(i1, j), fx);
        let bot = lerp(self.at_grid(i, j1), self.at_grid(i1, j1), fx);
        lerp(top, bot, fy)
    }

    /// One dab at `c` (box units) with radii `r` (box units), moving by `step` (Push), as `brush`: each grid point
    /// inside the brush gets its new fetch offset — where its color now comes from, looked up in the map so far
    /// (`liquify.py`: dabs put on top of each other).
    fn dab(&mut self, brush: Brush, c: (f64, f64), r: (f64, f64), step: (f64, f64), k: f64, turn: f64, amount: f64) {
        let (nx, ny) = (self.nx, self.ny);
        let gx = |i: usize| i as f64 / (nx - 1) as f64;
        let gy = |j: usize| j as f64 / (ny - 1) as f64;
        let i0 = (((c.0 - r.0) * (nx - 1) as f64).floor().max(0.0)) as usize;
        let i1 = (((c.0 + r.0) * (nx - 1) as f64).ceil().min((nx - 1) as f64)).max(0.0) as usize;
        let j0 = (((c.1 - r.1) * (ny - 1) as f64).floor().max(0.0)) as usize;
        let j1 = (((c.1 + r.1) * (ny - 1) as f64).ceil().min((ny - 1) as f64)).max(0.0) as usize;
        if i0 > i1 || j0 > j1 {
            return;
        }
        // Every point reads the map as it was before this dab (the changes are written after).
        let mut changes = Vec::new();
        let p = amount; // (Restore / Smooth / Freeze / Thaw: the pressure)
        if matches!(brush, Brush::Freeze | Brush::Thaw) && self.frozen.is_empty() {
            if brush == Brush::Thaw {
                return;
            }
            self.frozen = vec![0.0; nx * ny];
        }
        for j in j0..=j1 {
            for i in i0..=i1 {
                let (u, v) = (gx(i), gy(j));
                let (x, y) = ((u - c.0) / r.0, (v - c.1) / r.1);
                let q = x * x + y * y;
                if q >= 1.0 {
                    continue;
                }
                let shape = (1.0 - q) * (1.0 - q);
                let at = j * nx + i;
                // (`mask_dab`: frozen spots are left alone, partly frozen less)
                if matches!(brush, Brush::Freeze | Brush::Thaw) {
                    let kk = shape * p.min(1.0);
                    let old = self.frozen[at];
                    self.frozen[at] = if brush == Brush::Freeze { old + (1.0 - old) * kk } else { old * (1.0 - kk) };
                    continue;
                }
                let free = 1.0 - self.frozen.get(at).copied().unwrap_or(0.0).clamp(0.0, 1.0);
                if free <= 0.0 {
                    continue;
                }
                if brush == Brush::Restore {
                    let f = 1.0 - shape * free * (0.25 * p).min(1.0);
                    let o = self.d[at];
                    changes.push((at, (o.0 * f, o.1 * f)));
                    continue;
                }
                if brush == Brush::Smooth {
                    // (a 3 × 3 average of the map before this dab, edges held)
                    let mut sum = (0.0, 0.0);
                    for dj in -1i64..=1 {
                        for di in -1i64..=1 {
                            let ii = (i as i64 + di).clamp(0, nx as i64 - 1) as usize;
                            let jj = (j as i64 + dj).clamp(0, ny as i64 - 1) as usize;
                            let o = self.at_grid(ii, jj);
                            sum = (sum.0 + o.0, sum.1 + o.1);
                        }
                    }
                    let blur = (sum.0 / 9.0, sum.1 / 9.0);
                    let f = shape * free * (0.5 * p).min(1.0);
                    let o = self.d[at];
                    changes.push((at, (o.0 + (blur.0 - o.0) * f, o.1 + (blur.1 - o.1) * f)));
                    continue;
                }
                let w = shape * k * free;
                // Where this spot now fetches from (box units).
                let src = match brush {
                    Brush::Push => (u - step.0 * w, v - step.1 * w),
                    Brush::Twirl => {
                        let a = -turn * w;
                        let (s, co) = a.sin_cos();
                        let (rx, ry) = (x * co - y * s, x * s + y * co);
                        (c.0 + rx * r.0, c.1 + ry * r.1)
                    }
                    Brush::Pinch => (u + (u - c.0) * amount * w, v + (v - c.1) * amount * w),
                    Brush::Bulge => (u - (u - c.0) * amount * w, v - (v - c.1) * amount * w),
                    _ => (u, v),
                };
                let o = self.at(src.0, src.1);
                changes.push((j * nx + i, (src.0 + o.0 - u, src.1 + o.1 - v)));
            }
        }
        for (k, d) in changes {
            self.d[k] = d;
        }
    }
}

/// The colors before the edit, looked up by spot: per track, per key row, the notes' `(start, end, sub)` by start (a
/// note takes colors from its own track only: Subchannels belong to their track).
pub(super) struct Colors {
    lo: i64,
    rows: Vec<Vec<(f64, f64, u32)>>,
}

impl Colors {
    pub(super) fn of<'a>(notes: impl Iterator<Item = &'a super::super::TNote> + Clone) -> Colors {
        let lo = notes.clone().map(|n| i64::from(n.pitch)).min().unwrap_or(0);
        let hi = notes.clone().map(|n| i64::from(n.pitch)).max().unwrap_or(0);
        let mut rows = vec![Vec::new(); (hi - lo + 1).max(1) as usize];
        for n in notes {
            rows[(i64::from(n.pitch) - lo) as usize].push((
                n.start as f64,
                n.start.saturating_add(n.dur.max(1)) as f64,
                n.sub,
            ));
        }
        for r in &mut rows {
            r.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        Colors { lo, rows }
    }

    /// The color at tick `t` on key `k` (nearest row with notes, then the note sounding there or the nearest by time).
    pub(super) fn at(&self, t: f64, k: f64) -> u32 {
        let n = self.rows.len() as i64;
        let want = (k.round() as i64 - self.lo).clamp(0, n - 1);
        for d in 0..n {
            for r in [want - d, want + d] {
                if !(0..n).contains(&r) {
                    continue;
                }
                let row = &self.rows[r as usize];
                if row.is_empty() {
                    continue;
                }
                let i = row.partition_point(|x| x.0 <= t);
                let mut best: Option<(f64, u32)> = None;
                for c in [i.checked_sub(1), Some(i)].into_iter().flatten() {
                    if let Some(&(s, e, sub)) = row.get(c) {
                        let dist = if t < s {
                            s - t
                        } else if t >= e {
                            t - e
                        } else {
                            0.0
                        };
                        if best.is_none_or(|b| dist < b.0) {
                            best = Some((dist, sub));
                        }
                    }
                }
                if let Some((_, sub)) = best {
                    return sub;
                }
            }
        }
        0
    }
}

impl Kernel for Liquify {
    fn growth(&self) -> Growth {
        Growth::Map
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let notes = &src.notes;
        let stroke = self.stroke.as_ref().filter(|s| s.points.iter().filter(|q| !q.pitch.is_nan()).count() >= 2);
        if notes.is_empty() || stroke.is_none() {
            for n in notes.iter() {
                if !out.emit(i128::from(n.start), i128::from(n.dur), i64::from(n.pitch), i64::from(n.vel), n) {
                    break;
                }
            }
            if stroke.is_none() {
                out.message = Some("Drag the brush over the notes in the Piano Roll to liquify their colors.".into());
            }
            return out.check();
        }
        let stroke = stroke.expect("checked");
        // The notes' box (ticks × keys).
        let t0 = notes.iter().map(|n| n.start).min().unwrap_or(0) as f64;
        let t1 = notes.iter().map(|n| n.start + n.dur.max(1)).max().unwrap_or(1) as f64;
        let k0 = notes.iter().map(|n| n.pitch).min().unwrap_or(0) as f64;
        let k1 = notes.iter().map(|n| n.pitch).max().unwrap_or(0) as f64 + 1.0;
        let (w, h) = ((t1 - t0).max(1.0), (k1 - k0).max(1.0));
        let unit = |t: f64, k: f64| ((t - t0) / w, (k - k0) / h);
        // The grid: GRID_LONG along the longer side (as seen at one beat per key), at least GRID_SHORT along the other.
        let (aw, ah) = (w / self.ppq, h);
        let (nx, ny) = if aw >= ah {
            (GRID_LONG, ((GRID_LONG as f64 * ah / aw).round() as usize).clamp(GRID_SHORT, GRID_LONG))
        } else {
            (((GRID_LONG as f64 * aw / ah).round() as usize).clamp(GRID_SHORT, GRID_LONG), GRID_LONG)
        };
        let mut map = Map::new(nx, ny);
        for (set, pts) in drags(&stroke.points, self.set) {
            let r = ((set.rb * self.ppq) / w, set.rk / h);
            let every = pts.len().div_ceil(MOST_DABS).max(1);
            let mut prev = unit(pts[0].0, pts[0].1);
            // (Restore / Smooth / Freeze / Thaw dab at every sample, the
            // first too)
            let lone = matches!(set.brush, Brush::Restore | Brush::Smooth | Brush::Freeze | Brush::Thaw);
            let from = if lone { 0 } else { 1 };
            for q in pts.iter().skip(from).step_by(every) {
                let c = unit(q.0, q.1);
                let step = (c.0 - prev.0, c.1 - prev.1);
                let amount = if lone { set.pressure } else { set.amount };
                map.dab(set.brush, c, r, step, set.strength, set.turn, amount);
                prev = c;
            }
        }
        let mut by_track: std::collections::BTreeMap<u16, Colors> = std::collections::BTreeMap::new();
        for tr in notes.iter().map(|n| n.track).collect::<std::collections::BTreeSet<_>>() {
            by_track.insert(tr, Colors::of(notes.iter().filter(move |n| n.track == tr)));
        }
        for n in notes.iter() {
            let colors = &by_track[&n.track];
            let (u, v) = unit(n.start as f64, f64::from(n.pitch) + 0.5);
            let (du, dv) = map.at(u, v);
            let (fu, fv) = ((u + du).clamp(0.0, 1.0), (v + dv).clamp(0.0, 1.0));
            let mut t = *n;
            t.sub = colors.at(t0 + fu * w, k0 + fv * h - 0.5);
            if !out.emit(i128::from(n.start), i128::from(n.dur), i64::from(n.pitch), i64::from(n.vel), &t) {
                break;
            }
        }
        out.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_map_fetches_from_the_spot_itself_and_a_push_from_behind() {
        let mut m = Map::new(17, 17);
        assert_eq!(m.at(0.3, 0.7), (0.0, 0.0));
        m.dab(Brush::Push, (0.5, 0.5), (0.25, 0.25), (0.1, 0.0), 1.0, 0.0, 0.0);
        let (du, dv) = m.at(0.5, 0.5);
        assert!((du + 0.1).abs() < 1e-9 && dv.abs() < 1e-9, "{du} {dv}");
        // Outside the brush nothing changes.
        assert_eq!(m.at(0.9, 0.9), (0.0, 0.0));
        // A twirl leaves the center and turns the rest.
        let mut t = Map::new(17, 17);
        t.dab(Brush::Twirl, (0.5, 0.5), (0.25, 0.25), (0.0, 0.0), 1.0, 0.5, 0.0);
        let c = t.at(0.5, 0.5);
        assert!(c.0.abs() < 1e-9 && c.1.abs() < 1e-9);
        assert_ne!(t.at(0.5 + 1.0 / 16.0, 0.5), (0.0, 0.0));
    }
}
