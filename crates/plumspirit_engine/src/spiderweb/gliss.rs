//! v1.4 (parity S05, S42): Spiderweb 1.8.3's Glissando run shapes (`notes/gliss.py`, read as data) for opening
//! Spiderweb projects: a dragged line (or a pen-tool curve: a bent run) = a run of short notes on picked keys only, one
//! key per grid step, each note one step long (Note length); copies one picked key above / below; "line" / "smooth"
//! timing puts each note where the line crosses its key's row (smoothed). PlumSpirit's own Glissando Run is Lines c31
//! (labeled in the tool).

use super::curves::sample;
use super::fnum;
use super::paths::P;
use crate::json::Value;

const WHITE: [i64; 7] = [0, 2, 4, 5, 7, 9, 11];
const TOP_KEY: i64 = 255;
const LIST_DEFAULT: &str = "1/16, 1/32, 1/64";
const SAMPLES: usize = 240;
const MOST_COPIES: i64 = 127;

/// A run's cleaned settings (`clean_gliss`).
#[derive(Clone, Debug, PartialEq)]
pub struct Gliss {
    pub list: Option<Vec<(i64, i64)>>,
    pub step: Option<(i64, i64)>,
    pub above: i64,
    pub below: i64,
    pub len: f64,
    pub ticks_unit: bool,
    /// 0 grid, 1 line, 2 smooth.
    pub timing: u8,
    pub smooth: f64,
    pub keys: Vec<i64>,
}

fn grid_name(t: &str) -> Option<(i64, i64)> {
    let (a, b) = t.trim().split_once('/')?;
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() || b.is_empty() || a.len() > 6 || b.len() > 7 {
        return None;
    }
    let (a, b) = (a.parse::<i64>().ok()?, b.parse::<i64>().ok()?);
    (a >= 1 && b >= 1).then_some((a, b))
}

fn read_list(t: &str) -> Option<Vec<(i64, i64)>> {
    let mut out: Vec<(i64, i64)> = Vec::new();
    let parts: Vec<&str> =
        t.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    for p in parts {
        let g = grid_name(p)?;
        if !out.contains(&g) {
            out.push(g);
        }
    }
    Some(out)
}

/// A run's settings from a file → valid settings.
pub fn clean_gliss(g: Option<&Value>) -> Gliss {
    let mut o = Gliss {
        list: None,
        step: None,
        above: 0,
        below: 0,
        len: 100.0,
        ticks_unit: false,
        timing: 0,
        smooth: 0.0,
        keys: Vec::new(),
    };
    let Some(g) = g.filter(|g| matches!(g, Value::Obj(_))) else {
        return o;
    };
    let s = |k: &str| g.get(k).and_then(Value::as_str);
    if s("grids") == Some("list") {
        o.list = read_list(s("list").unwrap_or(LIST_DEFAULT)).or_else(|| read_list(LIST_DEFAULT));
    }
    if let Some(st) = s("step")
        && st != "auto"
    {
        o.step = grid_name(st);
    }
    let whole = |k: &str| match g.get(k) {
        Some(Value::Num(n)) if n.fract() == 0.0 => Some(*n as i64),
        _ => None,
    };
    if let Some(v) = whole("above").filter(|v| (0..=MOST_COPIES).contains(v)) {
        o.above = v;
    }
    if let Some(v) = whole("below").filter(|v| (0..=MOST_COPIES).contains(v)) {
        o.below = v;
    }
    o.ticks_unit = s("unit") == Some("ticks");
    o.timing = match s("timing") {
        Some("line") => 1,
        Some("smooth") => 2,
        _ => 0,
    };
    if let Some(sm) = g.get("smooth").and_then(fnum).filter(|v| v.is_finite() && (0.0..=100.0).contains(v)) {
        o.smooth = sm;
    }
    let most = if o.ticks_unit { 1e7 } else { 100_000.0 };
    match g.get("len").and_then(fnum) {
        Some(n) if n.is_finite() && n > 0.0 && n <= most => o.len = n,
        _ => {
            if o.ticks_unit {
                o.ticks_unit = false;
            }
        }
    }
    if let Some(a) = g.get("keys").and_then(Value::as_arr) {
        let mut k: Vec<i64> = a
            .iter()
            .filter_map(|v| match v {
                Value::Num(n) if n.fract() == 0.0 && (0.0..=TOP_KEY as f64).contains(n) => Some(*n as i64),
                _ => None,
            })
            .collect();
        k.sort_unstable();
        k.dedup();
        o.keys = k;
    }
    o
}

impl Gliss {
    fn picked(&self, k: i64) -> bool {
        if self.keys.is_empty() { WHITE.contains(&k.rem_euclid(12)) } else { self.keys.binary_search(&k).is_ok() }
    }
}

fn grid_ticks((a, b): (i64, i64), ppq: f64) -> f64 {
    a as f64 * 4.0 * ppq / b as f64
}

