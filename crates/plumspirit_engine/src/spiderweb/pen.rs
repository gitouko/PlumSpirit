//! v1.4 (parity S01): Spiderweb 1.8.3's wide pen (`notes/pen.py`, read as data): a line's Thickness (keys). Every key
//! the band around the stroke covers gets one note for as long as the band covers it — a filled ribbon, not stacked
//! copies of the line. The width runs across the stroke as the piano roll looked when it was drawn (`k` beats per key),
//! so steep parts get wider in time too. Round ends without taper or speed use [`super::shrink::near_rows`]; flat ends,
//! a taper or width from speed use [`band_rows`] (the band between two points of different widths is the convex hull of
//! their two circles).

use super::fnum;
use super::paths::{P, Raw, dedupe};
use super::shrink::{RowSpans, Seg, near_rows};
use crate::json::Value;

pub const PEN_KINDS: [&str; 5] = ["line", "poly", "free", "curve", "arc"];
pub const THICK_MIN: f64 = 1.0;
pub const THICK_MAX: f64 = 128.0;
pub const TAPER_MAX: f64 = 50.0;
pub const SPEED_LEAST: f64 = 0.25;
/// A varying band: the stroke cut into at most this many pieces.
const FINE: f64 = 2000.0;

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// A Thickness from a file: 1 … 128 keys, two decimals; broken = 1.
pub fn clean_thick(v: Option<&Value>) -> f64 {
    match v.and_then(fnum) {
        Some(x) if x.is_finite() => round2(x.clamp(THICK_MIN, THICK_MAX)),
        _ => THICK_MIN,
    }
}

/// The shape's Thickness when it is a wide pen (> 1), else None.
pub fn thick_of(sh: &Value) -> Option<f64> {
    let k = sh.get("kind").and_then(Value::as_str)?;
    if !PEN_KINDS.contains(&k) {
        return None;
    }
    let t = match sh.get("thick")? {
        Value::Num(n) => *n,
        _ => return None,
    };
    (t > THICK_MIN).then_some(t)
}

/// The pen's own beats per key where it is round ("pk", else "k", else 1).
pub fn pen_k(st: &Value) -> f64 {
    for key in ["pk", "k"] {
        if let Some(k) = st.get(key).and_then(fnum)
            && k.is_finite()
            && 1e-9 < k
            && k < 1e9
        {
            return k;
        }
    }
    1.0
}

/// The pen's shape: flat ends, taper (% of the length at each end), width from the hand's speed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pen {
    pub flat: bool,
    pub taper: f64,
    pub speed: bool,
}

/// `sh["pen"]` from a file: only what differs from the default; None when nothing does.
pub fn clean_pen(v: Option<&Value>) -> Option<Value> {
    let v = v?;
    if !matches!(v, Value::Obj(_)) {
        return None;
    }
    let mut out = Value::obj();
    let mut any = false;
    if v.get("ends").and_then(Value::as_str) == Some("flat") {
        out.set("ends", Value::Str("flat".into()));
        any = true;
    }
    let t = v.get("taper").and_then(fnum).filter(|t| t.is_finite()).map_or(0.0, |t| round2(t.clamp(0.0, TAPER_MAX)));
    if t != 0.0 {
        out.set("taper", Value::Num(t));
        any = true;
    }
    if v.get("speed").and_then(Value::as_bool) == Some(true) {
        out.set("speed", Value::Bool(true));
        any = true;
    }
    any.then_some(out)
}

pub fn pen_of(sh: &Value) -> Pen {
    let p = clean_pen(sh.get("pen"));
    Pen {
        flat: p.as_ref().and_then(|p| p.get("ends")).and_then(Value::as_str) == Some("flat"),
        taper: p.as_ref().and_then(|p| p.get("taper")).and_then(fnum).unwrap_or(0.0),
        speed: p.as_ref().and_then(|p| p.get("speed")).and_then(Value::as_bool).unwrap_or(false),
    }
}

/// `sh["ink"]`: n width shares (0.25 … 1), one per drawn point; else None.
pub fn clean_ink(v: Option<&Value>, n: usize) -> Option<Vec<f64>> {
    let a = v?.as_arr()?;
    if a.len() != n || n < 2 {
        return None;
    }
    a.iter()
        .map(|x| fnum(x).filter(|x| x.is_finite()).map(|x| (x.clamp(SPEED_LEAST, 1.0) * 1000.0).round() / 1000.0))
        .collect()
}

