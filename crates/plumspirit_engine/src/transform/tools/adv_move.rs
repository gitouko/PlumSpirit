//! Advanced Move (v1.2 contract §021, `advanced_move`; Piano Roll): moves the selected notes by exact tick and semitone
//! arithmetic — the base Move (time in ticks, key in semitones) plus 21 functions that add their own per-note
//! displacement or constrain where notes land. Every note keeps its length, velocity, channel and Subchannel unless a
//! function says otherwise; keys stay inside the project's keyboard (clamped) and starts never go before the song
//! (clamped to 0).
//!
//! Order (ids `n01` – `n21`, controls `nNN.*`):
//!
//! 1. n15 mirrors positions (and keys) around the pivot;
//! 2. displacements add up per note: the base, n01 grid steps, n03 curve, n04 key, n05 velocity, n06 Subchannel, n07
//!    index, n08 alternating groups, n12 path, n13 rotation, n14 jitter, n17 wave, n19 formula; n09 gives every chord
//!    its first note's displacement; n02 adds the selection's own span (edge to edge);
//! 3. where notes land: n18 bar phase, n01 grid landing, n11 magnet to the
//!    reference track's onsets, n10 the selection's span (clamp or wrap);
//! 4. n16 keeps a minimum gap between notes on one key; n20 pushes a moved
//!    note past an unselected note it would overlap;
//! 5. n21 couples velocity and length to how far each note moved.

use super::super::param::*;
use super::super::registry::{BuildCtx, Family, FunctionSpec, ToolDef, ToolSpec};
use super::super::rng::Rng;
use super::super::{Growth, Kernel, Output, Source, TNote, TransformError};
use super::{NOTE_VALUES, note_value};
use crate::editor::expr::Expr;
use crate::view::grid::MeterMap;
use std::sync::Arc;

pub const ADVANCED_MOVE: ToolDef = ToolDef { id: "advanced_move", spec: move_spec, build: move_build };

const N: usize = 21;

/// The formulas' variables (n12, n19): the note's place `s` / `u` (0 at the selection's start, 1 at its end), `i` /
/// `index` (time order) of `n` / `count`, start `t`, key `p` / `k`, velocity `v`, length `d` / `g` and a seeded random
/// `rnd` in [0, 1) — Note Properties' names included.
pub const VARS: [&str; 13] = ["s", "u", "i", "index", "n", "count", "t", "p", "k", "v", "d", "g", "rnd"];
const BOUNDS: &[&str] = &["Clamp to the span", "Wrap inside the span"];
pub const REF_TRACKS: &[&str] = &["Track below", "Track above"];

pub fn functions() -> Vec<FunctionSpec> {
    let f = |id, name, order| FunctionSpec { id, name, order };
    vec![
        f("n01", "Grid-relative shift", 110),
        f("n02", "Edge-to-edge displacement", 120),
        f("n03", "Nonlinear time offset curve", 130),
        f("n04", "Pitch-dependent time shift", 140),
        f("n05", "Velocity-dependent shift", 150),
        f("n06", "Subchannel-dependent shift", 160),
        f("n07", "Note-index progressive shift", 170),
        f("n08", "Alternating group shift", 180),
        f("n09", "Chord-group preserving displacement", 190),
        f("n10", "Span-boundary-aware move", 200),
        f("n11", "Reference-track magnet alignment", 210),
        f("n12", "Movement on a parametric path", 220),
        f("n13", "Radial / angular displacement", 230),
        f("n14", "Per-note deterministic jitter", 240),
        f("n15", "Fixed-point mirror around a pivot", 250),
        f("n16", "Shift with gap constraints", 260),
        f("n17", "Wave-driven time / pitch movement", 270),
        f("n18", "Bar / beat phase shift", 280),
        f("n19", "Multi-axis transform by formula", 290),
        f("n20", "Content-aware collision avoidance", 300),
        f("n21", "Velocity / gate coupled move", 310),
    ]
}

