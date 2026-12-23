//! v1.4 Time Manipulator (P14-TIME, contract §030 – §031; Experimental): a graph transforms the musical time
//! progression of the notes in scope (selected notes, the active track, selected tracks, an opened clip). Unlike Visual
//! BPM it changes audible timing against the unchanged Conductor (the preserve-audio workflow is Song → Visual BPM
//! Manipulation).
//!
//! **Base (always):** the graph reads normalized source time (0 = the scope's first start, 1 = its last end; one range
//! for every track unless "Each track on its own" is on) and gives either the destination position (Map) or a positive
//! local speed whose integral is the map (Speed). Default: identity. Then the length policy (keep the total length, or
//! scale it around an anchor), and each note's duration policy (map both ends, keep each length, or keep each length
//! and anchor its end).
//!
//! **Functions n01 – n21** run in this order after the base (each its own kernel; the shared four — Subchannel / Pitch
//! Offset Drivers, Remove Overlaps, Graph Controls — follow): n01 direct monotone warp, n02 local speed integration,
//! n03 density equalization, n04 swing, n05 accelerating / decelerating progression, n06 piecewise elastic anchors, n07
//! beat-locked micro-warp, n08 barwise phase warp, n09 gate-relative progression, n10 chord-coherent spacing, n11
//! velocity-conditioned timing, n12 pitch-conditioned timing, n13 lane stagger, n14 index-based onset curve, n15
//! reference alignment, n16 time-envelope dilation, n17 interval redistribution, n18 temporal mirror segments, n19
//! segment permutation, n20 periodic phase modulation, n21 multi-stage composition.
//!
//! Every note keeps its key, velocity, channel, Subchannel, release velocity, group and flags; the count never changes.
//! Positions are planned in f64 ticks from the scope's start and rounded once at the end (no accumulated rounding);
//! notes never start before tick 0 and last at least one tick.

use super::super::drivers::Place;
use super::super::param::*;
use super::super::registry::{BuildCtx, Family, FunctionSpec, ToolDef, ToolSpec};
use super::super::rng::{Rng, hash};
use super::super::shared::metric_position::bar_bounds;
use super::super::sweep::{UnitSweeps, note_places};
use super::super::{Growth, Kernel, Output, Source, TNote, TransformError};
use super::{NOTE_VALUES, boxed, note_value};
use crate::transform::shared::fast_hash::FastMap;
use crate::view::grid::MeterMap;
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;
use std::sync::Arc;

pub const TIME_MANIPULATOR: ToolDef = ToolDef { id: "time_manipulator", spec, build };

/// The kernel evaluates these graphs from each unit's original note. Its
/// stages can use the full scope to rank onsets, keys, or lanes.
pub(crate) fn reads_unit_graph(key: &str) -> bool {
    matches!(
        key,
        "n01"
            | "n03"
            | "n03.amount"
            | "n04"
            | "n04.grid"
            | "n04.ratio"
            | "n05"
            | "n05.kind"
            | "n05.amount"
            | "n06"
            | "n07"
            | "n07.unit"
            | "n08"
            | "n09"
            | "n09.exp"
            | "n09.amount"
            | "n10"
            | "n10.tol"
            | "n10.amount"
            | "n11"
            | "n11.range"
            | "n12"
            | "n12.range"
            | "n12.norm"
            | "n13"
            | "n13.by"
            | "n13.step"
            | "n14"
            | "n14.monotone"
            | "n15"
            | "n15.ref"
            | "n15.grid"
            | "n15.key"
            | "n15.amount"
            | "n15.reach"
            | "n16"
            | "n16.anchor"
            | "n17"
            | "n17.exp"
            | "n17.keep"
            | "n18"
            | "n18.count"
            | "n18.which"
            | "n19"
            | "n19.count"
            | "n19.mode"
            | "n20"
            | "n20.period"
            | "n20.depth"
            | "n20.phase"
            | "n20.monotone"
            | "n21"
            | "n21.order"
            | "n21.domain"
    )
}

/// The functions in execution order (`order` is the composition order).
pub fn functions() -> Vec<FunctionSpec> {
    let f = |id, name, order| FunctionSpec { id, name, order };
    vec![
        f("n01", "Direct monotone time-map warp", 110),
        f("n02", "Local speed integration", 120),
        f("n03", "Time-density equalization", 130),
        f("n04", "Swing progression", 140),
        f("n05", "Accelerating / decelerating progression", 150),
        f("n06", "Piecewise elastic time", 160),
        f("n07", "Beat-locked micro-warp", 170),
        f("n08", "Barwise phase warp", 180),
        f("n09", "Gate-relative progression", 190),
        f("n10", "Chord-coherent spacing", 200),
        f("n11", "Velocity-conditioned timing", 210),
        f("n12", "Pitch-conditioned timing", 220),
        f("n13", "Subchannel / track stagger", 230),
        f("n14", "Index-based onset curve", 240),
        f("n15", "Reference alignment", 250),
        f("n16", "Time envelope dilation", 260),
        f("n17", "Interval redistribution", 270),
        f("n18", "Temporal mirror segments", 280),
        f("n19", "Segment permutation", 290),
        f("n20", "Periodic phase modulation", 300),
        f("n21", "Multi-stage graph composition", 310),
    ]
}

const MODES: &[&str] =
    &["Map (the graph gives the new position)", "Speed (the graph gives the local speed; its integral is the map)"];
const LENGTHS: &[&str] = &["Keep the total length", "Scale the total length"];
const ANCHORS: &[&str] = &["The scope's start", "The scope's end", "The scope's middle"];
const DURATIONS: &[&str] = &["Map both ends", "Keep each length", "Keep each length, anchor the end"];
const EASES: &[&str] = &["Power", "Exponential", "Sine"];
const LANES: &[&str] = &["Track", "Subchannel position"];
const REFS: &[&str] = &["A grid", "The lowest note of each onset (bass line)", "Notes at or below a key"];
const DIL_ANCHORS: &[&str] = &["Note start", "Note middle", "Note end"];
const MIRRORS: &[&str] = &["Every other (2nd, 4th …)", "All", "Odd ones (1st, 3rd …)"];
const PERMS: &[&str] = &["Reverse order", "Seeded shuffle", "Rotate by one", "Explicit order"];
const STAGE_ORDERS: &[&str] = &["A then B", "B then A"];
const STAGE_DOMAINS: &[&str] =
    &["Compose (the second reads the first one's result)", "Parallel (both read the original; displacements add)"];
const PITCH_NORM: &[&str] = &["The scope's key range", "The whole keyboard"];