/// (place along the drawn stroke 0 … 1, width share) for its points (beats, keys; `k` beats per key as drawn).
pub fn ink_share(pts: &[P], ink: &[f64], k: f64) -> Option<(Vec<f64>, Vec<f64>)> {
    if pts.len() < 2 || ink.len() != pts.len() {
        return None;
    }
    let mut s = vec![0.0];
    for w in pts.windows(2) {
        let d = ((w[1][0] - w[0][0]) / k.max(1e-9)).hypot(w[1][1] - w[0][1]);
        s.push(s[s.len() - 1] + d);
    }
    let total = s[s.len() - 1];
    if total <= 0.0 {
        return None;
    }
    Some((s.iter().map(|x| x / total).collect(), ink.to_vec()))
}

/// `np.interp`.
fn interp(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    if x <= xp[0] {
        return fp[0];
    }
    if x >= xp[xp.len() - 1] {
        return fp[fp.len() - 1];
    }
    let j = xp.partition_point(|&v| v <= x).max(1);
    let (x0, x1) = (xp[j - 1], xp[j]);
    if x1 <= x0 {
        return fp[j];
    }
    fp[j - 1] + (fp[j] - fp[j - 1]) * (x - x0) / (x1 - x0)
}

/// Width share at places `f` along the stroke with a taper (% of the length
/// at each end): a quarter sine from nothing at the tip to the full width.
fn taper_share(f: f64, taper: f64) -> f64 {
    if taper <= 0.0 {
        return 1.0;
    }
    let t = taper / 100.0;
    let h = std::f64::consts::FRAC_PI_2;
    (h * (f / t).clamp(0.0, 1.0)).sin() * (h * ((1.0 - f) / t).clamp(0.0, 1.0)).sin()
}

/// The stroke with points added so no piece is longer than 1 / 2000 of it.
fn finer(xy: &[P]) -> Vec<P> {
    let d: Vec<f64> = xy.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).collect();
    let total: f64 = d.iter().sum();
    if total <= 0.0 {
        return xy.to_vec();
    }
    let n: Vec<usize> = d.iter().map(|x| ((x / (total / FINE)).ceil() as usize).max(1)).collect();
    if n.iter().all(|&m| m == 1) {
        return xy.to_vec();
    }
    let mut out = Vec::new();
    for (i, &m) in n.iter().enumerate() {
        for j in 0..m {
            let t = j as f64 / m as f64;
            out.push([xy[i][0] + (xy[i + 1][0] - xy[i][0]) * t, xy[i][1] + (xy[i + 1][1] - xy[i][1]) * t]);
        }
    }
    out.push(xy[xy.len() - 1]);
    out
}