fn move_spec() -> ToolSpec {
    let mut p = vec![
        int("dx", "Move in time (ticks)", -(1 << 40), 1 << 40, 240),
        int("dy", "Move in key (semitones)", -255, 255, 0),
        seed("seed"),
        flag("n01", "Grid-relative shift", false),
        int("n01.steps", "Grid steps", -1_000_000, 1_000_000, 1),
        choice("n01.unit", "Grid", NOTE_VALUES, 2),
        ticks("n01.ticks", "Custom grid (ticks)", 1, 1 << 40, 240),
        flag("n01.land", "Land on the grid", false),
        flag("n02", "Edge-to-edge displacement", false),
        int("n02.gap", "Gap (ticks)", 0, 1 << 40, 0),
        flag("n02.back", "Backwards", false),
        flag("n03", "Nonlinear time offset curve", false),
        int("n03.amount", "Largest offset (ticks)", -(1 << 40), 1 << 40, 960),
        float("n03.power", "Curve power", 0.05, 20.0, 2.0, ""),
        flag("n04", "Pitch-dependent time shift", false),
        int("n04.pivot", "Pivot key", 0, 255, 60),
        int("n04.per", "Ticks per semitone", -100_000, 100_000, 10),
        flag("n05", "Velocity-dependent shift", false),
        int("n05.per", "Ticks per velocity step", -100_000, 100_000, 2),
        flag("n06", "Subchannel-dependent shift", false),
        int("n06.ticks", "Ticks per Subchannel", -100_000, 100_000, 60),
        int("n06.keys", "Semitones per Subchannel", -127, 127, 0),
        flag("n07", "Note-index progressive shift", false),
        int("n07.ticks", "Ticks per note", -100_000, 100_000, 10),
        int("n07.keys", "Semitones per note", -127, 127, 0),
        flag("n08", "Alternating group shift", false),
        int("n08.size", "Notes per group", 1, 1_000_000, 1),
        int("n08.ticks", "Ticks for every other group", -100_000, 100_000, 120),
        int("n08.keys", "Semitones for every other group", -127, 127, 0),
        flag("n09", "Chord-group preserving displacement", false),
        flag("n10", "Span-boundary-aware move", false),
        choice("n10.mode", "At the edge", BOUNDS, 0),
        flag("n11", "Reference-track magnet alignment", false),
        choice("n11.track", "Reference", REF_TRACKS, 0),
        int("n11.radius", "Reach (ticks)", 0, 1 << 40, 240),
        flag("n12", "Movement on a parametric path", false),
        text("n12.x", "Time X(s) (ticks)", 1000, "0"),
        text("n12.y", "Key Y(s) (semitones)", 1000, "12*sin(2*pi*s)"),
        flag("n13", "Radial / angular displacement", false),
        float("n13.angle", "Angle (degrees)", -3600.0, 3600.0, 90.0, "°"),
        int("n13.aspect", "Ticks per semitone", 1, 1_000_000, 60),
        flag("n14", "Per-note deterministic jitter", false),
        int("n14.ticks", "Time jitter (± ticks)", 0, 1 << 30, 30),
        int("n14.keys", "Key jitter (± semitones)", 0, 127, 0),
        flag("n15", "Fixed-point mirror around a pivot", false),
        flag("n15.keys", "Mirror the keys too", false),
        flag("n16", "Shift with gap constraints", false),
        int("n16.gap", "Smallest gap on a key (ticks)", 0, 1 << 30, 0),
        flag("n17", "Wave-driven time / pitch movement", false),
        int("n17.ticks", "Time amplitude (ticks)", -1_000_000, 1_000_000, 120),
        int("n17.keys", "Key amplitude (semitones)", -127, 127, 0),
        float("n17.cycles", "Cycles across the selection", 0.0, 10_000.0, 2.0, ""),
        flag("n18", "Bar / beat phase shift", false),
        float("n18.phase", "Phase (share of the bar)", -1.0, 1.0, 0.25, ""),
        flag("n19", "Multi-axis transform by formula", false),
        text("n19.x", "Time shift (ticks)", 1000, "i*10"),
        text("n19.y", "Key shift (semitones)", 1000, "0"),
        flag("n20", "Content-aware collision avoidance", false),
        flag("n21", "Velocity / gate coupled move", false),
        float("n21.vel", "Velocity per beat moved", -127.0, 127.0, 8.0, ""),
        float("n21.gate", "Length change per beat moved", -100.0, 100.0, 0.0, "%"),
    ];
    with_help(&mut p, HELP);
    ToolSpec {
        id: "advanced_move",
        name: "Advanced Move",
        family: Family::Editor,
        summary: "Moves the selected notes by exact ticks and semitones, with functions that shift each note by its key, velocity, order, a curve, a path or a formula, and that keep moved notes on the grid, in their span or clear of other notes.",
        params: p,
        advanced: Vec::new(),
        functions: functions(),
        needs_selection: true,
        context: false,
    }
}