const HELP: &[(&str, &str)] = &[
    (
        "mode",
        "How the graph is read: the new position of each moment (Map), or how fast time passes there (Speed: higher = closer together).",
    ),
    (
        "map",
        "Normalized source time (x) → normalized destination time (y). The straight diagonal changes nothing; it is made monotone before use.",
    ),
    (
        "speed",
        "Local speed over normalized source time: 0.5 = unchanged, 1 = four times as fast, 0 = four times as slow.",
    ),
    ("length", "Keep the scope's total length, or scale it around the anchor."),
    ("length.pct", "The new total length in percent of the old one."),
    ("anchor", "The point that stays in place when the total length changes."),
    ("durations", "Map both ends of each note, or keep each note's length (moving its start, or its end)."),
    (
        "per_track",
        "On: each track is measured over its own first start and last end. Off (default): every track shares one range, so they stay in sync.",
    ),
    ("n02.range", "The speed graph's span in octaves of speed (2 = from four times slower to four times faster)."),
    ("n02.keep", "Keep the total length (the speeds are normalized)."),
    ("n03.amount", "How far onsets move toward even spacing (100 % = evenly spaced)."),
    ("n03.chords", "Notes starting together move together."),
    ("n04.grid", "The swing grid (the off-beat is every second step)."),
    ("n04.ratio", "Where the off-beat falls inside each pair of steps: 50 % = straight, 66 % = triplet swing."),
    ("n05.kind", "The shape of the progression."),
    ("n05.amount", "Positive: the music speeds up toward the end; negative: it slows down."),
    ("n06.from", "Source positions (% of the scope) that are pinned."),
    ("n06.to", "Where each pinned position goes (% of the scope), in the same order."),
    ("n07.unit", "The beat whose boundaries never move."),
    ("n07.curve", "The position inside each beat (x) → its new position (y)."),
    ("n08.curve", "The position inside each bar (x) → its new position (y), bar by bar with the song's meter."),
    ("n09.exp", "Each onset is followed by a gap proportional to its note's length to this power."),
    ("n09.amount", "How far onsets move toward the gate-relative spacing."),
    ("n10.tol", "Onsets this close (ticks) form one chord. A graph reads the first note of the chord."),
    (
        "n10.amount",
        "How far chord starts move toward even spacing. A graph reads the first note and moves the whole chord together.",
    ),
    ("n11.curve", "Velocity (x) → delay (y: 0.5 none, 1 the full range later, 0 earlier)."),
    ("n11.range", "The largest delay in ticks."),
    ("n11.order", "Keep the notes' order in time."),
    ("n12.curve", "Key (x) → delay (y: 0.5 none, 1 the full range later, 0 earlier)."),
    ("n12.range", "The largest delay in ticks."),
    ("n12.norm", "What the key axis spans."),
    ("n13.by", "What the lanes are."),
    ("n13.step", "Ticks between consecutive lanes."),
    ("n13.curve", "Lane (x, first to last) → multiplier of its offset (y)."),
    ("n14.curve", "Onset number (x, first to last) → its new position (y)."),
    ("n14.monotone", "Keep the onsets in order. A graph reads the first note at each onset."),
    ("n15.ref", "What the notes are pulled to."),
    ("n15.grid", "The grid of the first reference."),
    ("n15.key", "Notes at or below this key are the reference."),
    ("n15.amount", "How far a note is pulled (100 % = onto the reference)."),
    ("n15.reach", "Notes farther than this (ticks) from every reference stay."),
    ("n16.curve", "Position (x) → length factor (y: 0.5 = unchanged, 1 = four times longer, 0 = four times shorter)."),
    ("n16.anchor", "The point of each note that stays."),
    ("n17.exp", "Each gap is raised to this power. Graphs use the first note at the earlier onset."),
    ("n17.curve", "Position (x) → weight of the gap there (0.5 = unchanged)."),
    ("n17.keep", "Keep the sum of the gaps where this is on. Disabled gaps retain their length."),
    ("n18.count", "Equal segments of the scope."),
    ("n18.which", "Which segments are played backwards."),
    ("n19.count", "Equal segments of the scope."),
    ("n19.mode", "The new order of the segments."),
    ("n19.order", "Explicit order: segment numbers from 1, one per place."),
    ("n20.period", "The modulation's period."),
    (
        "n20.depth",
        "Depth in percent of the largest depth that keeps the order (or of the period when order is not kept).",
    ),
    ("n20.phase", "Phase in degrees."),
    ("n20.monotone", "Keep each phase map monotone. Different source notes can receive different maps from graphs."),
    ("n21.a", "The first time map (x → y)."),
    ("n21.b", "The second time map (x → y)."),
    ("n21.order", "Which map runs first."),
    ("n21.domain", "Whether the second map reads the first one's result."),
    (
        "seed",
        "The same seed gives the same result where a function draws at random (Segment permutation's Seeded shuffle); another seed, another draw.",
    ),
    (
        "n01",
        "Moves every moment of the scope to the position its own warp graph gives (always forwards, so the order is kept).",
    ),
    (
        "n01.curve",
        "Source position (left to right) → new position (bottom to top) inside the scope; the diagonal changes nothing.",
    ),
    (
        "n02",
        "Lets time run faster or slower along the scope: the speed graph is integrated into positions, so no note overtakes another.",
    ),
    (
        "n02.rate",
        "How fast time passes at each point of the scope: the middle line is unchanged speed, higher plays the notes closer together.",
    ),
    ("n03", "Moves the onsets towards even spacing, so busy and sparse passages share the scope's time more equally."),
    (
        "n04",
        "Moves every off-beat of the grid to the chosen point between two beats (swing), stretching the time around it.",
    ),
    ("n05", "Makes the music speed up or slow down steadily across the scope with the chosen easing shape."),
    (
        "n06",
        "Pins points of the scope (Pinned at) to new places (Moved to) and stretches the time between them evenly.",
    ),
    ("n07", "Reshapes time inside every beat with the same graph; the beats themselves stay where they are."),
    ("n08", "Reshapes time inside every bar with the same graph; the bar lines stay where they are."),
    (
        "n09",
        "Spaces the notes by their lengths: each note gets room in proportion to its length (raised to Length power).",
    ),
    ("n10", "Gives every chord (onsets within the tolerance) the same spacing, so chords move as one and stay intact."),
    ("n11", "Delays each note by its velocity through the graph, up to Largest delay ticks."),
    ("n12", "Delays each note by its key through the graph, up to Largest delay ticks."),
    (
        "n13",
        "Offsets each lane (each track, or each Subchannel position) by a step per lane, scaled by the lane graph.",
    ),
    ("n14", "Places the k-th onset where the graph gives for k (onset number left to right → position in the scope)."),
    (
        "n15",
        "Pulls each note towards the nearest reference onset (a grid, the bass line, or the notes up to the reference key) within Reach, by Strength.",
    ),
    (
        "n16",
        "Stretches or squeezes note lengths through the scope with the graph, anchored at the start, the middle or the end of each note.",
    ),
    (
        "n17",
        "Redistributes the gaps between onsets: each gap is raised to Gap power and weighted by the graph at its place.",
    ),
    ("n18", "Cuts the scope into equal segments and plays the chosen ones backwards in time inside their own place."),
    (
        "n19",
        "Cuts the scope into equal segments and reorders them (reversed, shuffled by the seed, rotated or in the explicit order).",
    ),
    (
        "n20",
        "Moves time back and forth periodically (a sine of the chosen period, depth and phase) without changing the overall progression.",
    ),
    ("n21", "Runs two time maps after each other (Map A then Map B, or the reverse), or adds their changes."),
];

