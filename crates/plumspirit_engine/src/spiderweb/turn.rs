//! v1.4 (parity S42): Spiderweb 1.8.3's turn steps in a shape's note pages (`fx.turn_notes`, `fx.turn_pts`,
//! `fx.turn_shape`, `engine.turned_back`; read as data). A shape turned after some pages: those pages run on its
//! drawing turned back, and their notes are turned within their own box, each note becoming the short notes of the key
//! rows whose middle line it then crosses (close, not exact); pieces touching on a row that came from notes on
//! different keys join.

use super::after::Row;
use super::paths::P;
use super::{fnum, pts_of, pts_value, shape_pts};
use crate::json::Value;

const FAR: f64 = 1e18;

fn round_even(v: f64) -> i64 {
    v.round_ties_even() as i64
}

/// `fx.groups`: one number per row, the same for the same (velocity, track)
/// (the rank among the sorted distinct pairs, as `np.unique`).
fn groups(rows: &[Row]) -> Vec<i64> {
    let mut pairs: Vec<(i64, i64)> = rows.iter().map(|r| (r[3], r[4])).collect();
    pairs.sort_unstable();
    pairs.dedup();
    rows.iter().map(|r| pairs.binary_search(&(r[3], r[4])).unwrap_or(0) as i64).collect()
}

/// `fx.turn_notes`: rows turned `deg` degrees clockwise on screen within
/// their own box; `ticks` = ticks per key on screen; `keys` rows exist.
pub fn turn_rows(a: Vec<Row>, deg: f64, ticks: f64, keys: i64) -> Vec<Row> {
    turn_rows_at(a, deg, ticks, keys, None)
}

/// `turn_notes` round `mid` (tick, key) instead of the box's middle.
pub fn turn_rows_at(a: Vec<Row>, deg: f64, ticks: f64, keys: i64, mid: Option<(f64, f64)>) -> Vec<Row> {
    if a.is_empty() || !(ticks > 0.0) {
        return a;
    }
    let rad = -deg.to_radians();
    let (mut c, mut s) = (rad.cos(), rad.sin());
    if (deg / 90.0 - (deg / 90.0).round()).abs() < 1e-12 {
        c = c.round();
        s = s.round();
    }
    let x0: Vec<f64> = a.iter().map(|r| r[0] as f64 / ticks).collect();
    let x1: Vec<f64> = a.iter().map(|r| r[1] as f64 / ticks).collect();
    let k: Vec<f64> = a.iter().map(|r| r[2] as f64).collect();
    let (xc, kc) = match mid {
        Some((t, key)) => (t / ticks, key),
        None => (
            (x0.iter().copied().fold(f64::INFINITY, f64::min) + x1.iter().copied().fold(f64::NEG_INFINITY, f64::max))
                / 2.0,
            (k.iter().copied().fold(f64::INFINITY, f64::min) + k.iter().copied().fold(f64::NEG_INFINITY, f64::max))
                / 2.0,
        ),
    };
    let same = groups(&a);
    let mut out: Vec<Row> = Vec::new();
    let mut idx: Vec<usize> = Vec::new();
    for i in 0..a.len() {
        let mx = (x0[i] + x1[i]) / 2.0 - xc;
        let my = k[i] - kc;
        let cx = xc + mx * c - my * s;
        let cy = kc + mx * s + my * c;
        let h = (x1[i] - x0[i]) / 2.0;
        let reach = h * s.abs() + 0.5 * c.abs();
        let (lo, hi) = (cy - reach, cy + reach);
        let mut first = (lo - 1e-9).ceil();
        let mut last = (hi - 1e-9).ceil() - 1.0;
        if last < first {
            first = cy.round_ties_even();
            last = first;
        }
        // (`np.clip`: the lower bound first, then the upper one, so a key count under one never panics)
        let first = (first as i64).max(0).min(keys - 1);
        let last = (last as i64).max(0).min(keys - 1);
        if hi < -0.5 || lo > keys as f64 - 0.5 {
            continue;
        }
        for row in first..=last {
            let dy = row as f64 - cy;
            let (u0, u1) = if c != 0.0 {
                let (p, q) = ((-h - dy * s) / c, (h - dy * s) / c);
                (p.min(q), p.max(q))
            } else {
                (-FAR, FAR)
            };
            let (v0, v1) = if s != 0.0 {
                let (p, q) = ((dy * c - 0.5) / s, (dy * c + 0.5) / s);
                (p.min(q), p.max(q))
            } else {
                (-FAR, FAR)
            };
            let (mut d0, mut d1) = (u0.max(v0), u1.min(v1));
            if d0 > d1 {
                let m = (d0 + d1) / 2.0;
                d0 = m;
                d1 = m;
            }
            let start = round_even((cx + d0) * ticks);
            let end = round_even((cx + d1) * ticks).max(start + 1);
            let start = start.max(0);
            if end > start {
                let mut r = a[i];
                r[0] = start;
                r[1] = end;
                r[2] = row;
                out.push(r);
                idx.push(i);
            }
        }
    }
    joined_pieces(out, &idx, &a, &same)
}

