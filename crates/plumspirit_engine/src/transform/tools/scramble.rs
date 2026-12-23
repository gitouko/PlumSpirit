//! Scramble (v1.2 contract §019, `scramble`; Experimental): cuts the selection's time span into equal **slices** (the
//! Unit, from the grid of the selection's first slice) and puts them back in another order, every note keeping its
//! place inside its slice, its key, length, velocity and Subchannel. The base order is a seeded shuffle of all slices,
//! each track (of a multi-track selection) with its own.
//!
//! Functions (ids `n01` – `n21`, controls `nNN.*`), applied in this order:
//!
//! 1. **The order of the slices** — the first of these that is on decides it: n01 derangement (no slice keeps its
//!    place), n03 every other bar reversed, n04 rotation, n10 by mean velocity, n11 blocks exchanged, n12 weighted by
//!    note count, n13 Markov (next slice near in key), n14 dense and sparse alternating, n17 blocks reversed (and
//!    mirrored), n18 neighbours swapped in pairs; none: the seeded shuffle. n02 keeps every order inside its bar.
//! 2. **Constraints** — n21 keeps the first and last slice; n16 lets a slice
//!    move only with a probability rising from its start to its end strength.
//! 3. **Who shares an order** — the base: each track its own; n07 every track the same order (synchronized); n05 each
//!    key its own; n06 each Subchannel its own.
//! 4. **Note-level modes** (instead of slices) — n08 chords (notes starting together) exchange their onsets as wholes;
//!    n09 every note takes another note's onset (lengths kept).
//! 5. **After moving** — n15 each slice takes the rhythm of one of the first slices (a motif pool); n17 mirrors each
//!    slice's content; n19 trims a note that would reach past its slice; n20 writes a controller lane with each slice's
//!    original position (0 – 127) at its new start, so automation can follow the new order.

use super::super::output::Lane;
use super::super::param::*;
use super::super::registry::{BuildCtx, Family, FunctionSpec, ToolDef, ToolSpec};
use super::super::rng::Rng;
use super::super::{Growth, Kernel, Output, Source, TNote, TransformError};
use super::{NOTE_VALUES, note_value};
use crate::view::grid::MeterMap;

pub const SCRAMBLE: ToolDef = ToolDef { id: "scramble", spec: scramble_spec, build: scramble_build };

const N: usize = 21;

pub fn functions() -> Vec<FunctionSpec> {
    let f = |id, name, order| FunctionSpec { id, name, order };
    vec![
        f("n01", "Global derangement of time slices", 110),
        f("n02", "Within-bar permutation", 120),
        f("n03", "Alternating-bar reversal", 130),
        f("n04", "Cyclic slice rotation", 140),
        f("n05", "Pitch-row independent shuffle", 150),
        f("n06", "Subchannel independent shuffle", 160),
        f("n07", "Track-synchronized shuffle", 170),
        f("n08", "Chord-preserving cluster shuffle", 180),
        f("n09", "Note onset reordering (gates kept)", 190),
        f("n10", "Velocity-ordered relocation", 200),
        f("n11", "Random block exchange", 210),
        f("n12", "Weighted slice order", 220),
        f("n13", "Markov-adjacent slice order", 230),
        f("n14", "Density equalization", 240),
        f("n15", "Rhythm motif pool", 250),
        f("n16", "Progressive scramble strength", 260),
        f("n17", "Per-block reverse mirror", 270),
        f("n18", "Pairwise alternating swap", 280),
        f("n19", "Gate-aware slice repair", 290),
        f("n20", "Controller lane follows the order", 300),
        f("n21", "Keep the first and last slice", 310),
    ]
}