/// The grids the step can be (none under one tick).
fn grids(g: &Gliss, ppq: f64) -> Vec<(i64, i64)> {
    let names: Vec<(i64, i64)> = match &g.list {
        Some(l) => l.clone(),
        None => {
            let mut out = Vec::new();
            let mut b = 1;
            while 4.0 * ppq / b as f64 >= 1.0 {
                out.push((1, b));
                b *= 2;
            }
            if out.is_empty() {
                out.push((1, 1));
            }
            out
        }
    };
    let ok: Vec<(i64, i64)> = names.into_iter().filter(|n| grid_ticks(*n, ppq) >= 1.0).collect();
    if ok.is_empty() { vec![(1, (4.0 * ppq) as i64)] } else { ok }
}

/// The drawn line, the earlier end first.
fn run_path(pts: &[P]) -> Vec<P> {
    let mut a: Vec<P> = if pts.len() >= 4 { sample(pts, SAMPLES) } else { vec![pts[0], pts[pts.len() - 1]] };
    if a[a.len() - 1][0] < a[0][0] {
        a.reverse();
    }
    a
}

/// The picked keys in the order the line crosses their rows' middles.
fn crossings(pts: &[P], g: &Gliss, top: i64) -> Vec<(i64, f64)> {
    let a = run_path(pts);
    let mut out: Vec<(i64, f64)> = Vec::new();
    let add = |key: i64, t: f64, out: &mut Vec<(i64, f64)>| {
        if (0..=top).contains(&key) && g.picked(key) && out.last().is_none_or(|l| l.0 != key) {
            out.push((key, t));
        }
    };
    add((a[0][1] + 0.5).floor() as i64, a[0][0], &mut out);
    for w in a.windows(2) {
        let ([t0, x0], [t1, x1]) = (w[0], w[1]);
        if x1.floor() > x0.floor() {
            for key in (x0.floor() as i64 + 1)..=(x1.floor() as i64) {
                add(key, t0 + (t1 - t0) * (key as f64 - x0) / (x1 - x0), &mut out);
            }
        } else if x1.ceil() < x0.ceil() {
            let mut key = x0.ceil() as i64 - 1;
            while key > x1.ceil() as i64 - 1 {
                add(key, t0 + (t1 - t0) * (key as f64 - x0) / (x1 - x0), &mut out);
                key -= 1;
            }
        }
    }
    let l = a[a.len() - 1];
    add((l[1] + 0.5).floor() as i64, l[0], &mut out);
    out
}

/// `smoothed`: gaps smoothed by `amount` % keeping their total (in log
/// space, three box averages about a Gaussian wide).
fn smoothed(gap: &[f64], amount: f64) -> Vec<f64> {
    let n = gap.len();
    let total: f64 = gap.iter().sum();
    let u = amount / 100.0;
    if n < 2 || total <= 0.0 {
        return gap.to_vec();
    }
    if u >= 1.0 {
        return vec![total / n as f64; n];
    }
    let mut lg: Vec<f64> = gap.iter().map(|g| g.max(total / n as f64 / 100.0).ln()).collect();
    let sigma = n as f64 * u / (1.0 - u) / 12.0;
    let w = (4.0 * sigma * sigma + 1.0).sqrt().round_ties_even() as usize;
    if w > 1 {
        let h = w / 2;
        for _ in 0..3 {
            let mut c = vec![0.0];
            for v in &lg {
                c.push(c[c.len() - 1] + v);
            }
            lg = (0..n)
                .map(|i| {
                    let lo = i.saturating_sub(h);
                    let hi = (i + w - h).min(n);
                    (c[hi] - c[lo]) / (hi - lo) as f64
                })
                .collect();
        }
    }
    let s: Vec<f64> = lg.iter().map(|v| v.exp()).collect();
    let sum: f64 = s.iter().sum();
    s.iter().map(|v| v * total / sum).collect()
}