fn spec() -> ToolSpec {
    let mut p = vec![
        choice("mode", "The graph is", MODES, 0),
        curve("map", "Time map", Curve::identity()),
        curve("speed", "Local speed", Curve::flat(0.5)),
        choice("length", "Total length", LENGTHS, 0),
        float("length.pct", "New total length", 1.0, 10_000.0, 100.0, "%"),
        choice("anchor", "Anchor", ANCHORS, 0),
        choice("durations", "Note lengths", DURATIONS, 0),
        flag("per_track", "Each track on its own", false),
        seed("seed"),
        flag("n01", "Direct monotone time-map warp", false),
        curve("n01.curve", "Warp", Curve::new(vec![(0.0, 0.0), (0.5, 0.3), (1.0, 1.0)])),
        flag("n02", "Local speed integration", false),
        curve("n02.rate", "Speed", Curve::new(vec![(0.0, 0.3), (0.5, 0.8), (1.0, 0.3)])),
        float("n02.range", "Speed span", 0.0, 8.0, 2.0, "octaves"),
        flag("n02.keep", "Keep the total length", true),
        flag("n03", "Time-density equalization", false),
        float("n03.amount", "Amount", 0.0, 100.0, 100.0, "%"),
        flag("n03.chords", "Chords move as one", true),
        flag("n04", "Swing progression", false),
        choice("n04.grid", "Grid", NOTE_VALUES, 3),
        float("n04.ratio", "Off-beat at", 10.0, 90.0, 66.0, "%"),
        flag("n05", "Accelerating / decelerating progression", false),
        choice("n05.kind", "Shape", EASES, 0),
        float("n05.amount", "Amount", -100.0, 100.0, 50.0, "%"),
        flag("n06", "Piecewise elastic time", false),
        list("n06.from", "Pinned at (% of the scope)", 0, 100, 64, &[25, 50, 75]),
        list("n06.to", "Moved to (% of the scope)", 0, 100, 64, &[40, 50, 60]),
        flag("n07", "Beat-locked micro-warp", false),
        choice("n07.unit", "Beat", NOTE_VALUES, 2),
        curve("n07.curve", "Inside each beat", Curve::new(vec![(0.0, 0.0), (0.5, 0.65), (1.0, 1.0)])),
        flag("n08", "Barwise phase warp", false),
        curve("n08.curve", "Inside each bar", Curve::new(vec![(0.0, 0.0), (0.5, 0.35), (1.0, 1.0)])),
        flag("n09", "Gate-relative progression", false),
        float("n09.exp", "Length power", 0.0, 4.0, 1.0, ""),
        float("n09.amount", "Amount", 0.0, 100.0, 100.0, "%"),
        flag("n10", "Chord-coherent spacing", false),
        int("n10.tol", "Chord tolerance", 0, 1_000_000, 10),
        float("n10.amount", "Amount", 0.0, 100.0, 100.0, "%"),
        flag("n11", "Velocity-conditioned timing", false),
        curve("n11.curve", "Velocity → delay", Curve::new(vec![(0.0, 1.0), (1.0, 0.0)])),
        int("n11.range", "Largest delay", 0, 1_000_000, 60),
        flag("n11.order", "Keep the order", false),
        flag("n12", "Pitch-conditioned timing", false),
        curve("n12.curve", "Key → delay", Curve::new(vec![(0.0, 0.0), (1.0, 1.0)])),
        int("n12.range", "Largest delay", 0, 1_000_000, 60),
        choice("n12.norm", "Key axis", PITCH_NORM, 0),
        flag("n13", "Subchannel / track stagger", false),
        choice("n13.by", "Lanes", LANES, 0),
        int("n13.step", "Offset per lane", -1_000_000, 1_000_000, 30),
        curve("n13.curve", "Lane → multiplier", Curve::flat(1.0)),
        flag("n14", "Index-based onset curve", false),
        curve("n14.curve", "Onset number → position", Curve::identity()),
        flag("n14.monotone", "Keep the order", true),
        flag("n15", "Reference alignment", false),
        choice("n15.ref", "Reference", REFS, 0),
        choice("n15.grid", "Grid", NOTE_VALUES, 4),
        pitch("n15.key", "Reference keys up to", 48),
        float("n15.amount", "Strength", 0.0, 100.0, 100.0, "%"),
        int("n15.reach", "Reach", 0, 10_000_000, 240),
        flag("n16", "Time envelope dilation", false),
        curve("n16.curve", "Position → length factor", Curve::new(vec![(0.0, 0.25), (1.0, 0.75)])),
        choice("n16.anchor", "Anchor", DIL_ANCHORS, 0),
        flag("n17", "Interval redistribution", false),
        float("n17.exp", "Gap power", 0.0, 4.0, 0.5, ""),
        curve("n17.curve", "Position → gap weight", Curve::flat(0.5)),
        flag("n17.keep", "Keep the total span", true),
        flag("n18", "Temporal mirror segments", false),
        int("n18.count", "Segments", 1, 4096, 4),
        choice("n18.which", "Mirrored", MIRRORS, 0),
        flag("n19", "Segment permutation", false),
        int("n19.count", "Segments", 1, 4096, 4),
        choice("n19.mode", "Order", PERMS, 0),
        list("n19.order", "Explicit order", 1, 4096, 4096, &[2, 1, 4, 3]),
        flag("n20", "Periodic phase modulation", false),
        choice("n20.period", "Period", NOTE_VALUES, 0),
        float("n20.depth", "Depth", 0.0, 100.0, 50.0, "%"),
        float("n20.phase", "Phase", -360.0, 360.0, 0.0, "°"),
        flag("n20.monotone", "Monotone phase map", true),
        flag("n21", "Multi-stage graph composition", false),
        curve("n21.a", "Map A", Curve::new(vec![(0.0, 0.0), (0.5, 0.3), (1.0, 1.0)])),
        curve("n21.b", "Map B", Curve::new(vec![(0.0, 0.0), (0.25, 0.5), (1.0, 1.0)])),
        choice("n21.order", "Order", STAGE_ORDERS, 0),
        choice("n21.domain", "Second map reads", STAGE_DOMAINS, 0),
    ];
    with_help(&mut p, HELP);
    ToolSpec {
        id: "time_manipulator",
        name: "Time Manipulator",
        family: Family::Experimental,
        summary: "Reshapes how time runs through the notes in scope with a graph (position or speed) and 21 time functions; the Conductor is unchanged, so what you hear changes (Song → Visual BPM keeps it).",
        params: p,
        advanced: Vec::new(),
        functions: functions(),
        needs_selection: false,
        context: false,
    }
}

/// A monotone table of a curve over [0, 1] (`None` when it is the identity).
#[derive(Clone, Debug)]
struct Warp {
    y: Vec<f64>,
}

const SAMPLES: usize = 1024;

impl Warp {
    fn new(c: &Curve, monotone: bool) -> Option<Warp> {
        if *c == Curve::identity() {
            return None;
        }
        let mut y: Vec<f64> = (0..=SAMPLES).map(|i| c.eval(i as f64 / SAMPLES as f64)).collect();
        if monotone {
            for i in 1..y.len() {
                if y[i] < y[i - 1] {
                    y[i] = y[i - 1];
                }
            }
        }
        Some(Warp { y })
    }

    fn at(&self, u: f64) -> f64 {
        let x = u.clamp(0.0, 1.0) * SAMPLES as f64;
        let i = (x.floor() as usize).min(SAMPLES - 1);
        let f = x - i as f64;
        self.y[i] + (self.y[i + 1] - self.y[i]) * f
    }

    /// From a cumulative table (normalized speed integral).
    fn cumulative(rate: impl Fn(f64) -> f64, normalize: bool) -> Warp {
        let mut y = Vec::with_capacity(SAMPLES + 1);
        let mut acc = 0.0;
        y.push(0.0);
        for i in 0..SAMPLES {
            let (a, b) = (i as f64 / SAMPLES as f64, (i + 1) as f64 / SAMPLES as f64);
            // Time spent = distance / speed (trapezoid of 1/rate).
            acc += 0.5 * (1.0 / rate(a) + 1.0 / rate(b)) / SAMPLES as f64;
            y.push(acc);
        }
        if normalize && acc > 0.0 {
            for v in &mut y {
                *v /= acc;
            }
        }
        Warp { y }
    }
}

