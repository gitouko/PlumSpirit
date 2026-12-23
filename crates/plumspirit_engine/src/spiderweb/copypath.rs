//! v1.4 (parity S23, S42): Spiderweb 1.8.3's Copy along a path (`notes/copypath.py`, read as data): a shape's notes
//! copied again and again along a path through points A, B, C, … — a note page like Claw or Strum.
//!
//! The points sit on the copies' corners: going up, A = the box's bottom-left corner and B = the last copy's top-right;
//! each run of the path going one way slides the corner from one point to the next, so the copies stay between its
//! points. Ported: straight stretches, One copy every / Number of copies, Speed Even / Speed up / Slow down (and
//! starting again at each point), Copies on the points (or evenly through them), half copies at the turns, Colours Keep
//! / Shift / Turn / One each, Flip each / Mirror, which copy is on top, Keep inside. Not ported (reported by
//! [`unported`]): bent stretches (Curve / Arc middle points), a pattern along the path, a custom Speed curve, growing
//! and turned copies.

use super::after::Row;
use super::curves::rne;
use super::fnum;
use crate::json::Value;

pub const MOST_POINTS: usize = 25;
pub const MOST_COPIES: usize = 10_000;
const FAR: f64 = 1e6;
const SAMPLES: usize = 1024;
const SPEED_POWER: f64 = 2.0;
/// A colour group's round (`custom.ROUND`): only the colour moves.
const ROUND: i64 = 1 << 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Even,
    Up,
    Down,
    Custom,
}

/// How stretches with a middle point of their own bend (`KINDS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Straight,
    Curve,
    Arc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colours {
    Keep,
    Shift,
    Turn,
    One,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flip {
    None,
    Each,
    Mirror,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Keys,
    Time,
    Both,
}

/// A page's settings (`PATH_DEFAULTS`), cleaned as `clean_path` does.
#[derive(Clone, Debug, PartialEq)]
pub struct PathCfg {
    /// B, C, …: [beats, keys] from the group's first start, lowest key.
    pub pts: Vec<[f64; 2]>,
    /// Some stretch has a middle point of its own.
    pub mids: bool,
    /// "straight" (else "curve" / "arc").
    pub straight: bool,
    /// v1.4 P44: how bent stretches bend, and each stretch's own middle point (None: half way, straight).
    pub kind: Kind,
    pub mid_pts: Vec<Option<[f64; 2]>>,
    /// v1.4 P44: Speed Custom's curve ([copy, place, bend], `clean_curve`).
    pub curve: Option<Vec<[f64; 3]>>,
    pub every_mode: bool,
    pub every: f64,
    pub count: usize,
    pub k: f64,
    pub speed: Speed,
    /// A custom Speed curve that is not straight.
    pub bent_curve: bool,
    pub restart: bool,
    pub size: [f64; 2],
    pub turn: [f64; 2],
    pub colours: Colours,
    pub step: i64,
    pub most: i64,
    pub flip: Flip,
    pub way: Way,
    pub top_last: bool,
    pub half: bool,
    pub anchor: bool,
    pub inside: bool,
    pub low: i64,
    pub high: i64,
    pub pattern: bool,
    pub grp: [f64; 4],
}

impl Default for PathCfg {
    fn default() -> PathCfg {
        PathCfg {
            pts: Vec::new(),
            mids: false,
            straight: true,
            kind: Kind::Straight,
            mid_pts: Vec::new(),
            curve: None,
            every_mode: true,
            every: 0.25,
            count: 8,
            k: 0.25,
            speed: Speed::Even,
            bent_curve: false,
            restart: false,
            size: [100.0, 100.0],
            turn: [0.0, 0.0],
            colours: Colours::Keep,
            step: 1,
            most: 15,
            flip: Flip::None,
            way: Way::Keys,
            top_last: true,
            half: true,
            anchor: true,
            inside: false,
            low: 0,
            high: 127,
            pattern: false,
            grp: [0.0; 4],
        }
    }
}

fn pt(v: &Value) -> Option<[f64; 2]> {
    let a = v.as_arr()?;
    let (b, p) = (fnum(a.first()?)?, fnum(a.get(1)?)?);
    (b.is_finite() && p.is_finite() && b.abs() <= FAR && p.abs() <= FAR).then_some([b, p])
}

fn num(v: Option<&Value>, lo: f64, hi: f64) -> Option<f64> {
    let v = fnum(v?)?;
    v.is_finite().then(|| v.clamp(lo, hi))
}

/// A page's settings from a file → valid ones, or None when there are none
/// or the page does nothing (no B yet) (`clean_path`).
pub fn clean_path(c: Option<&Value>) -> Option<PathCfg> {
    let c = c?;
    if !matches!(c, Value::Obj(_)) {
        return None;
    }
    let mut o = PathCfg::default();
    let (pts, mids): (Option<Vec<Value>>, Vec<Value>) = match c.get("pts") {
        Some(Value::Arr(a)) => {
            (Some(a.clone()), c.get("mids").and_then(Value::as_arr).map(<[Value]>::to_vec).unwrap_or_default())
        }
        _ => match c.get("b") {
            Some(b) if !matches!(b, Value::Null) => {
                (Some(vec![b.clone()]), vec![c.get("mid").cloned().unwrap_or(Value::Null)])
            }
            _ => (None, Vec::new()),
        },
    };
    let pts = pts.filter(|p| !p.is_empty())?;
    for p in pts.iter().take(MOST_POINTS) {
        o.pts.push(pt(p)?);
    }
    o.mid_pts = (0..o.pts.len())
        .map(|i| mids.get(i).and_then(|m| if matches!(m, Value::Null) { None } else { pt(m) }))
        .collect();
    o.mids = o.mid_pts.iter().any(Option::is_some);
    let flag = |k: &str| c.get(k).and_then(Value::as_bool);
    if let Some(v) = flag("half") {
        o.half = v;
    }
    if let Some(v) = flag("anchor") {
        o.anchor = v;
    }
    if let Some(v) = flag("inside") {
        o.inside = v;
    }
    let s = |k: &str| c.get(k).and_then(Value::as_str);
    match s("kind") {
        Some("curve") => {
            o.straight = false;
            o.kind = Kind::Curve;
        }
        Some("arc") => {
            o.straight = false;
            o.kind = Kind::Arc;
        }
        _ => {}
    }
    match s("mode") {
        Some("count") => o.every_mode = false,
        Some("every") => o.every_mode = true,
        _ => {}
    }
    o.speed = match s("speed") {
        Some("up") => Speed::Up,
        Some("down") => Speed::Down,
        Some("custom") => Speed::Custom,
        _ => Speed::Even,
    };
    o.colours = match s("colours") {
        Some("shift") => Colours::Shift,
        Some("turn") => Colours::Turn,
        Some("one") => Colours::One,
        _ => Colours::Keep,
    };
    o.flip = match s("flip") {
        Some("each") => Flip::Each,
        Some("mirror") => Flip::Mirror,
        _ => Flip::None,
    };
    o.way = match s("way") {
        Some("time") => Way::Time,
        Some("both") => Way::Both,
        _ => Way::Keys,
    };
    if s("top") == Some("first") {
        o.top_last = false;
    }
    let whole = |v: f64| rne(v) as i64;
    if let Some(v) = num(c.get("every").or(Some(&Value::Num(o.every))), 1e-6, 1024.0) {
        o.every = v;
    }
    if let Some(v) = num(c.get("count").or(Some(&Value::Num(8.0))), 2.0, 10_000.0) {
        o.count = whole(v) as usize;
    }
    if let Some(v) = num(c.get("k").or(Some(&Value::Num(o.k))), 1e-9, 1e9) {
        o.k = v;
    }
    if let Some(v) = num(c.get("step").or(Some(&Value::Num(1.0))), -15.0, 15.0) {
        o.step = whole(v);
    }
    if let Some(v) = num(c.get("most").or(Some(&Value::Num(15.0))), 15.0, 16.0) {
        o.most = whole(v);
    }
    if let Some(v) = num(c.get("low").or(Some(&Value::Num(0.0))), 0.0, 255.0) {
        o.low = whole(v);
    }
    if let Some(v) = num(c.get("high").or(Some(&Value::Num(127.0))), 0.0, 255.0) {
        o.high = whole(v);
    }
    for (key, lo, hi, dst) in [("size", 1.0, 1000.0, &mut o.size), ("turn", -36000.0, 36000.0, &mut o.turn)] {
        if let Some(a) = c.get(key).and_then(Value::as_arr)
            && a.len() == 2
            && let (Some(x), Some(y)) = (num(a.first(), lo, hi), num(a.get(1), lo, hi))
        {
            *dst = [x, y];
        }
    }
    if o.low > o.high {
        std::mem::swap(&mut o.low, &mut o.high);
    }
    o.pattern = c.get("pattern").is_some_and(|p| !matches!(p, Value::Null));
    o.curve = clean_curve(c.get("curve"));
    // A custom Speed curve: straight from corner to corner = Even.
    if let Some(g) = c.get("curve").and_then(Value::as_arr)
        && g.len() >= 2
    {
        o.bent_curve = g.iter().enumerate().any(|(i, p)| {
            let a = p.as_arr().unwrap_or(&[]);
            let u = a.first().and_then(fnum).unwrap_or(0.0);
            let v = a.get(1).and_then(fnum).unwrap_or(0.0);
            let m = a.get(2).and_then(fnum).unwrap_or(0.5);
            (u - v).abs() >= 1e-9 || ((m - 0.5).abs() >= 1e-9 && i != g.len() - 1)
        });
    }
    o.restart = match flag("restart") {
        Some(v) => v,
        None => o.every_mode && matches!(o.speed, Speed::Up | Speed::Down),
    };
    if let Some(a) = c.get("grp").and_then(Value::as_arr)
        && a.len() == 4
    {
        let g: Vec<Option<f64>> = a.iter().map(|v| num(Some(v), -FAR, FAR)).collect();
        if g.iter().all(Option::is_some) {
            for (d, v) in o.grp.iter_mut().zip(g) {
                *d = v.unwrap_or(0.0);
            }
        }
    }
    Some(o)
}

/// What of a page this port does not make (None: all of it). Since v1.4 P44 bent stretches, a custom Speed curve and
/// grown / turned copies are made (grown / turned copies from the notes, as Spiderweb does for a shape it can't draw
/// again: rows sampled like a stretched picture, notes turned as a Turn step turns them).
pub fn unported(c: &PathCfg) -> Option<&'static str> {
    if c.pattern { Some("a pattern along the path") } else { None }
}

