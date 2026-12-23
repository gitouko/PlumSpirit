//! v1.4 (parity S06): tempo jumps that follow the melody — Spiderweb 1.8.3's Melody (`notes/melody.py`,
//! `window/melody_window.py`), its "Keep the audio" way, built as a target curve for Visual BPM Manipulation (which
//! keeps every note where it is heard, so the area's notes never move).
//!
//! Melody notes are the active track's (or each chord's top note across all tracks); every note start is an **anchor**
//! (notes starting together count once). Notes shorter than *shortest* are skipped (fast runs and trills would make
//! wild jumps); a rest longer than *rest* ends a **run**, where the tempo goes back to normal. *Every step* puts
//! anchors on a grid instead, with no melody. Between two anchors the tempo takes one of the shapes: Burst (from the
//! first BPM to the second, rising into the next jump), Jump (the first BPM, back to normal halfway), Up–down (the two
//! BPMs in turns), Random (anywhere between them; seeded). "Higher notes jump further" scales each jump by its anchor
//! key between the lowest share and the whole jump.
//!
//! Everything here works in song ticks of the current tempo; the caller turns
//! the anchors into elapsed seconds (they do not change under Visual BPM).

/// More anchors than this in one curve are refused (each is a tempo point or more; Spiderweb's limit).
pub const MOST_ANCHORS: usize = 100_000;

/// One melody note in song ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MelodyNote {
    pub start: u64,
    pub end: u64,
    pub key: u8,
}

/// A run of anchors (sorted, unique song ticks) with each anchor's key (the
/// highest key starting there) and the tick where the run ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub anchors: Vec<u64>,
    pub keys: Vec<u8>,
    pub end: u64,
}

/// The runs of `notes` (any order): notes shorter than `shortest` ticks left out; a new run where the time from the
/// latest end so far to the next start is more than `rest` ticks. A run ends where its last note ends. `every`: only
/// every n-th anchor of each run jumps (its first one too).
pub fn melody_runs(notes: &[MelodyNote], shortest: u64, rest: u64, every: usize) -> Vec<Run> {
    let mut v: Vec<MelodyNote> =
        notes.iter().copied().filter(|n| n.end > n.start && n.end - n.start >= shortest).collect();
    if v.is_empty() {
        return Vec::new();
    }
    v.sort_by_key(|n| (n.start, n.end));
    let every = every.max(1);
    let mut out = Vec::new();
    let mut run = Run { anchors: Vec::new(), keys: Vec::new(), end: 0 };
    let mut reach = 0u64;
    for n in &v {
        if !run.anchors.is_empty() && n.start.saturating_sub(reach) > rest {
            run.end = reach;
            out.push(std::mem::replace(&mut run, Run { anchors: Vec::new(), keys: Vec::new(), end: 0 }));
        }
        if run.anchors.last() == Some(&n.start) {
            let k = run.keys.last_mut().expect("a key per anchor");
            *k = (*k).max(n.key);
        } else {
            run.anchors.push(n.start);
            run.keys.push(n.key);
        }
        reach = reach.max(n.end);
    }
    run.end = reach;
    out.push(run);
    if every > 1 {
        for r in &mut out {
            r.anchors = r.anchors.iter().copied().step_by(every).collect();
            r.keys = r.keys.iter().copied().step_by(every).collect();
        }
    }
    out
}

/// Which notes are the top note at their start: no higher note is sounding then (started at or before it, not ended
/// yet), so of a chord only its highest note counts ("Top note of all tracks").
pub fn top_notes(notes: &[MelodyNote]) -> Vec<bool> {
    let mut top = vec![true; notes.len()];
    if notes.len() < 2 {
        return top;
    }
    // Per key: its notes as (start, furthest end so far), sorted by start.
    let mut by_key: Vec<Vec<(u64, u64)>> = vec![Vec::new(); 256];
    for n in notes {
        by_key[usize::from(n.key)].push((n.start, n.end));
    }
    for k in &mut by_key {
        k.sort_unstable();
        let mut far = 0;
        for p in k.iter_mut() {
            far = far.max(p.1);
            p.1 = far;
        }
    }
    for (i, n) in notes.iter().enumerate() {
        for k in &by_key[usize::from(n.key) + 1..] {
            // The last note of this key starting at or before n.
            let j = k.partition_point(|p| p.0 <= n.start);
            if j > 0 && k[j - 1].1 > n.start {
                top[i] = false;
                break;
            }
        }
    }
    top
}