/// One note as the pipeline moves it (ticks from the range's start).
#[derive(Clone, Copy, Debug)]
struct Nt {
    s: f64,
    e: f64,
    /// Index into the source notes.
    i: usize,
}

struct TimeManipulator {
    p: Settings,
    sweeps: Option<Arc<UnitSweeps>>,
}

struct TimeGraphs<'a> {
    sweeps: &'a UnitSweeps,
    notes: &'a [TNote],
    places: Vec<Place>,
}

impl TimeGraphs<'_> {
    fn flag(&self, key: &str, base: bool, i: usize) -> bool {
        self.sweeps.value(key, ParamValue::Bool(base), &self.notes[i], self.places[i]) == ParamValue::Bool(true)
    }

    fn ticks(&self, key: &str, base: f64, i: usize) -> f64 {
        self.sweeps.int(key, base as i64, &self.notes[i], self.places[i]) as f64
    }

    fn choice(&self, key: &str, base: usize, i: usize) -> usize {
        match self.sweeps.value(key, ParamValue::Choice(base as u32), &self.notes[i], self.places[i]) {
            ParamValue::Choice(value) => value as usize,
            _ => base,
        }
    }

    fn amount(&self, i: usize, enabled: bool, amount: f64) -> f64 {
        if self.flag("n03", enabled, i) { self.percent("n03.amount", amount, i) } else { 0.0 }
    }

    fn percent(&self, key: &str, base: f64, i: usize) -> f64 {
        self.number(key, base * 100.0, i) / 100.0
    }

    fn number(&self, key: &str, base: f64, i: usize) -> f64 {
        self.sweeps.float(key, base, &self.notes[i], self.places[i])
    }
}

#[derive(Clone, Debug)]
struct Settings {
    speed_mode: bool,
    map: Option<Warp>,
    speed: Curve,
    scale: Option<(f64, usize)>,
    durations: usize,
    per_track: bool,
    seed: u64,
    meter: MeterMap,
    note_ticks: [f64; NOTE_VALUES.len()],
    on: [bool; 22],
    // Function settings.
    w01: Option<Warp>,
    rate02: Curve,
    range02: f64,
    keep02: bool,
    amount03: f64,
    chords03: bool,
    grid04: usize,
    ratio04: f64,
    kind05: usize,
    amount05: f64,
    pins06: Vec<(f64, f64)>,
    unit07: usize,
    w07: Option<Warp>,
    w08: Option<Warp>,
    exp09: f64,
    amount09: f64,
    tol10: f64,
    amount10: f64,
    c11: Curve,
    range11: f64,
    order11: bool,
    c12: Curve,
    range12: f64,
    norm12: usize,
    max_key: f64,
    by13: usize,
    step13: f64,
    c13: Curve,
    c14: Curve,
    mono14: bool,
    ref15: usize,
    grid15: usize,
    key15: u8,
    amount15: f64,
    reach15: f64,
    c16: Curve,
    anchor16: usize,
    exp17: f64,
    c17: Curve,
    keep17: bool,
    count18: usize,
    which18: usize,
    count19: usize,
    mode19: usize,
    order19: Vec<i64>,
    period20: usize,
    depth20: f64,
    phase20: f64,
    mono20: bool,
    a21: Option<Warp>,
    b21: Option<Warp>,
    order21: usize,
    domain21: usize,
}

fn build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let ctx = b.ctx;
    let mut on = [false; 22];
    for (k, o) in on.iter_mut().enumerate().skip(1) {
        *o = p.flag(&format!("n{k:02}"));
    }
    let mut pins: Vec<(f64, f64)> = Vec::new();
    if on[6] || ctx.sweeps.as_ref().is_some_and(|g| g.drives("n06")) {
        let (from, to) = (p.list("n06.from"), p.list("n06.to"));
        if from.len() != to.len() {
            return Err(TransformError::Invalid(
                "Piecewise elastic time: give as many “moved to” positions as pinned ones.".into(),
            ));
        }
        pins = from.iter().zip(&to).map(|(&a, &b)| (a as f64 / 100.0, b as f64 / 100.0)).collect();
        pins.sort_by(|a, b| a.0.total_cmp(&b.0));
        pins.dedup_by(|a, b| a.0 == b.0);
        // Targets in order (an elastic map never folds back).
        for i in 1..pins.len() {
            if pins[i].1 < pins[i - 1].1 {
                pins[i].1 = pins[i - 1].1;
            }
        }
    }
    let s = Settings {
        speed_mode: p.choice("mode") == 1,
        map: Warp::new(&p.curve("map"), true),
        speed: p.curve("speed"),
        scale: (p.choice("length") == 1).then(|| (p.float("length.pct") / 100.0, p.choice("anchor"))),
        durations: p.choice("durations"),
        per_track: p.flag("per_track"),
        seed: p.seed("seed"),
        meter: ctx.meter.clone(),
        note_ticks: std::array::from_fn(|i| note_value(i, 0, ctx) as f64),
        on,
        w01: Warp::new(&p.curve("n01.curve"), true),
        rate02: p.curve("n02.rate"),
        range02: p.float("n02.range"),
        keep02: p.flag("n02.keep"),
        amount03: p.float("n03.amount") / 100.0,
        chords03: p.flag("n03.chords"),
        grid04: p.choice("n04.grid"),
        ratio04: (p.float("n04.ratio") / 100.0).clamp(0.05, 0.95),
        kind05: p.choice("n05.kind"),
        amount05: p.float("n05.amount") / 100.0,
        pins06: pins,
        unit07: p.choice("n07.unit"),
        w07: Warp::new(&p.curve("n07.curve"), true),
        w08: Warp::new(&p.curve("n08.curve"), true),
        exp09: p.float("n09.exp"),
        amount09: p.float("n09.amount") / 100.0,
        tol10: p.int("n10.tol").max(0) as f64,
        amount10: p.float("n10.amount") / 100.0,
        c11: p.curve("n11.curve"),
        range11: p.int("n11.range") as f64,
        order11: p.flag("n11.order"),
        c12: p.curve("n12.curve"),
        range12: p.int("n12.range") as f64,
        norm12: p.choice("n12.norm"),
        max_key: f64::from(ctx.keys.max_pitch()),
        by13: p.choice("n13.by"),
        step13: p.int("n13.step") as f64,
        c13: p.curve("n13.curve"),
        c14: p.curve("n14.curve"),
        mono14: p.flag("n14.monotone"),
        ref15: p.choice("n15.ref"),
        grid15: p.choice("n15.grid"),
        key15: p.int("n15.key").clamp(0, 255) as u8,
        amount15: p.float("n15.amount") / 100.0,
        reach15: p.int("n15.reach").max(0) as f64,
        c16: p.curve("n16.curve"),
        anchor16: p.choice("n16.anchor"),
        exp17: p.float("n17.exp"),
        c17: p.curve("n17.curve"),
        keep17: p.flag("n17.keep"),
        count18: p.int("n18.count").clamp(1, 4096) as usize,
        which18: p.choice("n18.which"),
        count19: p.int("n19.count").clamp(1, 4096) as usize,
        mode19: p.choice("n19.mode"),
        order19: p.list("n19.order"),
        period20: p.choice("n20.period"),
        depth20: p.float("n20.depth") / 100.0,
        phase20: p.float("n20.phase"),
        mono20: p.flag("n20.monotone"),
        a21: Warp::new(&p.curve("n21.a"), true),
        b21: Warp::new(&p.curve("n21.b"), true),
        order21: p.choice("n21.order"),
        domain21: p.choice("n21.domain"),
    };
    boxed(TimeManipulator { p: s, sweeps: ctx.sweeps.clone() })
}

