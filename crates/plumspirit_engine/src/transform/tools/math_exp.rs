//! Math Functions — Experimental Manipulator (v1.2 contract §016, `math_experimental`; Experimental): formulas of the
//! shared expression language (V12-EXPR-01) evaluated against every selected note, with an explicit update order —
//! **simultaneous** (every formula reads the note as it was) or **sequential** (each reads the results before it) — and
//! a boundary policy for keys (clamp, wrap by octaves, or drop the note).
//!
//! Variables of the core formulas: `t` start (beats from the selection's start), `d` length (beats), `p` key, `v`
//! velocity, `c` MIDI channel (0 – 15), `s` Subchannel position, `i` / `n` the note's index in time order and the
//! count, `u` = i / (n − 1), `x` / `y` the note's place in the selection's box (0 – 1 along time / keys), `r` a seeded
//! random number (0 – 1) per note, `bar` / `beat` the bar (from the selection's first) and the beat in it, `a` / `b`
//! constants.
//!
//! The base is the Key formula (p by default: nothing changes). Functions (ids `n01` – `n21`), applied in this order to
//! each note: n19 X / Y warp, the Key formula, n01 start, n14 index, n17 bar / beat and n20 gradient expressions, n02
//! gate, n03 transposition (folded into a range), n15 neighbours, n16 chords, n18 the reference track, n04 velocity,
//! n07 note-off velocity, n05 channel, n06 Subchannel, n13 program (instrument Subchannels, D-028), n09 group, n21
//! assignments in order, n08 the selection / mute filter; then the events: n10 a controller per note, n11 a controller
//! at a formula's time, n12 pitch bend.

use super::super::output::Lane;
use super::super::param::*;
use super::super::registry::{BuildCtx, Family, FunctionSpec, ToolDef, ToolSpec};
use super::super::rng::{Rng, hash};
use super::super::{FLAG_MUTED, Growth, Kernel, Output, Source, TNote, TransformError};
use super::boxed;
use crate::editor::expr::Expr;
use crate::transform::shared::fast_hash::FastMap;
use crate::view::grid::MeterMap;
use std::sync::Arc;

pub const MATH_EXPERIMENTAL: ToolDef = ToolDef { id: "math_experimental", spec, build };

pub const VARS: [&str; 16] = ["t", "d", "p", "v", "c", "s", "i", "n", "u", "x", "y", "r", "bar", "beat", "a", "b"];
const NEIGHBOUR_VARS: [&str; 9] = ["p", "t", "v", "pp", "np", "pt", "nt", "i", "n"];
const CHORD_VARS: [&str; 9] = ["p", "t", "v", "k", "j", "lo", "hi", "i", "n"];
const REF_VARS: [&str; 9] = ["p", "t", "v", "dt", "dp", "i", "n", "x", "y"];
const WARP_VARS: [&str; 7] = ["x", "y", "i", "n", "u", "a", "b"];

pub fn functions() -> Vec<FunctionSpec> {
    let f = |id, name, order| FunctionSpec { id, name, order };
    vec![
        f("n01", "Start-tick expression", 110),
        f("n02", "Gate-length expression", 120),
        f("n03", "Transposition expression", 130),
        f("n04", "Velocity expression", 140),
        f("n05", "MIDI channel expression", 150),
        f("n06", "Subchannel mapping expression", 160),
        f("n07", "Note-off velocity expression", 170),
        f("n08", "Selection / mute expression", 180),
        f("n09", "Group assignment expression", 190),
        f("n10", "Controller value expression", 200),
        f("n11", "Controller tick expression", 210),
        f("n12", "Pitch-bend expression", 220),
        f("n13", "Program mapping expression", 230),
        f("n14", "Temporal index expression", 240),
        f("n15", "Neighbor-aware expression", 250),
        f("n16", "Chord-aware expression", 260),
        f("n17", "Bar / beat expression", 270),
        f("n18", "Reference-track distance expression", 280),
        f("n19", "Parametric X / Y warp", 290),
        f("n20", "Signed time / key gradient", 300),
        f("n21", "Ordered multi-attribute assignment", 310),
    ]
}

const ORDERS: &[&str] =
    &["Simultaneous (every formula reads the original note)", "Sequential (each formula reads the results before it)"];
const BOUNDS: &[&str] = &["Clamp to the keyboard", "Wrap by octaves", "Drop the note"];
const TARGETS: &[&str] = &["Start shift (beats)", "Key shift (semitones)", "Velocity factor", "Gate factor"];
const KV: &[&str] = &["Key", "Velocity"];
const FILTER: &[&str] = &["Keep only where true", "Delete where true", "Mute where true"];
const REF_TRACKS: &[&str] = &["Track below", "Track above"];
const REF_TARGETS: &[&str] = &["Key", "Velocity", "Start (beats)"];