pub const HELP: &[(&str, &str)] = &[
    ("dx", "How far every note moves in time, in ticks (negative: earlier)."),
    ("dy", "How far every note moves in key, in semitones (negative: lower)."),
    ("seed", "The seed of the jitter (n14): the same seed gives the same moves."),
    ("n01", "Adds whole grid steps to the move; with Land on the grid the moved starts snap to it."),
    ("n01.steps", "How many grid steps (negative: earlier)."),
    ("n01.unit", "The grid of the steps."),
    ("n01.ticks", "The grid in ticks when Grid is Custom ticks."),
    ("n01.land", "Moved starts snap to the nearest grid line (off-grid timing is kept without it)."),
    (
        "n02",
        "Adds the selection's own length, so the moved notes start where the selection ended (or end where it started).",
    ),
    ("n02.gap", "Extra space between the old and the new place, in ticks."),
    ("n02.back", "Moves the selection before itself instead of after."),
    (
        "n03",
        "Adds an offset that grows along the selection as a power curve: none at its start, the largest at its end.",
    ),
    ("n03.amount", "The offset of the last note, in ticks."),
    ("n03.power", "1 is a straight line; above 1 the offset grows late, below 1 early."),
    ("n04", "Higher keys move later (or earlier, with a negative amount) than the pivot key."),
    ("n04.pivot", "The key that does not move from this function."),
    ("n04.per", "Ticks per semitone above the pivot."),
    ("n05", "Louder notes move later (negative: earlier) than velocity 64."),
    ("n05.per", "Ticks per velocity step above 64."),
    ("n06", "Each Subchannel moves by its number times these amounts."),
    ("n06.ticks", "Ticks per Subchannel number."),
    ("n06.keys", "Semitones per Subchannel number."),
    ("n07", "Each note moves a little more than the one before it, in time order."),
    ("n07.ticks", "Ticks added per note."),
    ("n07.keys", "Semitones added per note."),
    ("n08", "Every other group of notes (in time order) moves by these amounts."),
    ("n08.size", "Notes per group."),
    ("n08.ticks", "Ticks for the second, fourth … group."),
    ("n08.keys", "Semitones for the second, fourth … group."),
    ("n09", "Notes starting together move together: each chord takes the move of its first note."),
    ("n10", "Moved notes stay inside the selection's own time span."),
    ("n10.mode", "A note past an edge stops at it (Clamp) or comes in from the other side (Wrap)."),
    ("n11", "Each moved start snaps to the nearest note start of the reference track, when one is near enough."),
    ("n11.track", "The track whose note starts attract."),
    ("n11.radius", "How far a start may jump to a reference onset, in ticks."),
    (
        "n12",
        "Each note moves along a path: time X(s) and key Y(s) for s from 0 (the selection's start) to 1 (its end).",
    ),
    ("n12.x", "The path's time shift in ticks (s, i and n are known)."),
    ("n12.y", "The path's key shift in semitones (s, i and n are known)."),
    ("n13", "Notes turn around the selection's center by an angle (time and key measured with the aspect)."),
    ("n13.angle", "The angle, counter-clockwise."),
    ("n13.aspect", "How many ticks count as one semitone for the turn."),
    ("n14", "Each note moves by its own seeded random amount: the same seed gives the same moves."),
    ("n14.ticks", "The largest time jitter either way."),
    ("n14.keys", "The largest key jitter either way."),
    (
        "n15",
        "Mirrors the notes in time around the selection's center (the last note becomes the first), before every other move.",
    ),
    ("n15.keys", "Also mirrors the keys around the selection's middle key."),
    ("n16", "After moving, a note that starts too soon after the previous note on its key is pushed later."),
    ("n16.gap", "The smallest space from one note's end to the next note's start on a key."),
    ("n17", "A sine wave along the selection moves notes in time and key."),
    ("n17.ticks", "The time amplitude in ticks."),
    ("n17.keys", "The key amplitude in semitones."),
    ("n17.cycles", "How many waves across the selection."),
    ("n18", "Each note moves by a share of its bar and wraps inside the bar."),
    ("n18.phase", "The share of the bar (0.25 is a quarter of it)."),
    (
        "n19",
        "Time and key shifts from formulas of the note: t start (ticks), p key, v velocity, d length, i index, n count, u position (0–1).",
    ),
    ("n19.x", "The time shift in ticks."),
    ("n19.y", "The key shift in semitones."),
    ("n20", "A moved note that would overlap an unselected note on its key is pushed past it."),
    ("n21", "Notes moved later get louder (or softer) and longer (or shorter) by these amounts per beat moved."),
    ("n21.vel", "Velocity added per beat moved later (negative per beat earlier)."),
    ("n21.gate", "Percent of length added per beat moved later."),
];

