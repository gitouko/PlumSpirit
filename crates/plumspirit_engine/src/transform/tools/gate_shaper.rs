//! v1.4 Gate Shaper (P14-PORT parity S26 / S27, contract §014): the gate edits of Spiderweb's shapes, done natively on
//! the notes in scope — no shape, no second editor. Ported from Spiderweb 1.8.3 (© 2026 Kanade Tachibana, MIT;
//! `scripts/notes/{fillgaps,gateflip,trim,wrap,sustain, extend,subtract}.py`), each function the upstream rule exactly
//! on key rows: every note on one key together (as upstream: "every colour together", two notes on one key at once
//! clash in any MIDI player), or each track's key rows on their own ("Each track on its own").
//!
//! Functions, in this order (upstream's own order of these steps: the gate flip and trims before Sustain, Gate extend
//! after Sustain, Gate subtract last):
//! * n01 **Fill gaps** — close the empty space between the notes of a key row (the end moves on, the start moves back,
//!   or both meet halfway; notes starting on one tick of one key: the earlier / later track's stays, or all of them).
//!   `fillgaps.fill_gaps`.
//! * n02 **Gate-aware flip** — each run of a key row (notes whose gaps are no longer than the usual gap) mirrored
//!   inside itself, its first start and last end kept. `gateflip.mirrored_runs`.
//! * n03 **Run trim** — every run of touching notes keeps a share (or a fixed length) of itself from its start or its
//!   end; the note the cut falls on is cut there, the rest of the run goes. `trim.apply_trim`.
//! * n04 **Wrapped slices** — each key row (or run) cut into slices as if it were wrapped round a ball (Round) or cut
//!   evenly (Even); each slice moves to its own Subchannel. `wrap.upright`.
//! * n05 **Sustain** — notes of a row whose gaps are no longer than the hold gap make one group and are held to the
//!   group's last end (or a longest hold), never shortened. `sustain.sustained`.
//! * n06 **Gate extend** — each note ends later by a share of its length, of the average length, or ticks; never into
//!   the next note on its key. `extend.extended`.
//! * n08 **Channel per strip** — on each key, a track coming back after at least `gap` notes of other tracks is its
//!   next strip; strips are lined up key by key and each moves to Subchannels of its own (`strips.py`).
//! * n07 **Gate subtract** — the ends earlier and / or the starts later (optionally only where notes touch); never
//!   under one tick; both sides wanting more than the note has are cut by the same share. `subtract.subtracted`.
//!
//! Notes keep their key, velocity (n02 can keep velocities in place), channel and every flag. Per-note graphs (Graph
//! Controls) vary each amount per note; the row rules see the notes of one graph level together.

use super::super::param::*;
use super::super::registry::{BuildCtx, Family, FunctionSpec, ToolDef, ToolSpec};
use super::super::{Growth, Kernel, Output, Source, TNote, TransformError};
use super::boxed;
use crate::transform::shared::fast_hash::FastMap;

pub const GATE_SHAPER: ToolDef = ToolDef { id: "gate_shaper", spec, build };

pub fn functions() -> Vec<FunctionSpec> {
    let f = |id, name, order| FunctionSpec { id, name, order };
    vec![
        f("n01", "Fill gaps", 110),
        f("n02", "Gate-aware flip", 120),
        f("n03", "Run trim", 130),
        f("n04", "Wrapped slices", 140),
        f("n05", "Sustain", 150),
        f("n06", "Gate extend", 160),
        f("n07", "Gate subtract", 170),
        f("n08", "Channel per strip", 180),
        f("n09", "Fold Subchannels", 190),
        f("n10", "Gate range", 200),
        f("n11", "Gate-sensitive merge", 210),
        f("n12", "Mould (cut by notes)", 220),
    ]
}

const WAYS: &[&str] = &["The end moves on (right)", "The start moves back (left)", "Both meet in the middle"];
const SAME: &[&str] = &["The earlier track's note stays", "The later track's note stays", "Keep them all"];
const TRIM_BY: &[&str] = &["Share of the run", "Fixed length"];
const TRIM_SIDE: &[&str] = &["From the run's start", "From the run's end"];
const WRAP_ROWS: &[&str] = &["Each whole key row", "Each run of touching notes"];
const FOLD_HOW: &[&str] = &["In a row", "Looping"];
const HOLD: &[&str] = &["Worked out from the notes", "Typed"];
const EXTEND_UNIT: &[&str] = &["% of each note's length", "% of the average length", "Ticks"];
const SUB_UNIT: &[&str] = &["Ticks", "% of each note's length"];

/// Most slices (upstream's guard is 100,000; a slice per tick of a 4096-slice row is already a dense chop).
const MOST_SLICES: i64 = 4096;
/// Subchannels a slice moves through at most.
const MOST_SUBS: i64 = 4096;
const BIG: i64 = 1_000_000_000_000;

const HELP: &[(&str, &str)] = &[
    (
        "per_track",
        "Off: every note on one key is one row, whatever its track (as Spiderweb). On: each track's key rows are worked on alone.",
    ),
    ("n01", "Closes the empty space between the notes on each key, so the row plays without rests."),
    (
        "n01.way",
        "Which side moves: a note's end on to the next note's start, a note's start back to the end before it, or both halfway (an odd gap gives the earlier note the extra tick).",
    ),
    (
        "n01.same",
        "Notes starting on one tick of one key: the one of the lower track (then channel, Subchannel) stays, the higher one stays, or all stay (overlaps then stay uncut).",
    ),
    (
        "n02",
        "Mirrors each run of every key row inside itself (gates, velocities and all), keeping where the run starts and ends.",
    ),
    (
        "n02.vel",
        "On: each place keeps its velocity (only the gates are mirrored). Off: notes take their velocities with them.",
    ),
    ("n03", "Cuts every run of touching notes on a key down to a share of itself; the notes inside stay as they are."),
    ("n03.by", "Keep a share of each run, or a fixed length (a shorter run stays whole)."),
    ("n03.keep", "How much of each run stays, in percent."),
    ("n03.ticks", "How long each run stays, in ticks."),
    ("n03.side", "Counted from the run's start (its end is cut away) or from its end (its start is cut away)."),
    (
        "n04",
        "Cuts each key row into slices as if it were wrapped round a ball, and moves each slice to its own Subchannel.",
    ),
    ("n04.slices", "How many slices each row is cut into."),
    (
        "n04.round",
        "100 %: Round (thin slices at the ends, wide in the middle, like stripes on a ball); 0 %: Even (equal widths).",
    ),
    ("n04.rows", "Cut each key row from its first start to its last end, or each run of touching notes on its own."),
    (
        "n04.colors",
        "Slice k goes to the note's Subchannel + (k mod this), so this many Subchannels repeat across the slices.",
    ),
    ("n04.reverse", "Counts the slices from each row's end, so the first Subchannel is on the right."),
    (
        "n05",
        "Holds the notes of each key row on to the end of their group (good for lagging out MIDI players); holes longer than the hold gap stay.",
    ),
    ("n05.gap", "Worked out: the most common gap between notes on a key plus half of it. Typed: the ticks below."),
    ("n05.ticks", "Gaps no longer than this many ticks join the notes into one held group."),
    ("n05.most_on", "Limits how long a held note may become (it is never shortened)."),
    ("n05.most", "The longest a held note becomes, in ticks."),
    (
        "n06",
        "Every note ends a little later, so it runs over into what follows, but never into the next note on its key.",
    ),
    (
        "n06.unit",
        "The amount is a percent of each note's own length, a percent of the average note length (every note the same), or ticks.",
    ),
    ("n06.pct", "How much longer, in percent of the length chosen above."),
    ("n06.ticks", "How much longer, in ticks."),
    ("n06.plus", "Ticks added on top of the percent (for example 50 % + 10 ticks)."),
    (
        "n07",
        "Ends notes earlier and / or starts them later so a gap shows between notes that touched; a note never gets shorter than one tick.",
    ),
    ("n07.end", "Takes ticks off each note's end."),
    ("n07.end_unit", "The end amount in ticks or in percent of each note's length."),
    ("n07.end_ticks", "How many ticks come off each note's end."),
    ("n07.end_pct", "How much comes off each note's end, in percent of its length."),
    ("n07.end_touch", "Only notes the next note on their key starts on or before the end of."),
    ("n07.start", "Takes ticks off each note's start."),
    ("n07.start_unit", "The start amount in ticks or in percent of each note's length."),
    ("n07.start_ticks", "How many ticks come off each note's start."),
    ("n07.start_pct", "How much comes off each note's start, in percent of its length."),
    (
        "n08",
        "For a pasted song whose tracks come back in strips: each strip of a track moves to Subchannels of its own, so each can be edited alone (a guess: check the result).",
    ),
    (
        "n08.gap",
        "A track coming back on a key after at least this many notes of other tracks there starts its next strip.",
    ),
    (
        "n09",
        "Folds many Subchannels of each track down to fewer (Spiderweb's Fold tracks): neighboring stripes become one wide band, or the colors repeat. Turn on Remove Note Overlaps to fix notes that now meet on one key.",
    ),
    ("n09.count", "How many Subchannels each track's notes use afterwards (its first ones, in order)."),
    (
        "n09.how",
        "In a row: Subchannels 1 … g become the first, g + 1 … 2g the second. Looping: Subchannel k becomes k mod the count (1, n + 1, 2n + 1 … the first).",
    ),
    ("n09.even", "In a row with groups as even as can be (otherwise each group is full and the last one short)."),
    (
        "n12",
        "The first group's notes (the lowest track, or Subchannel) are walls: on each key, the other notes keep only their parts between two walls — or only the parts outside — each note trimmed at the walls (Spiderweb's Cut with this shape).",
    ),
    ("n12.by", "What makes a group: each track, or each Subchannel of a track."),
    ("n12.keep", "The parts between the walls (inside), or the parts outside them."),
    ("n12.cutter", "The walls stay; off: only the cut notes are left."),
    (
        "n11",
        "Two or more groups of notes become one: each key row of the group that moves slides in time until it meets the other groups' notes on that key, gate end to next start (Spiderweb's Gate sensitive merge).",
    ),
    ("n11.by", "What makes a group: each track, or each Subchannel of a track."),
    (
        "n11.way",
        "To the right: the group that sits earliest slides right onto the others; to the left: the latest slides left; Up: the group with the lowest note is cut where notes start or end and each piece slides up until it sits under the others; Down: the highest slides down.",
    ),
    (
        "n11.rest",
        "Key rows the other groups have no note on slide by the smallest slide another row made; off: they stay.",
    ),
    (
        "n10",
        "Each key's touching notes become back-to-back notes whose gate goes from the first to the second across the notes, every whole-tick gate an equal share of the graph (Spiderweb's spam gate Range).",
    ),
    ("n10.gate", "The gate at the start of the range, in beats."),
    ("n10.to", "The gate at the end of the range, in beats."),
    (
        "n10.graph",
        "x: across the notes (0 = the start of the range, 1 = its end); y: 0 = the first gate, 1 = the second.",
    ),
    (
        "n10.dir",
        "In time (every key cut at the same places), by keys from the lowest up, or from the highest down (each key its own gate).",
    ),
    ("n10.halves", "The gate only halves or doubles from the first one, never past the second."),
    ("n10.fit", "Each run's first note starts and its last note ends right at the run's edges."),
    (
        "n10.exact",
        "Exact ends: the gates share the length out exactly (the last note kept or dropped, the ticks over or short shared out as one tick on notes spread along); by keys it fits each run's ends.",
    ),
    (
        "n10.rows",
        "In time: the whole graph over each run by itself (one too short for any note gets one note of the first gate) instead of one grid for every key.",
    ),
    (
        "n10.join",
        "With Each run by itself: the graph runs over each key's runs together, from its first start to its last end, gaps included.",
    ),
    (
        "n09.keep",
        "Each MIDI channel's Subchannels fold among themselves, the count shared between the channels by how many each had (at least one), so no note changes its MIDI channel.",
    ),
    ("n07.start_touch", "Only notes the note before on their key ends on or after the start of."),
];