fn spec() -> ToolSpec {
    let mut p = vec![
        text("key", "Key p′ =", 1000, "p"),
        choice("update", "Update order", ORDERS, 0),
        choice("bounds", "Keys outside the keyboard", BOUNDS, 0),
        float("a", "Constant a", -1e6, 1e6, 1.0, ""),
        float("b", "Constant b", -1e6, 1e6, 0.0, ""),
        seed("seed"),
        flag("n01", "Start-tick expression", false),
        text("n01.f", "Start t′ (beats) =", 1000, "t + 0.125*sin(2*pi*4*x) + 0.05*(r - 0.5)"),
        flag("n02", "Gate-length expression", false),
        text("n02.f", "Length d′ (beats) =", 1000, "d*(0.25 + 0.75*x)"),
        flag("n03", "Transposition expression", false),
        text("n03.f", "Semitones added =", 1000, "12*(i % 3)"),
        int("n03.lo", "Fold into: lowest key", 0, 255, 36),
        int("n03.hi", "Fold into: highest key", 0, 255, 96),
        flag("n04", "Velocity expression", false),
        text("n04.f", "Velocity v′ =", 1000, "v*(0.4 + 0.6*x)"),
        flag("n05", "MIDI channel expression", false),
        text("n05.f", "Channel c′ (0 – 15) =", 1000, "i % 4"),
        flag("n06", "Subchannel mapping expression", false),
        text("n06.f", "Subchannel position s′ =", 1000, "i % 2"),
        flag("n07", "Note-off velocity expression", false),
        text("n07.f", "Note-off velocity =", 1000, "v"),
        flag("n08", "Selection / mute expression", false),
        text("n08.f", "Condition", 1000, "i % 2 == 0"),
        choice("n08.mode", "Where the condition is true", FILTER, 0),
        flag("n09", "Group assignment expression", false),
        text("n09.f", "Group (0 = none) =", 1000, "1 + floor(i/4)"),
        flag("n10", "Controller value expression", false),
        int("n10.cc", "Controller (CC)", 0, 119, 1),
        text("n10.f", "Value (0 – 127) =", 1000, "v"),
        flag("n11", "Controller tick expression", false),
        int("n11.cc", "Controller (CC)", 0, 119, 11),
        text("n11.t", "Time (beats) =", 1000, "t + d/2"),
        text("n11.f", "Value (0 – 127) =", 1000, "64 + 63*sin(2*pi*x)"),
        flag("n12", "Pitch-bend expression", false),
        text("n12.f", "Bend (semitones) =", 1000, "sin(2*pi*x)"),
        float("n12.range", "Bend range (semitones)", 0.1, 96.0, 2.0, ""),
        flag("n12.reset", "Back to the center at the note's end", true),
        flag("n13", "Program mapping expression", false),
        text("n13.f", "Program slot =", 1000, "floor(y*3)"),
        list("n13.subs", "Instrument Subchannels (positions per slot)", 0, 4095, 16, &[0, 1, 2]),
        flag("n14", "Temporal index expression", false),
        text("n14.f", "Value from i, n, u =", 1000, "0.0625*i"),
        choice("n14.target", "Applies to", TARGETS, 0),
        flag("n15", "Neighbor-aware expression", false),
        text("n15.f", "Value from p, pp, np, pt, nt …", 1000, "round((pp + 2*p + np)/4)"),
        choice("n15.target", "Sets", KV, 0),
        flag("n16", "Chord-aware expression", false),
        text("n16.f", "Value from p, k, j, lo, hi …", 1000, "p + 12*(j == k - 1)"),
        choice("n16.target", "Sets", KV, 0),
        flag("n17", "Bar / beat expression", false),
        text("n17.f", "Value from bar, beat …", 1000, "1 + 0.3*(beat < 0.01)"),
        choice("n17.target", "Applies to", TARGETS, 2),
        flag("n18", "Reference-track distance expression", false),
        choice("n18.track", "Reference", REF_TRACKS, 0),
        text("n18.f", "Value from dt, dp …", 1000, "p + dp"),
        choice("n18.target", "Sets", REF_TARGETS, 0),
        flag("n19", "Parametric X / Y warp", false),
        text("n19.x", "x′ =", 1000, "x"),
        text("n19.y", "y′ =", 1000, "y + 0.1*sin(2*pi*2*x)"),
        flag("n20", "Signed time / key gradient", false),
        float("n20.dx", "Along time", -128.0, 128.0, 12.0, ""),
        float("n20.dy", "Across keys", -128.0, 128.0, 0.0, ""),
        choice("n20.target", "Applies to", TARGETS, 1),
        flag("n21", "Ordered multi-attribute assignment", false),
        text("n21.f", "Assignments (target = formula; …)", 2000, "v = v*0.8; p = p + floor(v/32); t = t + 0.01*p"),
        choice("n21.order", "Update order", ORDERS, 1),
    ];
    with_help(&mut p, HELP);
    ToolSpec {
        id: "math_experimental",
        name: "Math Functions — Experimental",
        family: Family::Experimental,
        summary: "Changes the selected notes by formulas: key, start, length, velocity, channel, Subchannel, groups, controllers and pitch bend, simultaneously or in order.",
        params: p,
        advanced: Vec::new(),
        functions: functions(),
        needs_selection: true,
        context: false,
    }
}