struct Cfg {
    on: [bool; N],
    dx: i64,
    dy: i64,
    seed: u64,
    ppq: u64,
    meter: MeterMap,
    grid: u64,
    steps: i64,
    land: bool,
    gap02: u64,
    back02: bool,
    amount03: i64,
    power03: f64,
    pivot04: i64,
    per04: i64,
    per05: i64,
    t06: i64,
    k06: i64,
    t07: i64,
    k07: i64,
    size08: usize,
    t08: i64,
    k08: i64,
    wrap10: bool,
    radius11: u64,
    x12: Option<Expr>,
    y12: Option<Expr>,
    angle13: f64,
    aspect13: f64,
    t14: u64,
    k14: u64,
    keys15: bool,
    gap16: u64,
    t17: f64,
    k17: f64,
    cycles17: f64,
    phase18: f64,
    x19: Option<Expr>,
    y19: Option<Expr>,
    vel21: f64,
    gate21: f64,
    top: i64,
}

struct AdvMove {
    c: Cfg,
}

/// A formula's value (an empty formula is 0), rounded to a whole number.
fn eval(e: &Option<Expr>, vals: &[f64; 13], what: &str) -> Result<i128, TransformError> {
    let Some(e) = e else {
        return Ok(0);
    };
    let v = e.eval_vars(vals).map_err(|e| TransformError::Invalid(format!("{what}: {}", e.message)))?;
    Ok(v.round().clamp(-1e15, 1e15) as i128)
}