fn spec() -> ToolSpec {
    let mut p = vec![
        flag("per_track", "Each track on its own", false),
        flag("n01", "Fill gaps", false),
        choice("n01.way", "Way", WAYS, 0),
        choice("n01.same", "Notes starting together", SAME, 0),
        flag("n02", "Gate-aware flip", false),
        flag("n02.vel", "Velocities stay in place", false),
        flag("n03", "Run trim", false),
        choice("n03.by", "Keep", TRIM_BY, 0),
        float("n03.keep", "Share kept", 0.0, 100.0, 50.0, "%"),
        int("n03.ticks", "Length kept (ticks)", 1, 1_000_000_000, 240),
        choice("n03.side", "Counted", TRIM_SIDE, 0),
        flag("n04", "Wrapped slices", false),
        int("n04.slices", "Slices", 2, MOST_SLICES, 8),
        float("n04.round", "Round", 0.0, 100.0, 100.0, "%"),
        choice("n04.rows", "Rows", WRAP_ROWS, 0),
        int("n04.colors", "Subchannels used", 1, MOST_SUBS, 8),
        flag("n04.reverse", "Count from the end", false),
        flag("n05", "Sustain", false),
        choice("n05.gap", "Hold gap", HOLD, 0),
        int("n05.ticks", "Hold gap (ticks)", 0, 1_000_000_000, 120),
        flag("n05.most_on", "Longest hold", false),
        int("n05.most", "Longest hold (ticks)", 1, 1_000_000_000, 1920),
        flag("n06", "Gate extend", false),
        choice("n06.unit", "Amount in", EXTEND_UNIT, 0),
        float("n06.pct", "Longer by", 0.0, 10_000.0, 50.0, "%"),
        int("n06.ticks", "Longer by (ticks)", 0, 1_000_000_000, 60),
        int("n06.plus", "Plus (ticks)", 0, 1_000_000_000, 0),
        flag("n07", "Gate subtract", false),
        flag("n07.end", "Note ends", true),
        choice("n07.end_unit", "End amount in", SUB_UNIT, 0),
        int("n07.end_ticks", "End off (ticks)", 0, 1_000_000_000, 10),
        float("n07.end_pct", "End off", 0.0, 100.0, 10.0, "%"),
        flag("n07.end_touch", "Only notes that touch the next", false),
        flag("n07.start", "Note starts", false),
        choice("n07.start_unit", "Start amount in", SUB_UNIT, 0),
        int("n07.start_ticks", "Start off (ticks)", 0, 1_000_000_000, 10),
        float("n07.start_pct", "Start off", 0.0, 100.0, 10.0, "%"),
        flag("n07.start_touch", "Only notes the one before touches", false),
        flag("n08", "Channel per strip", false),
        int("n08.gap", "Notes of other tracks between", 1, 1000, 1),
        flag("n09", "Fold Subchannels", false),
        int("n09.count", "Subchannels after", 1, MOST_SUBS, 4),
        choice("n09.how", "Fold", FOLD_HOW, 0),
        flag("n09.even", "Even groups", false),
        flag("n09.keep", "Keep MIDI channels", false),
        // v1.4 n10 (parity S07): Spiderweb 1.8.3's spam gate Range.
        flag("n10", "Gate range", false),
        float("n10.gate", "First gate (beats)", 0.001, 64.0, 0.0625, ""),
        float("n10.to", "Second gate (beats)", 0.001, 64.0, 0.25, ""),
        curve("n10.graph", "From the first gate to the second", Curve::new(vec![(0.0, 0.0), (1.0, 1.0)])),
        choice("n10.dir", "Across", RANGE_DIRS, 0),
        flag("n10.halves", "Steps (only halves or doubles)", false),
        flag("n10.fit", "Fit each run's ends", false),
        flag("n10.exact", "Exact ends", false),
        flag("n10.rows", "Each run by itself", false),
        flag("n10.join", "Each key's runs together", false),
        // v1.4 n11 (parity S30): Spiderweb 1.8.3's Gate sensitive merge.
        flag("n11", "Gate-sensitive merge", false),
        choice("n11.by", "Groups", MERGE_BY, 0),
        choice("n11.way", "Merge", MERGE_WAYS, 0),
        flag("n11.rest", "Rows with nothing to meet slide too", true),
        // v1.4 n12 (parity S31): Spiderweb 1.8.3's Cut with this shape.
        flag("n12", "Mould (cut by notes)", false),
        choice("n12.by", "Groups", MERGE_BY, 0),
        choice("n12.keep", "Keep", MOULD_KEEP, 0),
        flag("n12.cutter", "Keep the cutter's notes", true),
    ];
    with_help(&mut p, HELP);
    ToolSpec {
        id: "gate_shaper",
        name: "Gate Shaper",
        family: Family::Editor,
        summary: "Spiderweb's gate edits on the notes in scope, key row by key row: fill gaps, gate-aware flip, run trim, wrapped slices, sustain, gate extend and gate subtract.",
        params: p,
        advanced: Vec::new(),
        functions: functions(),
        needs_selection: false,
        context: false,
    }
}

/// One side of Gate subtract.
#[derive(Clone, Copy, Debug)]
struct Side {
    pct: bool,
    ticks: i64,
    share: f64,
    touch: bool,
}

#[derive(Clone, Debug)]
struct Settings {
    per_track: bool,
    on: [bool; 13],
    /// n12: groups by Subchannel, keep outside, keep the cutter.
    mould: (bool, bool, bool),
    /// n11: groups by Subchannel, merge to the left, leftover rows slide.
    merge: (bool, bool, bool),
    /// n11 up / down (v1.4 P45): Some(up) and the top key.
    merge_ud: Option<(bool, i64)>,
    /// n10: first and second gate (ticks), graph, by keys (down), halves, fit.
    range: Option<GateRange>,
    /// n09: Subchannels after, looping, even groups, keep MIDI channels.
    fold: (usize, bool, bool, bool),
    way: usize,
    same: usize,
    keep_vel_places: bool,
    trim_fixed: bool,
    trim_keep: f64,
    trim_ticks: i64,
    trim_right: bool,
    slices: i64,
    round: f64,
    wrap_runs: bool,
    colors: i64,
    wrap_reverse: bool,
    hold: Option<i64>,
    most: Option<i64>,
    ext_unit: usize,
    ext_pct: f64,
    ext_ticks: i64,
    ext_plus: i64,
    sub_end: Option<Side>,
    sub_start: Option<Side>,
    strip_gap: i64,
}

fn build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let mut on = [false; 13];
    for (k, o) in on.iter_mut().enumerate().skip(1) {
        *o = p.flag(&format!("n{k:02}"));
    }
    let side = |pre: &str| -> Option<Side> {
        p.flag(&format!("n07.{pre}")).then(|| Side {
            pct: p.choice(&format!("n07.{pre}_unit")) == 1,
            ticks: p.int(&format!("n07.{pre}_ticks")).max(0),
            share: p.float(&format!("n07.{pre}_pct")).clamp(0.0, 100.0),
            touch: p.flag(&format!("n07.{pre}_touch")),
        })
    };
    boxed(GateShaper {
        p: Settings {
            per_track: p.flag("per_track"),
            on,
            way: p.choice("n01.way"),
            same: p.choice("n01.same"),
            keep_vel_places: p.flag("n02.vel"),
            trim_fixed: p.choice("n03.by") == 1,
            trim_keep: p.float("n03.keep").clamp(0.0, 100.0),
            trim_ticks: p.int("n03.ticks").max(1),
            trim_right: p.choice("n03.side") == 1,
            slices: p.int("n04.slices").clamp(2, MOST_SLICES),
            round: p.float("n04.round").clamp(0.0, 100.0),
            wrap_runs: p.choice("n04.rows") == 1,
            colors: p.int("n04.colors").clamp(1, MOST_SUBS),
            wrap_reverse: p.flag("n04.reverse"),
            hold: (p.choice("n05.gap") == 1).then(|| p.int("n05.ticks").max(0)),
            most: p.flag("n05.most_on").then(|| p.int("n05.most").max(1)),
            ext_unit: p.choice("n06.unit"),
            ext_pct: p.float("n06.pct").max(0.0),
            ext_ticks: p.int("n06.ticks").max(0),
            ext_plus: p.int("n06.plus").max(0),
            sub_end: side("end"),
            sub_start: side("start"),
            strip_gap: p.int("n08.gap").clamp(1, 1000),
            fold: (
                p.int("n09.count").clamp(1, MOST_SUBS) as usize,
                p.choice("n09.how") == 1,
                p.flag("n09.even"),
                p.flag("n09.keep"),
            ),
            mould: (p.choice("n12.by") == 1, p.choice("n12.keep") == 1, p.flag("n12.cutter")),
            merge: (p.choice("n11.by") == 1, p.choice("n11.way") == 1, p.flag("n11.rest")),
            merge_ud: match p.choice("n11.way") {
                2 => Some((true, b.ctx.keys.keys() as i64 - 1)),
                3 => Some((false, b.ctx.keys.keys() as i64 - 1)),
                _ => None,
            },
            range: on[10].then(|| {
                let q = b.ctx.ppq.max(1) as f64;
                let curve = p.curve("n10.graph");
                let graph: Vec<[f64; 2]> = (0..=RANGE_SAMPLES)
                    .map(|i| {
                        let u = i as f64 / RANGE_SAMPLES as f64;
                        [u, curve.eval(u).clamp(0.0, 1.0)]
                    })
                    .collect();
                let mut graph = graph;
                let dir = p.choice("n10.dir");
                if dir == 2 {
                    graph = graph.iter().rev().map(|g| [1.0 - g[0], g[1]]).collect();
                }
                GateRange {
                    a: ((p.float("n10.gate") * q + 0.5).floor() as i64).max(1),
                    b: ((p.float("n10.to") * q + 0.5).floor() as i64).max(1),
                    graph,
                    keys: dir != 0,
                    halves: p.flag("n10.halves"),
                    fit: p.flag("n10.fit"),
                    exact: p.flag("n10.exact") && !p.flag("n10.fit"),
                    rows: p.flag("n10.rows") && dir == 0,
                    join: p.flag("n10.join"),
                    span: b.stats.max_end.saturating_sub(b.stats.min_start),
                }
            }),
        },
    })
}