/// One run with an anchor every `step` ticks from `t0` up to `t1` (ending there); `None` above [`MOST_ANCHORS`].
pub fn snap_runs(step: u64, t0: u64, t1: u64) -> Option<Vec<Run>> {
    if step == 0 || t1 <= t0 {
        return Some(Vec::new());
    }
    let n = (t1 - t0 - 1) / step + 1;
    if n > MOST_ANCHORS as u64 {
        return None;
    }
    let anchors: Vec<u64> = (0..n).map(|k| t0 + k * step).collect();
    Some(vec![Run { keys: vec![0; anchors.len()], anchors, end: t1 }])
}

/// Every run's anchor count.
pub fn anchor_count(runs: &[Run]) -> usize {
    runs.iter().map(|r| r.anchors.len()).sum()
}

/// "Higher notes jump further": per run, each anchor's share (the highest anchor key jumps the whole way, the lowest
/// `lowest`, the ones between straight by key; all on one key: whole jumps).
pub fn pitch_sizes(runs: &[Run], lowest: f64) -> Vec<Vec<f64>> {
    let all = runs.iter().flat_map(|r| r.keys.iter().copied());
    let (k0, k1) = all.fold((u8::MAX, 0u8), |(a, b), k| (a.min(k), b.max(k)));
    runs.iter()
        .map(|r| {
            r.keys
                .iter()
                .map(|&k| if k1 <= k0 { 1.0 } else { lowest + (1.0 - lowest) * f64::from(k - k0) / f64::from(k1 - k0) })
                .collect()
        })
        .collect()
}

/// The tempo between two jumps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JumpShape {
    /// From the first BPM to the second (rising into the next jump).
    Burst,
    /// The first BPM, back to the normal tempo halfway.
    Jump,
    /// The first and the second BPM in turns.
    UpDown,
    /// Anywhere between the two BPMs (seeded).
    Random,
}

pub const SHAPE_NAMES: &[&str] = &["Burst", "Jump", "Up–down", "Random"];

impl JumpShape {
    pub fn from_index(i: usize) -> JumpShape {
        match i {
            1 => JumpShape::Jump,
            2 => JumpShape::UpDown,
            3 => JumpShape::Random,
            _ => JumpShape::Burst,
        }
    }
}

/// One point of the made curve: at song tick `tick` (of the current tempo),
/// `bpm`, ramping linearly to the next point when `linear`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JumpPoint {
    pub tick: f64,
    pub bpm: f64,
    pub linear: bool,
}

/// The settings of a curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JumpSettings {
    pub shape: JumpShape,
    /// The first BPM box (Burst: leaving the jump).
    pub lo: f64,
    /// The second BPM box (Burst: arriving at the next jump).
    pub hi: f64,
    /// The tempo between runs (and before the first one).
    pub normal: f64,
    pub seed: u64,
}