const CURVE_POINTS: usize = 200;

/// `clean_curve`: a Speed curve → points from [0, 0] to [1, 1], both rising, bends within 0.02 … 0.98, or None.
pub fn clean_curve(g: Option<&Value>) -> Option<Vec<[f64; 3]>> {
    let g = g?.as_arr()?;
    if g.len() < 2 {
        return None;
    }
    let mut out: Vec<[f64; 3]> = Vec::new();
    for p in g.iter().take(CURVE_POINTS) {
        let a = p.as_arr()?;
        if !(a.len() == 2 || a.len() == 3) {
            return None;
        }
        let u = num(a.first(), 0.0, 1.0)?;
        let v = num(a.get(1), 0.0, 1.0)?;
        let m = num(Some(a.get(2).unwrap_or(&Value::Num(0.5))), 0.02, 0.98)?;
        match out.last() {
            Some(l) => {
                let (lu, lv) = (l[0], l[1]);
                out.push([u.max(lu), v.max(lv), m]);
            }
            None => out.push([u, v, m]),
        }
    }
    let n = out.len();
    out[0][0] = 0.0;
    out[0][1] = 0.0;
    out[n - 1][0] = 1.0;
    out[n - 1][1] = 1.0;
    Some(out)
}

/// `bent`: a stretch 0…1 bent so its middle is at height m.
fn bent(t: f64, m: f64) -> f64 {
    if (m - 0.5).abs() < 1e-9 {
        t
    } else if m < 0.5 {
        t.powf(m.ln() / 0.5f64.ln())
    } else {
        1.0 - (1.0 - t).powf((1.0 - m).ln() / 0.5f64.ln())
    }
}

/// `curve_at`: places 0…1 along the path for copies u 0…1.
fn curve_at(curve: &[[f64; 3]], u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    let mut out = 0.0;
    for w in curve.windows(2) {
        let ([u0, p0, m], [u1, p1, _]) = (w[0], w[1]);
        if u >= u0 && u <= u1 {
            let t = if u1 > u0 { (u - u0) / (u1 - u0) } else { 1.0 };
            out = p0 + (p1 - p0) * bent(t, m);
        }
    }
    out
}

/// `arc_centre`: the circle through (0, 0), m and b, round on screen (k
/// beats per key): its middle and the three points on screen.
fn arc_centre(b: [f64; 2], m: [f64; 2], k: f64) -> Option<(f64, f64, [[f64; 2]; 3])> {
    let pts = [[0.0, 0.0], [m[0] / k, m[1]], [b[0] / k, b[1]]];
    let ([ax, ay], [mx, my], [bx, by]) = (pts[0], pts[1], pts[2]);
    let d = 2.0 * (ax * (my - by) + mx * (by - ay) + bx * (ay - my));
    let size = pts.iter().flatten().map(|v| v.abs()).fold(0.0, f64::max).max(1e-9);
    if d.abs() < 1e-9 * size * size {
        return None;
    }
    let s = |x: f64, y: f64| x * x + y * y;
    let ux = (s(ax, ay) * (my - by) + s(mx, my) * (by - ay) + s(bx, by) * (ay - my)) / d;
    let uy = (s(ax, ay) * (bx - mx) + s(mx, my) * (ax - bx) + s(bx, by) * (mx - ax)) / d;
    Some((ux, uy, pts))
}

