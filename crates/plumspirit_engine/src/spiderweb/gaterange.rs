//! v1.4 (parity S07, S42): Spiderweb 1.8.3's spam gate Range (`notes/gaterange.py`, read as data): the gate goes from
//! the spam gate (`sh["gate"]`) to a second one (`range.to`) across the shape, instead of one gate for every note.
//!
//! The graph: u = 0 … 1 across the shape (left to right in time, bottom to top in keys, top to bottom for keys down), y
//! = 0 … 1 from the first gate to the second. Every whole-tick gate between the two gets an equal stretch of y. Time:
//! one row of back-to-back notes for the whole shape from its left edge, each note as long as the gate where it starts
//! (every key cut at the same places). Keys: each key row has its own gate. Fit: each stretch's first note starts and
//! its last ends right at its edges. Steps ("halves"): the gate only halves or doubles from the first one. Rows ("Each
//! key row by itself", time only): the whole graph over each stretch of a row on its own (join: over each key's first
//! to last stretch). Exact ends: the gates share the length out exactly (`exact_squares`).

use super::fnum;
use crate::json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Time,
    Keys,
}

/// A cleaned range (`clean_range`), keys down already turned into keys with the graph the other way (`keys_up`).
#[derive(Clone, Debug, PartialEq)]
pub struct Range {
    pub to: f64,
    pub graph: Vec<[f64; 2]>,
    pub dir: Dir,
    pub fit: bool,
    pub halves: bool,
    pub rows: bool,
    pub join: bool,
    pub exact: bool,
}

fn clean_graph(g: Option<&Value>) -> Option<Vec<[f64; 2]>> {
    let a = g?.as_arr()?;
    let mut pts: Vec<[f64; 2]> = Vec::new();
    for p in a {
        let q = p.as_arr()?;
        if q.len() != 2 {
            return None;
        }
        let (u, y) = (fnum(&q[0])?, fnum(&q[1])?);
        if !u.is_finite() || !y.is_finite() {
            return None;
        }
        pts.push([u.clamp(0.0, 1.0), y.clamp(0.0, 1.0)]);
    }
    if pts.len() < 2 {
        return None;
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
    pts[0][0] = 0.0;
    let n = pts.len();
    pts[n - 1][0] = 1.0;
    Some(pts)
}

/// A range from a file → valid one, or None.
pub fn clean_range(r: Option<&Value>) -> Option<Range> {
    let r = r?;
    if !matches!(r, Value::Obj(_)) {
        return None;
    }
    let to = fnum(r.get("to")?)?;
    if !to.is_finite() || to <= 0.0 {
        return None;
    }
    let mut graph = clean_graph(r.get("graph")).unwrap_or_else(|| vec![[0.0, 0.0], [1.0, 1.0]]);
    let dir = match r.get("dir").and_then(Value::as_str) {
        Some("keys") => Dir::Keys,
        Some("keys_down") => {
            graph = graph.iter().rev().map(|p| [1.0 - p[0], p[1]]).collect();
            Dir::Keys
        }
        _ => Dir::Time,
    };
    let b = |k: &str| r.get(k).is_some_and(Value::truthy);
    let fit = b("fit");
    Some(Range {
        to: to.min(1e4),
        graph,
        dir,
        fit,
        halves: b("halves"),
        rows: b("rows") && dir == Dir::Time,
        join: b("join"),
        exact: r.get("exact") == Some(&Value::Bool(true)) && !fit,
    })
}

/// What of a range this port does not make (None: all of it; since v1.4 P43 every range is made).
pub fn unported(_r: &Range) -> Option<&'static str> {
    None
}

/// Is a stretch's first and last note stretched to its edges (`stretched`)?
pub fn stretched(r: &Range) -> bool {
    r.fit || (r.exact && r.dir != Dir::Time)
}

fn steps_to(a: i64, b: i64) -> i64 {
    if a <= 0 || b <= 0 || a == b {
        return 0;
    }
    let x = (b as f64 / a as f64).log2();
    if x > 0.0 { (x + 1e-9).floor() as i64 } else { (x - 1e-9).ceil() as i64 }
}