/// The curve the jumps make over `[0, song_end]` (ticks): the normal tempo before the first run and after each, the
/// shape between the anchors of a run. Points on one tick keep their order (an arriving point before the one leaving
/// the same tick). `sizes`: per run, each anchor's share of its jump ([`pitch_sizes`]; `None`: whole jumps).
pub fn jump_curve(runs: &[Run], s: &JumpSettings, sizes: Option<&[Vec<f64>]>) -> Vec<JumpPoint> {
    let mut rng = s.seed ^ 0x9e37_79b9_7f4a_7c15;
    let mut random = move || {
        rng = rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut out = Vec::new();
    let push = |out: &mut Vec<JumpPoint>, tick: f64, bpm: f64, linear: bool, share: f64| {
        let bpm = s.normal + (bpm - s.normal) * share;
        out.push(JumpPoint { tick, bpm: bpm.max(1e-6), linear });
    };
    if runs.first().is_none_or(|r| r.anchors.first() != Some(&0)) {
        push(&mut out, 0.0, s.normal, false, 1.0);
    }
    for (r, run) in runs.iter().enumerate() {
        for (k, &x) in run.anchors.iter().enumerate() {
            let nxt = run.anchors.get(k + 1).copied().unwrap_or(run.end);
            if nxt <= x {
                continue;
            }
            let share = sizes.and_then(|z| z.get(r)).and_then(|z| z.get(k)).copied().unwrap_or(1.0);
            let (x, nx) = (x as f64, nxt as f64);
            match s.shape {
                JumpShape::Burst => {
                    push(&mut out, x, s.lo, true, share);
                    push(&mut out, nx, s.hi, false, share);
                }
                JumpShape::Jump => {
                    push(&mut out, x, s.lo, false, share);
                    push(&mut out, x + (nx - x) / 2.0, s.normal, false, 1.0);
                }
                JumpShape::UpDown => push(&mut out, x, if k % 2 == 0 { s.lo } else { s.hi }, false, share),
                JumpShape::Random => {
                    let v = s.lo + (s.hi - s.lo) * random();
                    push(&mut out, x, v, false, share);
                }
            }
        }
        push(&mut out, run.end as f64, s.normal, false, 1.0);
    }
    // Held points equal to the one before change nothing: left out.
    let mut kept: Vec<JumpPoint> = Vec::with_capacity(out.len());
    for p in out {
        if let Some(q) = kept.last()
            && !q.linear
            && !p.linear
            && q.bpm == p.bpm
            && q.tick < p.tick
        {
            continue;
        }
        kept.push(p);
    }
    kept
}

/// A curve from (0, 0) to (1, 1) bent through its control point (0 … 1 each way), read at `t` (upstream `tempo.bent`).
pub fn bent(t: f64, (cx, cy): (f64, f64)) -> f64 {
    let a = 1.0 - 2.0 * cx;
    let s = if a.abs() < 1e-9 { t } else { (-2.0 * cx + (4.0 * cx * cx + 4.0 * a * t).max(0.0).sqrt()) / (2.0 * a) };
    let s = s.clamp(0.0, 1.0);
    2.0 * s * (1.0 - s) * cy + s * s
}

/// A jump graph's height (0 … 1) at `t` (0 … 1): points `[along, height,
/// bend]` joined by stretches bent like a Conductor part (control point
/// [0.5, bend]: 0.5 = straight); two points on one spot = a jump
/// (upstream `melody.graph_at`).
pub fn graph_at(pts: &[[f64; 3]], t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    let mut out = pts.last().map_or(1.0, |p| p[1]);
    for w in pts.windows(2) {
        let ([u0, p0, m], [u1, p1, _]) = (w[0], w[1]);
        if u1 > u0 && t >= u0 && t < u1 {
            out = p0 + (p1 - p0) * bent((t - u0) / (u1 - u0), (0.5, m));
        }
    }
    out
}

/// Strength presets for the jumps (upstream draws the graph; these are its common shapes): every jump goes only its
/// share of the way from the normal tempo, read from the first jump to the last.
pub const STRENGTH_NAMES: &[&str] =
    &["Full all along", "Grow (0 → 100 %)", "Fade (100 → 0 %)", "Swell (0 → 100 → 0 %)", "Dip (100 → 0 → 100 %)"];

/// The graph of a strength preset (None: full all along).
pub fn strength_graph(i: usize) -> Option<Vec<[f64; 3]>> {
    match i {
        1 => Some(vec![[0.0, 0.0, 0.5], [1.0, 1.0, 0.5]]),
        2 => Some(vec![[0.0, 1.0, 0.5], [1.0, 0.0, 0.5]]),
        3 => Some(vec![[0.0, 0.0, 0.5], [0.5, 1.0, 0.5], [1.0, 0.0, 0.5]]),
        4 => Some(vec![[0.0, 1.0, 0.5], [0.5, 0.0, 0.5], [1.0, 1.0, 0.5]]),
        _ => None,
    }
}

/// Each jump's share with a Strength graph on top of `sizes` (pitch shares, or whole): the graph runs from the first
/// jump to the last (one jump: across the runs) and is read where each jump starts.
pub fn strength_sizes(runs: &[Run], graph: &[[f64; 3]], sizes: Option<&[Vec<f64>]>) -> Vec<Vec<f64>> {
    let jumps: Vec<u64> = runs.iter().flat_map(|r| r.anchors.iter().copied()).collect();
    let lo = jumps.iter().copied().min().unwrap_or(0);
    let hi = jumps.iter().copied().max().unwrap_or(0);
    let (s0, s1) = if jumps.len() > 1 && hi > lo {
        (lo as f64, hi as f64)
    } else {
        (lo as f64, runs.iter().map(|r| r.end).max().unwrap_or(lo + 1).max(lo + 1) as f64)
    };
    runs.iter()
        .enumerate()
        .map(|(r, run)| {
            run.anchors
                .iter()
                .enumerate()
                .map(|(k, &x)| {
                    let base = sizes.and_then(|z| z.get(r)).and_then(|z| z.get(k)).copied().unwrap_or(1.0);
                    base * graph_at(graph, (x as f64 - s0) / (s1 - s0))
                })
                .collect()
        })
        .collect()
}

/// The shape of a catch-up (upstream `CATCH_SHAPES`, `tempo.catch_weight`
/// with its default bend): how much of its push each moment gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CatchShape {
    /// The same all along (one BPM).
    #[default]
    Flat,
    /// Fast then slow: (1 − t)².
    Ease,
    /// Slow then fast: t².
    Rise,
    /// Up and back down: sin(πt).
    Ramp,
}

