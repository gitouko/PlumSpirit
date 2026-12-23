//! Changes made to a shape's notes after they are made: the claw machine and strum (ports of Spiderweb `claw.py` and
//! `strum.py`, MIT © Kanade Tachibana). Rows are `(start, end, key, velocity, track)`; the track column rides along.
use super::curves::rne;
use super::rng::NpRng;
use super::{fnum, inum};
use crate::json::Value;
use crate::transform::shared::fast_hash::FastMap;

pub type Row = [i64; 5];

// ================================================================ claw

/// Beats: the longest typed period (Spiderweb 1.8.3 `MAX_PERIOD`).
const MAX_PERIOD: f64 = 1000.0;
/// A typed Trash every k/n: n at most this (`MAX_SLICES`).
const MAX_SLICES: f64 = 1000.0;
const SHORT: f64 = 1.0 / 24.0;
const MAX_COUNT: f64 = 1000.0;

/// Python `min(a, b)`: `b` only when it is smaller.
#[inline]
pub fn pmin(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Python `max(a, b)`.
#[inline]
pub fn pmax(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

fn bend_k() -> f64 {
    50.0f64.ln()
}

/// A claw from a file → valid claw, or None (none / changes nothing).
pub fn clean_claw(c: Option<&Value>) -> Option<Value> {
    let c = c?;
    if !matches!(c, Value::Obj(_)) {
        return None;
    }
    let mode = c
        .get("mode")
        .and_then(Value::as_str)
        .filter(|m| matches!(*m, "time" | "notes" | "keys" | "chords" | "random"))
        .unwrap_or("time");
    // Python `max(lo, min(hi, v))` (a NaN goes to `hi`).
    let clamp = |v: f64, lo: f64, hi: f64| pmax(lo, pmin(hi, v));
    // (not a number / endless: the default; Spiderweb 1.8.3 `clean_claw`)
    let read = |key: &str, cur: f64, lo: f64, hi: f64, int: bool| -> f64 {
        match c.get(key).map_or(Some(cur), fnum) {
            Some(v) if !v.is_finite() => cur,
            Some(v) => clamp(if int { v.trunc() } else { v }, lo, hi),
            None => cur,
        }
    };
    let keep = read("keep", 1.0, 1.0, MAX_COUNT, true);
    let skip = read("skip", 1.0, 0.0, MAX_COUNT, true);
    let pct = read("pct", 50.0, 0.0, 100.0, false);
    let seed = read("seed", 1.0, 0.0, 1e9, true);
    let cut = read("cut", 25.0, 1.0, 99.0, false);
    // Any period above 0 up to MAX_PERIOD beats (`clean_period`).
    let period = match c.get("period") {
        Some(Value::Bool(_)) | None => None,
        Some(v) => fnum(v),
    }
    .filter(|p| p.is_finite() && (1e-6..=MAX_PERIOD).contains(p))
    .unwrap_or(1.0);
    // [k, n] whole numbers, 1 <= k <= n <= MAX_SLICES (`clean_trash`).
    let trash = c.get("trash").and_then(Value::as_arr).and_then(|t| {
        if t.len() != 2 || t.iter().any(|x| matches!(x, Value::Bool(_))) {
            return None;
        }
        let (k, n) = (fnum(&t[0])?, fnum(&t[1])?);
        (1.0 <= k && k <= n && n <= MAX_SLICES && k == k.trunc() && n == n.trunc()).then_some((k, n))
    });
    let dist = c.get("dist").map_or(Some(0.0), fnum).filter(|d| d.is_finite()).map_or(0.0, |d| clamp(d, -100.0, 100.0));
    let flag = |k: &str| c.get(k) == Some(&Value::Bool(true));
    let (stretch, short, shorten) = (flag("stretch"), flag("short"), flag("shorten"));
    let counts = matches!(mode, "notes" | "keys" | "chords");
    if (mode == "time" && trash.is_none() && dist == 0.0)
        || (counts && skip == 0.0)
        || (mode == "random" && pct == 100.0)
    {
        return None;
    }
    let mut out = Value::obj();
    out.set("mode", Value::Str(mode.to_owned()));
    let num = Value::Num;
    match mode {
        "time" => {
            out.set("period", num(period));
            out.set(
                "trash",
                match trash {
                    Some((a, b)) => Value::Arr(vec![num(a), num(b)]),
                    None => Value::Null,
                },
            );
            out.set("dist", num(dist));
            out.set("stretch", Value::Bool(stretch));
            out.set("short", Value::Bool(short));
        }
        "random" => {
            out.set("pct", num(pct));
            out.set("seed", num(seed));
            out.set("shorten", Value::Bool(shorten));
            out.set("cut", num(cut));
        }
        _ => {
            out.set("keep", num(keep));
            out.set("skip", num(skip));
            out.set("shorten", Value::Bool(shorten));
            out.set("cut", num(cut));
        }
    }
    Some(out)
}

fn bend(y: f64, period: f64, dist: f64) -> f64 {
    let a = bend_k() * dist / 100.0;
    let w = (y / period).floor();
    let x = y / period - w;
    (w + (1.0 - (-a * x).exp()) / (1.0 - (-a).exp())) * period
}

/// The notes after the claw.
pub fn apply_claw(a: Vec<Row>, claw: &Value, ppq: u32) -> Vec<Row> {
    if a.is_empty() {
        return a;
    }
    let g = |k: &str| claw.get(k).and_then(fnum).unwrap_or(0.0);
    let mode = claw.get("mode").and_then(Value::as_str).unwrap_or("time");
    if mode != "time" {
        let keep = picked(&a, claw, mode);
        if claw.get("shorten") != Some(&Value::Bool(true)) {
            return a.into_iter().zip(keep).filter(|(_, k)| *k).map(|(r, _)| r).collect();
        }
        let cut = g("cut");
        return a
            .into_iter()
            .zip(keep)
            .map(|(mut r, k)| {
                if !k {
                    let len = rne((r[1] - r[0]) as f64 * cut / 100.0).max(1.0);
                    r[1] = r[0] + len as i64;
                }
                r
            })
            .collect();
    }
    let s: Vec<f64> = a.iter().map(|r| r[0] as f64).collect();
    let e: Vec<f64> = a.iter().map(|r| r[1] as f64).collect();
    let t0 = s.iter().copied().fold(f64::INFINITY, f64::min);
    let period = g("period") * f64::from(ppq);
    let mut xs: Vec<f64> = s.iter().map(|v| v - t0).collect();
    let mut xe: Vec<f64> = e.iter().map(|v| v - t0).collect();
    if let Some(t) = claw.get("trash").and_then(Value::as_arr)
        && t.len() == 2
    {
        let (k, n) = (fnum(&t[0]).unwrap_or(1.0), fnum(&t[1]).unwrap_or(1.0));
        let cut = period / n;
        let lo = (k - 1.0) * cut;
        let close = |x: f64| x - cut * (x / period).floor() - (x.rem_euclid(period) - lo).clamp(0.0, cut);
        for v in xs.iter_mut().chain(xe.iter_mut()) {
            *v = close(*v);
        }
        if claw.get("stretch") == Some(&Value::Bool(true)) {
            let full = e.iter().map(|v| v - t0).fold(f64::NEG_INFINITY, f64::max);
            let left = close(full);
            if left > 0.0 {
                let f = full / left;
                for v in xs.iter_mut().chain(xe.iter_mut()) {
                    *v *= f;
                }
            }
        }
    }
    let mut keep: Vec<bool> = xs.iter().zip(&xe).map(|(a, b)| b - a > 1e-6).collect();
    let dist = g("dist");
    if dist != 0.0 {
        for v in xs.iter_mut().chain(xe.iter_mut()) {
            *v = bend(*v, period, dist);
        }
    }
    if claw.get("short") == Some(&Value::Bool(true)) {
        let short = SHORT * f64::from(ppq);
        for i in 0..a.len() {
            keep[i] &= (xe[i] - xs[i] >= short - 1e-6) || (e[i] - s[i] < short);
        }
    }
    let mut out = Vec::with_capacity(a.len());
    for (i, mut r) in a.into_iter().enumerate() {
        if !keep[i] {
            continue;
        }
        let st = rne(xs[i] + t0) as i64;
        r[0] = st;
        r[1] = (rne(xe[i] + t0) as i64).max(st + 1);
        out.push(r);
    }
    unstacked(out)
}

/// Notes squeezed onto the same key and start tick → only the longest of
/// them; the rest keep their order (Spiderweb 1.8.3 `unstacked`).
pub fn unstacked(a: Vec<Row>) -> Vec<Row> {
    let mut order: Vec<usize> = (0..a.len()).collect();
    order.sort_by_key(|&i| (a[i][2], a[i][0], a[i][0] - a[i][1]));
    let mut first = vec![false; a.len()];
    let mut all = true;
    for (j, &i) in order.iter().enumerate() {
        let new = j == 0 || {
            let p = order[j - 1];
            a[p][2] != a[i][2] || a[p][0] != a[i][0]
        };
        first[i] = new;
        all &= new;
    }
    if all {
        return a;
    }
    a.into_iter().zip(first).filter(|(_, f)| *f).map(|(r, _)| r).collect()
}

/// Which notes a counting / random claw keeps.
fn picked(a: &[Row], claw: &Value, mode: &str) -> Vec<bool> {
    let n = a.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| (a[i][0], a[i][2]));
    if mode == "random" {
        let seed = claw.get("seed").and_then(inum).unwrap_or(1).max(0) as u64;
        let pct = claw.get("pct").and_then(fnum).unwrap_or(50.0);
        let mut rng = NpRng::new(seed);
        let mut keep = vec![false; n];
        for &i in &order {
            keep[i] = rng.random() < pct / 100.0;
        }
        return keep;
    }
    let num: Vec<i64> = match mode {
        "notes" => {
            let mut v = vec![0i64; n];
            for (rank, &i) in order.iter().enumerate() {
                v[i] = rank as i64;
            }
            v
        }
        "keys" => {
            let lo = a.iter().map(|r| r[2]).min().unwrap_or(0);
            a.iter().map(|r| r[2] - lo).collect()
        }
        _ => {
            let mut starts: Vec<i64> = a.iter().map(|r| r[0]).collect();
            starts.sort_unstable();
            starts.dedup();
            a.iter().map(|r| starts.binary_search(&r[0]).expect("present") as i64).collect()
        }
    };
    let keep = claw.get("keep").and_then(inum).unwrap_or(1);
    let skip = claw.get("skip").and_then(inum).unwrap_or(1);
    num.iter().map(|v| v.rem_euclid(keep + skip) < keep).collect()
}

// ================================================================ strum

const STRUM_LIMITS: [(&str, f64, f64); 6] = [
    ("time", -4.0, 4.0),
    ("tension", -100.0, 100.0),
    ("vel", -127.0, 127.0),
    ("vel_tension", -100.0, 100.0),
    ("end_time", -4.0, 4.0),
    ("end_tension", -100.0, 100.0),
];
const STRUM_FLAGS: [(&str, bool); 6] =
    [("start", true), ("preserve", false), ("ahead", false), ("end", true), ("chop", false), ("alternate", false)];
/// Beats: no note moves further from its chord (Spiderweb 1.8.3 `CAP`).
pub const CAP_BEATS: f64 = 4000.0;
/// The velocity steps' cap (`VEL_KNOB`).
const VEL_CAP: f64 = 127.0;
/// Notes per step at most (`KEYS_MAX`).
pub const KEYS_MAX: i64 = 100_000;
pub const EDGES: [&str; 3] = ["off", "cut", "wrap"];

/// A notes-per-step count from a file: 1 … KEYS_MAX, else `default` (`whole`).
fn whole(v: Option<&Value>, default: i64) -> i64 {
    match v {
        Some(Value::Num(n)) if n.is_finite() => (n.trunc() as i64).clamp(1, KEYS_MAX),
        _ => default,
    }
}

/// A strum from a file → valid strum, or None (none / changes nothing). Spiderweb 1.8.3 (`keys` … `keys_to`, `edges`).
pub fn clean_strum(c: Option<&Value>) -> Option<Value> {
    let c = c?;
    if !matches!(c, Value::Obj(_)) {
        return None;
    }
    let mut out = Value::obj();
    for (k, lo, hi) in STRUM_LIMITS {
        let v = match c.get(k).map_or(Some(0.0), fnum) {
            Some(v) if v.is_finite() => v.clamp(lo, hi),
            _ => 0.0,
        };
        out.set(k, Value::Num(v));
    }
    for (k, d) in STRUM_FLAGS {
        let v = c.get(k).and_then(Value::as_bool).unwrap_or(d);
        out.set(k, Value::Bool(v));
    }
    let keys = whole(c.get("keys"), 1);
    out.set("keys", Value::Num(keys as f64));
    out.set("keys_to", Value::Num(whole(c.get("keys_to"), keys) as f64));
    let edges = c.get("edges").and_then(Value::as_str).filter(|e| EDGES.contains(e)).unwrap_or("off");
    out.set("edges", Value::Str(edges.to_string()));
    let f = |k: &str| out.get(k).and_then(fnum).unwrap_or(0.0);
    let b = |k: &str| out.get(k) == Some(&Value::Bool(true));
    if !(b("start") && (f("time") != 0.0 || f("vel") != 0.0) || b("end") && f("end_time") != 0.0) {
        return None;
    }
    Some(out)
}

/// `g + g·r + …` (k terms) with r from the tension (no cap).
fn sum_steps(k: f64, g: f64, tension: f64) -> f64 {
    let r = if tension >= 0.0 { 1.0 + tension / 100.0 } else { 1.0 + tension / 200.0 };
    if r == 1.0 { g * k } else { g * (r.powf(k) - 1.0) / (r - 1.0) }
}

/// `steps` without `kept`: past `cap` (or overflowing) → `cap`.
pub fn steps(k: f64, g: f64, tension: f64, cap: f64) -> f64 {
    let v = sum_steps(k, g, tension);
    if v < cap { v } else { cap }
}

/// `steps(…, kept=True)` for every `k` at once: the notes past `cap` keep
/// their order there, one more each (`first` = the first step past it).
fn steps_kept(ks: &[f64], g: f64, tension: f64, cap: f64) -> Vec<f64> {
    let over = |k: f64| !(sum_steps(k, g, tension) < cap);
    if !ks.iter().any(|&k| over(k)) {
        return ks.iter().map(|&k| sum_steps(k, g, tension)).collect();
    }
    let top = ks.iter().fold(0.0f64, |a, &k| a.max(k)) as i64;
    let first = (0..=top).find(|&j| over(j as f64)).unwrap_or(top) as f64;
    ks.iter().map(|&k| if over(k) { cap + (k - first) } else { sum_steps(k, g, tension) }).collect()
}

/// Every note cut where another note starts while it is held.
pub fn chop(a: Vec<Row>) -> Vec<Row> {
    let mut cuts: Vec<i64> = a.iter().map(|r| r[0]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut total = 0usize;
    let info: Vec<(usize, usize)> = a
        .iter()
        .map(|r| {
            let lo = cuts.partition_point(|&c| c <= r[0]);
            let hi = cuts.partition_point(|&c| c < r[1]);
            let n = hi.saturating_sub(lo);
            total += n;
            (lo, n)
        })
        .collect();
    if total == 0 {
        return a;
    }
    let Some(mut out) = crate::memory::try_vec(a.len().saturating_add(total)) else {
        crate::memory::note_shortage((a.len() + total) as u64);
        return a;
    };
    for (r, (lo, n)) in a.iter().zip(info) {
        for j in 0..=n {
            let mut p = *r;
            p[0] = if j == 0 { r[0] } else { cuts[lo + j - 1] };
            p[1] = if j == n { r[1] } else { cuts[lo + j] };
            out.push(p);
        }
    }
    out
}

/// Where each step of a keys range begins in a chord of `m` notes (places from the note struck first; `range_starts`).
fn range_starts(a: i64, b: i64, m: i64) -> Vec<i64> {
    let mut starts = Vec::new();
    let mut x = 0i64;
    while x < m {
        starts.push(x);
        let share = (x as f64 / (m - b).max(1) as f64).min(1.0);
        x += (rne(a as f64 + (b - a) as f64 * share) as i64).max(1);
    }
    starts
}

/// The step of the note `q` places from the one struck first in a chord of `m` notes (`groups`).
fn group_of(q: i64, m: i64, a: i64, b: i64, cache: &mut FastMap<i64, Vec<i64>>) -> i64 {
    if a == b {
        return q / a;
    }
    let starts = cache.entry(m).or_insert_with(|| range_starts(a, b, m));
    starts.partition_point(|&x| x <= q) as i64 - 1
}

/// The notes kept inside `lo … hi` (`cut`).
fn cut_block(a: Vec<Row>, lo: i64, hi: i64) -> Vec<Row> {
    a.into_iter()
        .filter(|r| r[1] > lo && r[0] < hi)
        .map(|mut r| {
            r[0] = r[0].max(lo);
            r[1] = r[1].min(hi);
            r
        })
        .collect()
}

/// The notes brought back inside `lo … hi` (`wrapped`, without rounds).
fn wrap_block(a: Vec<Row>, lo: i64, hi: i64) -> Vec<Row> {
    let span = hi - lo;
    if span <= 0 {
        return a;
    }
    let mut extra = Vec::new();
    let mut out: Vec<Row> = a
        .into_iter()
        .map(|mut r| {
            let length = r[1] - r[0];
            let trips = (r[0] - lo).div_euclid(span);
            let full = length >= span;
            let s = if full { lo } else { r[0] - trips * span };
            let e = if full { hi } else { s + length };
            if e > hi {
                let mut x = r;
                x[0] = lo;
                x[1] = lo + (e - hi);
                extra.push(x);
            }
            r[0] = s;
            r[1] = e.min(hi);
            r
        })
        .collect();
    out.extend(extra);
    out
}

/// The notes strummed (Spiderweb 1.8.3 `apply_strum`; sorted by start, then key, unless the edges wrap them).
pub fn apply_strum(a: Vec<Row>, st: &Value, ppq: u32) -> Vec<Row> {
    if a.is_empty() {
        return a;
    }
    let f = |k: &str| st.get(k).and_then(fnum).unwrap_or(0.0);
    let b = |k: &str| st.get(k) == Some(&Value::Bool(true));
    let edges = st.get("edges").and_then(Value::as_str).unwrap_or("off");
    let block = (edges != "off")
        .then(|| (a.iter().map(|r| r[0]).min().unwrap_or(0), a.iter().map(|r| r[1]).max().unwrap_or(0)));
    let keys = st.get("keys").and_then(inum).unwrap_or(1).clamp(1, KEYS_MAX);
    let keys_to = st.get("keys_to").and_then(inum).unwrap_or(keys).clamp(1, KEYS_MAX);
    let mut a = if b("chop") { chop(a) } else { a };
    a.sort_by_key(|r| (r[0], r[2]));
    let n = a.len();
    let mut firsts = Vec::new();
    let mut chord = vec![0usize; n];
    for i in 0..n {
        if i == 0 || a[i][0] != a[i - 1][0] {
            firsts.push(i);
        }
        chord[i] = firsts.len() - 1;
    }
    let size: Vec<usize> = (0..firsts.len()).map(|c| firsts.get(c + 1).copied().unwrap_or(n) - firsts[c]).collect();
    let start = b("start");
    let mut down = vec![start && f("time") < 0.0; firsts.len()];
    if b("alternate") {
        let mut count = 0;
        for (c, d) in down.iter_mut().enumerate() {
            if size[c] > 1 {
                count += 1;
                if count % 2 == 0 {
                    *d = !*d;
                }
            }
        }
    }
    let mut cache = FastMap::default();
    let mut q = vec![0f64; n];
    let mut last = vec![0f64; n];
    for i in 0..n {
        let c = chord[i];
        let m = size[c] as i64;
        let rank = (i - firsts[c]) as i64;
        let place = if down[c] { m - 1 - rank } else { rank };
        q[i] = group_of(place, m, keys, keys_to, &mut cache) as f64;
        last[i] = group_of(m - 1, m, keys, keys_to, &mut cache) as f64;
    }
    let ppqf = f64::from(ppq);
    let cap = CAP_BEATS * ppqf;
    let mut ns: Vec<f64> = a.iter().map(|r| r[0] as f64).collect();
    let mut ne: Vec<f64> = a.iter().map(|r| r[1] as f64).collect();
    if start && f("time") != 0.0 {
        let g = f("time").abs() * ppqf;
        let off: Vec<f64> = if b("ahead") {
            let t = -f("tension");
            let x = steps_kept(&q, g, t, cap);
            let y = steps_kept(&last, g, t, cap);
            x.iter().zip(&y).map(|(x, y)| x - y).collect()
        } else {
            steps_kept(&q, g, f("tension"), cap)
        };
        for i in 0..n {
            let off = rne(off[i]);
            let late = if block.is_none() { (-(ns[i] + off)).max(0.0) } else { 0.0 };
            ns[i] += off + late;
            if !b("preserve") {
                ne[i] += off + late;
            }
        }
    }
    if b("end") && f("end_time") != 0.0 {
        let k: Vec<f64> =
            if f("end_time") > 0.0 { last.iter().zip(&q).map(|(l, q)| l - q).collect() } else { q.clone() };
        let d = steps_kept(&k, f("end_time").abs() * ppqf, f("end_tension"), cap);
        for i in 0..n {
            ne[i] -= rne(d[i]);
        }
    }
    if start && f("vel") != 0.0 {
        for i in 0..n {
            let k = if f("vel") > 0.0 { q[i] } else { last[i] - q[i] };
            let v = a[i][3] as f64 - rne(steps(k, f("vel").abs(), f("vel_tension"), VEL_CAP));
            a[i][3] = v.max(1.0) as i64;
        }
    }
    for i in 0..n {
        let s = if block.is_none() { ns[i].max(0.0) } else { ns[i] };
        a[i][0] = s as i64;
        a[i][1] = ne[i].max(s + 1.0) as i64;
    }
    match (edges, block) {
        ("wrap", Some((lo, hi))) => wrap_block(a, lo, hi),
        (_, Some((lo, hi))) => cut_block(a, lo, hi),
        _ => a,
    }
}

// ================================================================ chop

/// Spiderweb 1.8.3 `chop.py`: the built-in rhythms (steps, pieces [start, length, velocity %] in steps).
pub const CHOP_RHYTHMS: [(&str, f64, &[[f64; 3]]); 8] = [
    ("even", 1.0, &[[0.0, 1.0, 100.0]]),
    ("half", 1.0, &[[0.0, 0.5, 100.0]]),
    ("swing", 2.0, &[[0.0, 4.0 / 3.0, 100.0], [4.0 / 3.0, 2.0 / 3.0, 75.0]]),
    ("offbeat", 2.0, &[[1.0, 1.0, 100.0]]),
    ("gallop", 2.0, &[[0.0, 1.0, 100.0], [1.0, 0.5, 80.0], [1.5, 0.5, 80.0]]),
    ("triplets", 1.0, &[[0.0, 1.0 / 3.0, 100.0], [1.0 / 3.0, 1.0 / 3.0, 80.0], [2.0 / 3.0, 1.0 / 3.0, 80.0]]),
    ("accent", 4.0, &[[0.0, 1.0, 100.0], [1.0, 1.0, 65.0], [2.0, 1.0, 65.0], [3.0, 1.0, 65.0]]),
    ("stutter", 4.0, &[[0.0, 0.5, 100.0], [0.5, 0.5, 80.0], [1.0, 0.5, 100.0], [1.5, 0.5, 80.0], [2.0, 2.0, 100.0]]),
];
const CHOP_MAX_STEPS: i64 = 64;
const CHOP_MAX_PIECES: usize = 256;

/// The pieces of a rhythm from a file / the window → valid ones inside one
/// repeat, sorted, at most 256 (`clean_pieces`).
pub fn clean_pieces(pieces: Option<&Value>, steps: f64, fixed: bool) -> Vec<[f64; 3]> {
    let top = if fixed { 127.0 } else { 200.0 };
    let mut out = Vec::new();
    for p in pieces.and_then(Value::as_arr).unwrap_or(&[]) {
        let Some(t) = p.as_arr().filter(|t| t.len() == 3) else {
            continue;
        };
        let (Some(s), Some(n), Some(v)) = (fnum(&t[0]), fnum(&t[1]), fnum(&t[2])) else {
            continue;
        };
        if !(s.is_finite() && n.is_finite() && v.is_finite()) {
            continue;
        }
        let (s, e) = (s.max(0.0), steps.min(s + n));
        if e - s > 1e-9 {
            out.push([s, e - s, v.clamp(1.0, top)]);
        }
    }
    out.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    out.truncate(CHOP_MAX_PIECES);
    out
}

/// A chop from a file → valid chop, or None (switched off, or no pieces).
pub fn clean_chop(c: Option<&Value>) -> Option<Value> {
    let c = c?;
    if !matches!(c, Value::Obj(_)) || c.get("on") == Some(&Value::Bool(false)) {
        return None;
    }
    let steps = c.get("steps").map_or(Some(1), inum).unwrap_or(1).clamp(1, CHOP_MAX_STEPS) as f64;
    let len = c.get("len").and_then(fnum).filter(|l| l.is_finite() && *l > 0.0).unwrap_or(0.25).min(1e4);
    let vel = c.get("vel").map_or(Some(100.0), fnum).filter(|v| v.is_finite()).map_or(100.0, |v| v.clamp(0.0, 100.0));
    let fixed = c.get("fixed") == Some(&Value::Bool(true));
    let default = Value::Arr(vec![Value::Arr(vec![Value::Num(0.0), Value::Num(1.0), Value::Num(100.0)])]);
    let pieces = clean_pieces(Some(c.get("pieces").unwrap_or(&default)), steps, fixed);
    if pieces.is_empty() {
        return None;
    }
    let mut out = Value::obj();
    out.set("steps", Value::Num(steps));
    out.set(
        "pieces",
        Value::Arr(pieces.iter().map(|p| Value::Arr(p.iter().map(|x| Value::Num(*x)).collect())).collect()),
    );
    out.set("len", Value::Num(len));
    out.set("vel", Value::Num(vel));
    out.set("fixed", Value::Bool(fixed));
    let snap = c.get("snap").and_then(Value::as_str).unwrap_or("");
    out.set("snap", Value::Str(snap.to_string()));
    out.set("abs", Value::Bool(c.get("abs") == Some(&Value::Bool(true))));
    out.set("runs", Value::Bool(c.get("runs") == Some(&Value::Bool(true))));
    Some(out)
}

/// Where each note's run starts: notes on one key that touch or overlap count as one long note (`run_starts`).
pub fn run_starts(a: &[Row]) -> Vec<i64> {
    let mut order: Vec<usize> = (0..a.len()).collect();
    order.sort_by_key(|&i| (a[i][2], a[i][0], a[i][1]));
    let mut out = vec![0i64; a.len()];
    let (mut run, mut reach, mut key) = (0i64, i64::MIN, None);
    for &i in &order {
        let r = a[i];
        if key != Some(r[2]) || r[0] > reach {
            run = r[0];
            reach = r[1];
            key = Some(r[2]);
        } else {
            reach = reach.max(r[1]);
        }
        out[i] = run;
    }
    out
}

/// Every note cut into pieces by the rhythm (Spiderweb 1.8.3 `apply_chop`;
/// the pieces note by note in order). Too many pieces: unchopped.
pub fn apply_chop(a: Vec<Row>, chop: &Value, ppq: u32) -> Vec<Row> {
    if a.is_empty() {
        return a;
    }
    let f = |k: &str| chop.get(k).and_then(fnum).unwrap_or(0.0);
    let b = |k: &str| chop.get(k) == Some(&Value::Bool(true));
    let pieces = clean_pieces(chop.get("pieces"), f("steps").max(1.0), b("fixed"));
    if pieces.is_empty() {
        return a;
    }
    let step = if chop.get("snap").and_then(Value::as_str) == Some("off") {
        1.0
    } else {
        (f("len") * f64::from(ppq)).max(1.0)
    };
    let cycle = f("steps").max(1.0) * step;
    let ps: Vec<f64> = pieces.iter().map(|p| p[0] * step).collect();
    let pe: Vec<f64> = pieces.iter().map(|p| (p[0] + p[1]) * step).collect();
    let (pe_max, ps_min) = (pe.iter().copied().fold(f64::MIN, f64::max), ps.iter().copied().fold(f64::MAX, f64::min));
    let origin: Vec<f64> = if b("abs") {
        vec![0.0; a.len()]
    } else if b("runs") {
        run_starts(&a).into_iter().map(|x| x as f64).collect()
    } else {
        a.iter().map(|r| r[0] as f64).collect()
    };
    let reps: Vec<(i64, i64)> = a
        .iter()
        .zip(&origin)
        .map(|(r, &o)| {
            let (s, e) = (r[0] as f64, r[1] as f64);
            let k0 = ((s - o - pe_max) / cycle).floor() as i64;
            let k1 = ((e - o - ps_min) / cycle).ceil() as i64;
            (k0, (k1 - k0).max(0))
        })
        .collect();
    // At most this many pieces (Spiderweb leaves the notes unchopped past
    // 20,000,000; PlumSpirit makes them while they fit in memory).
    let total = reps.iter().fold(0u64, |t, r| t.saturating_add(r.1 as u64)).saturating_mul(pieces.len() as u64);
    let Some(mut out) = usize::try_from(total).ok().and_then(crate::memory::try_vec) else {
        crate::memory::note_shortage(total);
        return a;
    };
    let amt = f("vel") / 100.0;
    let fixed = b("fixed");
    for (i, r) in a.iter().enumerate() {
        let (s, e) = (r[0] as f64, r[1] as f64);
        let (k0, n) = reps[i];
        for k in k0..k0 + n {
            let base = origin[i] + k as f64 * cycle;
            for (j, p) in pieces.iter().enumerate() {
                let (rlo, rhi) = ((base + ps[j]).max(s), (base + pe[j]).min(e));
                let lo = rne(rlo) as i64;
                let mut hi = rne(rhi) as i64;
                // (a piece shorter than a tick stays a 1-tick note)
                if hi <= lo && rhi > rlo && (lo as f64) < e {
                    hi = lo + 1;
                }
                if hi <= lo {
                    continue;
                }
                let mut x = *r;
                x[0] = lo;
                x[1] = hi;
                if amt != 0.0 && fixed {
                    x[3] = rne((1.0 - amt) * r[3] as f64 + amt * p[2]).clamp(1.0, 127.0) as i64;
                } else if amt != 0.0 {
                    let share = 1.0 - amt + amt * p[2] / 100.0;
                    x[3] = rne(r[3] as f64 * share).clamp(1.0, 127.0) as i64;
                }
                out.push(x);
            }
        }
    }
    out
}

// ================================================================ trim

/// A Trim shape page from a file → valid trim, or None (none, 100 %, or Wrapped slices — `mode: "wrap"`, not made by
/// this port) (Spiderweb 1.8.3 `trim.py` `clean_trim`).
pub fn clean_trim(c: Option<&Value>) -> Option<Value> {
    let c = c?;
    if !matches!(c, Value::Obj(_)) || c.get("mode").and_then(Value::as_str) == Some("wrap") {
        return None;
    }
    let keep = c
        .get("keep")
        .map_or(Some(100.0), fnum)
        .filter(|k| k.is_finite())
        .map_or(100.0, |k| (k.clamp(0.0, 100.0) * 1000.0).round() / 1000.0);
    let side = c.get("side").and_then(Value::as_str).filter(|s| matches!(*s, "left" | "right")).unwrap_or("left");
    let mut out = Value::obj();
    out.set("keep", Value::Num(keep));
    out.set("side", Value::Str(side.to_string()));
    if c.get("by").and_then(Value::as_str) == Some("ticks") {
        let length = c.get("length").map_or(Some(1.0), fnum)?;
        if !length.is_finite() || length <= 0.0 {
            return None;
        }
        out.set("by", Value::Str("ticks".into()));
        out.set("length", Value::Num(length.min(1e9)));
        return Some(out);
    }
    (keep < 100.0).then_some(out)
}

/// On each key, every run of notes touching or overlapping keeps `keep` % of its length (or `length` beats), from its
/// start or its end; the note the cut falls on is cut there and the rest of the run goes (`apply_trim`).
pub fn apply_trim(a: Vec<Row>, tr: &Value, ppq: u32) -> Vec<Row> {
    if a.is_empty() {
        return a;
    }
    let mut order: Vec<usize> = (0..a.len()).collect();
    order.sort_by_key(|&i| (a[i][2], a[i][0], a[i][1]));
    // Each note's run (first start, last end).
    let mut run_of = vec![0usize; a.len()];
    let mut runs: Vec<(i64, i64)> = Vec::new();
    let (mut key, mut reach) = (None, i64::MIN);
    for (j, &i) in order.iter().enumerate() {
        let r = a[i];
        if key != Some(r[2]) || r[0] > reach {
            runs.push((r[0], r[1]));
            key = Some(r[2]);
            reach = r[1];
        } else {
            reach = reach.max(r[1]);
            let last = runs.last_mut().expect("a run");
            last.1 = last.1.max(r[1]);
        }
        run_of[j] = runs.len() - 1;
    }
    let by_ticks = tr.get("by").and_then(Value::as_str) == Some("ticks");
    let keep_pct = tr.get("keep").and_then(fnum).unwrap_or(100.0);
    let kept = |lo: i64, hi: i64| -> i64 {
        if by_ticks {
            let len = tr.get("length").and_then(fnum).unwrap_or(1.0);
            (hi - lo).min(((len * f64::from(ppq) + 0.5).floor() as i64).max(1))
        } else {
            ((hi - lo) as f64 * (keep_pct / 100.0) + 0.5 + 1e-9).floor() as i64
        }
    };
    let right = tr.get("side").and_then(Value::as_str) == Some("right");
    let mut out = Vec::with_capacity(a.len());
    for (j, &i) in order.iter().enumerate() {
        let (lo, hi) = runs[run_of[j]];
        let k = kept(lo, hi);
        let mut r = a[i];
        if right {
            let cut = hi - k;
            if r[1] > cut {
                r[0] = r[0].max(cut);
                out.push(r);
            }
        } else {
            let cut = lo + k;
            if r[0] < cut {
                r[1] = r[1].min(cut);
                out.push(r);
            }
        }
    }
    out
}

// ================================================================ wrapped slices

const WRAP_MOST_SLICES: f64 = 100_000.0;

/// A Wrapped slices page (`trim` with `mode: "wrap"`) from a file → valid
/// settings, or None (1 slice). Spiderweb 1.8.3 `wrap.py` `clean_wrap`.
pub fn clean_wrap(c: Option<&Value>) -> Option<Value> {
    let c = c?;
    let num = |key: &str, default: f64, lo: f64, hi: f64, whole: bool| -> f64 {
        let v = c.get(key).map_or(Some(default), fnum).filter(|v| v.is_finite()).unwrap_or(default);
        let v = v.clamp(lo, hi);
        if whole { rne(v) } else { (v * 1000.0).round_ties_even() / 1000.0 }
    };
    let most = if c.get("most").and_then(fnum) == Some(16.0) { 16.0 } else { 15.0 };
    let slices = num("slices", 8.0, 1.0, WRAP_MOST_SLICES, true);
    let colours = num("colours", 8.0, 1.0, 16.0, true).min(most);
    let angle = ((num("angle", 0.0, -1e9, 1e9, false) + 180.0).rem_euclid(360.0) - 180.0) * 1000.0;
    let angle = angle.round_ties_even() / 1000.0;
    let gaps = c.get("gaps").and_then(Value::as_str).filter(|g| matches!(*g, "whole" | "each")).unwrap_or("whole");
    if slices <= 1.0 {
        return None;
    }
    let mut out = Value::obj();
    out.set("mode", Value::Str("wrap".into()));
    out.set("slices", Value::Num(slices));
    out.set("colours", Value::Num(colours));
    out.set("angle", Value::Num(angle));
    out.set("round", Value::Num(num("round", 100.0, 0.0, 100.0, false)));
    out.set("gaps", Value::Str(gaps.to_string()));
    out.set("most", Value::Num(most));
    Some(out)
}

/// Whether the wrap is upright (angle 0 or 180: rows cut along time; other angles are tilted slices, `wraptilt`).
pub fn wrap_upright(cfg: &Value) -> bool {
    let a = cfg.get("angle").and_then(fnum).unwrap_or(0.0).to_radians();
    a.sin().abs() <= 1e-9
}

/// `apply_wrap` with a drawn custom shape's outline (loops of (tick, key)
/// points, `engine.wrap_outline`) for tilted slices.
pub fn apply_wrap_outline(a: Vec<Row>, cfg: &Value, outline: Option<&[Vec<super::paths::P>]>) -> Vec<Row> {
    if a.is_empty() {
        return a;
    }
    let f = |k: &str| cfg.get(k).and_then(fnum).unwrap_or(0.0);
    let n = f("slices").max(2.0) as i64;
    let (colours, most) = (f("colours").max(1.0) as i64, f("most").max(1.0) as i64);
    let r = f("round") / 100.0;
    let shares: Vec<f64> = (1..n)
        .map(|k| {
            let k = k as f64;
            let n = n as f64;
            let v = r * (1.0 - (std::f64::consts::PI * k / n).cos()) / 2.0 + (1.0 - r) * k / n;
            (v * 1e12).round_ties_even() / 1e12
        })
        .collect();
    // Rows: each key whole, or each run of touching notes ("each").
    let each = cfg.get("gaps").and_then(Value::as_str) == Some("each");
    if !wrap_upright(cfg) {
        let th = f("angle").to_radians();
        let (pieces, ks) = super::wraptilt::tilted(&a, n, &shares, th, each, outline);
        return pieces
            .into_iter()
            .zip(ks)
            .map(|(mut p, k)| {
                p[4] = (p[4] + k % colours) % most;
                p
            })
            .collect();
    }
    let mut order: Vec<usize> = (0..a.len()).collect();
    if each {
        order.sort_by_key(|&i| (a[i][2], a[i][0], a[i][1]));
    } else {
        order.sort_by_key(|&i| (a[i][2], a[i][0]));
    }
    let mut row_of = vec![0usize; a.len()];
    let mut rows: Vec<(i64, i64)> = Vec::new();
    let (mut key, mut reach) = (None, i64::MIN);
    for (j, &i) in order.iter().enumerate() {
        let x = a[i];
        let new = key != Some(x[2]) || (each && x[0] > reach);
        if new {
            rows.push((x[0], x[1]));
            key = Some(x[2]);
            reach = x[1];
        } else {
            reach = reach.max(x[1]);
            let last = rows.last_mut().expect("a row");
            last.0 = last.0.min(x[0]);
            last.1 = last.1.max(x[1]);
        }
        row_of[j] = rows.len() - 1;
    }
    let flip = cfg.get("angle").and_then(fnum).unwrap_or(0.0).to_radians().cos() < 0.0;
    let mut out = Vec::with_capacity(a.len());
    for (j, &i) in order.iter().enumerate() {
        let (lo, hi) = rows[row_of[j]];
        let span = (hi - lo) as f64;
        let safe = span.max(1.0);
        let cut = |m: i64| lo + (span * shares[m.clamp(0, n - 2) as usize] + 0.5).floor() as i64;
        let cuts_by = |t: i64| -> i64 {
            let x = (t - lo) as f64 + 0.5;
            let x = x / safe - 1e-12;
            let mut k = shares.partition_point(|&v| v < x) as i64;
            for _ in 0..2 {
                if k < n - 1 && cut(k) <= t {
                    k += 1;
                }
                if k > 0 && cut(k - 1) > t {
                    k -= 1;
                }
            }
            k
        };
        let x = a[i];
        let (ka, kb) = (cuts_by(x[0]), cuts_by(x[1] - 1));
        for k in ka..=kb {
            let start = if k == ka { x[0] } else { cut(k - 1) };
            let end = if k == kb { x[1] } else { cut(k) };
            if end <= start {
                continue;
            }
            let slice = if flip { n - 1 - k } else { k };
            let mut p = x;
            p[0] = start;
            p[1] = end;
            p[4] = (x[4] + slice % colours) % most;
            out.push(p);
        }
    }
    out
}

// ================================================================ Colours (cycle)

const CYCLE_MAX: i64 = 15;

/// A saved `cycle` → a valid one, or None (off).
pub fn clean_cycle(c: Option<&Value>) -> Option<Value> {
    let c = c?;
    let by = c.get("by").and_then(Value::as_str)?;
    if !matches!(by, "step" | "key" | "time") {
        return None;
    }
    let n = inum(c.get("n").unwrap_or(&Value::Num(2.0)))?.clamp(2, CYCLE_MAX);
    let every = c.get("every").cloned().unwrap_or(Value::Num(1.0));
    let every = if by == "time" {
        let (a, b) = match every.as_arr() {
            Some(t) if t.len() == 2 => (inum(&t[0])?, inum(&t[1])?),
            _ => (1, 4),
        };
        Value::Arr(vec![Value::Num(a.clamp(1, 10_000) as f64), Value::Num(b.clamp(1, 10_000) as f64)])
    } else {
        Value::Num(inum(&every)?.clamp(1, 10_000) as f64)
    };
    let mut out = Value::obj();
    out.set("by", Value::Str(by.to_owned()));
    out.set("n", Value::Num(n as f64));
    out.set("every", every);
    Some(out)
}

/// Which turn (0 .. n − 1) each note gets ("Colours").
pub fn cycle_turns(sh: &Value, notes: &[[i64; 3]], ppq: u32) -> Vec<i64> {
    let c = sh.get("cycle").expect("cycling");
    let n = c.get("n").and_then(inum).unwrap_or(2).max(1);
    let by = c.get("by").and_then(Value::as_str).unwrap_or("step");
    let s: Vec<i64> = notes.iter().map(|r| r[0]).collect();
    let k: Vec<i64> = match by {
        "key" => {
            let lo = notes.iter().map(|r| r[2]).min().unwrap_or(0);
            notes.iter().map(|r| r[2] - lo).collect()
        }
        "time" => {
            let ev = c.get("every").and_then(Value::as_arr).unwrap_or(&[]);
            let a = ev.first().and_then(inum).unwrap_or(1) as f64;
            let b = ev.get(1).and_then(inum).unwrap_or(4);
            let d = 4.0 * a * f64::from(ppq);
            return s.iter().map(|&x| (((x * b) as f64 / d + 1e-9).floor() as i64).rem_euclid(n)).collect();
        }
        _ if super::kind(sh) == "custom" && matches!(super::gets(sh, "fill"), Some("spam" | "outline_spam")) => {
            let g = (super::getf(sh, "gate", 0.0625) * f64::from(ppq)).max(1.0);
            let aligned = super::gets(sh, "align") == Some("aligned") && !sh.get("hz").is_some_and(Value::truthy);
            let x0 = if aligned { 0 } else { *s.iter().min().unwrap_or(&0) };
            s.iter().map(|&x| ((x - x0) as f64 / g + 0.5).floor() as i64).collect()
        }
        _ => {
            let mut u = s.clone();
            u.sort_unstable();
            u.dedup();
            s.iter().map(|x| u.binary_search(x).expect("present") as i64).collect()
        }
    };
    let every = c.get("every").and_then(inum).unwrap_or(1).max(1);
    k.iter().map(|v| v.div_euclid(every).rem_euclid(n)).collect()
}