/// Distinct onsets (sorted) and, per note, the index of its onset.
fn onsets(v: &[Nt]) -> (Vec<f64>, Vec<usize>) {
    let mut o: Vec<f64> = v.iter().map(|n| n.s).collect();
    o.sort_by(f64::total_cmp);
    o.dedup();
    let idx = v.iter().map(|n| o.partition_point(|&x| x < n.s)).collect();
    (o, idx)
}

/// Moves each note by its own delta (lengths kept).
fn shift(v: &mut [Nt], d: impl Fn(&Nt) -> f64) {
    for n in v.iter_mut() {
        let k = d(n);
        n.s += k;
        n.e += k;
    }
}

/// Maps both ends through `f` (a position map).
fn map_pos(v: &mut [Nt], f: impl Fn(f64) -> f64) {
    for n in v.iter_mut() {
        map_ends(n, &f);
    }
}

fn map_ends(note: &mut Nt, f: impl Fn(f64) -> f64) {
    note.s = f(note.s);
    note.e = f(note.e);
}

/// Moves each distinct onset to `target[k]` blended by `a`; notes keep their lengths and move with their onset.
fn move_onsets(v: &mut [Nt], o: &[f64], idx: &[usize], target: &[f64], a: f64) {
    for (n, &k) in v.iter_mut().zip(idx) {
        let d = (target[k] - o[k]) * a;
        n.s += d;
        n.e += d;
    }
}

/// Signed delay from a curve value (0.5 = none).
fn signed(y: f64) -> f64 {
    (2.0 * y.clamp(0.0, 1.0) - 1.0).clamp(-1.0, 1.0)
}

fn nearest(onset: f64, left: Option<f64>, right: Option<f64>) -> f64 {
    match (left, right) {
        (Some(l), Some(r)) if r - onset < onset - l => r,
        (Some(l), _) => l,
        (None, Some(r)) => r,
        (None, None) => onset,
    }
}

/// Add eligible reference notes as each pitch threshold is reached. The tree orders their original onsets without
/// storing one copy of all the references for every distinct graph value.
fn keyed_references(v: &[Nt], notes: &[TNote], keys: &[Option<u8>]) -> Vec<f64> {
    let mut targets: Vec<_> = v.iter().map(|n| n.s).collect();
    let Some(max_key) = keys.iter().copied().flatten().max() else {
        return targets;
    };
    let mut ordered: Vec<_> = (0..v.len()).collect();
    ordered.sort_unstable_by(|&a, &b| v[a].s.total_cmp(&v[b].s));
    let mut candidates: [Vec<usize>; 256] = std::array::from_fn(|_| Vec::new());
    let mut queries: [Vec<usize>; 256] = std::array::from_fn(|_| Vec::new());
    for (rank, &j) in ordered.iter().enumerate() {
        let pitch = notes[v[j].i].pitch;
        if pitch <= max_key {
            candidates[pitch as usize].push(rank);
        }
        if let Some(key) = keys[j] {
            queries[key as usize].push(rank);
        }
    }
    let mut active = BTreeSet::new();
    let at = |&rank: &usize| v[ordered[rank]].s;
    for (eligible, queries) in candidates.into_iter().zip(queries).take(usize::from(max_key) + 1) {
        active.extend(eligible);
        for rank in queries {
            let j = ordered[rank];
            let left = active.range(..rank).next_back().map(at);
            let right = active.range(rank..).next().map(at);
            targets[j] = nearest(v[j].s, left, right);
        }
    }
    targets
}

fn permutation_destinations(count: usize, mode: usize, seed: u64, explicit: &[i64]) -> Vec<u16> {
    let mut order: Vec<_> = (0..count).collect();
    if mode == 1 {
        let mut rng = Rng::new(hash(&[seed, 0x5449_4D45, count as u64]));
        for i in (1..count).rev() {
            let j = (rng.unit() * (i + 1) as f64) as usize;
            order.swap(i, j.min(i));
        }
    } else {
        order.clear();
        let mut seen = vec![false; count];
        for &value in explicit {
            let i = value.saturating_sub(1).max(0) as usize;
            if i < count && !seen[i] {
                seen[i] = true;
                order.push(i);
            }
        }
        order.extend((0..count).filter(|&i| !seen[i]));
    }
    let mut destinations = vec![0; count];
    for (new, old) in order.into_iter().enumerate() {
        destinations[old] = new as u16;
    }
    destinations
}

impl TimeManipulator {
    /// The base graph and length policy over one range of length `len`.
    fn base(&self, v: &mut [Nt], len: f64) {
        let p = &self.p;
        if p.speed_mode {
            let span = 2.0;
            let w = Warp::cumulative(|u| 2f64.powf(span * signed(p.speed.eval(u))), p.scale.is_none());
            map_pos(v, |x| len * w.at(x / len));
        } else if let Some(w) = &p.map {
            map_pos(v, |x| len * w.at(x / len));
        }
        if let Some((k, anchor)) = p.scale {
            let a = match anchor {
                1 => len,
                2 => len / 2.0,
                _ => 0.0,
            };
            map_pos(v, |x| a + (x - a) * k);
        }
    }