/// `fx.joined_pieces`: turned pieces joined where they touch on a row, came
/// from notes on different keys and have the same group.
fn joined_pieces(out: Vec<Row>, idx: &[usize], a: &[Row], same: &[i64]) -> Vec<Row> {
    if out.len() < 2 {
        return out;
    }
    let mut order: Vec<usize> = (0..out.len()).collect();
    order.sort_by_key(|&j| (out[j][2], same[idx[j]], out[j][0]));
    let o: Vec<Row> = order.iter().map(|&j| out[j]).collect();
    let g: Vec<i64> = order.iter().map(|&j| same[idx[j]]).collect();
    let kw: Vec<i64> = order.iter().map(|&j| a[idx[j]][2]).collect();
    let mut res: Vec<Row> = Vec::new();
    // (the furthest end so far on this row and group: `reach`)
    let mut reach = i64::MIN;
    for j in 0..o.len() {
        let part = j == 0 || o[j][2] != o[j - 1][2] || g[j] != g[j - 1];
        let new = part || o[j][0] > reach + 1 || kw[j] == kw[j - 1];
        reach = if part { o[j][1] } else { reach.max(o[j][1]) };
        if new {
            res.push(o[j]);
        } else {
            let last = res.len() - 1;
            res[last][1] = res[last][1].max(o[j][1]);
        }
    }
    res
}

/// `fx.turn_pts`: points (beats, keys) turned `deg` degrees clockwise on screen around (`cb`, `cp`), `r` beats per key.
pub fn turn_pts(pts: &[P], deg: f64, r: f64, cb: f64, cp: f64) -> Vec<P> {
    let rad = -deg.to_radians();
    let (c, s) = (rad.cos(), rad.sin());
    pts.iter()
        .map(|&[b, p]| [cb + ((b - cb) / r * c - (p - cp) * s) * r, cp + (b - cb) / r * s + (p - cp) * c])
        .collect()
}

fn scaled(v: &mut Value, key: &str, f: impl Fn(f64) -> f64) {
    if let Some(x) = v.get(key).and_then(fnum) {
        v.set(key, Value::Num(f(x)));
    }
}

fn reversed_graph(g: &[P]) -> Vec<P> {
    g.iter().rev().map(|p| [1.0 - p[0], p[1]]).collect()
}

/// `gaterange.turned_range`: time becomes keys and keys time.
fn turned_range(r: &Value, clockwise: bool) -> Value {
    let mut r = r.clone();
    let Some(mut g) = r.get("graph").and_then(pts_of) else {
        return r;
    };
    let mut dir = r.get("dir").and_then(Value::as_str).unwrap_or("time").to_string();
    if dir == "keys_down" {
        g = reversed_graph(&g);
        dir = "keys".into();
    }
    let to_keys = dir == "time";
    if to_keys == clockwise {
        g = reversed_graph(&g);
    }
    r.set("dir", Value::Str(if to_keys { "keys" } else { "time" }.into()));
    r.set("graph", pts_value(&g));
    r
}