/// `arc_points`: the circle's piece from (0, 0) through m to b.
fn arc_points(b: [f64; 2], m: [f64; 2], k: f64, n: usize) -> Option<Vec<[f64; 2]>> {
    let (ux, uy, pts) = arc_centre(b, m, k)?;
    let tau = std::f64::consts::TAU;
    let ang = |p: [f64; 2]| (p[1] - uy).atan2(p[0] - ux);
    let (a0, am, a1) = (ang(pts[0]), ang(pts[1]), ang(pts[2]));
    let mut span = (a1 - a0).rem_euclid(tau);
    if (am - a0).rem_euclid(tau) > span {
        span -= tau;
    }
    let r = (pts[0][0] - ux).hypot(pts[0][1] - uy);
    Some(
        (0..n)
            .map(|j| {
                let t = if n > 1 { j as f64 / (n - 1) as f64 } else { 0.0 };
                let a = a0 + t * span;
                [(ux + r * a.cos()) * k, uy + r * a.sin()]
            })
            .collect(),
    )
}

/// `_stretch`: one stretch's points from (0, 0) to b, bent through m.
fn stretch(b: [f64; 2], m: Option<[f64; 2]>, kind: Kind, k: f64, n: usize) -> Vec<[f64; 2]> {
    let t = |j: usize| {
        if n > 1 { j as f64 / (n - 1) as f64 } else { 0.0 }
    };
    if let Some(m) = m {
        if kind == Kind::Curve {
            let c = [2.0 * m[0] - b[0] / 2.0, 2.0 * m[1] - b[1] / 2.0];
            return (0..n)
                .map(|j| {
                    let t = t(j);
                    [2.0 * (1.0 - t) * t * c[0] + t * t * b[0], 2.0 * (1.0 - t) * t * c[1] + t * t * b[1]]
                })
                .collect();
        }
        if kind == Kind::Arc
            && let Some(a) = arc_points(b, m, k, n)
        {
            return a;
        }
    }
    (0..n).map(|j| [t(j) * b[0], t(j) * b[1]]).collect()
}

/// `bend_of`: stretch i's own middle point, or None (straight).
fn bend_of(c: &PathCfg, i: usize) -> Option<[f64; 2]> {
    if c.kind == Kind::Straight { None } else { c.mid_pts.get(i).copied().flatten() }
}

/// `_stretch_peak`: beats from the stretch's start where it turns back in keys inside it, or None.
fn stretch_peak(b: [f64; 2], m: [f64; 2], kind: Kind, k: f64) -> Option<f64> {
    if kind == Kind::Curve {
        let (cb, ck) = (2.0 * m[0] - b[0] / 2.0, 2.0 * m[1] - b[1] / 2.0);
        if (2.0 * ck - b[1]).abs() > 1e-12 {
            let t = ck / (2.0 * ck - b[1]);
            if 1e-9 < t && t < 1.0 - 1e-9 {
                return Some(2.0 * (1.0 - t) * t * cb + t * t * b[0]);
            }
        }
        return None;
    }
    let pts = arc_points(b, m, k, SAMPLES)?;
    let dk: Vec<f64> = pts.windows(2).map(|w| w[1][1] - w[0][1]).collect();
    let moving: Vec<f64> = dk.iter().copied().filter(|d| d.abs() > 1e-9).collect();
    if moving.len() < 2 || !moving.windows(2).any(|w| w[0].signum() != w[1].signum()) {
        return None;
    }
    Some(arc_centre(b, m, k)?.0 * k)
}

fn sign(v: f64) -> i32 {
    if v > 1e-9 {
        1
    } else if v < -1e-9 {
        -1
    } else {
        0
    }
}

/// A, B, C, … (`all_points`; A = `corner_a`).
fn all_points(c: &PathCfg, size: (f64, f64)) -> Vec<[f64; 2]> {
    let (w, h) = size;
    let b = c.pts[0];
    let a = [if b[0] >= w / 2.0 { 0.0 } else { w }, if b[1] >= h / 2.0 { 0.0 } else { h }];
    std::iter::once(a).chain(c.pts.iter().copied()).collect()
}

/// The path's runs going one way: (first stretch, last stretch, time way, key way).
fn runs(pts: &[[f64; 2]]) -> Vec<(usize, usize, i32, i32)> {
    let mut out: Vec<(usize, usize, i32, i32)> = Vec::new();
    for i in 0..pts.len().saturating_sub(1) {
        let (dt, dk) = (sign(pts[i + 1][0] - pts[i][0]), sign(pts[i + 1][1] - pts[i][1]));
        if let Some(last) = out.last_mut() {
            let (s, _, wt, wk) = *last;
            if !(dt != 0 && wt != 0 && dt != wt) && !(dk != 0 && wk != 0 && dk != wk) {
                *last = (s, i, if wt != 0 { wt } else { dt }, if wk != 0 { wk } else { dk });
                continue;
            }
        }
        out.push((i, i, dt, dk));
    }
    out.into_iter().map(|(s, e, wt, wk)| (s, e, if wt != 0 { wt } else { 1 }, if wk != 0 { wk } else { 1 })).collect()
}

/// The path sampled (`_track`, straight stretches): points, the corner as
/// parts of the box, the run, does it go down there.
struct Track {
    p: Vec<[f64; 2]>,
    f: Vec<[f64; 2]>,
    run: Vec<usize>,
    down: Vec<bool>,
}

fn track(c: &PathCfg, size: (f64, f64)) -> Track {
    let pts = all_points(c, size);
    let n = SAMPLES;
    let (t0, t_span) = (pts[0][0], pts[pts.len() - 1][0] - pts[0][0]);
    let segs: Vec<Vec<[f64; 2]>> = (0..pts.len() - 1)
        .map(|i| {
            let d = [pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1]];
            let m = bend_of(c, i).map(|m| [m[0] - pts[i][0], m[1] - pts[i][1]]);
            stretch(d, m, c.kind, c.k, n).into_iter().map(|q| [pts[i][0] + q[0], pts[i][1] + q[1]]).collect()
        })
        .collect();
    let mut tr = Track { p: Vec::new(), f: Vec::new(), run: Vec::new(), down: Vec::new() };
    for (r, (s, e, mut wt, wk)) in runs(&pts).into_iter().enumerate() {
        let mut r0 = pts[s];
        let mut span = [pts[e + 1][0] - pts[s][0], pts[e + 1][1] - pts[s][1]];
        if !c.anchor {
            r0[0] = t0;
            span[0] = t_span;
            wt = if t_span >= 0.0 { 1 } else { -1 };
        }
        for seg in &segs[s..=e] {
            for (j, q) in seg.iter().enumerate() {
                let mut f = [0.0; 2];
                for k in 0..2 {
                    if span[k].abs() > 1e-9 {
                        f[k] = ((q[k] - r0[k]) / span[k]).clamp(0.0, 1.0);
                    }
                }
                if wt < 0 {
                    f[0] = 1.0 - f[0];
                }
                if wk < 0 {
                    f[1] = 1.0 - f[1];
                }
                let dk = if j + 1 < seg.len() { seg[j + 1][1] - q[1] } else { q[1] - seg[j - 1][1] };
                tr.p.push(*q);
                tr.f.push(f);
                tr.run.push(r);
                tr.down.push(dk < -1e-9 || (dk.abs() <= 1e-9 && wk < 0));
            }
        }
    }
    tr
}