const HELP: &[(&str, &str)] = &[
    (
        "key",
        "Each note's new key from its values (t start, d length in beats, p key, v velocity, c channel, s Subchannel, i / n index and count, u = i/(n−1), x / y place in the selection's box, r random, bar, beat, a, b); p keeps the key.",
    ),
    (
        "update",
        "Simultaneous: every formula reads the note as it was. Sequential: each formula reads what the formulas before it made.",
    ),
    (
        "bounds",
        "What happens to a key outside the keyboard: clamped to the nearest key, moved by octaves until it fits, or the note is dropped.",
    ),
    ("a", "The value of a in every formula."),
    ("b", "The value of b in every formula."),
    ("seed", "Where the random numbers (r) start: the same seed gives the same notes."),
    ("n01", "Gives each note a new start from a formula (in beats from the selection's start)."),
    ("n01.f", "The new start in beats from the selection's start."),
    ("n02", "Gives each note a new length from a formula (in beats)."),
    ("n02.f", "The new length in beats (at least one tick)."),
    ("n03", "Adds semitones from a formula, then folds the key by octaves into a range."),
    ("n03.f", "How many semitones are added."),
    ("n03.lo", "The lowest key of the fold range."),
    ("n03.hi", "The highest key of the fold range."),
    ("n04", "Gives each note a new velocity from a formula (1 – 127)."),
    ("n04.f", "The new velocity."),
    ("n05", "Moves each note to the first Subchannel of its track on the MIDI channel a formula gives."),
    ("n05.f", "The MIDI channel, 0 – 15 (a note stays where its track has no Subchannel on that channel)."),
    ("n06", "Moves each note to the Subchannel position a formula gives (wrapping around the track's list)."),
    ("n06.f", "The Subchannel position, 0 for the first."),
    ("n07", "Gives each note a note-off (release) velocity from a formula."),
    ("n07.f", "The note-off velocity, 0 – 127."),
    ("n08", "Keeps, deletes or mutes the notes where a condition is true."),
    ("n08.f", "The condition: true when not 0 (comparisons give 1 or 0)."),
    ("n08.mode", "What happens where the condition is true."),
    ("n09", "Puts notes into groups by a formula: notes with the same value share a new group (0: no group)."),
    ("n09.f", "The group number; equal numbers become one group."),
    ("n10", "Writes a controller value at each note's start."),
    ("n10.cc", "The controller number."),
    ("n10.f", "The controller value, 0 – 127."),
    ("n11", "Writes a controller value per note at a time a formula gives."),
    ("n11.cc", "The controller number."),
    ("n11.t", "The event's time in beats from the selection's start."),
    ("n11.f", "The controller value, 0 – 127."),
    ("n12", "Writes a pitch bend at each note's start (and back to the center at its end)."),
    ("n12.f", "The bend in semitones."),
    ("n12.range", "The synth's bend range in semitones (the bend's full scale)."),
    ("n12.reset", "Returns the bend to the center where each note ends."),
    (
        "n13",
        "Chooses an instrument per note: the formula's slot picks one of the listed Subchannels (each plays its own program).",
    ),
    ("n13.f", "The slot, 0 for the first listed Subchannel (wrapping)."),
    ("n13.subs", "The Subchannel positions of the instrument slots, in order."),
    ("n14", "Applies a formula of the note's place in time order (i, n, u) to its start, key, velocity or gate."),
    ("n14.f", "The value from i, n and u."),
    (
        "n14.target",
        "What the value changes: a start shift in beats, a key shift in semitones, or a factor of the velocity or the gate.",
    ),
    (
        "n15",
        "Sets the key or velocity from the note's neighbors on its track (pp / np the keys before and after, pt / nt the beats to them).",
    ),
    ("n15.f", "The new key or velocity."),
    ("n15.target", "Key or velocity."),
    (
        "n16",
        "Sets the key or velocity from the note's chord (k notes starting together, j its place from the lowest, lo / hi the chord's lowest and highest keys).",
    ),
    ("n16.f", "The new key or velocity."),
    ("n16.target", "Key or velocity."),
    ("n17", "Applies a formula of the bar and beat to the start, key, velocity or gate."),
    ("n17.f", "The value from bar (from the selection's first) and beat (in the bar, from 0)."),
    ("n17.target", "What the value changes."),
    ("n18", "Uses the distance to the nearest note of a reference track (dt beats, dp semitones) in a formula."),
    ("n18.track", "The track below or above the edited one."),
    ("n18.f", "The new key, velocity or start."),
    ("n18.target", "What the value sets."),
    ("n19", "Moves each note to a new place in the selection's box: x′ and y′ from x and y."),
    ("n19.x", "The new place along time, 0 – 1 across the selection."),
    ("n19.y", "The new place across keys, 0 – 1 across the selection's keys."),
    (
        "n20",
        "Adds a signed gradient across the selection's box (−1 at one edge, +1 at the other) to the start, key, velocity or gate.",
    ),
    ("n20.dx", "The gradient's size along time (negative falls)."),
    ("n20.dy", "The gradient's size across keys (negative falls)."),
    ("n20.target", "What the gradient changes."),
    ("n21", "Runs a list of assignments (t, d, p, v, c, s = formula; separated by ;) in the written order."),
    ("n21.f", "The assignments, for example v = v*0.8; p = p + 1."),
    (
        "n21.order",
        "Simultaneous: every assignment reads the note as it was; sequential: each reads the ones before it.",
    ),
];