/// Steps: a gate snapped to the nearest halving / doubling of `a`, never past `b` (`halved`).
pub fn halved(g: i64, a: i64, b: i64) -> i64 {
    if a == b {
        return g;
    }
    let k = (g as f64 / a as f64).log2().round_ties_even();
    let (lo, hi) = {
        let s = steps_to(a, b);
        (s.min(0) as f64, s.max(0) as f64)
    };
    (a as f64 * 2f64.powf(k.clamp(lo, hi))).round_ties_even() as i64
}

fn interp(x: f64, g: &[[f64; 2]]) -> f64 {
    if x <= g[0][0] {
        return g[0][1];
    }
    let n = g.len();
    if x >= g[n - 1][0] {
        return g[n - 1][1];
    }
    let j = g.partition_point(|p| p[0] <= x).max(1);
    let (p, q) = (g[j - 1], g[j]);
    if q[0] <= p[0] {
        return q[1];
    }
    p[1] + (q[1] - p[1]) * (x - p[0]) / (q[0] - p[0])
}

/// The whole-tick gate where the graph is at y (0 … 1): a … b ticks, each an equal stretch of y (`y_gate`).
pub fn y_gate(a: i64, b: i64, y: f64, halves: bool) -> i64 {
    let n = (b - a).abs() + 1;
    let g = a + if b >= a { 1 } else { -1 } * (n - 1).min((y * n as f64) as i64);
    if halves { halved(g, a, b) } else { g }
}

/// The gate at u across the shape (`gate_at`).
pub fn gate_at(graph: &[[f64; 2]], a: i64, b: i64, u: f64, halves: bool) -> i64 {
    y_gate(a, b, interp(u, graph), halves)
}