fn scramble_spec() -> ToolSpec {
    let mut p = vec![
        choice("unit", "Slice", NOTE_VALUES, 2),
        ticks("unit.ticks", "Custom slice (ticks)", 1, 1 << 40, 960),
        seed("seed"),
        flag("n01", "Global derangement of time slices", false),
        flag("n02", "Within-bar permutation", false),
        flag("n03", "Alternating-bar reversal", false),
        flag("n03.first", "Reverse the first bar", true),
        flag("n04", "Cyclic slice rotation", false),
        int("n04.by", "Rotate by (slices; 0 = from the seed)", -65_536, 65_536, 1),
        flag("n05", "Pitch-row independent shuffle", false),
        flag("n06", "Subchannel independent shuffle", false),
        flag("n07", "Track-synchronized shuffle", false),
        flag("n08", "Chord-preserving cluster shuffle", false),
        flag("n09", "Note onset reordering (gates kept)", false),
        flag("n10", "Velocity-ordered relocation", false),
        flag("n10.down", "Loudest first", false),
        flag("n11", "Random block exchange", false),
        int("n11.size", "Block (slices)", 1, 4096, 2),
        flag("n12", "Weighted slice order", false),
        flag("n13", "Markov-adjacent slice order", false),
        float("n13.temp", "Temperature (semitones)", 0.1, 128.0, 3.0, ""),
        flag("n14", "Density equalization", false),
        flag("n15", "Rhythm motif pool", false),
        int("n15.pool", "Motifs (the first slices)", 1, 64, 2),
        flag("n16", "Progressive scramble strength", false),
        float("n16.from", "Strength at the start", 0.0, 100.0, 0.0, "%"),
        float("n16.to", "Strength at the end", 0.0, 100.0, 100.0, "%"),
        flag("n17", "Per-block reverse mirror", false),
        int("n17.size", "Block (slices)", 1, 4096, 2),
        flag("n18", "Pairwise alternating swap", false),
        flag("n18.offset", "Start with the second slice", false),
        flag("n19", "Gate-aware slice repair", false),
        flag("n20", "Controller lane follows the order", false),
        int("n20.cc", "Controller (CC)", 0, 119, 20),
        flag("n21", "Keep the first and last slice", false),
    ];
    with_help(&mut p, HELP);
    ToolSpec {
        id: "scramble",
        name: "Scramble",
        family: Family::Experimental,
        summary: "Cuts the selection's time into equal slices and puts them back in another (seeded) order; every note keeps its place inside its slice.",
        params: p,
        advanced: Vec::new(),
        functions: functions(),
        needs_selection: true,
        context: false,
    }
}

pub const HELP: &[(&str, &str)] = &[
    (
        "unit",
        "How long one slice is: the selection's time is cut into slices of this length from the grid line at or before its first note.",
    ),
    ("unit.ticks", "The slice length in ticks when Slice is Custom ticks."),
    ("seed", "The same seed gives the same order; another seed another order."),
    ("n01", "Every slice moves: an order in which no slice keeps its place (when there are at least two)."),
    ("n02", "The order stays inside each bar: slices only change places with slices of their own bar."),
    ("n03", "Every other bar plays its slices backwards (the slices' contents unchanged)."),
    ("n03.first", "On: the first bar is reversed, then the third …; off: the second, the fourth …"),
    ("n04", "All slices move by the same number of places, the ones at the end wrapping to the start."),
    ("n04.by", "How many places (negative: earlier); 0 takes the amount from the seed."),
    ("n05", "Each key gets its own order: notes of different keys scatter to different slices."),
    ("n06", "Each Subchannel gets its own order."),
    ("n07", "Every track of the selection uses the same order (without it each track gets its own)."),
    ("n08", "Chords stay chords: notes starting together move as one, taking another chord's start."),
    ("n09", "Every note takes another note's start; lengths, keys and velocities stay with the note."),
    ("n10", "Slices are ordered by their mean velocity, the softest first."),
    ("n10.down", "Loudest first instead."),
    ("n11", "Blocks of neighboring slices exchange places; the order inside a block stays."),
    ("n11.size", "Slices per block."),
    ("n12", "A seeded order in which slices with more notes tend to come first."),
    (
        "n13",
        "A chain: from the first slice, the next one is likely the slice whose first key is near the last key so far.",
    ),
    (
        "n13.temp",
        "How far a likely next key may be: small values follow the nearest keys, large ones are almost random.",
    ),
    ("n14", "Dense and sparse slices alternate: the fullest, the emptiest, the next fullest …"),
    (
        "n15",
        "After the order, every later slice takes the rhythm (start offsets) of one of the first slices, chosen by the seed.",
    ),
    ("n15.pool", "How many of the first slices are the motifs."),
    ("n16", "The chance that a slice moves rises from the start of the selection to its end."),
    ("n16.from", "The chance for the first slice."),
    ("n16.to", "The chance for the last slice."),
    ("n17", "Blocks of slices are reversed in order and each slice's notes mirrored in time."),
    ("n17.size", "Slices per block."),
    ("n18", "Neighboring slices swap places in pairs: 1 ↔ 2, 3 ↔ 4 …"),
    ("n18.offset", "Pairs start with the second slice: 2 ↔ 3, 4 ↔ 5 …"),
    ("n19", "A note that would sound past the end of its slice after moving is shortened to it."),
    (
        "n20",
        "Writes a controller lane: at each slice's new start, where it came from (0 the first slice … 127 the last).",
    ),
    ("n20.cc", "The controller number of that lane."),
    ("n21", "The first and the last slice stay where they are; the others move."),
];