impl Kernel for AdvMove {
    fn growth(&self) -> Growth {
        Growth::Map
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let c = &self.c;
        let on = &c.on;
        let notes = &src.notes;
        if notes.is_empty() {
            return Ok(());
        }
        let st = &src.stats;
        let (lo, hi) = (st.min_start, st.max_end.max(st.min_start + 1));
        let span = hi - lo;
        let mid_key = (i64::from(st.min_pitch) + i64::from(st.max_pitch)) / 2;
        // Time order (ties by key) gives every note its index.
        let mut idx: Vec<usize> = (0..notes.len()).collect();
        idx.sort_by_key(|&i| (notes[i].start, notes[i].pitch, i));
        let mut rank = vec![0usize; notes.len()];
        for (k, &i) in idx.iter().enumerate() {
            rank[i] = k;
        }
        let n = notes.len();
        // 1. n15: mirrored positions (and keys).
        let mut start: Vec<i128> = notes.iter().map(|x| i128::from(x.start)).collect();
        let mut key: Vec<i64> = notes.iter().map(|x| i64::from(x.pitch)).collect();
        if on[14] {
            for (i, x) in notes.iter().enumerate() {
                start[i] = i128::from(lo) + i128::from(hi) - i128::from(x.start) - i128::from(x.dur);
                if c.keys15 {
                    key[i] = i64::from(st.min_pitch) + i64::from(st.max_pitch) - key[i];
                }
            }
        }
        // 2. Displacements.
        let mut dx = vec![i128::from(c.dx); n];
        let mut dy = vec![c.dy; n];
        let frac = |i: usize| -> f64 { if span == 0 { 0.0 } else { (notes[i].start - lo) as f64 / span as f64 } };
        let mut vals = [0f64; 13];
        for (i, x) in notes.iter().enumerate() {
            let u = frac(i);
            let r = rank[i];
            if on[0] {
                dx[i] += i128::from(c.steps) * i128::from(c.grid);
            }
            if on[2] {
                dx[i] += (c.amount03 as f64 * u.powf(c.power03)).round() as i128;
            }
            if on[3] {
                dx[i] += i128::from((i64::from(x.pitch) - c.pivot04) * c.per04);
            }
            if on[4] {
                dx[i] += i128::from((i64::from(x.vel) - 64) * c.per05);
            }
            if on[5] {
                dx[i] += i128::from(i64::from(x.sub) * c.t06);
                dy[i] += i64::from(x.sub).saturating_mul(c.k06);
            }
            if on[6] {
                dx[i] += i128::from(r as i64) * i128::from(c.t07);
                dy[i] += (r as i64).saturating_mul(c.k07);
            }
            if on[7] && (r / c.size08.max(1)) % 2 == 1 {
                dx[i] += i128::from(c.t08);
                dy[i] += c.k08;
            }
            if on[11] || on[18] {
                let rnd =
                    Rng::new(super::super::rng::hash(&[c.seed ^ 0x5EED, x.start, u64::from(x.pitch), r as u64])).unit();
                let (d, k) = (x.dur as f64, f64::from(x.pitch));
                vals =
                    [u, u, r as f64, r as f64, n as f64, n as f64, x.start as f64, k, k, f64::from(x.vel), d, d, rnd];
            }
            if on[11] {
                dx[i] += eval(&c.x12, &vals, "Time X(s)")?;
                dy[i] += eval(&c.y12, &vals, "Key Y(s)")? as i64;
            }
            if on[12] {
                let cx = (lo as f64 + hi as f64) / 2.0;
                let tx = (start[i] as f64 - cx) / c.aspect13;
                let ty = (key[i] - mid_key) as f64;
                let (s, co) = c.angle13.to_radians().sin_cos();
                let (nx, ny) = (tx * co - ty * s, tx * s + ty * co);
                dx[i] += ((nx - tx) * c.aspect13).round() as i128;
                dy[i] += (ny - ty).round() as i64;
            }
            if on[13] {
                let mut rng = Rng::new(super::super::rng::hash(&[c.seed, x.start, u64::from(x.pitch), r as u64]));
                if c.t14 > 0 {
                    dx[i] += i128::from(rng.below(2 * c.t14 + 1)) - i128::from(c.t14);
                }
                if c.k14 > 0 {
                    dy[i] += rng.below(2 * c.k14 + 1) as i64 - c.k14 as i64;
                }
            }
            if on[16] {
                let w = (std::f64::consts::TAU * c.cycles17 * u).sin();
                dx[i] += (c.t17 * w).round() as i128;
                dy[i] += (c.k17 * w).round() as i64;
            }
            if on[18] {
                dx[i] += eval(&c.x19, &vals, "Time shift")?;
                dy[i] += eval(&c.y19, &vals, "Key shift")? as i64;
            }
        }
        if on[8] {
            // Each chord (notes starting together) takes its first note's move.
            let mut k = 0;
            while k < n {
                let lead = idx[k];
                let mut e = k;
                while e < n && notes[idx[e]].start == notes[lead].start {
                    let j = idx[e];
                    dx[j] = dx[lead];
                    dy[j] = dy[lead];
                    e += 1;
                }
                k = e;
            }
        }
        if on[1] {
            let d = i128::from(span) + i128::from(c.gap02);
            for v in &mut dx {
                *v += if c.back02 { -d } else { d };
            }
        }
        let mut new: Vec<i128> = (0..n).map(|i| start[i] + dx[i]).collect();
        // 3. Where notes land.
        if on[17] {
            for v in &mut new {
                // Clamped and saturating: a bar at the far end of the tick range.
                let t = (*v).clamp(0, i128::from(u64::MAX)) as u64;
                let b0 = c.meter.bar_start_at_or_before(t);
                let b1 = c.meter.next_bar(b0).unwrap_or(b0.saturating_add(4 * c.ppq)).max(b0.saturating_add(1));
                let len = (b1 - b0) as f64;
                let pos = (t - b0) as f64 + c.phase18 * len;
                *v = i128::from(b0) + pos.rem_euclid(len).floor() as i128;
            }
        }
        if on[0] && c.land {
            let g = i128::from(c.grid.max(1));
            for v in &mut new {
                *v = (*v + g / 2).div_euclid(g) * g;
            }
        }
        if on[10] {
            let reference = src.aux.first().map(Vec::as_slice).unwrap_or(&[]);
            let mut onsets: Vec<u64> = reference.iter().map(|x| x.start).collect();
            onsets.sort_unstable();
            onsets.dedup();
            if !onsets.is_empty() {
                for v in &mut new {
                    let t = (*v).max(0) as u64;
                    let k = onsets.partition_point(|&o| o < t);
                    let near = [k.checked_sub(1), Some(k)]
                        .into_iter()
                        .flatten()
                        .filter_map(|k| onsets.get(k))
                        .min_by_key(|&&o| o.abs_diff(t));
                    if let Some(&o) = near
                        && o.abs_diff(t) <= c.radius11
                    {
                        *v = i128::from(o);
                    }
                }
            }
        }
        if on[9] {
            for (i, v) in new.iter_mut().enumerate() {
                let d = i128::from(notes[i].dur.min(span));
                let (a, b) = (i128::from(lo), i128::from(hi) - d);
                if c.wrap10 {
                    // Starts wrap around the selection's span.
                    let w = i128::from(span.max(1));
                    *v = a + (*v - a).rem_euclid(w);
                } else {
                    *v = (*v).clamp(a, b.max(a));
                }
            }
        }
        let mut dur: Vec<u64> = notes.iter().map(|x| x.dur).collect();
        let keys: Vec<i64> = (0..n).map(|i| (key[i] + dy[i]).clamp(0, c.top)).collect();
        let mut starts: Vec<u64> = new.iter().map(|v| (*v).clamp(0, i128::from(u64::MAX >> 1)) as u64).collect();
        // 4. Gaps and collisions on each key.
        if on[15] {
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by_key(|&i| (keys[i], starts[i], i));
            for w in 1..n {
                let (a, b) = (order[w - 1], order[w]);
                if keys[a] == keys[b] {
                    let earliest = starts[a] + dur[a] + c.gap16;
                    if starts[b] < earliest {
                        starts[b] = earliest;
                    }
                }
            }
        }
        if on[19] {
            let mut ctx: Vec<(u8, u64, u64)> =
                src.context.iter().map(|x| (x.pitch, x.start, x.start + x.dur)).collect();
            ctx.sort_unstable();
            for i in 0..n {
                let k = keys[i] as u8;
                for _ in 0..64 {
                    let lo_k = ctx.partition_point(|e| e.0 < k);
                    let hit = ctx[lo_k..]
                        .iter()
                        .take_while(|e| e.0 == k)
                        .find(|e| e.1 < starts[i] + dur[i] && starts[i] < e.2);
                    match hit {
                        Some(e) => starts[i] = e.2,
                        None => break,
                    }
                }
            }
        }
        // 5. Velocity and length follow the move.
        let mut vels: Vec<u8> = notes.iter().map(|x| x.vel).collect();
        if on[20] {
            for i in 0..n {
                let beats = (starts[i] as f64 - notes[i].start as f64) / c.ppq.max(1) as f64;
                vels[i] = (f64::from(vels[i]) + c.vel21 * beats).round().clamp(1.0, 127.0) as u8;
                let g = (1.0 + c.gate21 / 100.0 * beats).max(0.0);
                dur[i] = ((dur[i] as f64 * g).round() as u64).max(1);
            }
        }
        for i in 0..n {
            let mut t: TNote = notes[i];
            t.start = starts[i];
            t.dur = dur[i];
            t.pitch = keys[i] as u8;
            t.vel = vels[i];
            if !out.emit(i128::from(t.start), i128::from(t.dur), keys[i], i64::from(t.vel), &t) {
                break;
            }
        }
        Ok(())
    }
}