/// A note as the pipeline changes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct W {
    s: i64,
    e: i64,
    /// The key row (track × 256 + key with "Each track on its own").
    k: i64,
    /// Tie order of notes starting together (track, channel, Subchannel).
    tie: u64,
    vel: i64,
    sub: u32,
    /// Index into the source notes.
    i: usize,
}

/// Indices of `v` by key row, then start, then their place in `v` (stable).
fn by_row(v: &[W]) -> Vec<usize> {
    let mut o: Vec<usize> = (0..v.len()).collect();
    o.sort_by_key(|&i| (v[i].k, v[i].s, i));
    o
}

/// Per place in `o` (by_row order): the gap to everything before it on its
/// row (−1 for a row's first note). `sustain.row_order`.
fn row_gaps(v: &[W], o: &[usize]) -> Vec<i64> {
    let mut gaps = vec![-1; o.len()];
    let mut ran = i64::MIN;
    for (j, &i) in o.iter().enumerate() {
        if j > 0 && v[o[j - 1]].k == v[i].k {
            gaps[j] = (v[i].s - ran).max(0);
            ran = ran.max(v[i].e);
        } else {
            ran = v[i].e;
        }
    }
    gaps
}

/// The usual gap: the most common gap (the smallest of equally common ones),
/// plus half of it (at least one tick). `sustain.gap_of`.
fn gap_of(gaps: impl Iterator<Item = i64>) -> i64 {
    let mut count: std::collections::BTreeMap<i64, usize> = Default::default();
    for g in gaps.filter(|g| *g >= 0) {
        *count.entry(g).or_default() += 1;
    }
    let Some(best) = count.values().copied().max() else {
        return 1;
    };
    let most = count.iter().find(|(_, c)| **c == best).map(|(g, _)| *g).unwrap_or(0);
    most + (most / 2).max(1)
}

/// n01 `fillgaps.fill_gaps`.
fn fill_gaps(v: &mut Vec<W>, way: usize, same: usize) {
    if v.len() < 2 {
        return;
    }
    let mut o: Vec<usize> = (0..v.len()).collect();
    o.sort_by_key(|&i| (v[i].k, v[i].s, v[i].tie, i));
    let at = |j: usize, o: &[usize], v: &[W]| (v[o[j]].k, v[o[j]].s);
    if same != 2 {
        let keep: Vec<usize> = (0..o.len())
            .filter(|&j| {
                if same == 0 {
                    j == 0 || at(j - 1, &o, v) != at(j, &o, v)
                } else {
                    j + 1 == o.len() || at(j + 1, &o, v) != at(j, &o, v)
                }
            })
            .map(|j| o[j])
            .collect();
        o = keep;
    }
    let n = o.len();
    let k: Vec<i64> = o.iter().map(|&i| v[i].k).collect();
    let mut s: Vec<i64> = o.iter().map(|&i| v[i].s).collect();
    let mut e: Vec<i64> = o.iter().map(|&i| v[i].e).collect();
    // Groups: notes starting on one tick of one key.
    let mut g = vec![0usize; n];
    let (mut gk, mut gs) = (Vec::new(), Vec::new());
    for j in 0..n {
        if j == 0 || k[j] != k[j - 1] || s[j] != s[j - 1] {
            gk.push(k[j]);
            gs.push(s[j]);
        }
        g[j] = gk.len() - 1;
    }
    let ng = gk.len();
    let same_key_next = |x: usize| x + 1 < ng && gk[x + 1] == gk[x];
    let nxt: Vec<i64> = (0..ng).map(|x| if same_key_next(x) { gs[x + 1] } else { -1 }).collect();
    let group_max = |e: &[i64]| {
        let mut m = vec![-1i64; ng];
        for j in 0..n {
            m[g[j]] = m[g[j]].max(e[j]);
        }
        m
    };
    // The latest end on the key before each group (−1: the first on its key).
    let before_of = |m: &[i64]| {
        let mut run = vec![0i64; ng];
        let mut before = vec![-1i64; ng];
        for x in 0..ng {
            let on = x > 0 && gk[x] == gk[x - 1];
            run[x] = if on { run[x - 1].max(m[x]) } else { m[x] };
            if on {
                before[x] = run[x - 1];
            }
        }
        before
    };
    if same != 2 {
        let before = before_of(&group_max(&e));
        for j in 0..n {
            let b = before[g[j]];
            if b > s[j] && e[j] < b {
                e[j] = b;
            }
            let to = nxt[g[j]];
            if to >= 0 && e[j] > to {
                e[j] = to;
            }
        }
    }
    let prev = before_of(&group_max(&e));
    let gap: Vec<bool> = (0..ng).map(|x| prev[x] >= 0 && prev[x] < gs[x]).collect();
    match way {
        0 => {
            for j in 0..n {
                let to = nxt[g[j]];
                if to >= 0 && e[j] < to {
                    e[j] = to;
                }
            }
        }
        1 => {
            for j in 0..n {
                if gap[g[j]] {
                    s[j] = prev[g[j]];
                }
            }
        }
        _ => {
            let mid: Vec<i64> = (0..ng).map(|x| prev[x] + (gs[x] - prev[x] + 1).div_euclid(2)).collect();
            for j in 0..n {
                let x = g[j];
                if gap[x] {
                    s[j] = mid[x];
                }
                if x + 1 < ng && gap[x + 1] && e[j] < mid[x + 1] {
                    e[j] = mid[x + 1];
                }
            }
        }
    }
    let mut out: Vec<(usize, W)> = o.iter().enumerate().map(|(j, &i)| (i, W { s: s[j], e: e[j], ..v[i] })).collect();
    out.sort_by_key(|(i, _)| *i);
    *v = out.into_iter().map(|(_, w)| w).collect();
}

/// n02 `gateflip.mirrored_runs`.
fn gate_flip(v: &mut [W], keep_vel_places: bool) {
    if v.len() < 2 {
        return;
    }
    let o = by_row(v);
    let gaps = row_gaps(v, &o);
    let n = o.len();
    let dup: Vec<bool> = (0..n)
        .map(|j| {
            j > 0 && {
                let (a, b) = (&v[o[j]], &v[o[j - 1]]);
                (a.s, a.e, a.k) == (b.s, b.e, b.k)
            }
        })
        .collect();
    let usual = gap_of((0..n).filter(|&j| !dup[j]).map(|j| gaps[j]));
    let new: Vec<bool> = (0..n).map(|j| (gaps[j] < 0 || gaps[j] > usual) && (!dup[j] || gaps[j] < 0)).collect();
    let a: Vec<W> = o.iter().map(|&i| v[i]).collect();
    let mut j = 0;
    while j < n {
        let mut last = j;
        while last + 1 < n && !new[last + 1] {
            last += 1;
        }
        let lo = a[j..=last].iter().map(|w| w.s).min().unwrap_or(0);
        let hi = a[j..=last].iter().map(|w| w.e).max().unwrap_or(0);
        for x in j..=last {
            let w = &mut v[o[x]];
            w.s = lo + hi - a[x].e;
            w.e = lo + hi - a[x].s;
            if keep_vel_places {
                w.vel = a[j + last - x].vel;
            }
        }
        j = last + 1;
    }
}

/// Runs of notes touching or overlapping on a key (`trim.runs`): (the order
/// by key, start, end; each note's run; each run's first start and last end).
fn touch_runs(v: &[W]) -> (Vec<usize>, Vec<usize>, Vec<i64>, Vec<i64>) {
    let mut o: Vec<usize> = (0..v.len()).collect();
    o.sort_by_key(|&i| (v[i].k, v[i].s, v[i].e, i));
    let (mut run, mut lo, mut hi) = (Vec::with_capacity(o.len()), Vec::new(), Vec::new());
    let mut reach = i64::MIN;
    for (j, &i) in o.iter().enumerate() {
        let w = &v[i];
        let fresh = j == 0 || v[o[j - 1]].k != w.k || w.s > reach;
        if fresh {
            lo.push(w.s);
            hi.push(w.e);
            reach = w.e;
        } else {
            reach = reach.max(w.e);
            let r = hi.len() - 1;
            hi[r] = hi[r].max(w.e);
        }
        run.push(lo.len() - 1);
    }
    (o, run, lo, hi)
}

/// n03 `trim.apply_trim`.
fn run_trim(v: &mut Vec<W>, p: &Settings) {
    if v.is_empty() {
        return;
    }
    let (o, run, lo, hi) = touch_runs(v);
    let keep: Vec<i64> = lo
        .iter()
        .zip(&hi)
        .map(|(&a, &b)| {
            if p.trim_fixed {
                (b - a).min(p.trim_ticks.max(1))
            } else {
                ((b - a) as f64 * (p.trim_keep / 100.0) + 0.5 + 1e-9).floor() as i64
            }
        })
        .collect();
    let mut out = Vec::with_capacity(v.len());
    for (j, &i) in o.iter().enumerate() {
        let mut w = v[i];
        let r = run[j];
        if p.trim_right {
            let cut = hi[r] - keep[r];
            if w.e > cut {
                w.s = w.s.max(cut);
                out.push((i, w));
            }
        } else {
            let cut = lo[r] + keep[r];
            if w.s < cut {
                w.e = w.e.min(cut);
                out.push((i, w));
            }
        }
    }
    out.sort_by_key(|(i, _)| *i);
    *v = out.into_iter().map(|(_, w)| w).collect();
}

/// The cuts' shares of a row, f(1) … f(n − 1), rising (`wrap.shares`).
fn shares(n: i64, round: f64) -> Vec<f64> {
    let r = round / 100.0;
    (1..n)
        .map(|k| {
            let x =
                r * (1.0 - (std::f64::consts::PI * k as f64 / n as f64).cos()) / 2.0 + (1.0 - r) * k as f64 / n as f64;
            (x * 1e12).round() / 1e12
        })
        .collect()
}