struct Cfg {
    on: [bool; N],
    unit: u64,
    seed: u64,
    meter: MeterMap,
    rev_first: bool,
    rot: i64,
    vel_down: bool,
    block11: usize,
    temp: f64,
    pool: usize,
    s_from: f64,
    s_to: f64,
    block17: usize,
    pair_off: bool,
    cc: u8,
}

struct Scramble {
    c: Cfg,
}

fn mix(a: u64, b: u64) -> u64 {
    super::super::rng::hash(&[a, b])
}

fn shuffle(v: &mut [usize], rng: &mut Rng) {
    for i in (1..v.len()).rev() {
        let j = rng.below(i as u64 + 1) as usize;
        v.swap(i, j);
    }
}

/// One slice's summary for the orders that read the notes.
#[derive(Clone, Copy, Default)]
struct Slot {
    count: u64,
    vel_sum: u64,
    first_key: Option<u8>,
    last_key: Option<u8>,
    first_start: u64,
    last_start: u64,
}

impl Scramble {
    /// The new slot of every old slot (`perm[old] = new`), for `slots` of
    /// the slices starting at `s0`, seeded by `seed`.
    fn order(&self, slots: &[Slot], s0: u64, seed: u64) -> Vec<usize> {
        let c = &self.c;
        let n = slots.len();
        let on = &c.on;
        let mut rng = Rng::new(seed);
        // Groups of slots that change places among themselves.
        let bar_of = |s: usize| c.meter.bar_start_at_or_before(s0 + s as u64 * c.unit);
        let groups: Vec<std::ops::Range<usize>> = if on[1] || on[2] {
            let mut g = Vec::new();
            let mut a = 0;
            for s in 1..=n {
                if s == n || bar_of(s) != bar_of(a) {
                    g.push(a..s);
                    a = s;
                }
            }
            g
        } else {
            vec![0..n]
        };
        // The new order of old slots, group by group.
        let mut seq: Vec<usize> = Vec::with_capacity(n);
        for (gi, g) in groups.iter().enumerate() {
            let mut part: Vec<usize> = g.clone().collect();
            let m = part.len();
            if on[0] {
                // A derangement: a shuffle, then every fixed point swapped
                // with its neighbour (cyclically).
                shuffle(&mut part, &mut rng);
                if m > 1 {
                    for k in 0..m {
                        if part[k] == g.start + k {
                            let j = (k + 1) % m;
                            part.swap(k, j);
                        }
                    }
                }
            } else if on[2] {
                let reverse = (gi % 2 == 0) == c.rev_first;
                if reverse {
                    part.reverse();
                }
            } else if on[3] {
                if m > 0 {
                    let by = if c.rot == 0 { (rng.below(m as u64) as i64).max(1) } else { c.rot };
                    let r = by.rem_euclid(m as i64) as usize;
                    part.rotate_right(r);
                }
            } else if on[9] {
                let mean = |s: usize| {
                    let q = &slots[s];
                    if q.count == 0 { 0.0 } else { q.vel_sum as f64 / q.count as f64 }
                };
                part.sort_by(|&a, &b| {
                    let o = mean(a).total_cmp(&mean(b));
                    if c.vel_down { o.reverse() } else { o }.then(a.cmp(&b))
                });
            } else if on[10] {
                let k = c.block11.max(1);
                let mut blocks: Vec<Vec<usize>> = part.chunks(k).map(<[usize]>::to_vec).collect();
                let mut idx: Vec<usize> = (0..blocks.len()).collect();
                shuffle(&mut idx, &mut rng);
                part = idx.iter().flat_map(|&b| std::mem::take(&mut blocks[b])).collect();
            } else if on[11] {
                // Efraimidis–Spirakis: key u^(1 / weight), largest first.
                let mut keyed: Vec<(f64, usize)> = part
                    .iter()
                    .map(|&s| {
                        let w = (slots[s].count + 1) as f64;
                        (rng.unit().max(1e-300).powf(1.0 / w), s)
                    })
                    .collect();
                keyed.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
                part = keyed.into_iter().map(|k| k.1).collect();
            } else if on[12] {
                let mut left = part.clone();
                let mut out = Vec::with_capacity(m);
                if !left.is_empty() {
                    let mut cur = left.remove(0);
                    out.push(cur);
                    while !left.is_empty() {
                        let from = slots[cur].last_key.map_or(60.0, f64::from);
                        let w: Vec<f64> = left
                            .iter()
                            .map(|&s| {
                                let to = slots[s].first_key.map_or(60.0, f64::from);
                                (-(to - from).abs() / c.temp).exp()
                            })
                            .collect();
                        let total: f64 = w.iter().sum();
                        let mut r = rng.unit() * total;
                        let mut pick = left.len() - 1;
                        for (k, wk) in w.iter().enumerate() {
                            if r < *wk {
                                pick = k;
                                break;
                            }
                            r -= wk;
                        }
                        cur = left.remove(pick);
                        out.push(cur);
                    }
                }
                part = out;
            } else if on[13] {
                let mut by: Vec<usize> = part.clone();
                by.sort_by(|&a, &b| slots[b].count.cmp(&slots[a].count).then(a.cmp(&b)));
                let mut out = Vec::with_capacity(m);
                let (mut i, mut j) = (0usize, m);
                while i < j {
                    out.push(by[i]);
                    i += 1;
                    if i < j {
                        j -= 1;
                        out.push(by[j]);
                    }
                }
                part = out;
            } else if on[16] {
                let k = c.block17.max(1);
                part = part.chunks(k).flat_map(|b| b.iter().rev().copied().collect::<Vec<_>>()).collect();
            } else if on[17] {
                let start = usize::from(c.pair_off);
                let mut k = start;
                while k + 1 < m {
                    part.swap(k, k + 1);
                    k += 2;
                }
            } else {
                shuffle(&mut part, &mut rng);
            }
            seq.extend(part);
        }
        let mut perm = vec![0usize; n];
        for (new, &old) in seq.iter().enumerate() {
            perm[old] = new;
        }
        // Constraints: slots that must stay; the others keep their relative new order among the free places.
        let mut fixed = vec![false; n];
        if on[20] && n > 0 {
            fixed[0] = true;
            fixed[n - 1] = true;
        }
        if on[15] && n > 1 {
            let mut r = Rng::new(mix(seed, 0x5743));
            for (s, f) in fixed.iter_mut().enumerate() {
                let t = s as f64 / (n - 1) as f64;
                let strength = (c.s_from + (c.s_to - c.s_from) * t) / 100.0;
                if r.unit() >= strength {
                    *f = true;
                }
            }
        }
        if fixed.iter().any(|&f| f) {
            let mut movers: Vec<usize> = (0..n).filter(|&s| !fixed[s]).collect();
            movers.sort_by_key(|&s| perm[s]);
            let free: Vec<usize> = (0..n).filter(|&s| !fixed[s]).collect();
            for (k, &s) in movers.iter().enumerate() {
                perm[s] = free[k];
            }
            for (s, p) in perm.iter_mut().enumerate() {
                if fixed[s] {
                    *p = s;
                }
            }
        }
        perm
    }
}