    /// The functions in order over one range of length `len`; `src` gives
    /// each note's attributes; `t0` is the range's song tick.
    fn functions(&self, v: &mut [Nt], len: f64, t0: f64, src: &Source, graphs: Option<&TimeGraphs<'_>>) {
        let p = &self.p;
        let notes = &src.notes;
        let unit = |x: f64| (x / len).clamp(0.0, 1.0);
        let active = |stage: usize, key| p.on[stage] || graphs.is_some_and(|g| g.sweeps.drives(key));
        let enabled = |stage: usize, key, n: &Nt| graphs.map_or(p.on[stage], |g| g.flag(key, p.on[stage], n.i));
        let ticks = |key, base, n: &Nt| graphs.map_or(base, |g| g.ticks(key, base, n.i));
        let choice = |key, base, n: &Nt| graphs.map_or(base, |g| g.choice(key, base, n.i));
        let percent = |key, base, n: &Nt| graphs.map_or(base, |g| g.percent(key, base, n.i));
        let number = |key, base, n: &Nt| graphs.map_or(base, |g| g.number(key, base, n.i));
        let flag = |key, base, n: &Nt| graphs.map_or(base, |g| g.flag(key, base, n.i));
        if active(1, "n01")
            && let Some(w) = &p.w01
        {
            for n in v.iter_mut().filter(|n| enabled(1, "n01", n)) {
                map_ends(n, |x| len * w.at(x / len));
            }
        }
        if p.on[2] {
            let r = p.range02;
            let w = Warp::cumulative(|u| 2f64.powf(r * signed(p.rate02.eval(u))), p.keep02);
            map_pos(v, |x| len * w.at(x / len));
        }
        if active(3, "n03") {
            let amount = |n: &Nt| graphs.map_or(p.amount03, |g| g.amount(n.i, p.on[3], p.amount03));
            if p.chords03 {
                let (o, idx) = onsets(v);
                if o.len() > 1 {
                    let (a, b) = (o[0], o[o.len() - 1]);
                    let t: Vec<f64> = (0..o.len()).map(|k| a + (b - a) * k as f64 / (o.len() - 1) as f64).collect();
                    if graphs.is_some() {
                        // All notes starting together take the value at the
                        // first note of their chord and move as one unit.
                        let mut chord_amounts = vec![None; o.len()];
                        for (note, k) in v.iter_mut().zip(idx) {
                            let a = *chord_amounts[k].get_or_insert_with(|| amount(note));
                            let shift = (t[k] - o[k]) * a;
                            note.s += shift;
                            note.e += shift;
                        }
                    } else {
                        move_onsets(v, &o, &idx, &t, p.amount03);
                    }
                }
            } else {
                let mut ord: Vec<usize> = (0..v.len()).collect();
                ord.sort_by(|&x, &y| v[x].s.total_cmp(&v[y].s).then(notes[v[x].i].pitch.cmp(&notes[v[y].i].pitch)));
                if ord.len() > 1 {
                    let (a, b) = (v[ord[0]].s, v[ord[ord.len() - 1]].s);
                    let m = (ord.len() - 1) as f64;
                    for (k, &j) in ord.iter().enumerate() {
                        let d = (a + (b - a) * k as f64 / m - v[j].s) * amount(&v[j]);
                        v[j].s += d;
                        v[j].e += d;
                    }
                }
            }
        }
        if active(4, "n04") {
            shift(v, |n| {
                if !enabled(4, "n04", n) {
                    return 0.0;
                }
                let g2 = 2.0 * p.note_ticks[choice("n04.grid", p.grid04, n)];
                let r = percent("n04.ratio", p.ratio04, n).clamp(0.05, 0.95);
                let abs = t0 + n.s;
                let base = (abs / g2).floor() * g2;
                let phi = (abs - base) / g2;
                let to = if phi < 0.5 { phi / 0.5 * r } else { r + (phi - 0.5) / 0.5 * (1.0 - r) };
                base + to * g2 - abs
            });
        }
        if active(5, "n05") {
            for n in v.iter_mut().filter(|n| enabled(5, "n05", n)) {
                let a = percent("n05.amount", p.amount05, n);
                if a == 0.0 {
                    continue;
                }
                let kind = choice("n05.kind", p.kind05, n);
                map_ends(n, |x| {
                    let u = unit(x);
                    let to = match kind {
                        1 => {
                            let c = 6.0 * a;
                            if c.abs() < 1e-9 { u } else { (c * u).exp_m1() / c.exp_m1() }
                        }
                        2 => u - a / (2.0 * PI) * (2.0 * PI * u).sin(),
                        _ => u.powf(2f64.powf(2.0 * a)),
                    };
                    len * to
                });
            }
        }
        if active(6, "n06") {
            let mut pts = vec![(0.0, 0.0)];
            pts.extend(p.pins06.iter().copied().filter(|q| q.0 > 0.0 && q.0 < 1.0));
            pts.push((1.0, 1.0));
            let f = move |u: f64| -> f64 {
                let k = pts.partition_point(|q| q.0 <= u).clamp(1, pts.len() - 1);
                let (a, b) = (pts[k - 1], pts[k]);
                if b.0 <= a.0 { b.1 } else { a.1 + (b.1 - a.1) * (u - a.0) / (b.0 - a.0) }
            };
            for n in v.iter_mut().filter(|n| enabled(6, "n06", n)) {
                map_ends(n, |x| len * f(unit(x)));
            }
        }
        if active(7, "n07")
            && let Some(w) = &p.w07
        {
            for n in v.iter_mut().filter(|n| enabled(7, "n07", n)) {
                let u = p.note_ticks[choice("n07.unit", p.unit07, n)];
                map_ends(n, |x| {
                    let abs = t0 + x;
                    let base = (abs / u).floor() * u;
                    base + u * w.at((abs - base) / u) - t0
                });
            }
        }
        if active(8, "n08")
            && let Some(w) = &p.w08
        {
            for n in v.iter_mut().filter(|n| enabled(8, "n08", n)) {
                map_ends(n, |x| {
                    let abs = (t0 + x).max(0.0);
                    let (bs, bl) = bar_bounds(&p.meter, abs.floor() as u64);
                    let (bs, bl) = (bs as f64, bl.max(1) as f64);
                    bs + bl * w.at((abs - bs) / bl) - t0
                });
            }
        }
        if active(9, "n09") {
            let mut ord: Vec<usize> = (0..v.len()).collect();
            ord.sort_by(|&x, &y| {
                v[x].s.total_cmp(&v[y].s).then(notes[v[x].i].pitch.cmp(&notes[v[y].i].pitch)).then(x.cmp(&y))
            });
            if ord.len() > 1 {
                let (a, b) = (v[ord[0]].s, v[ord[ord.len() - 1]].s);
                let w: Vec<f64> = ord
                    .iter()
                    .map(|&j| {
                        let n = &v[j];
                        let power = graphs.map_or(p.exp09, |g| g.number("n09.exp", p.exp09, n.i));
                        (n.e - n.s).max(1.0).powf(power)
                    })
                    .collect();
                let total: f64 = w[..w.len() - 1].iter().sum::<f64>().max(1e-12);
                let mut at = a;
                for (k, &j) in ord.iter().enumerate() {
                    let n = &mut v[j];
                    // A disabled note keeps its position and still
                    // contributes its gate to the progression's spacing.
                    if enabled(9, "n09", n) {
                        let amount = graphs.map_or(p.amount09, |g| g.percent("n09.amount", p.amount09, n.i));
                        let d = (at - n.s) * amount;
                        n.s += d;
                        n.e += d;
                    }
                    at += (b - a) * w[k] / total;
                }
            }
        }
        if active(10, "n10") {
            let mut ord: Vec<usize> = (0..v.len()).collect();
            ord.sort_by(|&x, &y| v[x].s.total_cmp(&v[y].s));
            // The first onset determines membership and controls the chord's move.
            let mut chord = vec![0usize; v.len()];
            let mut starts: Vec<(f64, f64)> = Vec::new();
            let mut tolerance = 0.0;
            for &j in &ord {
                let n = &v[j];
                if starts.last().is_none_or(|&(start, _)| n.s - start > tolerance) {
                    tolerance = ticks("n10.tol", p.tol10, n);
                    let amount = if enabled(10, "n10", n) {
                        graphs.map_or(p.amount10, |g| g.percent("n10.amount", p.amount10, n.i))
                    } else {
                        0.0
                    };
                    starts.push((n.s, amount));
                }
                chord[j] = starts.len() - 1;
            }
            if starts.len() > 1 {
                let (a, b) = (starts[0].0, starts[starts.len() - 1].0);
                let m = (starts.len() - 1) as f64;
                for (c, (start, amount)) in starts.iter_mut().enumerate() {
                    *start = (a + (b - a) * c as f64 / m - *start) * *amount;
                }
                for (c, n) in chord.into_iter().zip(v.iter_mut()) {
                    let d = starts[c].0;
                    n.s += d;
                    n.e += d;
                }
            }
        }
        if active(11, "n11") {
            let before = p.order11.then(|| v.iter().map(|n| n.s).collect::<Vec<_>>());
            shift(v, |n| {
                if enabled(11, "n11", n) {
                    signed(p.c11.eval(f64::from(notes[n.i].vel) / 127.0)) * ticks("n11.range", p.range11, n)
                } else {
                    0.0
                }
            });
            if let Some(before) = before {
                keep_order(v, &before);
            }
        }
        if active(12, "n12") {
            let (lo, hi) =
                v.iter().map(|n| notes[n.i].pitch).fold((u8::MAX, 0), |(lo, hi), pitch| (lo.min(pitch), hi.max(pitch)));
            let (lo, span) = (f64::from(lo), f64::from(hi.saturating_sub(lo).max(1)));
            shift(v, |n| {
                if !enabled(12, "n12", n) {
                    return 0.0;
                }
                let pitch = f64::from(notes[n.i].pitch);
                let x = if choice("n12.norm", p.norm12, n) == 1 { pitch / p.max_key } else { (pitch - lo) / span };
                signed(p.c12.eval(x)) * ticks("n12.range", p.range12, n)
            });
        }
        if active(13, "n13") {
            let lane = |n: &Nt, by: usize| -> u64 {
                let t = &notes[n.i];
                if by == 1 {
                    src.tracks
                        .get(usize::from(t.track))
                        .and_then(|tr| tr.subs.iter().position(|s| s.0 == t.sub))
                        .unwrap_or(0) as u64
                        + (u64::from(t.track) << 32)
                } else {
                    u64::from(t.track)
                }
            };
            let mut ranks = [Vec::new(), Vec::new()];
            let driven = graphs.is_some_and(|g| g.sweeps.drives("n13.by"));
            for (by, lanes) in ranks.iter_mut().enumerate() {
                if driven || by == p.by13 {
                    lanes.extend(v.iter().map(|n| lane(n, by)));
                    lanes.sort_unstable();
                    lanes.dedup();
                }
            }
            shift(v, |n| {
                if enabled(13, "n13", n) {
                    let by = choice("n13.by", p.by13, n);
                    let lanes = &ranks[by];
                    let m = (lanes.len().max(2) - 1) as f64;
                    let k = lanes.binary_search(&lane(n, by)).unwrap_or(0) as f64;
                    k * ticks("n13.step", p.step13, n) * p.c13.eval(k / m)
                } else {
                    0.0
                }
            });
        }
        if active(14, "n14") {
            let (o, idx) = onsets(v);
            if o.len() > 1 {
                let (a, b) = (o[0], o[o.len() - 1]);
                let m = (o.len() - 1) as f64;
                let mut t: Vec<f64> = (0..o.len()).map(|k| a + (b - a) * p.c14.eval(k as f64 / m)).collect();
                if let Some(g) = graphs.filter(|g| g.sweeps.drives("n14") || g.sweeps.drives("n14.monotone")) {
                    let mut policy = vec![None; o.len()];
                    for (&onset, n) in idx.iter().zip(v.iter()) {
                        policy[onset].get_or_insert_with(|| {
                            (g.flag("n14", p.on[14], n.i), g.flag("n14.monotone", p.mono14, n.i))
                        });
                    }
                    // Disabled onsets are fixed. Fit each enabled span
                    // between its neighboring fixed anchors.
                    let mut from = 0;
                    let mut lower = f64::NEG_INFINITY;
                    for (boundary, active) in
                        policy.iter().map(|rule| rule.unwrap().0).chain(std::iter::once(false)).enumerate()
                    {
                        if active {
                            continue;
                        }
                        let upper = o.get(boundary).copied().unwrap_or(f64::INFINITY);
                        for k in from..boundary {
                            if policy[k].unwrap().1 {
                                t[k] = t[k].max(lower).min(upper);
                            }
                            lower = t[k];
                        }
                        if boundary < o.len() {
                            t[boundary] = upper;
                            lower = upper;
                        }
                        from = boundary + 1;
                    }
                } else if p.mono14 {
                    for k in 1..t.len() {
                        t[k] = t[k].max(t[k - 1]);
                    }
                }
                move_onsets(v, &o, &idx, &t, 1.0);
            }
        }
        if active(15, "n15") {
            let driven = |key| graphs.is_some_and(|g| g.sweeps.drives(key));
            let variable_ref = driven("n15.ref");
            let variable_key = driven("n15.key");
            let ref_for = |n: &Nt| choice("n15.ref", p.ref15, n);
            let sorted = |mut refs: Vec<f64>| {
                refs.sort_unstable_by(f64::total_cmp);
                refs.dedup();
                refs
            };
            let bass = if variable_ref || p.ref15 == 1 {
                let mut lowest = BTreeMap::<i64, u8>::new();
                for n in v.iter() {
                    let key = notes[n.i].pitch;
                    lowest.entry(n.s.round() as i64).and_modify(|old| *old = (*old).min(key)).or_insert(key);
                }
                let refs = v
                    .iter()
                    .filter(|n| lowest.get(&(n.s.round() as i64)) == Some(&notes[n.i].pitch))
                    .map(|n| n.s)
                    .collect();
                sorted(refs)
            } else {
                Vec::new()
            };
            let (fixed, varying) = if !variable_ref && p.ref15 < 2 {
                (Vec::new(), None)
            } else if variable_key {
                let keys: Vec<_> = v
                    .iter()
                    .map(|n| {
                        (enabled(15, "n15", n) && ref_for(n) == 2)
                            .then(|| ticks("n15.key", f64::from(p.key15), n) as u8)
                    })
                    .collect();
                (Vec::new(), Some(keyed_references(v, notes, &keys)))
            } else {
                let refs = v.iter().filter(|n| notes[n.i].pitch <= p.key15).map(|n| n.s).collect();
                (sorted(refs), None)
            };
            let from = |refs: &[f64], onset| {
                let i = refs.partition_point(|&tick| tick < onset);
                nearest(onset, i.checked_sub(1).map(|i| refs[i]), refs.get(i).copied())
            };
            for (i, n) in v.iter_mut().enumerate().filter(|(_, n)| enabled(15, "n15", n)) {
                let target = match ref_for(n) {
                    0 => {
                        let grid = p.note_ticks[choice("n15.grid", p.grid15, n)];
                        ((t0 + n.s) / grid).round() * grid - t0
                    }
                    1 => from(&bass, n.s),
                    _ => varying.as_ref().map_or_else(|| from(&fixed, n.s), |targets| targets[i]),
                };
                let delta = target - n.s;
                if delta.abs() <= ticks("n15.reach", p.reach15, n) {
                    let offset = delta * percent("n15.amount", p.amount15, n);
                    n.s += offset;
                    n.e += offset;
                }
            }
        }
        if active(16, "n16") {
            for n in v.iter_mut() {
                if !enabled(16, "n16", n) {
                    continue;
                }
                let d = n.e - n.s;
                let f = 4f64.powf(signed(p.c16.eval(unit(n.s))));
                let d2 = d * f;
                match choice("n16.anchor", p.anchor16, n) {
                    1 => {
                        let m = (n.s + n.e) / 2.0;
                        n.s = m - d2 / 2.0;
                        n.e = m + d2 / 2.0;
                    }
                    2 => n.s = n.e - d2,
                    _ => n.e = n.s + d2,
                }
            }
        }
        if active(17, "n17") {
            let (o, idx) = onsets(v);
            if o.len() > 2 {
                let settings =
                    graphs.filter(|g| ["n17", "n17.exp", "n17.keep"].iter().any(|key| g.sweeps.drives(key))).map(|g| {
                        let mut settings = vec![None; o.len() - 1];
                        for (&k, note) in idx.iter().zip(v.iter()) {
                            if let Some(gap) = settings.get_mut(k) {
                                gap.get_or_insert_with(|| {
                                    (
                                        g.flag("n17", p.on[17], note.i),
                                        g.number("n17.exp", p.exp17, note.i),
                                        g.flag("n17.keep", p.keep17, note.i),
                                    )
                                });
                            }
                        }
                        settings
                    });
                let (mut old_total, mut new_total) = (0.0, 0.0);
                let new: Vec<(f64, bool)> = o
                    .windows(2)
                    .enumerate()
                    .map(|(i, w)| {
                        let original = w[1] - w[0];
                        let (enabled, power, keep) =
                            settings.as_ref().and_then(|settings| settings[i]).unwrap_or((p.on[17], p.exp17, p.keep17));
                        if !enabled {
                            return (original, false);
                        }
                        let gap = original.powf(power) * 2.0 * p.c17.eval(unit(w[0])).max(0.0);
                        if keep {
                            old_total += original;
                            new_total += gap;
                        }
                        (gap, keep)
                    })
                    .collect();
                let mut t = Vec::with_capacity(o.len());
                t.push(o[0]);
                for (i, (gap, keep)) in new.into_iter().enumerate() {
                    let gap = match (keep, new_total > 0.0) {
                        (true, true) => gap * (old_total / new_total),
                        (true, false) => o[i + 1] - o[i],
                        _ => gap,
                    };
                    t.push(t[i] + gap);
                }
                move_onsets(v, &o, &idx, &t, 1.0);
            }
        }
        if active(18, "n18") {
            for n in v.iter_mut().filter(|n| enabled(18, "n18", n)) {
                let count = ticks("n18.count", p.count18 as f64, n) as usize;
                let seg = len / count as f64;
                let j = ((n.s / seg).floor() as usize).min(count - 1);
                let mirrored = match choice("n18.which", p.which18, n) {
                    1 => true,
                    2 => j % 2 == 0,
                    _ => j % 2 == 1,
                };
                if mirrored && seg > 0.0 {
                    let (a, b) = (j as f64 * seg, (j + 1) as f64 * seg);
                    let (s, e) = (n.s, n.e);
                    n.s = a + b - e;
                    n.e = a + b - s;
                }
            }
        }
        if active(19, "n19") {
            // Each count has at most two stored permutations of 1–4096
            // short indices. Reverse and rotation need no table.
            let mut destinations = FastMap::default();
            for n in v.iter_mut().filter(|n| enabled(19, "n19", n)) {
                let count = ticks("n19.count", p.count19 as f64, n) as usize;
                let segment = len / count as f64;
                let source = ((n.s / segment).floor() as usize).min(count - 1);
                let mode = choice("n19.mode", p.mode19, n);
                let target = match mode {
                    1 | 3 => usize::from(
                        destinations
                            .entry((count, mode))
                            .or_insert_with(|| permutation_destinations(count, mode, p.seed, &p.order19))[source],
                    ),
                    2 => (source + count - 1) % count,
                    _ => count - 1 - source,
                };
                let delta = (target as f64 - source as f64) * segment;
                n.s += delta;
                n.e += delta;
            }
        }
        if active(20, "n20") {
            for n in v.iter_mut().filter(|n| enabled(20, "n20", n)) {
                let depth = percent("n20.depth", p.depth20, n);
                if depth == 0.0 {
                    continue;
                }
                let per = p.note_ticks[choice("n20.period", p.period20, n)];
                let phase = number("n20.phase", p.phase20, n) * PI / 180.0;
                let d = if flag("n20.monotone", p.mono20, n) { depth * per / (2.0 * PI) } else { depth * per };
                map_ends(n, |x| x + d * ((2.0 * PI * (t0 + x) / per + phase).sin() - phase.sin()));
            }
        }
        if active(21, "n21") {
            let f = |w: &Option<Warp>, u: f64| w.as_ref().map_or(u, |w| w.at(u));
            for n in v.iter_mut().filter(|n| enabled(21, "n21", n)) {
                let (first, second) =
                    if choice("n21.order", p.order21, n) == 1 { (&p.b21, &p.a21) } else { (&p.a21, &p.b21) };
                if choice("n21.domain", p.domain21, n) == 1 {
                    map_ends(n, |x| {
                        let u = unit(x);
                        len * (u + (f(first, u) - u) + (f(second, u) - u))
                    });
                } else {
                    map_ends(n, |x| len * f(second, f(first, unit(x))));
                }
            }
        }
    }
}