/// n04 `wrap.upright` (angle 0; Count from the end = angle 180).
fn wrap(v: &mut Vec<W>, p: &Settings) {
    if v.is_empty() {
        return;
    }
    let n = p.slices;
    let f = shares(n, p.round);
    // Rows: each key row whole, or each run of touching notes.
    let (o, row, lo, hi) = if p.wrap_runs {
        touch_runs(v)
    } else {
        let mut o: Vec<usize> = (0..v.len()).collect();
        o.sort_by_key(|&i| (v[i].k, v[i].s, i));
        let (mut row, mut lo, mut hi) = (Vec::with_capacity(o.len()), Vec::new(), Vec::new());
        for (j, &i) in o.iter().enumerate() {
            if j == 0 || v[o[j - 1]].k != v[i].k {
                lo.push(v[i].s);
                hi.push(v[i].e);
            }
            let r = lo.len() - 1;
            lo[r] = lo[r].min(v[i].s);
            hi[r] = hi[r].max(v[i].e);
            row.push(r);
        }
        (o, row, lo, hi)
    };
    let mut out = Vec::with_capacity(v.len());
    for (j, &i) in o.iter().enumerate() {
        let w = v[i];
        let (base, span) = (lo[row[j]], (hi[row[j]] - lo[row[j]]) as f64);
        let cut = |m: i64| base + (span * f[m as usize] + 0.5).floor() as i64;
        // How many cuts lie at or before tick t (cuts rise with m).
        let cuts_by = |t: i64| {
            let (mut a, mut b) = (0i64, n - 1);
            while a < b {
                let m = (a + b) / 2;
                if cut(m) <= t { a = m + 1 } else { b = m }
            }
            a
        };
        let (ka, kb) = (cuts_by(w.s), cuts_by(w.e - 1));
        for k in ka..=kb {
            let s = if k == ka { w.s } else { cut(k - 1) };
            let e = if k == kb { w.e } else { cut(k) };
            if e > s {
                let slice = if p.wrap_reverse { n - 1 - k } else { k };
                let sub = (i64::from(w.sub) + slice % p.colors) % MOST_SUBS;
                out.push((i, k, W { s, e, sub: sub as u32, ..w }));
            }
        }
    }
    out.sort_by_key(|(i, k, _)| (*i, *k));
    *v = out.into_iter().map(|(_, _, w)| w).collect();
}

/// n05 `sustain.sustained`.
fn sustain(v: &mut [W], p: &Settings) {
    if v.len() < 2 {
        return;
    }
    let o = by_row(v);
    let gaps = row_gaps(v, &o);
    let hold = p.hold.unwrap_or_else(|| gap_of(gaps.iter().copied()));
    let n = o.len();
    let mut j = 0;
    while j < n {
        let mut last = j;
        while last + 1 < n && !(gaps[last + 1] < 0 || gaps[last + 1] > hold) {
            last += 1;
        }
        let end = o[j..=last].iter().map(|&i| v[i].e).max().unwrap_or(0);
        for &i in &o[j..=last] {
            let w = &mut v[i];
            let to = match p.most {
                Some(m) => w.e.max(end.min(w.s.saturating_add(m.max(1)))),
                None => end,
            };
            w.e = to;
        }
        j = last + 1;
    }
}

/// Per note: the start of the next note on its key that starts later, or `i64::MAX` (`extend.next_starts`).
fn next_starts(v: &[W]) -> Vec<i64> {
    let o = by_row(v);
    let mut out = vec![i64::MAX; v.len()];
    // Walk each row backwards remembering the nearest later start.
    let mut j = o.len();
    while j > 0 {
        let mut a = j - 1;
        while a > 0 && v[o[a - 1]].k == v[o[j - 1]].k {
            a -= 1;
        }
        // Row o[a..j]: notes sharing a start see the first later start.
        let mut later = i64::MAX;
        let mut x = j;
        while x > a {
            let mut y = x - 1;
            while y > a && v[o[y - 1]].s == v[o[x - 1]].s {
                y -= 1;
            }
            for &i in &o[y..x] {
                out[i] = later;
            }
            later = v[o[y]].s;
            x = y;
        }
        j = a;
    }
    out
}

/// n06 `extend.extended`.
fn extend(v: &mut [W], p: &Settings) {
    if v.is_empty() {
        return;
    }
    let nxt = next_starts(v);
    let avg = v.iter().map(|w| (w.e - w.s) as f64).sum::<f64>() / v.len() as f64;
    for (w, &to) in v.iter_mut().zip(&nxt) {
        let len = (w.e - w.s) as f64;
        let add = match p.ext_unit {
            0 => (len * p.ext_pct / 100.0 + 0.5).floor() as i64 + p.ext_plus,
            1 => (avg * p.ext_pct / 100.0 + 0.5).floor() as i64 + p.ext_plus,
            _ => p.ext_ticks,
        };
        let want = w.e.saturating_add(add.max(0));
        w.e = want.min(w.e.max(to));
    }
}

/// n07 `subtract.subtracted`.
fn subtract(v: &mut [W], p: &Settings) {
    if v.is_empty() || (p.sub_end.is_none() && p.sub_start.is_none()) {
        return;
    }
    let o = by_row(v);
    let n = o.len();
    let mut touching = vec![false; v.len()];
    let mut touched = vec![false; v.len()];
    for j in 0..n.saturating_sub(1) {
        let (a, b) = (&v[o[j]], &v[o[j + 1]]);
        if a.k == b.k && b.s <= a.e {
            touching[o[j]] = true;
            touched[o[j + 1]] = true;
        }
    }
    let amount = |w: &W, side: &Option<Side>, takes: bool| -> i64 {
        match side {
            Some(sd) if !sd.touch || takes => {
                if sd.pct {
                    ((w.e - w.s) as f64 * sd.share / 100.0 + 0.5).floor() as i64
                } else {
                    sd.ticks
                }
            }
            _ => 0,
        }
    };
    for (i, w) in v.iter_mut().enumerate() {
        let mut ne = amount(w, &p.sub_end, touching[i]);
        let mut ns = amount(w, &p.sub_start, touched[i]);
        let room = (w.e - w.s - 1).max(0);
        let total = ne + ns;
        if total > room {
            ns = room * ns / total.max(1);
            ne = room - ns;
        }
        w.s += ns;
        w.e -= ne;
    }
}

/// Each note's piece of its track on its key (0, 1, 2 … in time order): a run of one track's notes coming back after at
/// least `gap` notes of other tracks on that key is its next piece (`strips.key_laps`).
fn key_laps(v: &[W], track: &[i64], gap: i64) -> Vec<i64> {
    let n = v.len();
    let mut o: Vec<usize> = (0..n).collect();
    o.sort_by_key(|&i| (v[i].k, v[i].s, track[i], i));
    // Runs of one track on a key (positions in `o`).
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for j in 0..n {
        let new = j == 0 || v[o[j]].k != v[o[j - 1]].k || track[o[j]] != track[o[j - 1]];
        if new {
            runs.push((j, j));
        } else {
            runs.last_mut().unwrap().1 = j;
        }
    }
    // The runs of each track on each key, in time order.
    let mut r: Vec<usize> = (0..runs.len()).collect();
    r.sort_by_key(|&x| (v[o[runs[x].0]].k, track[o[runs[x].0]], runs[x].0));
    let mut lap_of_run = vec![0i64; runs.len()];
    let mut lap = 0i64;
    for (y, &x) in r.iter().enumerate() {
        let same = y > 0 && {
            let p = r[y - 1];
            v[o[runs[p].0]].k == v[o[runs[x].0]].k && track[o[runs[p].0]] == track[o[runs[x].0]]
        };
        if !same {
            lap = 0;
        } else {
            let between = runs[x].0 as i64 - runs[r[y - 1]].1 as i64 - 1;
            if between >= gap {
                lap += 1;
            }
        }
        lap_of_run[x] = lap;
    }
    let mut out = vec![0i64; n];
    for (x, &(a, b)) in runs.iter().enumerate() {
        for &i in &o[a..=b] {
            out[i] = lap_of_run[x];
        }
    }
    out
}

/// Each note's strip of its track, 0 = the first (in the order they start): pieces are lined up key by key — while two
/// neighbouring keys have as many pieces of a track they keep its numbering; where the count changes each piece is
/// matched to the nearest one in time on the key below and the shift most of them agree on is carried up
/// (`strips.strip_laps`).
fn strip_laps(v: &[W], track: &[i64], gap: i64) -> Vec<i64> {
    let n = v.len();
    if n == 0 {
        return Vec::new();
    }
    let laps = key_laps(v, track, gap);
    // Pieces (track, key, lap): first start, last end.
    let mut ids: Vec<(i64, i64, i64)> = (0..n).map(|i| (track[i], v[i].k, laps[i])).collect();
    ids.sort_unstable();
    ids.dedup();
    let which: Vec<usize> = (0..n).map(|i| ids.binary_search(&(track[i], v[i].k, laps[i])).unwrap()).collect();
    let mut p0 = vec![i64::MAX; ids.len()];
    let mut p1 = vec![i64::MIN; ids.len()];
    for i in 0..n {
        p0[which[i]] = p0[which[i]].min(v[i].s);
        p1[which[i]] = p1[which[i]].max(v[i].e);
    }
    let mid: Vec<f64> = (0..ids.len()).map(|x| (p0[x] as f64 + p1[x] as f64) / 2.0).collect();
    let mut shift = vec![0i64; ids.len()];
    let mut prev: Option<(i64, i64, usize, usize, i64)> = None;
    let mut lo = 0;
    while lo < ids.len() {
        let (t, k) = (ids[lo].0, ids[lo].1);
        let mut hi = lo;
        while hi < ids.len() && ids[hi].0 == t && ids[hi].1 == k {
            hi += 1;
        }
        let mut s = 0i64;
        if let Some((pt, pk, plo, phi, ps)) = prev
            && pt == t
            && pk == k - 1
        {
            s = ps;
            if phi - plo != hi - lo {
                let m = &mid[plo..phi];
                let here = &mid[lo..hi];
                let j: Vec<usize> = here
                    .iter()
                    .map(|&h| {
                        if m.len() > 1 {
                            let x = m.partition_point(|&q| q < h).clamp(1, m.len() - 1);
                            if h - m[x - 1] <= m[x] - h { x - 1 } else { x }
                        } else {
                            0
                        }
                    })
                    .collect();
                let d: Vec<f64> = here.iter().zip(&j).map(|(&h, &x)| (h - m[x]).abs()).collect();
                let room: Vec<f64> = (0..here.len())
                    .map(|y| {
                        let a = if y + 1 < here.len() { here[y + 1] - here[y] } else { f64::INFINITY };
                        let b = if y > 0 { here[y] - here[y - 1] } else { f64::INFINITY };
                        a.min(b)
                    })
                    .collect();
                let mut ok: Vec<bool> = (0..here.len()).map(|y| d[y] < room[y] / 2.0).collect();
                if !ok.iter().any(|&b| b) {
                    let best = d.iter().copied().fold(f64::INFINITY, f64::min);
                    ok = d.iter().map(|&x| x == best).collect();
                }
                let mut votes: std::collections::BTreeMap<i64, usize> = Default::default();
                for y in 0..here.len() {
                    if ok[y] {
                        *votes.entry(ids[plo + j[y]].2 + s - ids[lo + y].2).or_default() += 1;
                    }
                }
                if let Some(top) = votes.values().copied().max() {
                    s = *votes.iter().find(|(_, c)| **c == top).unwrap().0;
                }
            }
        }
        for x in lo..hi {
            shift[x] = s;
        }
        prev = Some((t, k, lo, hi, s));
        lo = hi;
    }
    // A track's strips numbered by their first start.
    let mut comp: Vec<(i64, i64)> = (0..ids.len()).map(|x| (ids[x].0, ids[x].2 + shift[x])).collect();
    let cw_of: Vec<(i64, i64)> = comp.clone();
    comp.sort_unstable();
    comp.dedup();
    let cw: Vec<usize> = cw_of.iter().map(|c| comp.binary_search(c).unwrap()).collect();
    let mut c0 = vec![i64::MAX; comp.len()];
    for x in 0..ids.len() {
        c0[cw[x]] = c0[cw[x]].min(p0[x]);
    }
    let mut order: Vec<usize> = (0..comp.len()).collect();
    order.sort_by_key(|&c| (comp[c].0, c0[c], comp[c].1));
    let mut rank = vec![0i64; comp.len()];
    let mut r = 0i64;
    for (y, &c) in order.iter().enumerate() {
        if y > 0 && comp[order[y - 1]].0 != comp[c].0 {
            r = 0;
        }
        rank[c] = r;
        r += 1;
    }
    (0..n).map(|i| rank[cw[which[i]]]).collect()
}