/// `fx.turn_shape`: the shape turned 90 degrees around (`cb`, `cp`) as it looks on screen (`r` beats per key): its
/// points, roundness, wide pen, tumours, formulas and gate Range along.
pub fn turn_shape(sh: &mut Value, clockwise: bool, r: f64, cb: f64, cp: f64) {
    let sign = if clockwise { 1.0 } else { -1.0 };
    let pts: Vec<P> =
        shape_pts(sh).into_iter().map(|[b, p]| [cb + sign * (p - cp) * r, cp - sign * (b - cb) / r]).collect();
    sh.set("pts", pts_value(&pts));
    let kind = sh.get("kind").and_then(Value::as_str).unwrap_or("").to_string();
    if kind == "arc" || (kind == "free" && sh.has("k")) {
        let k = sh.get("k").and_then(fnum).unwrap_or(1.0);
        sh.set("k", Value::Num(r * r / k));
    }
    scaled(sh, "pk", |k| r * r / k);
    if let Some(mut t) = sh.get("text").cloned().filter(Value::truthy) {
        scaled(&mut t, "k", |k| r * r / k);
        sh.set("text", t);
    }
    let turn_tm = |tm: &mut Value| {
        let k = tm.get("k").and_then(fnum).unwrap_or(0.25);
        scaled(tm, "size", |v| v * k / r);
        scaled(tm, "length", |v| v * r / k);
        scaled(tm, "dist", |v| v * r / k);
        let ease = tm.get("ease").and_then(fnum).unwrap_or(0.0);
        tm.set("ease", Value::Num(ease * r / k));
        tm.set("k", Value::Num(r * r / k));
    };
    if let Some(mut tm) = sh.get("tumour").cloned().filter(Value::truthy) {
        turn_tm(&mut tm);
        sh.set("tumour", tm);
    }
    if let Some(Value::Arr(tms)) = sh.get("tumours").cloned() {
        let tms: Vec<Value> = tms
            .into_iter()
            .map(|mut t| {
                if t.truthy() {
                    turn_tm(&mut t);
                }
                t
            })
            .collect();
        sh.set("tumours", Value::Arr(tms));
    }
    if let Some(mut pat) = sh.get("pattern").cloned().filter(Value::truthy) {
        let k = pat.get("k").and_then(fnum).unwrap_or(1.0);
        scaled(&mut pat, "scale", |v| v * k / r);
        pat.set("k", Value::Num(r * r / k));
        sh.set("pattern", pat);
    }
    if let Some(mut f) = sh.get("shape").cloned().filter(Value::truthy) {
        scaled(&mut f, "k", |k| r * r / k);
        sh.set("shape", f);
    }
    if kind != "funnel"
        && let Some(rg) = sh.get("range").cloned().filter(Value::truthy)
    {
        sh.set("range", turned_range(&rg, clockwise));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quarter turn worked by hand (upstream rule): one note 0..4 beats on key 60 at 1 beat per key (ticks 480 per
    /// key) turned 90 degrees clockwise in its own box becomes four one-beat notes on keys 58…61 at the box's middle
    /// beat (tick 960); the pieces come from one note on one key, so they stay apart (different rows anyway).
    #[test]
    fn a_long_note_turned_a_quarter_becomes_a_column() {
        let v = turn_rows(vec![[0, 1920, 60, 100, 0]], 90.0, 480.0, 128);
        // h = 2 keys; the middle (2, 60) stays; rows covered 58.0 … 61.99 →
        // ceil(58 - 1e-9) = 58 … ceil(62 - 1e-9) - 1 = 61.
        assert_eq!(v.iter().map(|r| r[2]).collect::<Vec<_>>(), vec![58, 59, 60, 61]);
        assert!(v.iter().all(|r| r[0] == 720 && r[1] == 1200), "{v:?}");
    }

    /// Two notes side by side on adjacent keys turned a quarter: on each row
    /// the pieces from the two different keys touch and join.
    #[test]
    fn pieces_from_different_keys_join_on_a_row() {
        let a = vec![[0, 960, 60, 100, 0], [0, 960, 61, 100, 0]];
        let v = turn_rows(a, 90.0, 480.0, 128);
        // box middle (1 key-width, 60.5); each note 2 key-widths long turns into a column on rows 60 and 61, key 60's
        // at 0…480 and key 61's at 480…960: on each row the two pieces touch and join (0…960).
        assert_eq!(v, vec![[0, 960, 60, 100, 0], [0, 960, 61, 100, 0]]);
    }

    #[test]
    fn turning_a_shape_back_and_forth_is_the_same_shape() {
        let mut sh = crate::json::parse(
            r#"{"kind": "line", "pts": [[0, 60], [4, 64]], "pk": 0.5,
                "range": {"to": 0.5, "dir": "time", "graph": [[0, 0], [1, 1]]}}"#,
        )
        .unwrap();
        let before = sh.clone();
        turn_shape(&mut sh, true, 0.25, 2.0, 62.0);
        assert_eq!(sh.get("range").unwrap().get("dir").unwrap().as_str(), Some("keys"));
        turn_shape(&mut sh, false, 0.25, 2.0, 62.0);
        let p = shape_pts(&sh);
        let q = shape_pts(&before);
        assert!(p.iter().zip(&q).all(|(a, b)| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9));
        assert_eq!(sh.get("range"), before.get("range"));
        assert!((sh.get("pk").and_then(fnum).unwrap() - 0.5).abs() < 1e-12);
    }

    /// A turn step after a Chop page (upstream `engine.before_step`): the page runs on the drawing turned back (here
    /// the vertical line from key 61 to 59 at beat 1, turned back a quarter around its middle (1, 60), is the level
    /// line from beat 0 to 2 on key 60), and its result is turned within its own box. Worked by hand: the 8 chopped
    /// 1/4-beat notes stand on the middle beat (ticks 240…720) on rows 61, 61, 60, 60, 60, 60, 59, 59 (each piece's
    /// nearest row; pieces of one key stay apart; Chop keeps the velocity, 127).
    #[test]
    fn a_turn_after_a_page_turns_the_pages_result() {
        let parse = |t: &str| super::super::clean_shape(&crate::json::parse(t).unwrap()).unwrap();
        let chop = r#"{"tool": "chop", "cfg": {"len": 0.25, "steps": 1, "pieces": [[0, 1, 100]]}}"#;
        let a = parse(&format!(
            r#"{{"kind": "line", "pts": [[1, 61], [1, 59]], "fx": [{chop}, {{"tool": "turn", "deg": 90, "r": 1}}]}}"#
        ));
        let b = parse(&format!(r#"{{"kind": "line", "pts": [[0, 60], [2, 60]], "fx": [{chop}]}}"#));
        let (na, _) = super::super::notes_tracks(&a, 480, 128);
        let (nb, _) = super::super::notes_tracks(&b, 480, 128);
        assert_eq!(nb.len(), 8, "{nb:?}");
        let rows: Vec<Row> = nb.iter().map(|r| [r[0], r[1], r[2], r[3], 0]).collect();
        let want: Vec<[i64; 4]> = turn_rows(rows, 90.0, 480.0, 128).iter().map(|r| [r[0], r[1], r[2], r[3]]).collect();
        assert_eq!(na, want);
        let keys: Vec<i64> = na.iter().map(|r| r[2]).collect();
        assert_eq!(keys, vec![59, 59, 60, 60, 60, 60, 61, 61]);
        assert!(na.iter().all(|r| r[0] == 240 && r[1] == 720 && r[3] == 127), "{na:?}");
    }
}