/// Pushes notes later where needed so their onsets keep the order they had.
fn keep_order(v: &mut [Nt], before: &[f64]) {
    let mut ord: Vec<usize> = (0..v.len()).collect();
    ord.sort_by(|&a, &b| before[a].total_cmp(&before[b]).then(a.cmp(&b)));
    let mut last = f64::NEG_INFINITY;
    for j in ord {
        if v[j].s < last {
            let d = last - v[j].s;
            v[j].s += d;
            v[j].e += d;
        }
        last = v[j].s;
    }
}

impl Kernel for TimeManipulator {
    fn growth(&self) -> Growth {
        Growth::Map
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let notes = &src.notes;
        if notes.is_empty() {
            return out.check();
        }
        let graphs = self.sweeps.as_deref().map(|sweeps| TimeGraphs { sweeps, notes, places: note_places(src) });
        // The ranges: one for every track, or one per track.
        let mut groups: std::collections::BTreeMap<u16, Vec<usize>> = Default::default();
        for (i, n) in notes.iter().enumerate() {
            let k = if self.p.per_track { n.track } else { 0 };
            groups.entry(k).or_default().push(i);
        }
        let mut planned: Vec<(f64, f64)> = vec![(0.0, 0.0); notes.len()];
        for idx in groups.values() {
            let t0 = idx.iter().map(|&i| notes[i].start).min().unwrap_or(0);
            let t1 = idx.iter().map(|&i| notes[i].end()).max().unwrap_or(t0 + 1);
            let len = (t1 - t0).max(1) as f64;
            let mut v: Vec<Nt> = idx
                .iter()
                .map(|&i| Nt { s: (notes[i].start - t0) as f64, e: (notes[i].end() - t0) as f64, i })
                .collect();
            self.base(&mut v, len);
            self.functions(&mut v, len, t0 as f64, src, graphs.as_ref());
            for n in &v {
                planned[n.i] = (t0 as f64 + n.s, t0 as f64 + n.e);
            }
        }
        for (i, n) in notes.iter().enumerate() {
            let (s, e) = planned[i];
            let (s, e) = if e < s { (e, s) } else { (s, e) };
            let d0 = n.dur as f64;
            let (s, e) = match self.p.durations {
                1 => (s, s + d0),
                2 => (e - d0, e),
                _ => (s, e),
            };
            let start = s.round().max(0.0);
            let end = e.round().max(start + 1.0);
            if !out.emit(start as i128, (end - start) as i128, i64::from(n.pitch), i64::from(n.vel), n) {
                break;
            }
        }
        out.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warps_are_monotone_and_the_identity_is_skipped() {
        assert!(Warp::new(&Curve::identity(), true).is_none());
        let w = Warp::new(&Curve::new(vec![(0.0, 0.0), (0.4, 0.8), (0.6, 0.2), (1.0, 1.0)]), true).unwrap();
        let mut last = -1.0;
        for i in 0..=100 {
            let y = w.at(f64::from(i) / 100.0);
            assert!(y >= last);
            last = y;
        }
        let c = Warp::cumulative(|_| 1.0, true);
        assert!((c.at(0.37) - 0.37).abs() < 1e-12, "a constant speed is the identity");
    }
}