/// For each height in `ys`: where the band of the stroke `xy` (half widths `r` per point) covers the line, merged
/// (`band_rows`). `flat`: square ends across the stroke; `s`: each point's length along.
pub fn band_rows(xy: &[P], r: &[f64], ys: &[f64], flat: bool, s: &[f64]) -> Vec<Vec<[f64; 2]>> {
    let mut out = RowSpans::new(ys.len());
    let n = xy.len().saturating_sub(1);
    if n == 0 {
        return out.merged();
    }
    // The flat ends' square cuts: (on, end point, the way into the stroke).
    let mut clip0: Option<[f64; 4]> = None;
    let mut clip1: Option<[f64; 4]> = None;
    let total = s[s.len() - 1];
    let rmax = r.iter().copied().fold(0.0, f64::max);
    let far = 2.0 * rmax;
    if flat {
        let reach = (rmax * 2.0).min(total / 2.0);
        for end in [0usize, n] {
            let o = xy[end];
            let mut j = if end == 0 {
                s.partition_point(|&v| v < reach)
            } else {
                (s.partition_point(|&v| v <= total - reach) as i64 - 1).max(0) as usize
            };
            j = j.min(n);
            if xy[j] == o {
                let found = if end == 0 { (1..=n).find(|&j| xy[j] != o) } else { (0..n).rev().find(|&j| xy[j] != o) };
                match found {
                    Some(f) => j = f,
                    None => continue,
                }
            }
            let (vx, vy) = (xy[j][0] - o[0], xy[j][1] - o[1]);
            let m = vx.hypot(vy);
            let c = [o[0], o[1], vx / m, vy / m];
            if end == 0 {
                clip0 = Some(c);
            } else {
                clip1 = Some(c);
            }
        }
    }
    for i in 0..n {
        let ([ax, ay], [bx, by], ra, rb) = (xy[i], xy[i + 1], r[i], r[i + 1]);
        let reach = ra.max(rb);
        let first = ys.partition_point(|&y| y < ay.min(by) - reach);
        let last = ys.partition_point(|&y| y <= ay.max(by) + reach);
        if last <= first {
            continue;
        }
        let (dx, dy) = (bx - ax, by - ay);
        let length = dx.hypot(dy);
        let a = if length > 0.0 { (ra - rb) / length } else { 2.0 };
        let has = a.abs() < 1.0 - 1e-12;
        let mut tangents = [[f64::NAN; 4]; 2];
        if has {
            let (ux, uy) = (dx / length, dy / length);
            let b = (1.0 - a * a).max(0.0).sqrt();
            for (t, sg) in tangents.iter_mut().zip([1.0, -1.0]) {
                let (nx, ny) = (a * ux - sg * b * uy, a * uy + sg * b * ux);
                *t = [ax + ra * nx, ay + ra * ny, bx + rb * nx, by + rb * ny];
            }
        }
        let near0 = flat && s[i] <= far;
        let near1 = flat && s[i + 1] >= total - far;
        for (row, &y) in ys.iter().enumerate().take(last).skip(first) {
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for (px, py, pr) in [(ax, ay, ra), (bx, by, rb)] {
                let h = pr * pr - (y - py) * (y - py);
                if h > 0.0 {
                    let w = h.sqrt();
                    lo = lo.min(px - w);
                    hi = hi.max(px + w);
                }
            }
            for t in &tangents {
                let [px, py, qx, qy] = *t;
                let span = qy - py;
                if (py - y) * (qy - y) <= 0.0 && span.abs() > 1e-12 {
                    let x = px + (y - py) / span * (qx - px);
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
            }
            for (on, c) in [(near0, clip0), (near1, clip1)] {
                let Some([ox, oy, vx, vy]) = c else {
                    continue;
                };
                if !on {
                    continue;
                }
                if vx.abs() < 1e-12 {
                    if (y - oy) * vy < 0.0 {
                        lo = f64::INFINITY;
                        hi = f64::NEG_INFINITY;
                    }
                } else {
                    let edge = ox - (y - oy) * vy / vx;
                    if vx > 0.0 {
                        lo = lo.max(edge);
                    } else {
                        hi = hi.min(edge);
                    }
                }
            }
            if hi > lo {
                out.add(row, lo, hi);
            }
        }
    }
    out.merged()
}

/// (tick, key) points of the stroke → (start, end, key) notes of the band `thick` keys wide around it (`band_notes`).
/// `k` = beats per key as drawn; `speed`: [`ink_share`]'s (place, share). Only keys in `within` are looked at.
pub fn band_notes(
    path: &[P], thick: f64, k: f64, ppq: u32, pen: &Pen, speed: Option<&(Vec<f64>, Vec<f64>)>,
    within: std::ops::Range<i64>,
) -> Vec<Raw> {
    if path.is_empty() {
        return Vec::new();
    }
    let kt = k.max(1e-9) * f64::from(ppq);
    let r = thick / 2.0;
    let path: Vec<P> = if path.len() == 1 { vec![path[0], path[0]] } else { path.to_vec() };
    let (kmin, kmax) = path.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    let lo_key = ((kmin - r).ceil() as i64).max(within.start);
    let hi_key = ((kmax + r).floor() as i64).min(within.end.saturating_sub(1));
    if hi_key < lo_key {
        return Vec::new();
    }
    let keys: Vec<i64> = (lo_key..=hi_key).collect();
    let ys: Vec<f64> = keys.iter().map(|&k| k as f64 * kt).collect();
    let xy: Vec<P> = path.iter().map(|p| [p[0], p[1] * kt]).collect();
    let rows = if !pen.flat && pen.taper == 0.0 && speed.is_none() {
        let seg: Vec<Seg> = xy.windows(2).map(|w| [w[0][0], w[0][1], w[1][0], w[1][1]]).collect();
        near_rows(&seg, &ys, r * kt)
    } else {
        let xy = finer(&xy);
        let mut s = vec![0.0];
        for w in xy.windows(2) {
            s.push(s[s.len() - 1] + (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]));
        }
        let total = s[s.len() - 1];
        let rr: Vec<f64> = s
            .iter()
            .map(|&x| {
                let f = if total > 0.0 { x / total } else { 0.0 };
                let mut share = taper_share(f, pen.taper);
                if let Some((xp, fp)) = speed {
                    share *= interp(f, xp, fp);
                }
                r * kt * share
            })
            .collect();
        band_rows(&xy, &rr, &ys, pen.flat, &s)
    };
    let mut out = Vec::new();
    for (key, spans) in keys.iter().zip(rows) {
        for [a, b] in spans {
            let (start, end) = ((a + 0.5).floor() as i64, (b + 0.5).floor() as i64);
            out.push([start, end.max(start + 1), *key]);
        }
    }
    out
}

/// (start, end, key) notes with those overlapping or touching on one key joined, by key then start.
pub fn joined_rows(mut n: Vec<Raw>) -> Vec<Raw> {
    if n.len() < 2 {
        return n;
    }
    n.sort_by_key(|r| (r[2], r[0], r[1]));
    let mut out: Vec<Raw> = Vec::with_capacity(n.len());
    for r in n {
        match out.last_mut() {
            Some(l) if l[2] == r[2] && r[0] <= l[1] => l[1] = l[1].max(r[1]),
            _ => out.push(r),
        }
    }
    out
}