/// n11: the reference track's notes (track below / above the edited one).
pub fn prepare(
    doc: &crate::model::PlumDocument, scopes: &[super::super::TrackScope], p: &Params, src: &mut Source, limit: usize,
    ctx: Option<&super::super::Ctx>,
) -> Result<(), TransformError> {
    if p.flag("n20") && !src.stats.is_empty() {
        // n20 looks at unselected notes wherever the moved notes may land: the selection's span widened by the base
        // move and the span itself (on each side), sounding notes included.
        let st = &src.stats;
        let reach = p.int("dx").unsigned_abs().saturating_add(st.span().saturating_mul(4));
        let (a, b) = (st.min_start.saturating_sub(reach), st.max_end.saturating_add(reach));
        *src = std::mem::take(src).with_context_sounding(doc, a, b);
    }
    if !p.flag("n11") {
        return Ok(());
    }
    let Some((active, shift)) = super::super::source::edit_place(scopes, ctx) else {
        return Ok(());
    };
    let base = if p.choice("n11.track") == 0 { active + 1 } else { active.wrapping_sub(1) };
    if doc.track(base).is_none() {
        return Err(TransformError::Invalid("The magnet needs a track below (or above) the one being edited.".into()));
    }
    let layer = src.placed_layer_slots(doc, base, limit, shift)?;
    src.aux = Arc::new(vec![layer]);
    Ok(())
}