/// n08 `strips` (Channel per strip): each strip of a track gets Subchannels of its own — strip k moves to Subchannel +
/// k × `stride` (the notes' highest Subchannel + 1, so strips never share one).
fn channel_per_strip(v: &mut [W], gap: i64, tracks: &[i64]) {
    if v.is_empty() {
        return;
    }
    let laps = strip_laps(v, tracks, gap);
    let stride = i64::from(v.iter().map(|w| w.sub).max().unwrap_or(0)) + 1;
    for (w, k) in v.iter_mut().zip(laps) {
        w.sub = (i64::from(w.sub) + k * stride).clamp(0, MOST_SUBS - 1) as u32;
    }
}

/// n09 `fold.chunks`: `count` slots in order → each one's new place (fewer when the groups come out short).
fn chunks(count: usize, n: usize, looping: bool, even: bool) -> Vec<usize> {
    let n = n.clamp(1, count.max(1));
    (0..count)
        .map(|k| {
            if looping {
                k % n
            } else if even {
                k * n / count
            } else {
                k / count.div_ceil(n)
            }
        })
        .collect()
}

/// n09 `fold.shares` (named apart from the wrap's `shares`): `n` new slots shared between colors of `sizes` slots
/// (largest remainders), each at least one and at most its own count.
fn fold_shares(sizes: &[usize], n: usize) -> Vec<usize> {
    let total: usize = sizes.iter().sum();
    let n = n.max(sizes.len()).min(total);
    let mut got = vec![1usize; sizes.len()];
    let mut left = n.saturating_sub(sizes.len());
    while left > 0 {
        let mut best: Option<(usize, f64)> = None;
        for (j, &sz) in sizes.iter().enumerate() {
            if sz > got[j] {
                let want = sz as f64 * n as f64 / total as f64 - got[j] as f64;
                if best.is_none_or(|(_, b)| want > b) {
                    best = Some((j, want));
                }
            }
        }
        let Some((j, _)) = best else { break };
        got[j] += 1;
        left -= 1;
    }
    got
}

/// n09 `fold.fold_map` per track: the Subchannels its notes use (in order)
/// folded to `n`; `keep`: each MIDI channel's among themselves.
fn fold_subs(v: &mut [W], fold: (usize, bool, bool, bool)) {
    let (n, looping, even, keep) = fold;
    let mut map: FastMap<(u64, u32), u32> = Default::default();
    let mut by_track: std::collections::BTreeMap<u64, std::collections::BTreeMap<u32, u8>> = Default::default();
    for w in v.iter() {
        by_track.entry(w.tie >> 40).or_default().entry(w.sub).or_insert(((w.tie >> 32) & 0xff) as u8);
    }
    for (track, subs) in &by_track {
        let olds: Vec<(u32, u8)> = subs.iter().map(|(s, c)| (*s, *c)).collect();
        if !keep {
            for (k, j) in chunks(olds.len(), n, looping, even).into_iter().enumerate() {
                map.insert((*track, olds[k].0), olds[j].0);
            }
            continue;
        }
        let mut colors: Vec<u8> = olds.iter().map(|o| o.1).collect();
        colors.sort_unstable();
        colors.dedup();
        let sizes: Vec<usize> = colors.iter().map(|c| olds.iter().filter(|o| o.1 == *c).count()).collect();
        for (c, m) in colors.iter().zip(fold_shares(&sizes, n)) {
            let mine: Vec<u32> = olds.iter().filter(|o| o.1 == *c).map(|o| o.0).collect();
            for (k, j) in chunks(mine.len(), m, looping, even).into_iter().enumerate() {
                map.insert((*track, mine[k]), mine[j]);
            }
        }
    }
    for w in v.iter_mut() {
        if let Some(&to) = map.get(&(w.tie >> 40, w.sub)) {
            w.sub = to;
        }
    }
}

/// v1.4 n12: which parts stay.
const MOULD_KEEP: &[&str] = &["Inside (between the walls)", "Outside"];
/// A part of a cut note shorter than this share of the note is dropped (`mould.SHORT`).
const MOULD_SHORT: f64 = 0.25;

/// n12 (parity S31, Spiderweb 1.8.3 `mould.py` `mould_rows` / `mould_cut`): the first group's notes are walls; on each
/// key the gaps between two of them are the inside (Spiderweb also asks the cutter's outline; notes have none, so every
/// gap between walls counts). The other notes keep their parts inside (or outside), trimmed at the walls; a part
/// shorter than a quarter of its note is dropped. Rows without gaps: all outside.
fn mould(v: &mut Vec<W>, (by_sub, outside, keep_cutter): (bool, bool, bool)) {
    use std::collections::BTreeMap;
    let group = |w: &W| -> u64 { if by_sub { ((w.tie >> 40) << 32) | u64::from(w.sub) } else { w.tie >> 40 } };
    let Some(cutter) = v.iter().map(group).min() else {
        return;
    };
    if v.iter().all(|w| group(w) == cutter) {
        return;
    }
    let key = |w: &W| w.k.rem_euclid(256);
    // The inside gaps per key between the cutter's notes.
    let mut walls: BTreeMap<i64, Vec<(i64, i64)>> = BTreeMap::new();
    for w in v.iter().filter(|w| group(w) == cutter) {
        walls.entry(key(w)).or_default().push((w.s, w.e));
    }
    let mut gaps: BTreeMap<i64, Vec<(i64, i64)>> = BTreeMap::new();
    for (k, row) in &mut walls {
        row.sort_unstable();
        let mut end: Option<i64> = None;
        for &(s, e) in row.iter() {
            if let Some(x) = end
                && s > x
            {
                gaps.entry(*k).or_default().push((x, s));
            }
            end = Some(end.map_or(e, |x| x.max(e)));
        }
    }
    let mut out: Vec<W> = Vec::with_capacity(v.len());
    for w in v.iter() {
        if group(w) == cutter {
            if keep_cutter {
                out.push(*w);
            }
            continue;
        }
        let Some(g) = gaps.get(&key(w)) else {
            if outside {
                out.push(*w);
            }
            continue;
        };
        let (lo, hi) = (w.s, w.e);
        let least = MOULD_SHORT * (hi - lo) as f64;
        let parts: Vec<(i64, i64)> = if outside {
            let mut p = Vec::new();
            let mut at = lo;
            for &(a, b) in g {
                p.push((at, hi.min(a)));
                at = at.max(b);
            }
            p.push((at, hi));
            p
        } else {
            g.iter().map(|&(a, b)| (lo.max(a), hi.min(b))).collect()
        };
        for (s, e) in parts {
            if e > s && (e - s) as f64 >= least {
                let mut x = *w;
                x.s = s;
                x.e = e;
                out.push(x);
            }
        }
    }
    out.sort_by_key(|w| (w.s, w.k));
    *v = out;
}

/// v1.4 n11: what makes a group, which way the merge goes.
const MERGE_BY: &[&str] = &["Tracks", "Subchannels"];
const MERGE_WAYS: &[&str] = &["To the right", "To the left", "Up", "Down"];

/// n11 (parity S30, Spiderweb 1.8.3 `merge.py` `_merge`, several shapes kept apart): the group that moves (right: the
/// earliest by its notes' middle time; left: the latest) slides each key row on its own until it meets the other
/// groups' notes on that key — its last end on their first start (right), its first start on their last end (left); a
/// group wholly behind the row on that key is left out. Rows with nothing to meet slide by the smallest slide (or
/// stay). Slid before tick 0: everything waits.
fn gate_merge(v: &mut [W], (by_sub, left, rest): (bool, bool, bool)) {
    // (Up / Down: merge_up_down)
    use std::collections::BTreeMap;
    let group = |w: &W| -> u64 { if by_sub { ((w.tie >> 40) << 32) | u64::from(w.sub) } else { w.tie >> 40 } };
    let mut groups: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (i, w) in v.iter().enumerate() {
        groups.entry(group(w)).or_default().push(i);
    }
    if groups.len() < 2 {
        return;
    }
    let mid =
        |ix: &[usize]| -> f64 { ix.iter().map(|&i| (v[i].s + v[i].e) as f64).sum::<f64>() / (2 * ix.len()) as f64 };
    let mover = *groups
        .iter()
        .map(|(g, ix)| (g, mid(ix)))
        .fold(None::<(&u64, f64)>, |best, (g, m)| match best {
            Some((_, bm)) if (if left { m <= bm } else { m >= bm }) => best,
            _ => Some((g, m)),
        })
        .map(|(g, _)| g)
        .expect("two groups");
    let from_left = !left;
    let key = |w: &W| w.k.rem_euclid(256);
    let moving: Vec<usize> = groups[&mover].clone();
    let stays: Vec<&Vec<usize>> = groups.iter().filter(|(g, _)| **g != mover).map(|(_, ix)| ix).collect();
    let mut rows: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for &i in &moving {
        rows.entry(key(&v[i])).or_default().push(i);
    }
    let mut shift_of: BTreeMap<i64, i64> = BTreeMap::new();
    for (&k, ix) in &rows {
        let row_lo = ix.iter().map(|&i| v[i].s).min().unwrap_or(0);
        let row_hi = ix.iter().map(|&i| v[i].e).max().unwrap_or(0);
        let mut here: Option<(i64, i64)> = None;
        for st in &stays {
            let h: Vec<&W> = st.iter().map(|&i| &v[i]).filter(|w| key(w) == k).collect();
            if h.is_empty() {
                continue;
            }
            let (lo, hi) = (h.iter().map(|w| w.s).min().unwrap_or(0), h.iter().map(|w| w.e).max().unwrap_or(0));
            let ahead = if from_left { hi > row_lo } else { lo < row_hi };
            if ahead {
                here = Some(here.map_or((lo, hi), |(a, b)| (a.min(lo), b.max(hi))));
            }
        }
        if let Some((lo, hi)) = here {
            shift_of.insert(k, if from_left { lo - row_hi } else { hi - row_lo });
        }
    }
    if shift_of.is_empty() {
        return;
    }
    let least = shift_of.values().copied().min_by_key(|s| s.unsigned_abs()).unwrap_or(0);
    for &i in &moving {
        let d = match shift_of.get(&key(&v[i])) {
            Some(&d) => d,
            None if rest => least,
            None => 0,
        };
        v[i].s += d;
        v[i].e += d;
    }
    let first = v.iter().map(|w| w.s).min().unwrap_or(0);
    if first < 0 {
        for w in v.iter_mut() {
            w.s -= first;
            w.e -= first;
        }
    }
}