fn eased(u: f64, c: &PathCfg) -> f64 {
    match c.speed {
        Speed::Up => u.powf(SPEED_POWER),
        Speed::Down => 1.0 - (1.0 - u).powf(SPEED_POWER),
        Speed::Custom => c.curve.as_deref().map_or(u, |g| curve_at(g, u)),
        Speed::Even => u,
    }
}

fn unease(u: f64, c: &PathCfg) -> f64 {
    match c.speed {
        Speed::Up => u.powf(1.0 / SPEED_POWER),
        Speed::Down => 1.0 - (1.0 - u).powf(1.0 / SPEED_POWER),
        Speed::Custom => match c.curve.as_deref() {
            // (read backwards: always rising a little, so flat parts read too)
            Some(g) => {
                let mut steps: Vec<f64> = (0..=SAMPLES).map(|i| i as f64 / SAMPLES as f64).collect();
                steps.extend(g.iter().map(|p| p[0]));
                steps.sort_by(f64::total_cmp);
                steps.dedup();
                let places: Vec<f64> = steps.iter().map(|&s| curve_at(g, s) + s * 1e-9).collect();
                let last = places[places.len() - 1];
                let xs: Vec<f64> = places.iter().map(|p| p / last).collect();
                interp1(u, &xs, &steps)
            }
            None => u,
        },
        Speed::Even => u,
    }
}

/// `np.interp` (xs rising).
fn interp1(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    if x <= xs[0] {
        return ys[0];
    }
    let n = xs.len();
    if x >= xs[n - 1] {
        return ys[n - 1];
    }
    let j = xs.partition_point(|v| *v <= x).max(1);
    let (x0, x1) = (xs[j - 1], xs[j]);
    if x1 <= x0 {
        return ys[j];
    }
    ys[j - 1] + (ys[j] - ys[j - 1]) * (x - x0) / (x1 - x0)
}

/// `speed_of(cfg) == "even"`: Even, or a Custom line still straight.
fn even(c: &PathCfg) -> bool {
    c.speed == Speed::Even || (c.speed == Speed::Custom && !c.bent_curve)
}

type Spans = Vec<(usize, usize)>;

#[allow(clippy::type_complexity)]
fn run_places(along: &[f64], spans: &Spans, c: &PathCfg) -> (Vec<(f64, f64)>, Vec<(f64, f64)>) {
    let total = along[along.len() - 1];
    if c.restart {
        return (
            vec![(0.0, 1.0); spans.len()],
            spans.iter().map(|&(lo, hi)| (along[lo], along[hi] - along[lo])).collect(),
        );
    }
    (
        spans.iter().map(|&(lo, hi)| (unease(along[lo] / total, c), unease(along[hi] / total, c))).collect(),
        vec![(0.0, total); spans.len()],
    )
}

fn linspace(a: f64, b: f64, n: usize) -> Vec<f64> {
    match n {
        0 => Vec::new(),
        1 => vec![a],
        _ => (0..n).map(|i| a + (b - a) * i as f64 / (n - 1) as f64).collect(),
    }
}

/// Lengths along the path (in run lo..hi's) → places along the samples.
fn along_pos(along: &[f64], lo: usize, hi: usize, at: &[f64]) -> Vec<f64> {
    let seg = &along[lo..=hi];
    let top = (hi - lo).saturating_sub(1);
    at.iter()
        .map(|&x| {
            let j = (seg.partition_point(|&s| s <= x) as i64 - 1).clamp(0, top as i64) as usize;
            let nx = (j + 1).min(hi - lo);
            let gap = seg[nx] - seg[j];
            let f = if gap > 0.0 { (x - seg[j]) / gap } else { 0.0 };
            (lo + j) as f64 + f.clamp(0.0, 1.0)
        })
        .collect()
}

fn counted(along: &[f64], spans: &Spans, count: usize, c: &PathCfg) -> Vec<f64> {
    let total = along[along.len() - 1];
    if total <= 0.0 {
        return vec![0.0; count];
    }
    let spans: Spans =
        if count < 2 * spans.len() { vec![(spans[0].0, spans[spans.len() - 1].1)] } else { spans.clone() };
    let (v, scale) = run_places(along, &spans, c);
    let room: Vec<f64> = if c.restart {
        spans.iter().map(|&(lo, hi)| along[hi] - along[lo]).collect()
    } else {
        v.iter().map(|&(a, b)| b - a).collect()
    };
    let sum: f64 = room.iter().sum();
    let extra = count - 2 * spans.len();
    let share: Vec<f64> = room.iter().map(|r| if sum > 0.0 { r / sum * extra as f64 } else { 0.0 }).collect();
    let mut n: Vec<usize> = share.iter().map(|s| s.floor() as usize).collect();
    let left = extra - n.iter().sum::<usize>();
    let mut order: Vec<usize> = (0..n.len()).collect();
    order.sort_by(|&a, &b| (n[a] as f64 - share[a]).total_cmp(&(n[b] as f64 - share[b])));
    for &i in order.iter().take(left) {
        n[i] += 1;
    }
    let mut pos = Vec::new();
    for (i, &(lo, hi)) in spans.iter().enumerate() {
        let (a, b) = v[i];
        let (s0, length) = scale[i];
        let at: Vec<f64> = linspace(a, b, n[i] + 2).into_iter().map(|u| s0 + eased(u, c) * length).collect();
        pos.extend(along_pos(along, lo, hi, &at));
    }
    pos
}

fn spaced(along: &[f64], spans: &Spans, count: usize) -> (Vec<f64>, Vec<f64>) {
    let step = along[along.len() - 1] / count.saturating_sub(1).max(1) as f64;
    let (mut pos, mut steps) = (Vec::new(), Vec::new());
    for &(lo, hi) in spans {
        let room = along[hi] - along[lo];
        let n = if step > 0.0 { ((room / step + 0.5 + 1e-6).floor() as usize).clamp(1, MOST_COPIES) } else { 1 };
        pos.extend(along_pos(along, lo, hi, &linspace(along[lo], along[hi], n + 1)));
        steps.push(room / n as f64);
    }
    pos.truncate(MOST_COPIES);
    (pos, steps)
}