/// A formula and the name it is reported under.
#[derive(Clone, Debug)]
struct F {
    e: Expr,
    name: String,
}

impl F {
    fn eval(&self, v: &[f64]) -> Result<f64, TransformError> {
        let x = self
            .e
            .eval_vars(v)
            .map_err(|e| TransformError::Invalid(format!("{}: {}.", self.name, e.message.trim_end_matches('.'))))?;
        if x.is_finite() {
            Ok(x)
        } else {
            Err(TransformError::Invalid(format!("{} has no value for one of the notes.", self.name)))
        }
    }
}

/// The note's values (t, d in beats).
#[derive(Clone, Copy, Debug)]
struct Vals {
    t: f64,
    d: f64,
    p: f64,
    v: f64,
    c: f64,
    s: f64,
}

#[derive(Debug)]
struct MathExp {
    /// None: the Key formula is `p` (nothing changes).
    key: Option<F>,
    sequential: bool,
    bounds: usize,
    consts: [f64; 2],
    seed: u64,
    ppq: f64,
    meter: MeterMap,
    keys: usize,
    f: Vec<Option<F>>,
    f2: Vec<Option<F>>,
    choices: [usize; 22],
    ints: [i64; 22],
    floats: [f64; 22],
    flags: [bool; 22],
    assign: Vec<(usize, F)>,
    assign_seq: bool,
    instr: Vec<i64>,
}

const T: usize = 0;
const D: usize = 1;
const PK: usize = 2;
const V: usize = 3;
const C: usize = 4;
const S: usize = 5;

impl MathExp {
    /// The core variables of `cur` (or the original values when simultaneous).
    fn vars(&self, cur: &Vals, orig: &Vals, base: &[f64; 16]) -> [f64; 16] {
        let src = if self.sequential { cur } else { orig };
        let mut v = *base;
        v[0] = src.t;
        v[1] = src.d;
        v[2] = src.p;
        v[3] = src.v;
        v[4] = src.c;
        v[5] = src.s;
        v
    }

    fn apply_target(&self, cur: &mut Vals, target: usize, x: f64) {
        match target {
            0 => cur.t += x,
            1 => cur.p += x,
            2 => cur.v *= x,
            _ => cur.d *= x,
        }
    }
}