fn move_build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let mut on = [false; N];
    for (k, f) in on.iter_mut().enumerate() {
        *f = p.flag(&format!("n{:02}", k + 1));
    }
    let parse = |key: &str, name: &str| -> Result<Option<Expr>, TransformError> {
        let t = p.text(key);
        if t.trim().is_empty() {
            return Ok(None);
        }
        Expr::parse_vars(&t, &VARS)
            .map(Some)
            .map_err(|e| TransformError::Invalid(format!("{name}: {}.", e.to_string().trim_end_matches('.'))))
    };
    let ppq = b.ctx.ppq.max(1);
    Ok(Box::new(AdvMove {
        c: Cfg {
            on,
            dx: p.int("dx"),
            dy: p.int("dy"),
            seed: p.seed("seed"),
            ppq,
            meter: b.ctx.meter.clone(),
            grid: note_value(p.choice("n01.unit"), p.ticks("n01.ticks"), b.ctx).max(1),
            steps: p.int("n01.steps"),
            land: p.flag("n01.land"),
            gap02: p.int("n02.gap").max(0) as u64,
            back02: p.flag("n02.back"),
            amount03: p.int("n03.amount"),
            power03: p.float("n03.power").max(0.05),
            pivot04: p.int("n04.pivot"),
            per04: p.int("n04.per"),
            per05: p.int("n05.per"),
            t06: p.int("n06.ticks"),
            k06: p.int("n06.keys"),
            t07: p.int("n07.ticks"),
            k07: p.int("n07.keys"),
            size08: p.int("n08.size").max(1) as usize,
            t08: p.int("n08.ticks"),
            k08: p.int("n08.keys"),
            wrap10: p.choice("n10.mode") == 1,
            radius11: p.int("n11.radius").max(0) as u64,
            x12: parse("n12.x", "Time X(s)")?,
            y12: parse("n12.y", "Key Y(s)")?,
            angle13: p.float("n13.angle"),
            aspect13: p.int("n13.aspect").max(1) as f64,
            t14: p.int("n14.ticks").max(0) as u64,
            k14: p.int("n14.keys").max(0) as u64,
            keys15: p.flag("n15.keys"),
            gap16: p.int("n16.gap").max(0) as u64,
            t17: p.int("n17.ticks") as f64,
            k17: p.int("n17.keys") as f64,
            cycles17: p.float("n17.cycles"),
            phase18: p.float("n18.phase"),
            x19: parse("n19.x", "Time shift")?,
            y19: parse("n19.y", "Key shift")?,
            vel21: p.float("n21.vel"),
            gate21: p.float("n21.gate"),
            top: i64::from(b.ctx.keys.max_pitch()),
        },
    }))
}