pub const CATCH_SHAPE_NAMES: &[&str] =
    &["Flat", "Ease (fast, then slow)", "Rise (slow, then fast)", "Ramp (up and back)"];

impl CatchShape {
    pub fn from_index(i: usize) -> CatchShape {
        match i {
            1 => CatchShape::Ease,
            2 => CatchShape::Rise,
            3 => CatchShape::Ramp,
            _ => CatchShape::Flat,
        }
    }

    /// The push share at `t` (0–1).
    pub fn weight(self, t: f64) -> f64 {
        match self {
            CatchShape::Flat => 1.0,
            CatchShape::Ease => (1.0 - t) * (1.0 - t),
            CatchShape::Rise => t * t,
            CatchShape::Ramp => (std::f64::consts::PI * t).sin(),
        }
    }
}

/// Held steps a shaped catch-up is written as (at most; fewer in a short
/// gap): each a tick slice at the shape's BPM there.
pub const CATCH_STEPS: u64 = 16;

/// A shaped catch-up over `n` ticks from a tempo of `normal` BPM that takes exactly `left` seconds: `(tick offset,
/// bpm)` per held step, the BPM `normal × 2^(push × weight)` with the push solved (upstream `_solve_push`); `None` when
/// no push in range does it.
fn shaped_catch_up(shape: CatchShape, n: u64, normal: f64, left: f64, ppq: f64) -> Option<Vec<(u64, f64)>> {
    let k = CATCH_STEPS.min(n).max(1);
    let cuts: Vec<u64> = (0..=k).map(|i| n * i / k).collect();
    let bpms = |push: f64| -> Vec<f64> {
        (0..k as usize)
            .map(|i| {
                let mid = (cuts[i] + cuts[i + 1]) as f64 / 2.0 / n as f64;
                normal * 2f64.powf(push * shape.weight(mid))
            })
            .collect()
    };
    let time = |push: f64| -> f64 {
        bpms(push).iter().enumerate().map(|(i, b)| (cuts[i + 1] - cuts[i]) as f64 / ppq * 60.0 / b).sum()
    };
    // Time falls as the push grows.
    let (mut a, mut b) = (-24.0f64, 24.0f64);
    if !(time(b) <= left && left <= time(a)) {
        return None;
    }
    for _ in 0..200 {
        let m = (a + b) / 2.0;
        if time(m) > left {
            a = m;
        } else {
            b = m;
        }
    }
    let v = bpms((a + b) / 2.0);
    if v.iter().any(|b| !(CATCH_BPM.0..=CATCH_BPM.1).contains(b)) {
        return None;
    }
    Some((0..k as usize).filter(|&i| cuts[i + 1] > cuts[i]).map(|i| (cuts[i], v[i])).collect())
}