impl Kernel for MathExp {
    fn growth(&self) -> Growth {
        Growth::Map
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let notes = &src.notes;
        let n = notes.len();
        if n == 0 {
            return out.check();
        }
        // Time order (ties by key) and the selection's box.
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| (notes[i].start, notes[i].pitch, notes[i].track));
        let mut index = vec![0usize; n];
        for (k, &i) in order.iter().enumerate() {
            index[i] = k;
        }
        let t0 = notes.iter().map(|x| x.start).min().unwrap_or(0);
        let t1 = notes.iter().map(TNote::end).max().unwrap_or(t0 + 1);
        let (plo, phi) =
            (notes.iter().map(|x| x.pitch).min().unwrap_or(0), notes.iter().map(|x| x.pitch).max().unwrap_or(0));
        let span = (t1 - t0).max(1) as f64;
        let prange = f64::from(phi - plo).max(1.0);
        let ppq = self.ppq;
        let beats = |tick: u64| (tick as f64 - t0 as f64) / ppq;
        let bar_len = ((4.0 * ppq) as u64).max(1);
        // (bar, ticks into it): the meter's, else 4/4.
        let bar_of = |tick: u64| self.meter.measure_at(tick).unwrap_or((tick / bar_len, tick % bar_len));
        let first_bar = bar_of(t0).0;
        // Each track's notes in time order (n15) and chords (n16).
        let mut by_track: std::collections::BTreeMap<u16, Vec<usize>> = Default::default();
        for &i in &order {
            by_track.entry(notes[i].track).or_default().push(i);
        }
        let mut pos_in_track = vec![0usize; n];
        for v in by_track.values() {
            for (k, &i) in v.iter().enumerate() {
                pos_in_track[i] = k;
            }
        }
        let reference: &[TNote] = src.aux.first().map(Vec::as_slice).unwrap_or(&[]);
        let mut ref_sorted: Vec<&TNote> = reference.iter().collect();
        ref_sorted.sort_by_key(|x| x.start);
        let sub_pos = |x: &TNote| -> f64 {
            src.tracks.get(usize::from(x.track)).and_then(|t| t.subs.iter().position(|s| s.0 == x.sub)).unwrap_or(0)
                as f64
        };
        let mut groups: FastMap<i64, u32> = Default::default();
        for (idx, note) in notes.iter().enumerate() {
            let i = index[idx];
            let x = (note.start - t0) as f64 / span;
            let y = f64::from(note.pitch - plo) / prange;
            let (bar_i, into) = bar_of(note.start);
            let beat = into as f64 / ppq;
            let rnd = Rng::new(hash(&[self.seed, 0x4D45, note.start, u64::from(note.pitch), idx as u64])).unit();
            let orig = Vals {
                t: beats(note.start),
                d: note.dur as f64 / ppq,
                p: f64::from(note.pitch),
                v: f64::from(note.vel),
                c: f64::from(note.ch),
                s: sub_pos(note),
            };
            let base: [f64; 16] = [
                orig.t,
                orig.d,
                orig.p,
                orig.v,
                orig.c,
                orig.s,
                i as f64,
                n as f64,
                if n > 1 { i as f64 / (n - 1) as f64 } else { 0.0 },
                x,
                y,
                rnd,
                (bar_i.saturating_sub(first_bar)) as f64,
                beat,
                self.consts[0],
                self.consts[1],
            ];
            let mut cur = orig;
            let mut rel = f64::from(note.rel);
            let mut group = note.group;
            let mut muted = note.flags & FLAG_MUTED != 0;
            let mut sub_override: Option<usize> = None;
            // n19 warp.
            if let (Some(fx), Some(fy)) = (&self.f[19], &self.f2[19]) {
                let w = [x, y, base[6], base[7], base[8], self.consts[0], self.consts[1]];
                let (nx, ny) = (fx.eval(&w)?, fy.eval(&w)?);
                cur.t = nx * span / ppq;
                cur.p = f64::from(plo) + ny * prange;
            }
            // The Key formula (p alone changes nothing), before the shifts.
            if let Some(k) = &self.key {
                cur.p = k.eval(&self.vars(&cur, &orig, &base))?;
            }
            if let Some(f) = &self.f[1] {
                cur.t = f.eval(&self.vars(&cur, &orig, &base))?;
            }
            for (k, key) in [(14usize, "n14"), (17, "n17")] {
                let _ = key;
                if let Some(f) = &self.f[k] {
                    let val = f.eval(&self.vars(&cur, &orig, &base))?;
                    self.apply_target(&mut cur, self.choices[k], val);
                }
            }
            if self.flags[20] {
                let g = self.floats[20] * (2.0 * x - 1.0) + self.floats[21] * (2.0 * y - 1.0);
                let t = self.choices[20];
                let g = if t >= 2 { 1.0 + g / 100.0 } else { g };
                self.apply_target(&mut cur, t, g);
            }
            if let Some(f) = &self.f[2] {
                cur.d = f.eval(&self.vars(&cur, &orig, &base))?;
            }
            if let Some(f) = &self.f[3] {
                let add = f.eval(&self.vars(&cur, &orig, &base))?;
                let (lo, hi) = (self.ints[3] as f64, (self.ints[21]) as f64);
                let (lo, hi) = (lo.min(hi), lo.max(hi));
                let mut k = (cur.p + add).round();
                if hi - lo >= 11.0 {
                    while k < lo {
                        k += 12.0;
                    }
                    while k > hi {
                        k -= 12.0;
                    }
                }
                cur.p = k;
            }
            if let Some(f) = &self.f[15] {
                let list = &by_track[&note.track];
                let k = pos_in_track[idx];
                let prev = (k > 0).then(|| &notes[list[k - 1]]);
                let next = list.get(k + 1).map(|&j| &notes[j]);
                let src_v = if self.sequential { &cur } else { &orig };
                let w = [
                    src_v.p,
                    src_v.t,
                    src_v.v,
                    prev.map_or(src_v.p, |q| f64::from(q.pitch)),
                    next.map_or(src_v.p, |q| f64::from(q.pitch)),
                    prev.map_or(0.0, |q| (note.start - q.start) as f64 / ppq),
                    next.map_or(0.0, |q| (q.start - note.start) as f64 / ppq),
                    i as f64,
                    n as f64,
                ];
                let val = f.eval(&w)?;
                if self.choices[15] == 0 { cur.p = val } else { cur.v = val }
            }
            if let Some(f) = &self.f[16] {
                let list = &by_track[&note.track];
                let chord: Vec<&TNote> = list.iter().map(|&j| &notes[j]).filter(|q| q.start == note.start).collect();
                let mut keys: Vec<u8> = chord.iter().map(|q| q.pitch).collect();
                keys.sort_unstable();
                let j = keys.iter().position(|&k| k == note.pitch).unwrap_or(0);
                let src_v = if self.sequential { &cur } else { &orig };
                let w = [
                    src_v.p,
                    src_v.t,
                    src_v.v,
                    keys.len() as f64,
                    j as f64,
                    f64::from(*keys.first().unwrap_or(&note.pitch)),
                    f64::from(*keys.last().unwrap_or(&note.pitch)),
                    i as f64,
                    n as f64,
                ];
                let val = f.eval(&w)?;
                if self.choices[16] == 0 { cur.p = val } else { cur.v = val }
            }
            if let Some(f) = &self.f[18] {
                let near = nearest(&ref_sorted, note.start);
                let (dt, dp) = near.map_or((0.0, 0.0), |q| {
                    ((q.start as f64 - note.start as f64) / ppq, f64::from(q.pitch) - f64::from(note.pitch))
                });
                let src_v = if self.sequential { &cur } else { &orig };
                let w = [src_v.p, src_v.t, src_v.v, dt, dp, i as f64, n as f64, x, y];
                let val = f.eval(&w)?;
                match self.choices[18] {
                    0 => cur.p = val,
                    1 => cur.v = val,
                    _ => cur.t = val,
                }
            }
            if let Some(f) = &self.f[4] {
                cur.v = f.eval(&self.vars(&cur, &orig, &base))?;
            }
            if let Some(f) = &self.f[7] {
                rel = f.eval(&self.vars(&cur, &orig, &base))?;
            }
            if let Some(f) = &self.f[5] {
                cur.c = f.eval(&self.vars(&cur, &orig, &base))?.round().clamp(0.0, 15.0);
                if let Some(tr) = src.tracks.get(usize::from(note.track))
                    && let Some(k) = tr.subs.iter().position(|s| f64::from(s.1) == cur.c)
                {
                    sub_override = Some(k);
                }
            }
            if let Some(f) = &self.f[6] {
                let s = f.eval(&self.vars(&cur, &orig, &base))?.round();
                sub_override = Some(s.max(0.0) as usize);
                cur.s = s;
            }
            if let Some(f) = &self.f[13] {
                let slot = f.eval(&self.vars(&cur, &orig, &base))?.floor().max(0.0) as usize;
                if !self.instr.is_empty() {
                    sub_override = Some(self.instr[slot % self.instr.len()].max(0) as usize);
                }
            }
            if let Some(f) = &self.f[9] {
                let g = f.eval(&self.vars(&cur, &orig, &base))?.round() as i64;
                group = if g == 0 {
                    0
                } else {
                    let next = 0x8000_0000u32 + groups.len() as u32 + 1;
                    *groups.entry(g).or_insert(next)
                };
            }
            if !self.assign.is_empty() {
                let snapshot = cur;
                for (target, f) in &self.assign {
                    let from = if self.assign_seq { cur } else { snapshot };
                    let mut b = base;
                    b[0] = from.t;
                    b[1] = from.d;
                    b[2] = from.p;
                    b[3] = from.v;
                    b[4] = from.c;
                    b[5] = from.s;
                    let val = f.eval(&b)?;
                    match *target {
                        T => cur.t = val,
                        D => cur.d = val,
                        PK => cur.p = val,
                        V => cur.v = val,
                        C => cur.c = val.round().clamp(0.0, 15.0),
                        _ => {
                            cur.s = val.round();
                            sub_override = Some(val.round().max(0.0) as usize);
                        }
                    }
                }
            }
            if let Some(f) = &self.f[8] {
                let cond = f.eval(&self.vars(&cur, &orig, &base))? != 0.0;
                match self.choices[8] {
                    0 if !cond => continue,
                    1 if cond => continue,
                    2 if cond => muted = true,
                    _ => {}
                }
            }
            // The note's new place and attributes.
            let start = (t0 as f64 + cur.t * ppq).round();
            if start < 0.0 && self.bounds == 2 {
                continue;
            }
            let start = start.max(0.0);
            let dur = (cur.d * ppq).round().max(1.0);
            let top = (self.keys - 1) as f64;
            let mut key = cur.p.round();
            if key < 0.0 || key > top {
                match self.bounds {
                    0 => key = key.clamp(0.0, top),
                    1 => {
                        while key < 0.0 {
                            key += 12.0;
                        }
                        while key > top {
                            key -= 12.0;
                        }
                    }
                    _ => continue,
                }
            }
            let mut t = *note;
            if let Some(k) = sub_override
                && let Some(tr) = src.tracks.get(usize::from(note.track))
                && !tr.subs.is_empty()
            {
                let (id, ch) = tr.subs[k % tr.subs.len()];
                t.sub = id;
                t.ch = ch;
            }
            t.rel = rel.round().clamp(0.0, 127.0) as u8;
            t.group = group;
            if muted {
                t.flags |= FLAG_MUTED;
            }
            let vel = cur.v.round().clamp(1.0, 127.0) as i64;
            if !out.emit(start as i128, dur as i128, key as i64, vel, &t) {
                return out.check();
            }
            // Events.
            let ch = t.ch;
            let at = |b: f64| (t0 as f64 + b * ppq).round() as i128;
            if let Some(f) = &self.f[10] {
                let val = f.eval(&self.vars(&cur, &orig, &base))?.round().clamp(0.0, 127.0);
                out.emit_event(note.track, Lane::Cc(self.ints[10].clamp(0, 119) as u8), ch, start as i128, val as i64);
            }
            if let (Some(ft), Some(fv)) = (&self.f2[11], &self.f[11]) {
                let tb = ft.eval(&self.vars(&cur, &orig, &base))?;
                let val = fv.eval(&self.vars(&cur, &orig, &base))?.round().clamp(0.0, 127.0);
                out.emit_event(note.track, Lane::Cc(self.ints[11].clamp(0, 119) as u8), ch, at(tb), val as i64);
            }
            if let Some(f) = &self.f[12] {
                let semis = f.eval(&self.vars(&cur, &orig, &base))?;
                let range = self.floats[12].max(0.1);
                let v = (8192.0 + semis / range * 8192.0).round().clamp(0.0, 16383.0);
                out.emit_event(note.track, Lane::PitchBend, ch, start as i128, v as i64);
                if self.flags[12] {
                    out.emit_event(note.track, Lane::PitchBend, ch, (start + dur) as i128, 8192);
                }
            }
        }
        out.check()
    }
}