fn every(along: &[f64], start: &[f64], spans: &Spans, every: f64, c: &PathCfg) -> (Vec<f64>, Vec<f64>) {
    let (mut pos, mut steps) = (Vec::new(), Vec::new());
    let (v, scale) = if along[along.len() - 1] > 0.0 {
        let (v, s) = run_places(along, spans, c);
        (v, Some(s))
    } else {
        (vec![(0.0, 1.0); spans.len()], None)
    };
    for (i, &(lo, hi)) in spans.iter().enumerate() {
        let (a, b) = v[i];
        let (span, room) = ((start[hi] - start[lo]).abs(), along[hi] - along[lo]);
        let n = ((span / every + 1e-9) as usize).min(MOST_COPIES);
        let step = if span > 0.0 { room * every / span } else { 0.0 };
        let at: Vec<f64> = if n > 0 && c.restart {
            (0..=n).map(|j| along[lo] + eased(j as f64 / n as f64, c) * n as f64 * step).collect()
        } else if n > 0
            && let Some(sc) = &scale
        {
            let (s0, length) = sc[i];
            (0..=n).map(|j| s0 + eased(a + j as f64 * (every / span) * (b - a), c) * length).collect()
        } else {
            vec![along[lo]]
        };
        pos.extend(along_pos(along, lo, hi, &at));
        steps.push(step);
    }
    pos.truncate(MOST_COPIES);
    (pos, steps)
}

/// A half copy's cut: beats from the group's start, which side stays (1:
/// before), key, which side stays (1: at or under), mirrored at the point.
type Cut = Option<[f64; 5]>;

#[allow(clippy::too_many_arguments)]
fn halves(
    p: &[[f64; 2]], val: &[f64], moved: &[[f64; 2]], f: &[[f64; 2]], down: &[bool], spans: &Spans, steps: &[f64],
    ways: &[(i32, i32)], size: (f64, f64),
) -> Vec<(f64, [f64; 2], [f64; 2], bool, Cut)> {
    let mut out = Vec::new();
    let (wide, tall) = size;
    for r in 0..spans.len().saturating_sub(1) {
        if ways[r].1 == ways[r + 1].1 {
            continue;
        }
        let (hi, lo2) = (spans[r].1, spans[r + 1].0);
        let [at, key] = p[hi];
        let under = if ways[r].1 > 0 { 1.0 } else { -1.0 };
        let (b, step) = (hi, steps[r]);
        if hi == 0 || step <= 0.0 {
            continue;
        }
        let o = hi - 1;
        if (val[b] - val[o]).abs() <= 1e-12 {
            continue;
        }
        let d = [moved[b][0] - moved[o][0], moved[b][1] - moved[o][1]];
        if d[0].abs() <= 1e-12 || d[1] * under < -1e-12 {
            continue;
        }
        let keep = if d[0] > 0.0 { 1.0 } else { -1.0 };
        for k in 1..MOST_COPIES {
            let a = k as f64 * step / (val[b] - val[o]).abs();
            let mv = [moved[b][0] + a * d[0], moved[b][1] + a * d[1]];
            if (keep > 0.0 && mv[0] >= at - 1e-9) || (keep < 0.0 && mv[0] + wide <= at + 1e-9) {
                break;
            }
            if (under > 0.0 && mv[1] > key + 1e-9) || (under < 0.0 && mv[1] + tall < key - 1e-9) {
                break;
            }
            if (mv[0] - moved[b][0]).abs() > wide + 1e-9 || (mv[1] - moved[b][1]).abs() > tall + 1e-9 {
                break;
            }
            let fr = [f[b][0] + a * (f[b][0] - f[o][0]), f[b][1] + a * (f[b][1] - f[o][1])];
            let kk = k as f64;
            out.push((hi as f64 + 0.1 + 0.3 * kk / (kk + 1.0), mv, fr, down[b], Some([at, keep, key, under, 0.0])));
            out.push((lo2 as f64 - 0.1 - 0.3 * kk / (kk + 1.0), mv, fr, down[b], Some([at, keep, key, under, 1.0])));
        }
    }
    out
}

/// One copy: how far it moves (beats, keys), does the path go down there, its half-copy cut.
struct Place {
    moved: [f64; 2],
    /// Its corner on the path (beats, keys from the group's box), the point it grows / shrinks round.
    corner: [f64; 2],
    falls: bool,
    cut: Cut,
}