/// `merge.spread`: per time piece 0 … count-1 the lowest (`low`; else highest) of vals over the notes sounding through
/// pieces first … end-1 (a tree of halves; nothing sounding = 1 << 40 / -1).
fn spread(first: &[usize], end: &[usize], vals: &[i64], count: usize, low: bool) -> Vec<i64> {
    let empty = if low { 1i64 << 40 } else { -1 };
    let size = 1usize << ((count.max(2) - 1).ilog2() + 1).max(1);
    let mut tree = vec![empty; 2 * size];
    let put = |t: &mut i64, v: i64| *t = if low { (*t).min(v) } else { (*t).max(v) };
    for j in 0..vals.len() {
        let (mut lo, mut hi) = (first[j] + size, end[j] + size);
        while lo < hi {
            if lo & 1 == 1 {
                put(&mut tree[lo], vals[j]);
                lo += 1;
            }
            if hi & 1 == 1 {
                hi -= 1;
                put(&mut tree[hi], vals[j]);
            }
            lo >>= 1;
            hi >>= 1;
        }
    }
    for at in 1..size {
        let top = tree[at];
        put(&mut tree[2 * at], top);
        put(&mut tree[2 * at + 1], top);
    }
    tree[size..size + count].to_vec()
}

/// v1.4 n11 Up / Down (parity S30, Spiderweb 1.8.3 `merge.up_down_plan`, `up_down_rows`): the moving group (Up: the one
/// with the lowest note; Down: the highest) is cut where any note starts or ends; each time piece slides as a block
/// until its highest note is right under the lowest note sounding then of the groups not wholly below it (Down:
/// mirrored). Pieces with nothing in their way slide by the smallest slide another piece made (Leftover rows slide), or
/// stay.
fn merge_up_down(v: &mut Vec<W>, by_sub: bool, up: bool, rest: bool, top: i64) {
    use std::collections::BTreeMap;
    let group = |w: &W| -> u64 { if by_sub { ((w.tie >> 40) << 32) | u64::from(w.sub) } else { w.tie >> 40 } };
    let key = |w: &W| w.k.rem_euclid(256);
    let mut groups: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (i, w) in v.iter().enumerate() {
        groups.entry(group(w)).or_default().push(i);
    }
    if groups.len() < 2 {
        return;
    }
    let pick = |ix: &[usize]| -> (i64, f64) {
        let ks = ix.iter().map(|&i| key(&v[i]));
        let mean = ks.clone().sum::<i64>() as f64 / ix.len() as f64;
        if up { (ks.min().unwrap_or(0), mean) } else { (ks.max().unwrap_or(0), mean) }
    };
    let mover = *groups
        .iter()
        .map(|(g, ix)| (g, pick(ix)))
        .fold(None::<(&u64, (i64, f64))>, |best, (g, m)| match best {
            Some((_, b)) if (if up { m >= b } else { m <= b }) => best,
            _ => Some((g, m)),
        })
        .map(|(g, _)| g)
        .expect("two groups");
    let rows: Vec<usize> = groups[&mover].clone();
    let stays: Vec<Vec<usize>> = groups.iter().filter(|(g, _)| **g != mover).map(|(_, ix)| ix.clone()).collect();
    // (Down = Up upside down)
    let flip = |k: i64| if up { k } else { top - k };
    let rk: Vec<i64> = rows.iter().map(|&i| flip(key(&v[i]))).collect();
    let sks: Vec<Vec<i64>> = stays.iter().map(|s| s.iter().map(|&i| flip(key(&v[i]))).collect()).collect();
    let mut cuts: Vec<i64> = v.iter().flat_map(|w| [w.s, w.e]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let count = cuts.len() + 1;
    let sounding = |ix: &[usize]| -> (Vec<usize>, Vec<usize>) {
        let f = ix.iter().map(|&i| cuts.partition_point(|c| *c <= v[i].s)).collect();
        let e = ix.iter().map(|&i| cuts.partition_point(|c| *c < v[i].e) + 1).collect();
        (f, e)
    };
    let (first, end) = sounding(&rows);
    let high = spread(&first, &end, &rk, count, false);
    let least = spread(&first, &end, &rk, count, true);
    let far = 1i64 << 40;
    let mut low = vec![far; count];
    let mut under = vec![-1i64; count];
    for (s, sk) in stays.iter().zip(&sks) {
        let (f, e) = sounding(s);
        let (s_low, s_high) = (spread(&f, &e, sk, count, true), spread(&f, &e, sk, count, false));
        for t in 0..count {
            if s_high[t] >= least[t] {
                low[t] = low[t].min(s_low[t]);
            } else {
                under[t] = under[t].max(s_high[t]);
            }
        }
    }
    let used: Vec<bool> = high.iter().map(|h| *h >= 0).collect();
    let met: Vec<bool> = (0..count).map(|t| used[t] && low[t] < far).collect();
    if !met.iter().any(|m| *m) {
        return;
    }
    let mut mv: Vec<i64> = (0..count).map(|t| if met[t] { low[t] - 1 - high[t] } else { top - high[t] }).collect();
    for t in 0..count {
        mv[t] = if used[t] { mv[t].max(-least[t]) } else { 0 };
    }
    let wall: Vec<bool> = (0..count).map(|t| used[t] && !met[t]).collect();
    let slid = (0..count).filter(|&t| met[t]).map(|t| mv[t]).min_by_key(|m| m.unsigned_abs()).unwrap_or(0);
    let code: Vec<i64> = (0..count).map(|t| mv[t] * 2 + i64::from(wall[t])).collect();
    let change: Vec<i64> = (0..count - 1).filter(|&t| code[t + 1] != code[t]).map(|t| cuts[t]).collect();
    let mut add: Vec<W> = Vec::new();
    let mut cut_rows: Vec<(usize, Vec<W>)> = Vec::new();
    for &i in &rows {
        let w = v[i];
        let lo = change.partition_point(|c| *c <= w.s);
        let hi = change.partition_point(|c| *c < w.e);
        let mut pieces = Vec::new();
        let mut a = w.s;
        for &c in &change[lo..hi.max(lo)] {
            pieces.push((a, c));
            a = c;
        }
        pieces.push((a, w.e));
        let mut out = Vec::new();
        for (a, b) in pieces {
            let t = cuts.partition_point(|c| *c <= a);
            let d = if wall[t] { if rest { slid } else { 0 } } else { mv[t] };
            let d = if up { d } else { -d };
            let mut p = w;
            p.s = a;
            p.e = b;
            let nk = (key(&w) + d).clamp(0, top.max(0));
            p.k = w.k - key(&w) + nk;
            out.push(p);
        }
        cut_rows.push((i, out));
    }
    for (i, mut out) in cut_rows {
        v[i] = out.remove(0);
        add.extend(out);
    }
    v.extend(add);
}

/// v1.4 n10: across the notes in time or by keys.
const RANGE_DIRS: &[&str] = &["Time", "Keys up", "Keys down"];
/// Points the graph is read at (straight pieces between).
const RANGE_SAMPLES: usize = 64;

/// v1.4 n10 (parity S07): a spam gate Range (`spiderweb::gaterange`).
#[derive(Clone, Debug)]
struct GateRange {
    a: i64,
    b: i64,
    graph: Vec<[f64; 2]>,
    keys: bool,
    halves: bool,
    fit: bool,
    /// Exact ends (`exact_squares`; by keys: fit).
    exact: bool,
    /// In time, the whole graph over each run by itself (`RangeRows`).
    rows: bool,
    /// With rows: each key's runs together.
    join: bool,
    /// The notes' span (for the growth bound).
    span: u64,
}

/// n10: each key row's touching / overlapping notes become runs, cut into back-to-back notes as Spiderweb cuts a spam
/// fill with a gate Range: the squares from the notes' first start (time: one grid for every key; keys: each key's own
/// gate), each run getting the squares whose middle is inside it (one too short for any stays as it is; Fit: ends at
/// the run's edges). Each piece keeps the attributes of the note sounding where it starts.
fn gate_range(v: &mut Vec<W>, r: &GateRange) {
    use crate::spiderweb::gaterange::{RangeKeys, RangeRows, exact_squares, range_squares};
    if v.is_empty() {
        return;
    }
    // (Exact by keys: one gate a key row, so the ends are fitted instead)
    let fit = r.fit || (r.exact && r.keys);
    let t0 = v.iter().map(|w| w.s).min().unwrap_or(0);
    let t1 = v.iter().map(|w| w.e).max().unwrap_or(0);
    let (k0, k1) = v.iter().fold((i64::MAX, i64::MIN), |(a, b), w| {
        let k = w.k.rem_euclid(256);
        (a.min(k), b.max(k))
    });
    let time = (!r.keys && !r.rows).then(|| {
        if r.exact {
            exact_squares(t0, t1, r.a, r.b, &r.graph, r.halves)
        } else {
            range_squares(t0, t1, r.a, r.b, &r.graph, r.halves)
        }
    });
    let rr = RangeRows { a: r.a, b: r.b, graph: r.graph.clone(), join: r.join, halves: r.halves, exact: r.exact };
    // (join: each key row's first start and last end)
    let mut key_span: std::collections::BTreeMap<i64, (i64, i64)> = std::collections::BTreeMap::new();
    if r.rows && r.join {
        for w in v.iter() {
            let e = key_span.entry(w.k).or_insert((w.s, w.e));
            e.0 = e.0.min(w.s);
            e.1 = e.1.max(w.e);
        }
    }
    let rk = RangeKeys { t0, t1, k0, k1, a: r.a, b: r.b, graph: r.graph.clone(), halves: r.halves };
    let order = by_row(v);
    let mut out: Vec<W> = Vec::with_capacity(v.len());
    let mut j = 0;
    while j < order.len() {
        // One run: touching / overlapping notes on one key row.
        let first = &v[order[j]];
        let (row, s0) = (first.k, first.s);
        let mut e0 = first.e;
        let mut members = vec![order[j]];
        j += 1;
        while j < order.len() && v[order[j]].k == row && v[order[j]].s <= e0 {
            e0 = e0.max(v[order[j]].e);
            members.push(order[j]);
            j += 1;
        }
        let own;
        let sq: &[[i64; 2]] = match &time {
            Some(sq) => sq,
            None if r.rows => {
                let (a, b) = if r.join { key_span[&row] } else { (s0, e0) };
                own = rr.squares(a, b);
                &own
            }
            None => {
                own = rk.squares(row.rem_euclid(256));
                &own
            }
        };
        let lo = sq.partition_point(|s| s[0] + s[1] < 2 * s0);
        let hi = sq.partition_point(|s| s[0] + s[1] < 2 * e0);
        let mut pieces: Vec<[i64; 2]> = if hi > lo {
            sq[lo..hi].to_vec()
        } else if r.rows && !fit {
            // (`chop_rows`: too short for any square: one note of the first gate)
            vec![[s0, s0 + r.a]]
        } else {
            vec![[s0, e0]]
        };
        if fit && hi > lo {
            pieces[0][0] = s0;
            let n = pieces.len();
            pieces[n - 1][1] = e0;
        }
        for [a, b] in pieces {
            // The note sounding where the piece starts (else the run's first).
            let src = members.iter().rev().find(|&&m| v[m].s <= a && a < v[m].e).copied().unwrap_or(members[0]);
            let mut w = v[src];
            w.s = a;
            w.e = b.max(a + 1);
            out.push(w);
        }
    }
    out.sort_by_key(|w| (w.s, w.k));
    *v = out;
}

struct GateShaper {
    p: Settings,
}

impl GateShaper {
    fn pipeline(&self, v: &mut Vec<W>) {
        let p = &self.p;
        if p.on[1] {
            fill_gaps(v, p.way, p.same);
        }
        if p.on[2] {
            gate_flip(v, p.keep_vel_places);
        }
        if p.on[3] {
            run_trim(v, p);
        }
        if p.on[4] {
            wrap(v, p);
        }
        if p.on[5] {
            sustain(v, p);
        }
        if p.on[6] {
            extend(v, p);
        }
        if p.on[7] {
            subtract(v, p);
        }
        if p.on[8] {
            let tracks: Vec<i64> = v.iter().map(|w| (w.tie >> 40) as i64).collect();
            channel_per_strip(v, p.strip_gap, &tracks);
        }
        if p.on[9] {
            fold_subs(v, p.fold);
        }
        if let Some(r) = &p.range {
            gate_range(v, r);
        }
        if p.on[11] {
            match p.merge_ud {
                Some((up, top)) => merge_up_down(v, p.merge.0, up, p.merge.2, top),
                None => gate_merge(v, p.merge),
            }
        }
        if p.on[12] {
            mould(v, p.mould);
        }
    }
}

fn working(notes: &[TNote], per_track: bool) -> Vec<W> {
    notes
        .iter()
        .enumerate()
        .map(|(i, n)| W {
            s: n.start.min(BIG as u64) as i64,
            e: n.start.saturating_add(n.dur).min(BIG as u64) as i64,
            k: if per_track { i64::from(n.track) * 256 + i64::from(n.pitch) } else { i64::from(n.pitch) },
            tie: (u64::from(n.track) << 40) | (u64::from(n.ch) << 32) | u64::from(n.sub),
            vel: i64::from(n.vel),
            sub: n.sub,
            i,
        })
        .collect()
}

impl Kernel for GateShaper {
    /// The growth bound, and with Mould (n12) or Merge Up / Down (n11) on — they cut notes where the others' notes
    /// start or end — each note at most into as many pieces as there are such places (twice the notes, plus one).
    fn estimate(&self, stats: &super::super::SourceStats) -> super::super::Estimate {
        let e = super::super::Estimate::from_growth(self.growth(), stats);
        let cuts = self.p.on[12] || (self.p.on[11] && self.p.merge_ud.is_some());
        if !cuts {
            return e;
        }
        let n = e.notes;
        super::super::Estimate::for_notes(stats.count as u64, n.saturating_mul(n.saturating_mul(2).saturating_add(2)))
    }

    fn growth(&self) -> Growth {
        let mut g = if self.p.on[4] { self.p.slices as u64 } else { 1 };
        if let Some(r) = &self.p.range {
            // Each note at most every square of the smaller gate over the
            // notes' span (and one more at each end).
            g = g.saturating_mul(r.span / r.a.min(r.b).max(1) as u64 + 3);
        }
        if g > 1 { Growth::Expand(g) } else { Growth::Map }
    }

    /// v1.4: Mould (n12) cuts a note into as many parts as the walls make, Gate range (n10) into its squares and Merge
    /// Up / Down (n11) where the others' notes change: with any on, the bound is the pipeline's own count on these
    /// notes.
    fn estimate_source(&self, src: &Source) -> super::super::Estimate {
        let up_down = self.p.on[11] && self.p.merge_ud.is_some();
        if !(self.p.on[12] || self.p.on[10] || up_down) {
            return self.estimate(&src.stats);
        }
        let mut v = working(&src.notes, self.p.per_track);
        self.pipeline(&mut v);
        super::super::Estimate::from_growth(Growth::Generate(v.len() as u64), &src.stats)
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let notes = &src.notes;
        let mut v = working(notes, self.p.per_track);
        self.pipeline(&mut v);
        for w in &v {
            let mut t = notes[w.i];
            t.sub = w.sub;
            let s = w.s.max(0);
            let d = (w.e - s).max(1);
            // (the key row's key: Merge Up / Down moves notes to other keys)
            let pitch = w.k.rem_euclid(256);
            if !out.emit(i128::from(s), i128::from(d), pitch, w.vel, &t) {
                break;
            }
        }
        out.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: i64, e: i64, k: i64) -> W {
        W { s, e, k, tie: 0, vel: 100, sub: 0, i: 0 }
    }

    fn ends(v: &[W]) -> Vec<(i64, i64, i64)> {
        v.iter().map(|w| (w.s, w.e, w.k)).collect()
    }

    fn settings() -> Settings {
        Settings {
            per_track: false,
            on: [false; 13],
            mould: (false, false, true),
            merge: (false, false, true),
            merge_ud: None,
            range: None,
            fold: (4, false, false, false),
            way: 0,
            same: 0,
            keep_vel_places: false,
            trim_fixed: false,
            trim_keep: 50.0,
            trim_ticks: 240,
            trim_right: false,
            slices: 8,
            round: 100.0,
            wrap_runs: false,
            colors: 8,
            wrap_reverse: false,
            hold: None,
            most: None,
            ext_unit: 0,
            ext_pct: 50.0,
            ext_ticks: 60,
            ext_plus: 0,
            sub_end: None,
            sub_start: None,
            strip_gap: 1,
        }
    }

    #[test]
    fn fill_gaps_closes_rows_each_way_like_spiderweb() {
        let row = || vec![w(0, 10, 60), w(20, 30, 60), w(25, 40, 61), w(31, 33, 60)];
        let mut v = row();
        fill_gaps(&mut v, 0, 0);
        assert_eq!(ends(&v), [(0, 20, 60), (20, 31, 60), (25, 40, 61), (31, 33, 60)]);
        let mut v = row();
        fill_gaps(&mut v, 1, 0);
        assert_eq!(ends(&v), [(0, 10, 60), (10, 30, 60), (25, 40, 61), (30, 33, 60)]);
        // Middle: a gap of 10 → 5 each; an odd gap of 1 gives the earlier note the extra tick.
        let mut v = row();
        fill_gaps(&mut v, 2, 0);
        assert_eq!(ends(&v), [(0, 15, 60), (15, 31, 60), (25, 40, 61), (31, 33, 60)]);
        // Notes starting together: the earlier track stays / the later one / both (and overlaps are then not cut).
        let pair = || {
            let mut a = w(0, 10, 60);
            let mut b = w(0, 30, 60);
            a.tie = 1;
            b.tie = 2;
            b.i = 1;
            vec![a, b, w(20, 25, 60)]
        };
        let mut v = pair();
        fill_gaps(&mut v, 0, 0);
        assert_eq!(ends(&v), [(0, 20, 60), (20, 25, 60)]);
        // The later (longer) note stays: cut at the next start, and the
        // short one it held runs on to where it would have ended.
        let mut v = pair();
        fill_gaps(&mut v, 0, 1);
        assert_eq!(ends(&v), [(0, 20, 60), (20, 30, 60)]);
        let mut v = pair();
        fill_gaps(&mut v, 0, 2);
        assert_eq!(ends(&v), [(0, 20, 60), (0, 30, 60), (20, 25, 60)]);
    }

    #[test]
    fn a_held_note_is_stretched_not_cut_when_one_track_wins() {
        // A long note holding a short one: the short one runs on to where the
        // long one would have ended, then to the next start.
        let mut v = vec![w(0, 100, 60), w(10, 20, 60), w(150, 160, 60)];
        fill_gaps(&mut v, 0, 0);
        assert_eq!(ends(&v), [(0, 10, 60), (10, 150, 60), (150, 160, 60)]);
    }

    #[test]
    fn gate_flip_mirrors_each_run_inside_itself() {
        // Run 1: 0–10, 10–30, 30–34 (touching); a hole; run 2 alone.
        let mut v = vec![w(0, 10, 60), w(10, 30, 60), w(30, 34, 60), w(200, 210, 60)];
        for (n, x) in v.iter_mut().enumerate() {
            x.vel = 10 * (n as i64 + 1);
        }
        let mut a = v.clone();
        gate_flip(&mut a, false);
        assert_eq!(ends(&a), [(24, 34, 60), (4, 24, 60), (0, 4, 60), (200, 210, 60)]);
        assert_eq!(a.iter().map(|x| x.vel).collect::<Vec<_>>(), [10, 20, 30, 40]);
        gate_flip(&mut a, false);
        assert_eq!(ends(&a), ends(&v), "flipping twice gives the notes back");
        let mut b = v.clone();
        gate_flip(&mut b, true);
        assert_eq!(b.iter().map(|x| x.vel).collect::<Vec<_>>(), [30, 20, 10, 40]);
    }

    #[test]
    fn run_trim_keeps_a_share_of_each_run_from_either_side() {
        // 60 + 40 + 70 ticks at 50 % = 85: 60 + 25 (upstream's own example).
        let run = || vec![w(0, 60, 60), w(60, 100, 60), w(100, 170, 60)];
        let mut p = settings();
        let mut v = run();
        run_trim(&mut v, &p);
        assert_eq!(ends(&v), [(0, 60, 60), (60, 85, 60)]);
        p.trim_right = true;
        let mut v = run();
        run_trim(&mut v, &p);
        assert_eq!(ends(&v), [(85, 100, 60), (100, 170, 60)]);
        p.trim_right = false;
        p.trim_fixed = true;
        p.trim_ticks = 1000;
        let mut v = run();
        run_trim(&mut v, &p);
        assert_eq!(ends(&v), ends(&run()), "a run shorter than the length stays whole");
    }

    #[test]
    fn wrapped_slices_cut_rows_round_or_even_into_subchannels() {
        let mut p = settings();
        p.slices = 4;
        p.round = 0.0;
        p.colors = 4;
        let mut v = vec![w(0, 100, 60)];
        wrap(&mut v, &p);
        assert_eq!(ends(&v), [(0, 25, 60), (25, 50, 60), (50, 75, 60), (75, 100, 60)]);
        assert_eq!(v.iter().map(|x| x.sub).collect::<Vec<_>>(), [0, 1, 2, 3]);
        // Round: f = (1 − cos(πk/4)) / 2 → 14.64…, 50, 85.35… → 15, 50, 85.
        p.round = 100.0;
        let mut v = vec![w(0, 100, 60)];
        wrap(&mut v, &p);
        assert_eq!(ends(&v), [(0, 15, 60), (15, 50, 60), (50, 85, 60), (85, 100, 60)]);
        // Two colors repeat; counted from the end.
        p.colors = 2;
        p.wrap_reverse = true;
        let mut v = vec![w(0, 100, 60)];
        wrap(&mut v, &p);
        assert_eq!(v.iter().map(|x| x.sub).collect::<Vec<_>>(), [1, 0, 1, 0]);
        // Notes keep their lengths except where a cut falls.
        p.colors = 8;
        p.wrap_reverse = false;
        p.round = 0.0;
        let mut v = vec![w(0, 20, 60), w(20, 60, 60), w(60, 100, 60)];
        wrap(&mut v, &p);
        assert_eq!(ends(&v), [(0, 20, 60), (20, 25, 60), (25, 50, 60), (50, 60, 60), (60, 75, 60), (75, 100, 60)]);
    }

    #[test]
    fn sustain_holds_groups_and_keeps_holes() {
        // Gaps 10, 10, 10 then a hole of 100: the usual gap 10 → hold 15.
        let mut v = vec![w(0, 10, 60), w(20, 30, 60), w(40, 50, 60), w(60, 70, 60), w(170, 180, 60)];
        let mut p = settings();
        sustain(&mut v, &p);
        assert_eq!(ends(&v), [(0, 70, 60), (20, 70, 60), (40, 70, 60), (60, 70, 60), (170, 180, 60)]);
        p.most = Some(25);
        let mut v = vec![w(0, 10, 60), w(20, 30, 60), w(40, 50, 60)];
        sustain(&mut v, &p);
        assert_eq!(ends(&v), [(0, 25, 60), (20, 45, 60), (40, 50, 60)]);
        p.most = None;
        p.hold = Some(5);
        let mut v = vec![w(0, 10, 60), w(20, 30, 60)];
        sustain(&mut v, &p);
        assert_eq!(ends(&v), [(0, 10, 60), (20, 30, 60)], "a typed gap smaller than the gaps holds nothing");
    }

    #[test]
    fn gate_extend_never_runs_into_the_next_note_on_its_key() {
        let mut p = settings();
        let row = || vec![w(0, 10, 60), w(12, 16, 60), w(30, 33, 61)];
        let mut v = row();
        extend(&mut v, &p);
        // 50 %: +5 (stops at 12), +2, +2 (halves up: 1.5 → 2).
        assert_eq!(ends(&v), [(0, 12, 60), (12, 18, 60), (30, 35, 61)]);
        p.ext_unit = 1; // average length 17/3 → 2.83 → +3
        let mut v = row();
        extend(&mut v, &p);
        assert_eq!(ends(&v), [(0, 12, 60), (12, 19, 60), (30, 36, 61)]);
        p.ext_unit = 2;
        p.ext_ticks = 100;
        let mut v = row();
        extend(&mut v, &p);
        assert_eq!(ends(&v), [(0, 12, 60), (12, 116, 60), (30, 133, 61)]);
        // A note already past the next start stays as it was.
        let mut v = vec![w(0, 50, 60), w(10, 20, 60)];
        extend(&mut v, &p);
        assert_eq!(ends(&v), [(0, 50, 60), (10, 120, 60)]);
    }

    #[test]
    fn gate_subtract_cuts_both_sides_by_the_same_share_when_short() {
        let mut p = settings();
        p.sub_end = Some(Side { pct: false, ticks: 4, share: 0.0, touch: false });
        let mut v = vec![w(0, 10, 60), w(10, 20, 60)];
        subtract(&mut v, &p);
        assert_eq!(ends(&v), [(0, 6, 60), (10, 16, 60)]);
        // Only touching notes: the last of a row keeps its end.
        p.sub_end = Some(Side { pct: false, ticks: 4, share: 0.0, touch: true });
        let mut v = vec![w(0, 10, 60), w(10, 20, 60)];
        subtract(&mut v, &p);
        assert_eq!(ends(&v), [(0, 6, 60), (10, 20, 60)]);
        // Both sides want 8 + 8 of a 10-tick note: 9 ticks of room shared.
        p.sub_end = Some(Side { pct: false, ticks: 8, share: 0.0, touch: false });
        p.sub_start = Some(Side { pct: false, ticks: 8, share: 0.0, touch: false });
        let mut v = vec![w(0, 10, 60)];
        subtract(&mut v, &p);
        assert_eq!(ends(&v), [(4, 5, 60)]);
        p.sub_start = None;
        p.sub_end = Some(Side { pct: true, ticks: 0, share: 25.0, touch: false });
        let mut v = vec![w(0, 10, 60)];
        subtract(&mut v, &p);
        assert_eq!(ends(&v), [(0, 7, 60)], "25 % of 10 = 2.5 → 3 (halves up)");
    }

    #[test]
    fn strips_follow_a_track_coming_back_and_line_up_across_keys() {
        // Two tracks taking turns on keys 60 and 61: A, B, A, B in time.
        let mut v = Vec::new();
        let mut tr = Vec::new();
        for k in [60, 61] {
            for (n, t) in [0i64, 1, 0, 1].iter().enumerate() {
                let s = n as i64 * 100 + (k - 60) * 10;
                v.push(w(s, s + 50, k));
                tr.push(*t);
            }
        }
        let laps = strip_laps(&v, &tr, 1);
        // Each track has two strips (before and after the other's notes), numbered alike on both keys.
        assert_eq!(laps, [0, 0, 1, 1, 0, 0, 1, 1]);
        // gap 2: one note of the other track is not enough for a new strip.
        assert_eq!(strip_laps(&v, &tr, 2), [0; 8]);
        // A strip only on the upper key lines up by time.
        let mut v2 = v.clone();
        let mut tr2 = tr.clone();
        for (s, t) in [(500, 0), (600, 1), (700, 0)] {
            v2.push(w(s, s + 50, 61));
            tr2.push(t);
        }
        let l2 = strip_laps(&v2, &tr2, 1);
        assert_eq!(&l2[..8], &laps[..], "the rows below keep their numbers");
        assert_eq!((l2[8], l2[9], l2[10]), (2, 2, 3), "track 0's third and fourth strips, track 1's third");
        // Subchannels: strip k → Subchannel + k × (highest + 1).
        let mut v3 = v.clone();
        channel_per_strip(&mut v3, 1, &tr);
        assert_eq!(v3.iter().map(|x| x.sub).collect::<Vec<_>>(), [0, 0, 1, 1, 0, 0, 1, 1]);
    }

    #[test]
    fn fold_subchannels_in_a_row_looping_and_keeping_channels() {
        // Spiderweb's fold.chunks / fold.shares examples.
        assert_eq!(chunks(6, 2, false, false), [0, 0, 0, 1, 1, 1]);
        assert_eq!(chunks(5, 2, false, false), [0, 0, 0, 1, 1]);
        assert_eq!(chunks(5, 2, false, true), [0, 0, 0, 1, 1]);
        assert_eq!(chunks(7, 3, false, true), [0, 0, 0, 1, 1, 2, 2]);
        assert_eq!(chunks(7, 3, false, false), [0, 0, 0, 1, 1, 1, 2]);
        assert_eq!(chunks(5, 2, true, false), [0, 1, 0, 1, 0]);
        assert_eq!(fold_shares(&[6, 2], 4), [3, 1]);
        assert_eq!(fold_shares(&[1, 1, 1], 2), [1, 1, 1], "each color keeps one");
        assert_eq!(fold_shares(&[2, 2], 10), [2, 2], "never more than its own");
        // Six Subchannels of one track (two MIDI channels) folded to two.
        let mk = |sub: u32, ch: u64| {
            let mut x = w(0, 10, 60);
            x.sub = sub;
            x.tie = (ch << 32) | u64::from(sub);
            x
        };
        let six = || vec![mk(0, 0), mk(1, 1), mk(2, 0), mk(3, 1), mk(4, 0), mk(5, 1)];
        let subs = |v: &[W]| v.iter().map(|x| x.sub).collect::<Vec<_>>();
        let mut v = six();
        fold_subs(&mut v, (2, false, false, false));
        assert_eq!(subs(&v), [0, 0, 0, 1, 1, 1], "the first two Subchannels");
        let mut v = six();
        fold_subs(&mut v, (2, true, false, false));
        assert_eq!(subs(&v), [0, 1, 0, 1, 0, 1]);
        // Keep MIDI channels: channel 0's (0, 2, 4) fold to 0; channel 1's
        // (1, 3, 5) to 1 — no note changes its channel.
        let mut v = six();
        fold_subs(&mut v, (2, false, false, true));
        assert_eq!(subs(&v), [0, 1, 0, 1, 0, 1]);
        let mut v = six();
        fold_subs(&mut v, (4, false, false, true));
        assert_eq!(subs(&v), [0, 1, 0, 1, 2, 3]);
    }

    #[test]
    fn the_usual_gap_is_the_most_common_one_plus_half() {
        assert_eq!(gap_of([10, 10, 3, -1].into_iter()), 15);
        assert_eq!(gap_of([4, 6].into_iter()), 6, "a tie takes the smaller gap");
        assert_eq!(gap_of([0, 0].into_iter()), 1);
        assert_eq!(gap_of([-1].into_iter()), 1);
    }
}