/// The reference note whose start is nearest `t` (ties: the earlier).
fn nearest<'a>(sorted: &[&'a TNote], t: u64) -> Option<&'a TNote> {
    if sorted.is_empty() {
        return None;
    }
    let i = sorted.partition_point(|x| x.start < t);
    let mut best: Option<&TNote> = None;
    for j in [i.wrapping_sub(1), i] {
        if let Some(q) = sorted.get(j)
            && best.is_none_or(|b| q.start.abs_diff(t) < b.start.abs_diff(t))
        {
            best = Some(q);
        }
    }
    best
}

/// n18: the reference track's notes (the track below / above the edited one).
pub fn prepare(
    doc: &crate::model::PlumDocument, scopes: &[super::super::TrackScope], p: &Params, src: &mut Source, limit: usize,
    ctx: Option<&super::super::Ctx>,
) -> Result<(), TransformError> {
    if !p.flag("n18") {
        return Ok(());
    }
    let Some((active, shift)) = super::super::source::edit_place(scopes, ctx) else {
        return Ok(());
    };
    let base = if p.choice("n18.track") == 0 { active + 1 } else { active.wrapping_sub(1) };
    if doc.track(base).is_none() {
        return Err(TransformError::Invalid(
            "The reference distance needs a track below (or above) the one being edited.".into(),
        ));
    }
    let layer = src.placed_layer_slots(doc, base, limit, shift)?;
    src.aux = Arc::new(vec![layer]);
    Ok(())
}