/// `band_of`: band_notes for a shape or stroke `st` (its "thick", "pen", "ink" on its drawn "pts").
fn band_of(path: &[P], st: &Value, k: f64, ppq: u32) -> Vec<Raw> {
    let pen = pen_of(st);
    let thick = clean_thick(st.get("thick"));
    let speed = if pen.speed {
        let pts = super::shape_pts(st);
        clean_ink(st.get("ink"), pts.len()).and_then(|ink| ink_share(&pts, &ink, k))
    } else {
        None
    };
    band_notes(path, thick, k, ppq, &pen, speed.as_ref(), i64::MIN..i64::MAX)
}

/// A wide line shape's band notes from its strokes as shown (beats, keys), in drawing order; a joined curve's pieces
/// each their own band, joined key by key where they meet (`shape_band`).
pub fn shape_band(sh: &Value, strokes: &[Vec<P>], ppq: u32) -> Vec<Raw> {
    let arrays: Vec<&Vec<P>> = strokes.iter().filter(|a| !a.is_empty()).collect();
    if arrays.is_empty() {
        return Vec::new();
    }
    let k = pen_k(sh);
    let q = f64::from(ppq);
    let ticks = |a: &[P]| -> Vec<P> { dedupe(a).iter().map(|p| [p[0] * q, p[1]]).collect() };
    if sh.get("kind").and_then(Value::as_str) == Some("free") || arrays.len() == 1 {
        let all: Vec<P> = arrays.iter().flat_map(|a| a.iter().copied()).collect();
        return band_of(&ticks(&all), sh, k, ppq);
    }
    joined_rows(arrays.iter().flat_map(|a| band_of(&ticks(a), sh, k, ppq)).collect())
}

/// (first, last) tick a wide line's band can reach: its line, half the
/// pen's width further each way (the velocity line runs over this).
pub fn band_reach(sh: &Value, strokes: &[Vec<P>], ppq: u32) -> Option<(f64, f64)> {
    let t = thick_of(sh)?;
    let pts: Vec<&P> = strokes.iter().flatten().collect();
    if pts.is_empty() {
        return None;
    }
    let q = f64::from(ppq);
    let r = t / 2.0 * pen_k(sh).max(1e-9) * q;
    let lo = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let hi = pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
    Some((lo * q - r, hi * q + r))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upstream rule worked by hand: a flat stroke on key 60 with Thickness 3 covers that key and one each side (a key
    /// row counts along its middle; touching only gets nothing), round ends reaching r = 1.5 keys (× k × ppq ticks)
    /// past the ends on the middle key.
    #[test]
    fn a_flat_stroke_three_keys_wide() {
        let path = [[0.0, 60.0], [960.0, 60.0]];
        let mut got = band_notes(&path, 3.0, 0.25, 960, &Pen::default(), None, i64::MIN..i64::MAX);
        got.sort_by_key(|r| r[2]);
        // kt = 240 ticks per key; r = 360 ticks: key 60 reaches 360 each way,
        // keys 59 / 61 (240 away) reach sqrt(360² − 240²) ≈ 268.3.
        assert_eq!(got, vec![[-268, 1228, 59], [-360, 1320, 60], [-268, 1228, 61]]);
        // Flat ends: the band stops square at the stroke's ends.
        let flat = Pen { flat: true, ..Pen::default() };
        let mut f = band_notes(&path, 3.0, 0.25, 960, &flat, None, i64::MIN..i64::MAX);
        f.sort_by_key(|r| r[2]);
        assert_eq!(f, vec![[0, 960, 59], [0, 960, 60], [0, 960, 61]]);
    }

    /// A taper of 50 % thins the band to nothing at both ends: the outer keys
    /// are shorter than the middle one and start later.
    #[test]
    fn a_taper_thins_the_band_toward_its_ends() {
        let path = [[0.0, 60.0], [9600.0, 60.0]];
        let pen = Pen { taper: 50.0, ..Pen::default() };
        let got = band_notes(&path, 5.0, 0.25, 960, &pen, None, i64::MIN..i64::MAX);
        let row = |k: i64| got.iter().find(|r| r[2] == k).copied().unwrap();
        let (mid, out) = (row(60), row(62));
        assert!(out[0] > mid[0] && out[1] < mid[1], "{mid:?} {out:?}");
        assert!(mid[0] >= -1 && mid[1] <= 9601);
    }

    #[test]
    fn touching_notes_on_a_key_join() {
        let got = joined_rows(vec![[0, 10, 5], [10, 20, 5], [30, 40, 5], [0, 5, 6]]);
        assert_eq!(got, vec![[0, 20, 5], [30, 40, 5], [0, 5, 6]]);
    }
}