/// Every copy (`_places`); the first moves nowhere.
fn places(c: &PathCfg, size: (f64, f64)) -> Vec<Place> {
    let tr = track(c, size);
    let m = tr.p.len();
    let moved: Vec<[f64; 2]> =
        tr.p.iter().zip(&tr.f).map(|(p, f)| [p[0] - f[0] * size.0, p[1] - f[1] * size.1]).collect();
    let nruns = tr.run.iter().max().map_or(0, |r| r + 1);
    let mut spans: Spans = (0..nruns)
        .map(|r| {
            let first = tr.run.iter().position(|&x| x == r).unwrap_or(0);
            let last = tr.run.iter().rposition(|&x| x == r).unwrap_or(0);
            (first, last)
        })
        .collect();
    let ways: Vec<(i32, i32)> = runs(&all_points(c, size)).into_iter().map(|(_, _, wt, wk)| (wt, wk)).collect();
    let with_halves = c.half && even(c) && c.anchor;
    if !c.anchor {
        spans = vec![(0, m - 1)];
    }
    let mut along = vec![0.0; m];
    for j in 1..m {
        let step = if tr.run[j] == tr.run[j - 1] {
            ((moved[j][0] - moved[j - 1][0]) / c.k).hypot(moved[j][1] - moved[j - 1][1])
        } else {
            0.0
        };
        along[j] = along[j - 1] + step;
    }
    let mut half = Vec::new();
    let mut pos: Vec<f64> = if !c.every_mode {
        if with_halves {
            let (pos, steps) = spaced(&along, &spans, c.count);
            half = halves(&tr.p, &along, &moved, &tr.f, &tr.down, &spans, &steps, &ways, size);
            pos
        } else {
            counted(&along, &spans, c.count, c)
        }
    } else {
        let starts: Vec<f64> = moved.iter().map(|q| q[0]).collect();
        let (mut pos, steps) = every(&along, &starts, &spans, c.every, c);
        for &(_, hi) in &spans[..spans.len() - 1] {
            let h = hi as f64;
            if !pos.contains(&h) {
                pos.push(h);
            }
        }
        pos.sort_by(f64::total_cmp);
        if with_halves {
            half = halves(&tr.p, &along, &moved, &tr.f, &tr.down, &spans, &steps, &ways, size);
        }
        pos.truncate(MOST_COPIES);
        pos
    };
    if pos.is_empty() {
        pos.push(0.0);
    }
    let mut out: Vec<(f64, Place)> = pos
        .iter()
        .map(|&x| {
            let j = (x.floor() as i64).clamp(0, m as i64 - 2) as usize;
            let u = x - j as f64;
            let mv =
                [moved[j][0] + u * (moved[j + 1][0] - moved[j][0]), moved[j][1] + u * (moved[j + 1][1] - moved[j][1])];
            let falls = tr.down[if u >= 1.0 { j + 1 } else { j }];
            let corner = [
                (tr.f[j][0] + u * (tr.f[j + 1][0] - tr.f[j][0])) * size.0,
                (tr.f[j][1] + u * (tr.f[j + 1][1] - tr.f[j][1])) * size.1,
            ];
            (x, Place { moved: mv, corner, falls, cut: None })
        })
        .collect();
    if !half.is_empty() {
        for (at, mv, fr, dn, ct) in half {
            out.push((at, Place { moved: mv, corner: [fr[0] * size.0, fr[1] * size.1], falls: dn, cut: ct }));
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.truncate(MOST_COPIES);
    }
    let mut out: Vec<Place> = out.into_iter().map(|(_, p)| p).collect();
    out[0].moved = [0.0, 0.0];
    out
}

/// How many copies a page makes of a box of `size` (beats, keys), half copies included (for bounds).
pub fn copies_for(c: &PathCfg, size: (f64, f64)) -> usize {
    if c.pts.is_empty() { 1 } else { places(c, size).len() }
}

/// Beats from the group's first start where the path first turns back in
/// keys (straight stretches: a point where it turns), or None.
fn peak(c: &PathCfg, size: (f64, f64)) -> Option<f64> {
    let pts = all_points(c, size);
    let mut last = 0;
    for i in 0..pts.len() - 1 {
        let b = [pts[i + 1][0] - pts[i][0], pts[i + 1][1] - pts[i][1]];
        let dk = sign(b[1]);
        if dk != 0 && last != 0 && dk != last {
            return Some(pts[i][0]);
        }
        if let Some(m) = bend_of(c, i)
            && let Some(got) = stretch_peak(b, [m[0] - pts[i][0], m[1] - pts[i][1]], c.kind, c.k)
        {
            return Some(pts[i][0] + got);
        }
        if dk != 0 {
            last = dk;
        }
    }
    None
}

/// `scaled`: notes grown / shrunk `s` times round (tick `at`, key `key`); each key row then = the row it came from
/// (nearest), like a stretched picture.
fn scaled(x: &[Row], s: f64, at: f64, key: f64) -> Vec<Row> {
    if x.is_empty() {
        return Vec::new();
    }
    let mut xs: Vec<Row> = x.to_vec();
    xs.sort_by_key(|r| r[2]);
    let (lo, hi) = (xs[0][2], xs[xs.len() - 1][2]);
    let r0 = (key + (lo as f64 - 0.5 - key) * s - 1e-9).ceil() as i64;
    let r1 = (key + (hi as f64 + 0.5 - key) * s - 1e-9).floor() as i64;
    let rows: Vec<i64> = if r1 >= r0 {
        (r0..=r1).collect()
    } else {
        vec![(key + ((lo + hi) as f64 / 2.0 - key) * s).round_ties_even() as i64]
    };
    let mut out = Vec::new();
    for row in rows {
        let src = ((key + (row as f64 - key) / s).round_ties_even() as i64).clamp(lo, hi);
        let a = xs.partition_point(|r| r[2] < src);
        let b = xs.partition_point(|r| r[2] <= src);
        for r in &xs[a..b] {
            let mut o = *r;
            o[2] = row;
            let start = (at + (r[0] as f64 - at) * s).round_ties_even() as i64;
            o[1] = ((at + (r[1] as f64 - at) * s).round_ties_even() as i64).max(start + 1);
            o[0] = start;
            out.push(o);
        }
    }
    out
}

fn flipped(x: &mut [Row], b: (i64, i64, i64, i64), way: Way) {
    for r in x.iter_mut() {
        if matches!(way, Way::Keys | Way::Both) {
            r[2] = b.2 + b.3 - r[2];
        }
        if matches!(way, Way::Time | Way::Both) {
            let s = r[0];
            r[0] = b.0 + b.1 - r[1];
            r[1] = b.0 + b.1 - s;
        }
    }
}

/// Copy i's colour groups (`coloured`, without colour rounds of their own).
fn coloured(t: i64, i: i64, c: &PathCfg, own: &[i64]) -> i64 {
    let (lap, t) = (t.div_euclid(ROUND), t.rem_euclid(ROUND));
    let (k, n) = match c.colours {
        Colours::Shift => (t + i * c.step, c.most),
        Colours::Turn => (own.partition_point(|&o| o < t) as i64 + i * c.step, own.len() as i64),
        Colours::One => (i * c.step, c.most),
        Colours::Keep => return t + lap * ROUND,
    };
    let got = if c.colours == Colours::Turn { own[k.rem_euclid(n) as usize] } else { k.rem_euclid(n) };
    got + lap * ROUND
}

/// Spans (any order) → sorted spans that do not overlap (touching joined).
fn merged(mut v: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    v.sort_by_key(|s| s.0);
    let mut out: Vec<(i64, i64)> = Vec::new();
    for (s, e) in v {
        match out.last_mut() {
            Some(l) if s <= l.1 => l.1 = l.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// Notes `x` with what the spans cover taken out, in pieces (`_minus`).
fn minus(x: Vec<Row>, cover: &[(i64, i64)], wide: i64) -> Vec<Row> {
    if cover.is_empty() {
        return x;
    }
    let mut out = Vec::with_capacity(x.len());
    for r in x {
        let (s, e) = (r[2] * wide + r[0], r[2] * wide + r[1]);
        let mut at = s;
        let i0 = cover.partition_point(|c| c.1 <= s);
        for c in &cover[i0..] {
            if c.0 >= e {
                break;
            }
            if c.0 > at {
                let mut p = r;
                p[0] = at - r[2] * wide;
                p[1] = c.0 - r[2] * wide;
                out.push(p);
            }
            at = at.max(c.1);
        }
        if e > at {
            let mut p = r;
            p[0] = at - r[2] * wide;
            p[1] = e - r[2] * wide;
            out.push(p);
        }
    }
    out
}

/// Copies top first → their notes, a copy cut away where copies above it cover it (`on_top` / `covered`).
fn on_top(parts: Vec<Vec<Row>>, wide: i64) -> Vec<Row> {
    // Bunches of copies whose times overlap (apart ones cannot cover each other).
    let bounds: Vec<(i64, i64)> = parts
        .iter()
        .map(|x| (x.iter().map(|r| r[0]).min().unwrap_or(0), x.iter().map(|r| r[1]).max().unwrap_or(0)))
        .collect();
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by_key(|&i| bounds[i].0);
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut reach = i64::MIN;
    for &i in &order {
        if groups.is_empty() || bounds[i].0 >= reach {
            groups.push(vec![i]);
        } else {
            groups.last_mut().expect("a group").push(i);
        }
        reach = reach.max(bounds[i].1);
    }
    let mut parts: Vec<Option<Vec<Row>>> = parts.into_iter().map(Some).collect();
    let mut out = Vec::new();
    for mut g in groups {
        g.sort_unstable();
        let mut cover: Vec<(i64, i64)> = Vec::new();
        for i in g {
            let x = parts[i].take().unwrap_or_default();
            let kept = minus(x, &cover, wide);
            let mut add: Vec<(i64, i64)> = kept.iter().map(|r| (r[2] * wide + r[0], r[2] * wide + r[1])).collect();
            add.append(&mut cover);
            cover = merged(add);
            out.extend(kept);
        }
    }
    out
}

/// Notes `a` (start, end, key, velocity, colour group) and their copies
/// along the path (`apply_path`, without remade copies).
pub fn apply_path(a: Vec<Row>, c: &PathCfg, ppq: u32, keys: i64) -> Vec<Row> {
    if a.is_empty() || c.pts.is_empty() {
        return a;
    }
    let q = f64::from(ppq);
    let bx = (
        a.iter().map(|r| r[0]).min().unwrap_or(0) + rne(c.grp[0] * q) as i64,
        a.iter().map(|r| r[1]).max().unwrap_or(0) + rne(c.grp[1] * q) as i64,
        a.iter().map(|r| r[2]).min().unwrap_or(0) + rne(c.grp[2]) as i64,
        a.iter().map(|r| r[2]).max().unwrap_or(0) + rne(c.grp[3]) as i64,
    );
    let size = ((bx.1 - bx.0) as f64 / q, (bx.3 - bx.2) as f64);
    let pl = places(c, size);
    let n = pl.len();
    let mut own: Vec<i64> = a.iter().map(|r| r[4].rem_euclid(ROUND)).collect();
    own.sort_unstable();
    own.dedup();
    let colours = c.colours != Colours::Keep;
    let mut parts: Vec<Vec<Row>> = Vec::new();
    // (grown / shrunk round the box's outer row edge at the corner)
    let h = (bx.3 - bx.2) as f64;
    let nf = (n.max(2) - 1) as f64;
    for (i, p) in pl.iter().take(n).enumerate() {
        let (dt, dk) = if i == 0 { (0, 0) } else { (rne(p.moved[0] * q) as i64, rne(p.moved[1]) as i64) };
        let u = i as f64 / nf;
        let grow = (c.size[0] + (c.size[1] - c.size[0]) * u) / 100.0;
        let deg = c.turn[0] + (c.turn[1] - c.turn[0]) * u;
        let turned = ((deg + 180.0).rem_euclid(360.0) - 180.0).abs() > 1e-9;
        let at = bx.0 as f64 + p.corner[0] * q;
        let mut key = bx.2 as f64 + p.corner[1];
        if h > 0.0 {
            key += p.corner[1] / h - 0.5;
        }
        let Some(mut x) = crate::memory::try_vec(a.len()) else {
            crate::memory::note_shortage((a.len() as u64).saturating_mul(n as u64));
            return a;
        };
        x.extend_from_slice(&a);
        if c.flip == Flip::Each && p.falls {
            flipped(&mut x, bx, c.way);
        }
        if (grow - 1.0).abs() > 1e-9 {
            x = scaled(&x, grow, at, key);
        }
        for r in &mut x {
            r[0] += dt;
            r[1] += dt;
            r[2] += dk;
        }
        if turned && !x.is_empty() {
            // (the notes turned as a Turn step turns them, round the group's
            // box's middle as this copy has it: grown, moved)
            let mt = at + ((bx.0 + bx.1) as f64 / 2.0 - at) * grow + dt as f64;
            let mk = key + ((bx.2 + bx.3) as f64 / 2.0 - key) * grow + dk as f64;
            let (s0, e1) = (x.iter().map(|r| r[0]).min().unwrap_or(0), x.iter().map(|r| r[1]).max().unwrap_or(0));
            let (k0, k1) = (x.iter().map(|r| r[2]).min().unwrap_or(0), x.iter().map(|r| r[2]).max().unwrap_or(0));
            let room =
                ((e1 - s0) as f64 / (c.k * q) + (k1 - k0) as f64 + (mk - (k0 + k1) as f64 / 2.0).abs()) as i64 + 2;
            for r in &mut x {
                r[2] += room;
            }
            let top = k1 + room + room + 1;
            x = super::turn::turn_rows_at(x, deg, c.k * q, top, Some((mt, mk + room as f64)));
            for r in &mut x {
                r[2] -= room;
            }
        }
        if let Some([at, keep, key, under, mirror]) = p.cut {
            let cut = bx.0 + rne(at * q) as i64;
            let k = bx.2 + rne(key) as i64;
            if keep > 0.0 {
                x.retain(|r| r[0] < cut);
                for r in &mut x {
                    r[1] = r[1].min(cut);
                }
            } else {
                x.retain(|r| r[1] > cut);
                for r in &mut x {
                    r[0] = r[0].max(cut);
                }
            }
            x.retain(|r| if under > 0.0 { r[2] <= k } else { r[2] >= k });
            if mirror > 0.0 {
                for r in &mut x {
                    let s = r[0];
                    r[0] = 2 * cut - r[1];
                    r[1] = 2 * cut - s;
                }
            }
        }
        if colours {
            for r in &mut x {
                r[4] = coloured(r[4], i as i64, c, &own);
            }
        }
        parts.push(x);
    }
    if c.flip == Flip::Mirror
        && let Some(pk) = peak(c, size)
    {
        let at = bx.0 + rne(pk * q) as i64;
        parts = parts
            .into_iter()
            .map(|x| {
                let mut out: Vec<Row> = x
                    .into_iter()
                    .filter(|r| r[0] < at)
                    .map(|mut r| {
                        r[1] = r[1].min(at);
                        r
                    })
                    .collect();
                let back: Vec<Row> = out
                    .iter()
                    .map(|r| {
                        let mut b = *r;
                        b[0] = 2 * at - r[1];
                        b[1] = 2 * at - r[0];
                        b
                    })
                    .collect();
                out.extend(back);
                out
            })
            .filter(|x| !x.is_empty())
            .collect();
    }
    let (lo, hi) = if c.inside { (c.low.max(0), c.high.min(keys - 1)) } else { (0, keys - 1) };
    let mut parts: Vec<Vec<Row>> = parts
        .into_iter()
        .map(|x| {
            x.into_iter()
                .filter(|r| r[2] >= lo && r[2] <= hi && r[1] > 0)
                .map(|mut r| {
                    r[0] = r[0].max(0);
                    r
                })
                .collect::<Vec<Row>>()
        })
        .filter(|x| !x.is_empty())
        .collect();
    match parts.len() {
        0 => Vec::new(),
        1 => parts.pop().unwrap_or_default(),
        _ => {
            let wide = parts.iter().flat_map(|x| x.iter().map(|r| r[1])).max().unwrap_or(0) + 2;
            if c.top_last {
                parts.reverse();
            }
            on_top(parts, wide)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    fn cfg(text: &str) -> PathCfg {
        clean_path(Some(&json::parse(text).unwrap())).unwrap()
    }

    fn note(s: i64, e: i64, k: i64) -> Row {
        [s, e, k, 100, 0]
    }

    /// Upstream rule worked by hand: a one-beat, one-key shape (box 1 beat × 0 keys) going up to B = (4, 4) one copy
    /// every beat: copies at beats 0, 1, 2, 3 (the last copy's corner on B), each a key higher — the corner slides from
    /// A to B, so copy k moves k × (B − size) / 3 … here (1, 4/3).
    #[test]
    fn one_copy_every_beat_up_to_b() {
        let c = cfg(r#"{"pts": [[4, 4]], "every": 1, "half": false}"#);
        let out = apply_path(vec![note(0, 480, 60)], &c, 480, 128);
        let mut got: Vec<(i64, i64)> = out.iter().map(|r| (r[0], r[2])).collect();
        got.sort_unstable();
        assert_eq!(got, vec![(0, 60), (480, 61), (960, 63), (1440, 64)]);
    }

    /// Number of copies: 5 evenly from A to B; Colours One each with step 2
    /// gives copy i the colour 2·i; Keep inside cuts keys above 62.
    #[test]
    fn number_of_copies_colours_and_keep_inside() {
        let c = cfg(r#"{"pts": [[4, 4]], "mode": "count", "count": 5, "half": false,
            "colours": "one", "step": 2, "inside": true, "low": 0, "high": 62}"#);
        let out = apply_path(vec![note(0, 480, 60)], &c, 480, 128);
        let mut got: Vec<(i64, i64, i64)> = out.iter().map(|r| (r[0], r[2], r[4])).collect();
        got.sort_unstable();
        // Copies at 0, 0.75, 1.5, 2.25, 3 beats and keys 60, 61, 62, 63, 64; over 62 cut.
        assert_eq!(got, vec![(0, 60, 0), (360, 61, 2), (720, 62, 4)]);
    }

    /// A peak: up to B then down to C; Flip each turns the copies going down upside down within the box; the later copy
    /// is on top where they overlap.
    #[test]
    fn up_then_down_flips_the_falling_copies() {
        let c = cfg(r#"{"pts": [[2, 4], [4, 0]], "every": 1, "half": false, "flip": "each"}"#);
        let shape = vec![note(0, 480, 60), note(0, 240, 61)];
        let mut got: Vec<(i64, i64, i64)> =
            apply_path(shape, &c, 480, 128).iter().map(|r| (r[0], r[1], r[2])).collect();
        got.sort_unstable();
        // Up: corner slides A (0, 0) → B, copies at (0, 0) and (1, 3);
        // down: (2, 3) and (3, 0), each turned upside down in the box.
        assert_eq!(
            got,
            vec![
                (0, 240, 61),
                (0, 480, 60),
                (480, 720, 64),
                (480, 960, 63),
                (960, 1200, 63),
                (960, 1440, 64),
                (1440, 1680, 60),
                (1440, 1920, 61),
            ]
        );
        assert!(unported(&c).is_none());
        assert_eq!(unported(&cfg(r#"{"pts": [[2, 4]], "size": [100, 50]}"#)), None);
        assert_eq!(
            unported(&cfg(r#"{"pts": [[2, 4]], "pattern": {"f": "sin(x)"}}"#)),
            Some("a pattern along the path")
        );
    }

    /// v1.4 P44, worked by hand from `apply_path` (no drawing to make again: the notes are turned / stretched): a
    /// 2-beat note on key 60, 2 copies to B = (4, 0) turning 0 → 90 degrees at 1 beat per key. The last copy (moved 2
    /// beats) turns round its own middle (tick 1,440, key 60) into one-beat notes on keys 59 and 60 at ticks 1,200 …
    /// 1,680.
    #[test]
    fn turned_copies_turn_round_their_middles() {
        let c = cfg(r#"{"pts": [[4, 0]], "mode": "count", "count": 2, "turn": [0, 90], "k": 1}"#);
        let mut got: Vec<(i64, i64, i64)> =
            apply_path(vec![note(0, 960, 60)], &c, 480, 128).iter().map(|r| (r[0], r[1], r[2])).collect();
        got.sort_unstable();
        assert_eq!(got, vec![(0, 960, 60), (1200, 1680, 59), (1200, 1680, 60)]);
    }

    /// Grown copies (`scaled`): the last copy at 200 % grows round its corner on the path (its right edge, tick 960
    /// before moving): -960 … 960 on rows 59 and 60, moved 960 → 0 … 1,920, drawn on top of the shape (which it covers
    /// on key 60).
    #[test]
    fn grown_copies_grow_round_their_corner() {
        let c = cfg(r#"{"pts": [[4, 0]], "mode": "count", "count": 2, "size": [100, 200]}"#);
        let mut got: Vec<(i64, i64, i64)> =
            apply_path(vec![note(0, 960, 60)], &c, 480, 128).iter().map(|r| (r[0], r[1], r[2])).collect();
        got.sort_unstable();
        assert_eq!(got, vec![(0, 1920, 59), (0, 1920, 60)]);
    }

    /// Bent stretches (`_stretch`): a curve through its middle point (2, 4) from A (0, 0) to B (4, 0) peaks there, so
    /// Mirror at the peak mirrors at beat 2; an arc through the same points is a half circle round on screen (k 1: 2
    /// beats = 2 keys), so the corner reaches 2 keys up at its top too.
    #[test]
    fn bent_stretches_follow_curves_and_arcs() {
        let curve = cfg(r#"{"pts": [[4, 0]], "mids": [[2, 4]], "kind": "curve", "k": 1}"#);
        assert_eq!(peak(&curve, (0.0, 0.0)), Some(2.0));
        let tr = track(&curve, (0.0, 0.0));
        let top = tr.p.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
        assert!((top - 4.0).abs() < 1e-3, "{top}");
        let arc = cfg(r#"{"pts": [[4, 0]], "mids": [[2, 2]], "kind": "arc", "k": 1}"#);
        let tr = track(&arc, (0.0, 0.0));
        let top = tr.p.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
        assert!((top - 2.0).abs() < 1e-3, "{top}");
        assert!(tr.p.iter().all(|p| ((p[0] - 2.0).hypot(p[1]) - 2.0).abs() < 1e-6));
        // (straight: no peak, the corner stays on key 0)
        let flat = cfg(r#"{"pts": [[4, 0]], "mids": [[2, 4]], "k": 1}"#);
        assert_eq!(peak(&flat, (0.0, 0.0)), None);
    }

    /// Speed Custom (`curve_at`, `bent`): a curve bent at 0.25 halfway is u², so 5 copies of a one-tick note over a
    /// 4-beat run land at 0, 0.25, 1, 2.25 and 4 beats along the path; each moves that far less its corner's share of
    /// the box's tick (× 1919/1920): 0, 120, 480, 1079, 1919 ticks.
    #[test]
    fn a_custom_speed_curve_places_the_copies() {
        let c = cfg(r#"{"pts": [[4, 0]], "mode": "count", "count": 5, "speed": "custom", "half": false,
                "curve": [[0, 0, 0.25], [1, 1]]}"#);
        let mut got: Vec<i64> = apply_path(vec![note(0, 1, 60)], &c, 480, 128).iter().map(|r| r[0]).collect();
        got.sort_unstable();
        assert_eq!(got, vec![0, 120, 480, 1079, 1919]);
    }

    /// On top: overlapping copies — the later one wins, the one under is cut away note by note.
    #[test]
    fn the_copy_on_top_cuts_the_one_under() {
        let parts = vec![vec![note(100, 300, 60)], vec![note(0, 400, 60)]];
        let mut got: Vec<(i64, i64)> = on_top(parts, 1000).iter().map(|r| (r[0], r[1])).collect();
        got.sort_unstable();
        assert_eq!(got, vec![(0, 100), (100, 300), (300, 400)]);
    }
}