fn build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let parse = |key: &str, label: &str, vars: &[&str]| -> Result<F, TransformError> {
        Expr::parse_vars(&p.text(key), vars)
            .map(|e| F { e, name: label.to_string() })
            .map_err(|e| TransformError::Invalid(format!("{label}: {e}.")))
    };
    let mut f: Vec<Option<F>> = vec![None; 22];
    let mut f2: Vec<Option<F>> = vec![None; 22];
    let mut choices = [0usize; 22];
    let mut ints = [0i64; 22];
    let mut floats = [0f64; 22];
    let mut flags = [false; 22];
    let on = |k: usize| p.flag(&format!("n{k:02}"));
    let core: &[&str] = &VARS;
    let plain = [
        (1, "n01.f", "Start t′"),
        (2, "n02.f", "Length d′"),
        (3, "n03.f", "Semitones added"),
        (4, "n04.f", "Velocity v′"),
        (5, "n05.f", "Channel c′"),
        (6, "n06.f", "Subchannel position s′"),
        (7, "n07.f", "Note-off velocity"),
        (8, "n08.f", "Condition"),
        (9, "n09.f", "Group"),
        (10, "n10.f", "Controller value"),
        (11, "n11.f", "Controller value"),
        (12, "n12.f", "Bend"),
        (13, "n13.f", "Program slot"),
        (14, "n14.f", "Index value"),
        (17, "n17.f", "Bar / beat value"),
    ];
    for (k, key, label) in plain {
        if on(k) {
            f[k] = Some(parse(key, label, core)?);
        }
    }
    if on(11) {
        f2[11] = Some(parse("n11.t", "Controller time", core)?);
    }
    if on(15) {
        f[15] = Some(parse("n15.f", "Neighbor value", &NEIGHBOUR_VARS)?);
    }
    if on(16) {
        f[16] = Some(parse("n16.f", "Chord value", &CHORD_VARS)?);
    }
    if on(18) {
        f[18] = Some(parse("n18.f", "Reference value", &REF_VARS)?);
    }
    if on(19) {
        f[19] = Some(parse("n19.x", "x′", &WARP_VARS)?);
        f2[19] = Some(parse("n19.y", "y′", &WARP_VARS)?);
    }
    choices[8] = p.choice("n08.mode");
    choices[14] = p.choice("n14.target");
    choices[15] = p.choice("n15.target");
    choices[16] = p.choice("n16.target");
    choices[17] = p.choice("n17.target");
    choices[18] = p.choice("n18.target");
    choices[20] = p.choice("n20.target");
    ints[3] = p.int("n03.lo");
    ints[21] = p.int("n03.hi");
    ints[10] = p.int("n10.cc");
    ints[11] = p.int("n11.cc");
    floats[12] = p.float("n12.range");
    flags[12] = p.flag("n12.reset");
    flags[20] = on(20);
    floats[20] = p.float("n20.dx");
    floats[21] = p.float("n20.dy");
    let mut assign = Vec::new();
    if on(21) {
        for (k, part) in p.text("n21.f").split(';').enumerate() {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let Some((lhs, rhs)) = part.split_once('=') else {
                return Err(TransformError::Invalid(format!(
                    "Assignment {} needs a target and = (for example v = v*0.8).",
                    k + 1
                )));
            };
            let target = match lhs.trim() {
                "t" => T,
                "d" => D,
                "p" => PK,
                "v" => V,
                "c" => C,
                "s" => S,
                other => {
                    return Err(TransformError::Invalid(format!(
                        "Assignment {}: \"{other}\" is not a target (t, d, p, v, c or s).",
                        k + 1
                    )));
                }
            };
            let e = Expr::parse_vars(rhs, core)
                .map_err(|e| TransformError::Invalid(format!("Assignment {}: {e}.", k + 1)))?;
            assign.push((target, F { e, name: format!("Assignment {}", k + 1) }));
        }
        if assign.len() > 64 {
            return Err(TransformError::Invalid("At most 64 assignments.".into()));
        }
    }
    boxed(MathExp {
        key: if p.text("key").trim() == "p" { None } else { Some(parse("key", "Key p′", core)?) },
        sequential: p.choice("update") == 1,
        bounds: p.choice("bounds").min(2),
        consts: [p.float("a"), p.float("b")],
        seed: p.seed("seed"),
        ppq: b.ctx.ppq.max(1) as f64,
        meter: b.ctx.meter.clone(),
        keys: b.ctx.keys.keys(),
        f,
        f2,
        choices,
        ints,
        floats,
        flags,
        assign,
        assign_seq: p.choice("n21.order") == 1,
        instr: if on(13) { p.list("n13.subs") } else { Vec::new() },
    })
}