impl Kernel for Scramble {
    fn growth(&self) -> Growth {
        Growth::Map
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let c = &self.c;
        let notes = &src.notes;
        if notes.is_empty() {
            return Ok(());
        }
        let unit = c.unit.max(1);
        let st = &src.stats;
        let s0 = st.min_start / unit * unit;
        let n_slots = (st.max_start - s0) / unit + 1;
        // An order takes a slot and a place for every slice of the span.
        if !crate::memory::room_for::<[Slot; 2]>(n_slots) {
            return Err(TransformError::no_room_for("slices"));
        }
        let n_slots = n_slots as usize;
        let slot_of = |n: &TNote| ((n.start - s0) / unit) as usize;
        let on = &c.on;
        // New start (and length) of each note.
        let mut new_start: Vec<u64> = notes.iter().map(|n| n.start).collect();
        let mut new_dur: Vec<u64> = notes.iter().map(|n| n.dur).collect();
        if on[7] || on[8] {
            // Note-level modes: chords' onsets, or every note's onset.
            let mut idx: Vec<usize> = (0..notes.len()).collect();
            idx.sort_by_key(|&i| (notes[i].start, notes[i].pitch, i));
            let mut rng = Rng::new(mix(c.seed, 0x0A5E7));
            if on[7] {
                let mut onsets: Vec<u64> = idx.iter().map(|&i| notes[i].start).collect();
                onsets.dedup();
                let mut to: Vec<usize> = (0..onsets.len()).collect();
                shuffle(&mut to, &mut rng);
                for &i in &idx {
                    let k = onsets.binary_search(&notes[i].start).unwrap_or(0);
                    new_start[i] = onsets[to[k]];
                }
            } else {
                let mut to: Vec<usize> = (0..idx.len()).collect();
                shuffle(&mut to, &mut rng);
                for (k, &i) in idx.iter().enumerate() {
                    new_start[i] = notes[idx[to[k]]].start;
                }
            }
        } else {
            // Who shares an order: a key, a Subchannel, a track, or all.
            let key = |n: &TNote| -> u64 {
                if on[4] {
                    u64::from(n.pitch) + 1
                } else if on[5] {
                    u64::from(n.sub) + 0x1000
                } else if !on[6] {
                    u64::from(n.track) + 0x10_0000
                } else {
                    0
                }
            };
            let mut keys: Vec<u64> =
                notes.iter().map(key).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
            keys.sort_unstable();
            for &k in &keys {
                let mut slots = vec![Slot::default(); n_slots];
                for n in notes.iter().filter(|n| key(n) == k) {
                    let s = &mut slots[slot_of(n)];
                    if s.count == 0 || n.start < s.first_start {
                        s.first_start = n.start;
                        s.first_key = Some(n.pitch);
                    }
                    if s.count == 0 || n.start >= s.last_start {
                        s.last_start = n.start;
                        s.last_key = Some(n.pitch);
                    }
                    s.count += 1;
                    s.vel_sum += u64::from(n.vel);
                }
                let perm = self.order(&slots, s0, mix(c.seed, k));
                for (i, n) in notes.iter().enumerate() {
                    if key(n) != k {
                        continue;
                    }
                    let old = slot_of(n);
                    let off = n.start - (s0 + old as u64 * unit);
                    let (mut o, d) = (off, n.dur);
                    if on[16] {
                        // n17: mirrored inside the slice.
                        o = unit.saturating_sub(off.saturating_add(d.min(unit)));
                    }
                    new_start[i] = s0.saturating_add((perm[old] as u64).saturating_mul(unit)).saturating_add(o);
                }
                // n20: the lane of where each slice came from.
                if on[19] {
                    let ch = notes.iter().find(|n| key(n) == k).map_or(0, |n| n.ch);
                    let track = notes.iter().find(|n| key(n) == k).map_or(0, |n| n.track);
                    for (old, &new) in perm.iter().enumerate() {
                        if slots[old].count == 0 {
                            continue;
                        }
                        let v = if n_slots > 1 { (127 * old / (n_slots - 1)) as i64 } else { 0 };
                        out.emit_event(track, Lane::Cc(c.cc), ch, i128::from(s0 + new as u64 * unit), v);
                    }
                }
            }
            // n15: every later output slice takes the rhythm of a motif.
            if on[14] {
                let pool = c.pool.max(1).min(n_slots);
                let mut by_slot: Vec<Vec<usize>> = vec![Vec::new(); n_slots];
                for (i, &s) in new_start.iter().enumerate() {
                    by_slot[((s - s0) / unit) as usize].push(i);
                }
                for v in &mut by_slot {
                    v.sort_by_key(|&i| (new_start[i], notes[i].pitch, i));
                }
                let motifs: Vec<Vec<u64>> = (0..pool)
                    .map(|s| {
                        let mut offs: Vec<u64> =
                            by_slot[s].iter().map(|&i| new_start[i] - (s0 + s as u64 * unit)).collect();
                        offs.dedup();
                        offs
                    })
                    .collect();
                let mut rng = Rng::new(mix(c.seed, 0x3071F));
                for s in pool..n_slots {
                    let m = &motifs[rng.below(pool as u64) as usize];
                    if m.is_empty() {
                        continue;
                    }
                    for (k, &i) in by_slot[s].iter().enumerate() {
                        new_start[i] =
                            s0.saturating_add((s as u64).saturating_mul(unit)).saturating_add(m[k % m.len()]);
                    }
                }
            }
            // n19: notes kept inside their (new) slice.
            if on[18] {
                for (i, d) in new_dur.iter_mut().enumerate() {
                    let s = (new_start[i] - s0) / unit;
                    // Saturating: the last slice may end past the tick range (far-end notes).
                    let end = s0.saturating_add((s + 1).saturating_mul(unit));
                    *d = (*d).min(end - new_start[i]).max(1);
                }
            }
        }
        for (i, n) in notes.iter().enumerate() {
            let mut t = *n;
            t.start = new_start[i];
            t.dur = new_dur[i];
            if !out.emit(i128::from(t.start), i128::from(t.dur), i64::from(t.pitch), i64::from(t.vel), &t) {
                break;
            }
        }
        Ok(())
    }
}

fn scramble_build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let mut on = [false; N];
    for (k, f) in on.iter_mut().enumerate() {
        *f = p.flag(&format!("n{:02}", k + 1));
    }
    Ok(Box::new(Scramble {
        c: Cfg {
            on,
            unit: note_value(p.choice("unit"), p.ticks("unit.ticks"), b.ctx).max(1),
            seed: p.seed("seed"),
            meter: b.ctx.meter.clone(),
            rev_first: p.flag("n03.first"),
            rot: p.int("n04.by"),
            vel_down: p.flag("n10.down"),
            block11: p.int("n11.size").max(1) as usize,
            temp: p.float("n13.temp").max(0.1),
            pool: p.int("n15.pool").max(1) as usize,
            s_from: p.float("n16.from"),
            s_to: p.float("n16.to"),
            block17: p.int("n17.size").max(1) as usize,
            pair_off: p.flag("n18.offset"),
            cc: p.int("n20.cc").clamp(0, 119) as u8,
        },
    }))
}