/// The shortest gap (ticks) a catch-up fits into (upstream `CATCH_LEAST`).
pub const CATCH_LEAST: u64 = 4;
/// BPMs a catch-up may need (outside: that gap keeps its tempo).
pub const CATCH_BPM: (f64, f64) = (1.0, 60_000.0);

/// The catch-up way (Spiderweb's "a catch-up after each jump"): the result of [`catch_up_points`].
#[derive(Clone, Debug, PartialEq)]
pub struct CatchUps {
    /// The held tempo from the first jump to the last run's end: `(tick,
    /// bpm)`, ascending (the tempo before and after is unchanged).
    pub points: Vec<(u64, f64)>,
    /// Gaps that got a jump and a catch-up.
    pub caught: usize,
    /// Gaps kept at their tempo (too short, or the catch-up would need a BPM out of range or no time at all).
    pub plain: usize,
}

/// The catch-up way over a held tempo `orig` (`(tick, bpm)` ascending, the first at tick 0; no ramps): each gap between
/// two anchors shows the jump's tempo for `hold` (0–1) of it, then catches up at the BPM that brings the next anchor
/// back to its time — so every jump is heard on time, the notes between them earlier or later. The jump's tempo by
/// shape (Burst and Jump: the first BPM, Up–down: the two in turns, Random: between them), scaled by `sizes` round the
/// tempo there. Points are in ticks at `ppq`.
pub fn catch_up_points(
    runs: &[Run], orig: &[(u64, f64)], ppq: u32, s: &JumpSettings, hold: f64, sizes: Option<&[Vec<f64>]>,
    shape: CatchShape,
) -> CatchUps {
    let ppq = f64::from(ppq.max(1));
    let bpm_at = |t: u64| -> f64 {
        let i = orig.partition_point(|p| p.0 <= t);
        if i == 0 { orig.first().map_or(120.0, |p| p.1) } else { orig[i - 1].1 }
    };
    // Seconds from tick a to tick b (a <= b) under the held tempo.
    let secs = |a: u64, b: u64| -> f64 {
        let mut t = a;
        let mut sum = 0.0;
        let mut i = orig.partition_point(|p| p.0 <= a);
        let mut bpm = bpm_at(a);
        while t < b {
            let next = orig.get(i).map_or(b, |p| p.0.min(b));
            sum += (next - t) as f64 / ppq * 60.0 / bpm;
            t = next;
            if let Some(p) = orig.get(i)
                && p.0 <= t
            {
                bpm = p.1;
                i += 1;
            }
        }
        sum
    };
    let mut rng = s.seed ^ 0x5851_f42d_4c95_7f2d;
    let mut random = move || {
        rng = rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    };
    let (Some(lo), Some(hi)) =
        (runs.iter().filter_map(|r| r.anchors.first()).min().copied(), runs.iter().map(|r| r.end).max())
    else {
        return CatchUps { points: Vec::new(), caught: 0, plain: 0 };
    };
    let mut out: std::collections::BTreeMap<u64, f64> = std::collections::BTreeMap::new();
    out.insert(lo, bpm_at(lo));
    for p in orig.iter().filter(|p| (lo..=hi).contains(&p.0)) {
        out.insert(p.0, p.1);
    }
    out.insert(hi, bpm_at(hi));
    let (mut caught, mut plain) = (0, 0);
    let hold = hold.clamp(0.0, 1.0);
    for (r, run) in runs.iter().enumerate() {
        for (k, &x) in run.anchors.iter().enumerate() {
            let nxt = run.anchors.get(k + 1).copied().unwrap_or(run.end);
            if nxt <= x {
                continue;
            }
            let share = sizes.and_then(|z| z.get(r)).and_then(|z| z.get(k)).copied().unwrap_or(1.0);
            let normal = bpm_at(x);
            let shown = match s.shape {
                JumpShape::Burst | JumpShape::Jump => s.lo,
                JumpShape::UpDown => {
                    if k % 2 == 0 {
                        s.lo
                    } else {
                        s.hi
                    }
                }
                JumpShape::Random => s.lo + (s.hi - s.lo) * random(),
            };
            let v = (normal + (shown - normal) * share).max(1e-6);
            let len = nxt - x;
            let hx = x + ((hold * len as f64).round() as u64).clamp(1, len.saturating_sub(CATCH_LEAST).max(1));
            let ok = len > CATCH_LEAST && hx < nxt && nxt - hx >= CATCH_LEAST;
            let spent = (hx - x) as f64 / ppq * 60.0 / v;
            let left = secs(x, nxt) - spent;
            let c = (nxt - hx) as f64 / ppq * 60.0 / left;
            let steps = if shape == CatchShape::Flat {
                Some(vec![(0, c)])
            } else if ok && left > 1e-9 {
                shaped_catch_up(shape, nxt - hx, normal, left, ppq)
            } else {
                None
            };
            let Some(steps) = steps.filter(|_| {
                ok && left > 1e-9
                    && (shape != CatchShape::Flat || (CATCH_BPM.0..=CATCH_BPM.1).contains(&c))
                    && (CATCH_BPM.0..=CATCH_BPM.1).contains(&v)
            }) else {
                plain += 1;
                continue;
            };
            let after = bpm_at(nxt);
            let keys: Vec<u64> = out.range(x..nxt).map(|(t, _)| *t).collect();
            for t in keys {
                out.remove(&t);
            }
            out.insert(x, v);
            for (off, b) in steps {
                out.insert(hx + off, b);
            }
            out.entry(nxt).or_insert(after);
            caught += 1;
        }
    }
    // Held points equal to the one before change nothing.
    let mut points: Vec<(u64, f64)> = Vec::with_capacity(out.len());
    for (t, b) in out {
        if points.last().is_some_and(|l: &(u64, f64)| l.1 == b) {
            continue;
        }
        points.push((t, b));
    }
    CatchUps { points, caught, plain }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(start: u64, end: u64, key: u8) -> MelodyNote {
        MelodyNote { start, end, key }
    }

    #[test]
    fn runs_skip_short_notes_split_at_rests_and_take_every_nth_anchor() {
        let notes = [
            n(0, 100, 60),
            n(0, 100, 64),
            n(100, 200, 62),
            n(200, 210, 70), // shorter than 50: skipped
            n(200, 300, 65),
            n(800, 900, 60), // after a rest of 500 > 240
            n(900, 1000, 61),
        ];
        let runs = melody_runs(&notes, 50, 240, 1);
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].anchors, vec![0, 100, 200]);
        assert_eq!(runs[0].keys, vec![64, 62, 65]);
        assert_eq!(runs[0].end, 300);
        assert_eq!(runs[1].anchors, vec![800, 900]);
        assert_eq!(runs[1].end, 1000);
        let every = melody_runs(&notes, 50, 240, 2);
        assert_eq!(every[0].anchors, vec![0, 200]);
        assert_eq!(every[1].anchors, vec![800]);
    }

    #[test]
    fn only_a_chords_highest_sounding_note_is_on_top() {
        let notes = [n(0, 100, 60), n(0, 100, 67), n(50, 150, 62), n(160, 200, 55)];
        assert_eq!(top_notes(&notes), vec![false, true, false, true]);
    }

    #[test]
    fn burst_rises_into_each_jump_and_returns_to_normal_after_a_run() {
        let runs = vec![Run { anchors: vec![0, 100], keys: vec![60, 72], end: 200 }];
        let s = JumpSettings { shape: JumpShape::Burst, lo: 60.0, hi: 240.0, normal: 120.0, seed: 1 };
        let c = jump_curve(&runs, &s, None);
        let v: Vec<(f64, f64, bool)> = c.iter().map(|p| (p.tick, p.bpm, p.linear)).collect();
        assert_eq!(
            v,
            vec![
                (0.0, 60.0, true),
                (100.0, 240.0, false),
                (100.0, 60.0, true),
                (200.0, 240.0, false),
                (200.0, 120.0, false)
            ]
        );
        // Higher notes jump further: the low anchor (lowest share 0) stays at the normal tempo.
        let sizes = pitch_sizes(&runs, 0.0);
        assert_eq!(sizes, vec![vec![0.0, 1.0]]);
        let c = jump_curve(&runs, &s, Some(&sizes));
        assert_eq!(c[0].bpm, 120.0);
        assert_eq!(c[2].bpm, 60.0);
    }

    #[test]
    fn jump_up_down_random_and_snap_runs() {
        let runs = snap_runs(100, 0, 400).unwrap();
        assert_eq!(runs[0].anchors, vec![0, 100, 200, 300]);
        assert!(snap_runs(1, 0, MOST_ANCHORS as u64 + 1).is_none());
        let mut s = JumpSettings { shape: JumpShape::Jump, lo: 200.0, hi: 90.0, normal: 120.0, seed: 7 };
        let j = jump_curve(&runs, &s, None);
        assert_eq!(j[0].bpm, 200.0);
        assert_eq!((j[1].tick, j[1].bpm), (50.0, 120.0));
        s.shape = JumpShape::UpDown;
        let u: Vec<f64> = jump_curve(&runs, &s, None).iter().map(|p| p.bpm).collect();
        assert_eq!(u, vec![200.0, 90.0, 200.0, 90.0, 120.0]);
        s.shape = JumpShape::Random;
        let r1 = jump_curve(&runs, &s, None);
        assert_eq!(r1, jump_curve(&runs, &s, None));
        assert!(r1[..4].iter().all(|p| (90.0..=200.0).contains(&p.bpm)));
    }

    #[test]
    fn catch_ups_keep_every_jump_on_time_and_move_the_notes_between() {
        // 120 BPM, then 90 from tick 3000; anchors every 480 at PPQ 480.
        let orig = [(0u64, 120.0), (3000, 90.0)];
        let runs = vec![Run { anchors: vec![960, 1440, 1920, 2400, 2880, 3360], keys: vec![60; 6], end: 3840 }];
        let s = JumpSettings { shape: JumpShape::UpDown, lo: 200.0, hi: 150.0, normal: 120.0, seed: 3 };
        let c = catch_up_points(&runs, &orig, 480, &s, 0.5, None, CatchShape::Flat);
        assert_eq!(c.caught, 6);
        assert_eq!(c.plain, 0);
        // Seconds to a tick under held points.
        let at = |pts: &[(u64, f64)], t: u64| -> f64 {
            let mut sum = 0.0;
            let mut bpm = pts[0].1;
            let mut prev = pts[0].0;
            for p in pts.iter().skip(1) {
                if p.0 >= t {
                    break;
                }
                sum += (p.0 - prev) as f64 / 480.0 * 60.0 / bpm;
                prev = p.0;
                bpm = p.1;
            }
            sum + (t - prev) as f64 / 480.0 * 60.0 / bpm
        };
        let mut merged: Vec<(u64, f64)> = orig.iter().copied().filter(|p| p.0 < 960).collect();
        merged.extend(c.points.iter().copied());
        merged.extend(orig.iter().copied().filter(|p| p.0 > 3840));
        for &t in runs[0].anchors.iter().chain([&3840u64]) {
            assert!((at(&merged, t) - at(&orig, t)).abs() < 1e-9, "anchor {t}");
        }
        // A note half-way between two jumps is heard earlier (the jump is faster than the tempo there).
        assert!(at(&merged, 1200) < at(&orig, 1200));
        // The show tempo and its catch-up: 200 for half the first gap.
        assert_eq!(c.points[0], (960, 200.0));
        assert_eq!(c.points[1].0, 1200);
        // Too fast a catch-up needed: the gap keeps its tempo.
        let slow = JumpSettings { lo: 40.0, hi: 40.0, ..s };
        let p = catch_up_points(&runs, &orig, 480, &slow, 0.9, None, CatchShape::Flat);
        assert_eq!(p.caught, 0);
        assert_eq!(p.plain, 6);
    }

    /// Upstream `catch_weight`: ease / rise / ramp catch-ups land each jump
    /// on time as the flat one does, ease starting fast, rise ending fast.
    #[test]
    fn shaped_catch_ups_land_on_time() {
        let runs = vec![Run { anchors: vec![0, 960, 1920], keys: vec![60, 62, 64], end: 2880 }];
        let orig = vec![(0, 120.0)];
        let s = JumpSettings { shape: JumpShape::Jump, lo: 90.0, hi: 200.0, normal: 120.0, seed: 1 };
        // Seconds from 0 to t under held points.
        let secs = |pts: &[(u64, f64)], t: u64| -> f64 {
            let mut sum = 0.0;
            for (i, p) in pts.iter().enumerate() {
                if p.0 >= t {
                    break;
                }
                let e = pts.get(i + 1).map_or(t, |q| q.0.min(t));
                sum += (e - p.0) as f64 / 480.0 * 60.0 / p.1;
            }
            sum
        };
        for shape in [CatchShape::Ease, CatchShape::Rise, CatchShape::Ramp] {
            let c = catch_up_points(&runs, &orig, 480, &s, 0.5, None, shape);
            assert_eq!(c.caught, 3, "{shape:?}");
            for &x in &[960u64, 1920, 2880] {
                let want = x as f64 / 480.0 * 0.5;
                assert!((secs(&c.points, x) - want).abs() < 1e-6, "{shape:?} at {x}");
            }
            // Within the first catch-up (ticks 480..960).
            let at = |t: u64| c.points[c.points.partition_point(|p| p.0 <= t) - 1].1;
            match shape {
                CatchShape::Ease => assert!(at(490) > at(950)),
                CatchShape::Rise => assert!(at(490) < at(950)),
                _ => assert!(at(720) > at(490) && at(720) > at(950)),
            }
        }
    }

    /// Upstream rule worked by hand: Grow from the first jump (0 %) to the last (100 %); a jump halfway goes half the
    /// way (120 → 240 at 50 % = 180).
    #[test]
    fn strength_scales_each_jump_by_the_graph() {
        let runs = vec![Run { anchors: vec![0, 100, 200], keys: vec![60; 3], end: 300 }];
        let g = strength_graph(1).unwrap();
        let sz = strength_sizes(&runs, &g, None);
        assert_eq!(sz, vec![vec![0.0, 0.5, 1.0]]);
        let s = JumpSettings { shape: JumpShape::UpDown, lo: 240.0, hi: 240.0, normal: 120.0, seed: 1 };
        let c = jump_curve(&runs, &s, Some(&sz));
        let bpms: Vec<f64> = c.iter().map(|p| p.bpm).collect();
        assert_eq!(bpms, vec![120.0, 180.0, 240.0, 120.0]);
        // A bend below the middle starts slow: the control point (0.5, 0.25) gives 0.375 halfway.
        assert!((graph_at(&[[0.0, 0.0, 0.25], [1.0, 1.0, 0.5]], 0.5) - 0.375).abs() < 1e-12);
    }
}