/// Where along the shape each gate holds: (u0s, u1s, gates) (`_steps`).
pub fn steps_of(graph: &[[f64; 2]], a: i64, b: i64, halves: bool) -> (Vec<f64>, Vec<f64>, Vec<i64>) {
    let n = (b - a).abs() + 1;
    let nf = n as f64;
    let mut cuts = vec![0.0, 1.0];
    for w in graph.windows(2) {
        let ([u0, y0], [u1, y1]) = (w[0], w[1]);
        cuts.push(u0);
        if y1 != y0 && u1 > u0 {
            let (lo, hi) = (y0.min(y1), y0.max(y1));
            let (k0, k1) = ((lo * nf).ceil() as i64, (hi * nf).floor() as i64);
            for k in k0..=k1 {
                let u = u0 + (k as f64 / nf - y0) * (u1 - u0) / (y1 - y0);
                if u0 < u && u < u1 {
                    cuts.push(u);
                }
            }
        }
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup();
    let (mut u0s, mut u1s, mut gs) = (Vec::new(), Vec::new(), Vec::<i64>::new());
    for w in cuts.windows(2) {
        let (p, q) = (w[0], w[1]);
        if q - p < 1e-12 {
            continue;
        }
        let y = interp((p + q) / 2.0, graph);
        let mut g = a + if b >= a { 1 } else { -1 } * (n - 1).min((y * nf) as i64);
        if halves {
            g = halved(g, a, b);
        }
        if gs.last() == Some(&g) {
            *u1s.last_mut().expect("a step") = q;
        } else {
            u0s.push(p);
            u1s.push(q);
            gs.push(g);
        }
    }
    (u0s, u1s, gs)
}

/// The notes' (start, end) ticks from t0 past t1, back to back, each as long
/// as the gate where it starts (`range_squares`).
pub fn range_squares(t0: i64, t1: i64, a: i64, b: i64, graph: &[[f64; 2]], halves: bool) -> Vec<[i64; 2]> {
    let span = (t1 - t0).max(1) as f64;
    let (_, u1s, gs) = steps_of(graph, a, b, halves);
    let ends: Vec<f64> = u1s.iter().map(|u| t0 as f64 + u * span).collect();
    let mut edges: Vec<i64> = Vec::new();
    let mut t = t0;
    let mut i = 0usize;
    loop {
        i += ends[i..].partition_point(|&e| e <= t as f64);
        if i >= ends.len() {
            break;
        }
        let g = gs[i].max(1);
        let n = ((ends[i] - t as f64) / g as f64).ceil() as i64;
        for k in 0..=n {
            edges.push(t + g * k);
        }
        t += n * g;
    }
    let g = gs.last().copied().unwrap_or(1).max(1);
    edges.push(t + g);
    edges.push(t + 2 * g);
    edges.sort_unstable();
    edges.dedup();
    edges.windows(2).map(|w| [w[0], w[1]]).collect()
}

/// `_in_order`: the shared-out gates sorted inside each run of equal gates
/// they came from, rising when the next run is longer, falling when shorter.
fn in_order(was: &[i64], now: &[i64]) -> Vec<i64> {
    let n = was.len();
    let mut firsts: Vec<usize> = Vec::new();
    for i in 0..n {
        if i == 0 || was[i] != was[i - 1] {
            firsts.push(i);
        }
    }
    let vals: Vec<i64> = firsts.iter().map(|&f| was[f]).collect();
    let m = vals.len();
    let mut up: Vec<bool> = if m > 1 {
        let mut u: Vec<bool> = (0..m - 1).map(|j| vals[j + 1] > vals[j]).collect();
        u.push(true);
        u
    } else {
        vec![true]
    };
    if m > 1 {
        up[m - 1] = vals[m - 1] > vals[m - 2];
    }
    let mut out = Vec::with_capacity(n);
    for (r, &f) in firsts.iter().enumerate() {
        let end = firsts.get(r + 1).copied().unwrap_or(n);
        let mut part: Vec<i64> = now[f..end].to_vec();
        if up[r] {
            part.sort();
        } else {
            part.sort_by(|a, b| b.cmp(a));
        }
        out.extend(part);
    }
    out
}

/// `_share`: d ticks shared out over notes that can each take room[i] more, as evenly as can be.
fn share(room: &[i64], d: i64) -> Vec<i64> {
    let (mut lo, mut hi) = (0i64, room.iter().copied().max().unwrap_or(0));
    while lo < hi {
        let mid = (lo + hi) / 2;
        if room.iter().map(|r| (*r).min(mid)).sum::<i64>() >= d {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let mut add: Vec<i64> = room.iter().map(|r| (*r).min((lo - 1).max(0))).collect();
    let rest = d - add.iter().sum::<i64>();
    if rest > 0 {
        let can: Vec<usize> = (0..room.len()).filter(|&i| room[i] > add[i]).collect();
        for k in 0..rest {
            let j = ((k as f64 + 0.5) * can.len() as f64 / rest as f64) as usize;
            add[can[j.min(can.len() - 1)]] += 1;
        }
    }
    add
}

/// `exact_squares`: range squares that end exactly at t1 (Exact ends): the last note kept or dropped (whichever is
/// nearer), the ticks left over / too many shared out as ±1 tick on notes spread evenly along; when that can't fit, the
/// last note is stretched / trimmed to t1.
pub fn exact_squares(t0: i64, t1: i64, a: i64, b: i64, graph: &[[f64; 2]], halves: bool) -> Vec<[i64; 2]> {
    let span = (t1 - t0).max(1);
    let sq: Vec<[i64; 2]> = range_squares(0, span, a, b, graph, halves).into_iter().filter(|s| s[0] < span).collect();
    let mut g: Vec<i64> = sq.iter().map(|s| s[1] - s[0]).collect();
    let sum = |g: &[i64]| g.iter().sum::<i64>();
    let over = sum(&g) - span;
    if g.len() > 1 && over > 0 && span - (sum(&g) - g[g.len() - 1]) < over {
        g.pop();
    }
    let (lo, hi) = (a.min(b), a.max(b));
    if a != b && !halves && !g.is_empty() {
        let least = (span + hi - 1) / hi;
        let most = span / lo;
        let len = g.len() as i64;
        if least <= most && !(least <= len && len <= most) {
            let n = len.max(least).min(most) as usize;
            if n < g.len() {
                g.truncate(n);
            } else {
                let last = g[g.len() - 1];
                g.resize(n, last);
            }
        }
    }
    let mut diff = span - sum(&g);
    if diff != 0 && a != b && !halves {
        let room: Vec<i64> = g.iter().map(|x| if diff > 0 { hi - x } else { x - lo }).collect();
        if room.iter().sum::<i64>() >= diff.abs() {
            let add = share(&room, diff.abs());
            let now: Vec<i64> = g.iter().zip(&add).map(|(x, d)| x + diff.signum() * d).collect();
            g = in_order(&g, &now);
            diff = 0;
        }
    }
    if diff != 0 {
        if g.is_empty() {
            g.push(span);
        } else {
            let l = g.len() - 1;
            g[l] = (g[l] + diff).max(1);
            if sum(&g) != span {
                g = vec![span];
            }
        }
    }
    let mut out = Vec::with_capacity(g.len());
    let mut t = t0;
    for x in g {
        out.push([t, t + x]);
        t += x;
    }
    out
}

/// Range along each key row (`RangeRows`): the whole graph over every
/// stretch's own length (join: each key's stretches together).
#[derive(Clone, Debug, PartialEq)]
pub struct RangeRows {
    pub a: i64,
    pub b: i64,
    pub graph: Vec<[f64; 2]>,
    pub join: bool,
    pub halves: bool,
    pub exact: bool,
}

impl RangeRows {
    /// The squares over (t0, t1) (`_row_squares` from 0, moved to t0).
    pub fn squares(&self, t0: i64, t1: i64) -> Vec<[i64; 2]> {
        let span = (t1 - t0).max(1);
        let sq = if self.exact {
            exact_squares(0, span, self.a, self.b, &self.graph, self.halves)
        } else {
            range_squares(0, span, self.a, self.b, &self.graph, self.halves)
        };
        sq.into_iter().map(|s| [s[0] + t0, s[1] + t0]).collect()
    }
}

/// `range_spans`: where a Range along each key row runs for each stretch:
/// its own ends, or join: its key's first stretch's start to last one's end.
pub fn range_spans(st: &[[i64; 3]], join: bool) -> Vec<(i64, i64)> {
    if !join {
        return st.iter().map(|s| (s[0], s[1])).collect();
    }
    let mut per: std::collections::BTreeMap<i64, (i64, i64)> = std::collections::BTreeMap::new();
    for s in st {
        let e = per.entry(s[2]).or_insert((s[0], s[1]));
        e.0 = e.0.min(s[0]);
        e.1 = e.1.max(s[1]);
    }
    st.iter().map(|s| per[&s[2]]).collect()
}

/// A frame's lowest and highest key for a keys range (`frame_keys`).
pub fn frame_keys(k0: f64, k1: f64) -> (i64, i64) {
    ((k0 + 0.5).floor() as i64, (k1 - 0.5).ceil() as i64)
}

/// Range by keys: every key row its own gate, notes back to back from the shape's left edge (`RangeKeys`).
#[derive(Clone, Debug, PartialEq)]
pub struct RangeKeys {
    pub t0: i64,
    pub t1: i64,
    pub k0: i64,
    pub k1: i64,
    pub a: i64,
    pub b: i64,
    pub graph: Vec<[f64; 2]>,
    pub halves: bool,
}

impl RangeKeys {
    pub fn squares(&self, key: i64) -> Vec<[i64; 2]> {
        let u = if self.k1 > self.k0 { (key - self.k0) as f64 / (self.k1 - self.k0) as f64 } else { 0.0 };
        let g = gate_at(&self.graph, self.a, self.b, u.clamp(0.0, 1.0), self.halves).max(1);
        let n = ((self.t1 - self.t0) as f64 / g as f64).ceil() as i64 + 2;
        (0..=n).map(|k| self.t0 + g * k).collect::<Vec<i64>>().windows(2).map(|w| [w[0], w[1]]).collect()
    }
}

/// What the spam fill is cut with for a custom shape with a range (`range_grid`): squares (time) or per-key squares
/// (keys). `pts` = the shape's frame (three corners, beats / keys); `gate` = the spam gate (beats).
pub enum Grid {
    Time(Vec<[i64; 2]>),
    Keys(RangeKeys),
    Rows(RangeRows),
}

pub fn range_grid(r: &Range, gate: f64, pts: &[[f64; 2]], ppq: u32) -> Option<Grid> {
    if pts.len() < 3 {
        return None;
    }
    let q = f64::from(ppq);
    let a = ((gate * q + 0.5).floor() as i64).max(1);
    let b = ((r.to * q + 0.5).floor() as i64).max(1);
    let ([b0, p0], [b1, p1], [b2, p2]) = (pts[0], pts[1], pts[2]);
    let bs = [b0, b1, b2, b1 + b2 - b0];
    let ps = [p0, p1, p2, p1 + p2 - p0];
    let lo = bs.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = bs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let k0 = ps.iter().copied().fold(f64::INFINITY, f64::min);
    let k1 = ps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if r.rows && r.dir == Dir::Time {
        return Some(Grid::Rows(RangeRows {
            a,
            b,
            graph: r.graph.clone(),
            join: r.join,
            halves: r.halves,
            exact: r.exact,
        }));
    }
    let (mut t0, mut t1) = ((lo * q).floor() as i64, (hi * q).ceil() as i64);
    if r.exact && r.dir == Dir::Time {
        t0 = (lo * q + 0.5).floor() as i64;
        t1 = (hi * q + 0.5).floor() as i64;
        return Some(Grid::Time(exact_squares(t0, t1, a, b, &r.graph, r.halves)));
    }
    Some(match r.dir {
        Dir::Keys => {
            let (k0, k1) = frame_keys(k0, k1);
            Grid::Keys(RangeKeys { t0, t1, k0, k1, a, b, graph: r.graph.clone(), halves: r.halves })
        }
        Dir::Time => Grid::Time(range_squares(t0, t1, a, b, &r.graph, r.halves)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upstream rule worked by hand: gates 1 … 4 ticks over a straight graph
    /// — each whole gate an equal quarter of y, so a quarter of the shape.
    #[test]
    fn each_gate_gets_an_equal_stretch_of_y() {
        let g = [[0.0, 0.0], [1.0, 1.0]];
        let (u0, u1, gs) = steps_of(&g, 1, 4, false);
        assert_eq!(gs, vec![1, 2, 3, 4]);
        assert_eq!(u0, vec![0.0, 0.25, 0.5, 0.75]);
        assert_eq!(u1, vec![0.25, 0.5, 0.75, 1.0]);
        assert_eq!(y_gate(1, 4, 0.6, false), 3);
        // Steps: 3 snaps to 4 (log2 1.58 → 2), never past b.
        assert_eq!(halved(3, 1, 4), 4);
        assert_eq!(halved(3, 1, 3), 2);
    }

    /// Back-to-back squares from t0: in the first quarter (0 … 25) gate 1,
    /// then 2, 3, 4, each note as long as the gate where it starts.
    #[test]
    fn squares_follow_the_gate_where_each_starts() {
        let sq = range_squares(0, 100, 1, 4, &[[0.0, 0.0], [1.0, 1.0]], false);
        assert_eq!(sq[0], [0, 1]);
        assert_eq!(sq[24], [24, 25]);
        assert_eq!(sq[25], [25, 27]);
        let at50 = sq.iter().find(|s| s[0] >= 50).unwrap();
        assert_eq!(at50[1] - at50[0], 3);
        let last = sq.iter().rev().find(|s| s[0] < 100).unwrap();
        assert_eq!(last[1] - last[0], 4);
        assert!(sq.windows(2).all(|w| w[0][1] == w[1][0]));
    }

    #[test]
    fn keys_down_turns_the_graph_round() {
        let v = crate::json::parse(r#"{"to": 0.5, "dir": "keys_down", "graph": [[0, 0], [1, 0.25]]}"#).unwrap();
        let r = clean_range(Some(&v)).unwrap();
        assert_eq!(r.dir, Dir::Keys);
        assert_eq!(r.graph, vec![[0.0, 0.25], [1.0, 0.0]]);
        let rows = crate::json::parse(r#"{"to": 0.5, "rows": true}"#).unwrap();
        assert!(unported(&clean_range(Some(&rows)).unwrap()).is_none());
    }

    /// Exact with one gate (30 ticks over 100): the 4th note (90 … 120) sticks out 20, more than the 10 left without
    /// it: dropped, and the last kept note takes the 10 (`exact_squares`).
    #[test]
    fn exact_ends_with_one_gate_stretch_the_last_note() {
        let sq = exact_squares(0, 100, 30, 30, &[[0.0, 0.0], [1.0, 1.0]], false);
        assert_eq!(sq, vec![[0, 30], [30, 60], [60, 100]]);
    }

    /// Shared-out ticks keep each run of equal gates in order (rising to a longer run): 10 10 10 + 2 ticks spread (1 0
    /// 1, evenly along) → 10 11 11 (`_share`, `_in_order`).
    #[test]
    fn shared_ticks_keep_the_gates_in_order() {
        assert_eq!(share(&[5, 5, 5], 2), vec![1, 0, 1]);
        assert_eq!(in_order(&[10, 10, 10, 20], &[11, 10, 11, 20]), vec![10, 11, 11, 20]);
    }
}