/// The run's notes `(start, end, key)` with its copies (`gliss_notes`).
pub fn gliss_notes(pts: &[P], end_dot: bool, g: &Gliss, ppq: u32, top: i64) -> Vec<[i64; 3]> {
    if pts.len() < 2 {
        return Vec::new();
    }
    let q = f64::from(ppq);
    let cross = crossings(pts, g, top);
    let keys: Vec<i64> = cross.iter().map(|c| c.0).collect();
    if keys.is_empty() {
        return Vec::new();
    }
    let path = run_path(pts);
    let (b0, b1) = (path[0][0], path[path.len() - 1][0]);
    let start = (b0 * q + 0.5).floor() as i64;
    let step = match g.step.filter(|s| grid_ticks(*s, q) >= 1.0) {
        Some(s) => grid_ticks(s, q),
        None => {
            let names = grids(g, q);
            let span = (b1 - b0) * q;
            let pick = if keys.len() < 2 || span <= 0.0 {
                *names.iter().min_by(|a, b| grid_ticks(**a, q).total_cmp(&grid_ticks(**b, q))).expect("a grid")
            } else {
                let want = span / (keys.len() - usize::from(end_dot)) as f64;
                *names
                    .iter()
                    .min_by(|a, b| {
                        (grid_ticks(**a, q) / want).ln().abs().total_cmp(&(grid_ticks(**b, q) / want).ln().abs())
                    })
                    .expect("a grid")
            };
            grid_ticks(pick, q)
        }
    };
    let n = g.len;
    let (mut starts, mut ends): (Vec<i64>, Vec<i64>) = (Vec::new(), Vec::new());
    if g.timing > 0 && keys.len() > 1 {
        // `line_starts`: each note where the line crosses its key's row.
        let end = b1 * q;
        let mut t: Vec<f64> = Vec::new();
        for c in &cross {
            let v = c.1 * q;
            t.push(t.last().map_or(v, |l: &f64| l.max(v)));
        }
        let m = t.len();
        if !end_dot && m > 1 && t[m - 1] >= end - 1e-6 {
            let t0 = t[0];
            for v in &mut t {
                *v = t0 + (*v - t0) * (m - 1) as f64 / m as f64;
            }
        }
        let last = if !end_dot || m < 2 { end } else { 2.0 * t[m - 1] - t[m - 2] };
        let mut gap: Vec<f64> = (0..m).map(|i| t.get(i + 1).copied().unwrap_or(last) - t[i]).collect();
        if g.timing == 2 && g.smooth > 0.0 && m > 2 {
            let k = if !end_dot { m } else { m - 1 };
            let sm = smoothed(&gap[..k], g.smooth);
            gap[..k].copy_from_slice(&sm);
            if k < m {
                gap[m - 1] = gap[m - 2];
            }
            let t0 = t[0];
            let mut acc = 0.0;
            for i in 0..m {
                t[i] = t0 + acc;
                acc += gap[i];
            }
        }
        for i in 0..m {
            let gp = if gap[i] > 0.0 { gap[i] } else { step };
            starts.push((t[i] + 0.5).floor() as i64);
            ends.push((t[i] + gp * n / 100.0 + 0.5).floor() as i64);
        }
    } else {
        for i in 0..keys.len() {
            let i = i as f64;
            starts.push(start + (i * step + 0.5).floor() as i64);
            ends.push(start + ((i + n / 100.0) * step + 0.5).floor() as i64);
        }
    }
    if g.ticks_unit {
        let len = ((n + 0.5).floor() as i64).max(1);
        for (e, s) in ends.iter_mut().zip(&starts) {
            *e = s + len;
        }
    }
    for (e, s) in ends.iter_mut().zip(&starts) {
        *e = (*e).max(s + 1);
    }
    let mut out: Vec<[i64; 3]> = (0..keys.len()).map(|i| [starts[i], ends[i], keys[i]]).collect();
    if g.above > 0 || g.below > 0 {
        let every: Vec<i64> = (0..=top).filter(|k| g.picked(*k)).collect();
        let at: Vec<usize> = keys.iter().map(|k| every.binary_search(k).unwrap_or(0)).collect();
        let shifts: Vec<i64> = (1..=g.above).chain((1..=g.below).map(|c| -c)).collect();
        for c in shifts {
            for i in 0..keys.len() {
                let j = at[i] as i64 + c;
                if j >= 0 && (j as usize) < every.len() {
                    out.push([starts[i], ends[i], every[j as usize]]);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upstream rule worked by hand: a straight run from (0, 60) to (1, 72) on the white keys at PPQ 480: keys 60 62 64
    /// 65 67 69 71 72 (8), the step the halving grid nearest 480 / 8 = 60 ticks → 1/32 = 60; one copy above: each
    /// note's next white key.
    #[test]
    fn a_rising_run_on_the_white_keys() {
        let g = clean_gliss(None);
        let v = gliss_notes(&[[0.0, 60.0], [1.0, 72.0]], false, &g, 480, 127);
        let keys: Vec<i64> = v.iter().map(|r| r[2]).collect();
        assert_eq!(keys, vec![60, 62, 64, 65, 67, 69, 71, 72]);
        assert!(v.iter().enumerate().all(|(i, r)| r[0] == 60 * i as i64 && r[1] == r[0] + 60));
        let mut up = clean_gliss(Some(&crate::json::parse(r#"{"above": 1}"#).unwrap()));
        up.keys = vec![];
        let c = gliss_notes(&[[0.0, 60.0], [1.0, 72.0]], false, &up, 480, 127);
        assert_eq!(c.len(), 16);
        assert!(c.contains(&[0, 60, 62]));
        // A fixed 1/16 step with picked C and G only.
        let fixed = clean_gliss(Some(&crate::json::parse(r#"{"step": "1/16", "keys": [60, 67, 72]}"#).unwrap()));
        let f = gliss_notes(&[[0.0, 60.0], [1.0, 72.0]], false, &fixed, 480, 127);
        assert_eq!(f, vec![[0, 120, 60], [120, 240, 67], [240, 360, 72]]);
    }
}
