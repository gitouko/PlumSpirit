//! Note Outline (V09-S46, contract §136 – §138): notes tracing the boundary of the selected note art, computed
//! **exactly** on row intervals ([`RowMask`]: the art's sorted tick intervals per pitch row) — never note against note
//! and never on a capped cell grid (Contour Trace's v0.8 grid is the coarse, cell-based counterpart).
//!
//! Per track slot, with a cell of Resolution ticks × one row:
//!
//! * the art A is the union of the notes' rectangles (optionally quantized outward to the cell grid), simplified when
//!   asked (a closing by a box of the Simplification: gaps, holes and notches up to about twice its size are bridged,
//!   so a mosaic of short notes is traced as one silhouette — art is never removed);
//! * **Outer** = D(A, offset + thickness) − D(A, offset), **Inner** = E(A, offset) − E(A, offset + thickness), **Both**
//!   their union — D / E dilation and erosion by a box (square corners) or a diamond (cut corners) of Thickness along
//!   time (cells) and across pitch (rows), `spatial::Shape`; the keyboard's ends and the time before the art are
//!   outside;
//! * Cut before the first note / after the last clips the outline to the art's span; the art is kept (carved where an
//!   inner outline lies, so no two notes overlap) or dropped;
//! * each outline interval becomes a note (or dashes on an absolute dash + gap grid) with the attributes of the
//!   **nearest art note** (rows × cell + the time gap; a search widening row by row), its velocity scaled or fixed, a
//!   subchannel step, a delay and a gate.
//!
//! Control Sweeps act per art note: thickness and offset by the note the outline grows from (the outline is the union
//! of each level's band minus the whole art's inner part, so no edges appear between levels), the attributes by each
//! piece's nearest note.
//!
//! **v1.2 functions** (ids `n01` – `n21`, controls `nNN.*`; all off keeps the v0.9 outline exactly): n01 – n03 pick the
//! bands (they override the Outline choice); n04 / n05 / n20 scale each art note's thickness by its time, its key and
//! its distance from the ends; n07 rounds the corners (the band shape is a box ⊕ diamond octagon); n09 adds rings and
//! n10 splits the band into unit-distance layers whose velocity fades; n16 keeps chosen connected components of the
//! art, n17 only the boundaries of holes, n18 only the outer silhouette (holes filled); n19 keeps one side; n08 turns
//! the outline into steps; then per piece: n15 boundary noise (growing only into free space, inner pieces only shrink),
//! n06 a cell pattern of dashes, n11 the nearest note's length (and exact velocity, a row weight for the nearest
//! search), n14 splits, n13 thins, n12 spreads Subchannels and n21 shapes velocity / gate along the outline's time.
//!
//! **Preflight (§138)**: the masks cost O(intervals · rows reached); the loose bound (intervals × the rows a band
//! reaches, dashes over the span) is used while under the warning size, else the output is counted exactly from the
//! masks before anything is emitted.

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::super::param::*;
use super::super::preflight::{Estimate, Growth};
use super::super::registry::{BuildCtx, Family, FunctionSpec, ToolDef, ToolSpec};
use super::super::rng::{Rng, hash};
use super::super::spatial::{RowMask, Shape};
use super::super::sweep::note_places;
use super::super::{Ctx, Kernel, Output, Source, SourceTrack, TNote, TransformError};
use super::xgeom::{sub_stepped, vel_scaled};
use super::xgrid::{by_slot, span_of};
use super::{NOTE_VALUES, boxed, note_value};

pub const NOTE_OUTLINE: ToolDef = ToolDef { id: "note_outline", spec: outline_spec, build: outline_build };

/// The outline modes (§137).
pub const MODES: &[&str] = &["Outer Outline", "Inner Outline", "Both"];
const CORNERS: &[&str] = &["Square corners (box)", "Cut corners (diamond)"];
const VELS: &[&str] = &["From the nearest art note (scaled)", "Fixed"];
/// Most different (thickness, offset) levels Control Sweeps may give one
/// slot (each costs a dilation / erosion of the art).
pub const MAX_LEVELS: usize = 64;
const MAX_THICK_X: i64 = 64;
const MAX_THICK_Y: i64 = 16;
const MAX_OFFSET: i64 = 64;
const MAX_SIMPLIFY: i64 = 32;

/// B1-0066: the tooltips of this tool's controls (each checked against its kernel).
const NOTE_OUTLINE_HELP: &[(&str, &str)] = &[
    ("mode", "Where the outline goes: around the outside of the note art, along the inside of its edge, or both."),
    ("thick_x", "How thick the outline is along time, in cells (0 = no thickness that way)."),
    ("thick_y", "How thick the outline is across pitch, in rows (0 = no thickness that way)."),
    ("offset", "How far the outline stays away from the art, in cells and rows."),
    ("res", "The length of one cell in time; the outline is built on this grid (Snap uses the Piano Roll's snap)."),
    ("res.ticks", "The cell length in ticks, used when Resolution is set to Custom Ticks."),
    ("quantize", "Snaps the art to the cell grid before tracing it."),
    ("corners", "Square Corners keeps the outline's corners full; Cut Corners rounds them off like a diamond."),
    ("simplify", "Smooths away gaps and notches up to this size, in cells, before tracing."),
    ("cut_start", "Leaves out the part of the outline before the first note."),
    ("cut_end", "Leaves out the part of the outline after the last note."),
    ("keep", "Keeps the note art itself (with an inner outline carved out of it); off leaves only the outline."),
    ("vel.mode", "The outline's velocity: taken from the nearest art note and scaled, or one fixed value."),
    ("vel.scale", "The outline's velocity as a share of the nearest art note's."),
    ("vel", "The velocity of every outline note, used with Fixed."),
    ("sub_step", "How many subchannel positions the outline moves from the art (0 = the same color)."),
    ("delay", "Moves the outline later in time, in ticks."),
    ("gate", "The outline notes' length as a share of their cell."),
    ("dash", "Breaks the outline into dashes this long, in ticks (0 = a solid outline)."),
    ("gap", "The length of the gaps between dashes, in ticks."),
    ("n01", "Puts the outline along the inside of the art's edge (with n02 / n03 this replaces the Outline choice)."),
    ("n02", "Puts the outline around the outside of the art (with n01 / n03 this replaces the Outline choice)."),
    ("n03", "Puts outlines both inside and outside the art's edge."),
    (
        "n04",
        "Changes the thickness along time: each art note's band is scaled from the start value to the end value by its place in the selection.",
    ),
    ("n04.from", "The thickness at the start of the selection, as a share of the set thickness."),
    ("n04.to", "The thickness at the end of the selection, as a share of the set thickness."),
    (
        "n05",
        "Changes the thickness by pitch: each art note's band is scaled from the low value to the high value by its key.",
    ),
    ("n05.low", "The thickness at the lowest selected key, as a share of the set thickness."),
    ("n05.high", "The thickness at the highest selected key, as a share of the set thickness."),
    ("n06", "Breaks the outline into dashes following a pattern of cells (on, off, on, off, …) on an absolute grid."),
    ("n06.cells", "The pattern in cells: the first number is a dash, the second a gap, and so on, repeated."),
    (
        "n07",
        "Rounds the outline's corners: part of the thickness is taken by a diamond, so corners are cut at 45 degrees.",
    ),
    ("n07.amount", "How much of the thickness is rounded: 0 % keeps square corners, 100 % gives a full diamond."),
    (
        "n08",
        "Turns the outline into steps: it is widened to blocks of the step length and height (it never covers the art).",
    ),
    ("n08.cells", "How long one step is, in cells."),
    ("n08.rows", "How high one step is, in rows."),
    (
        "n09",
        "Adds rings: further copies of the band, each one thickness and the ring space farther out (or deeper in).",
    ),
    ("n09.rings", "How many rings there are (1 = the band alone)."),
    ("n09.gap", "The empty space between two rings, in cells and rows."),
    (
        "n10",
        "Fades the velocity with the distance from the art: each ring (or each unit layer of the band) gets its own velocity.",
    ),
    ("n10.near", "The velocity of the layer nearest to the art's edge, as a share."),
    ("n10.far", "The velocity of the layer farthest from the art's edge, as a share."),
    (
        "n11",
        "Copies more from the nearest art note: its velocity exactly, optionally its length, with a chosen weight for rows in the search.",
    ),
    ("n11.row", "How far one row counts in the nearest-note search, in ticks (0 = one cell)."),
    ("n11.exact", "Gives each outline piece the nearest art note's own velocity (no scaling)."),
    ("n11.len", "Cuts each outline piece into notes as long as its nearest art note, one after another."),
    (
        "n12",
        "Spreads the outline over several Subchannels by ring, row, piece order or the side of the art it lies on.",
    ),
    (
        "n12.by",
        "What decides a piece's Subchannel: its ring, its row, its order, or whether it is above, below, before or after its nearest note.",
    ),
    ("n12.count", "How many Subchannels the outline cycles through."),
    ("n12.step", "How many Subchannel positions apart the cycled Subchannels are."),
    ("n13", "Thins the outline: each piece is kept with the given chance (from the seed)."),
    ("n13.keep", "The share of outline pieces that are kept."),
    ("n13.seed", "The seed of the thinning: the same seed keeps the same pieces."),
    ("n14", "Thickens the outline's note density: each piece is split into several notes."),
    ("n14.parts", "How many equal notes each piece becomes (0 = a note in every cell of the grid)."),
    (
        "n15",
        "Roughens the outline's ends: each piece's start and end move by a random number of cells (from the seed); outer pieces grow only into free space, inner pieces only shrink.",
    ),
    ("n15.cells", "The most a piece's start or end moves, in cells."),
    ("n15.seed", "The seed of the boundary noise."),
    (
        "n16",
        "Outlines only some connected parts of the art (notes touching along time or in neighboring rows belong together).",
    ),
    (
        "n16.which",
        "Which parts are outlined: the largest, the smallest, those with enough notes, or the one holding the first note.",
    ),
    ("n16.min", "The fewest notes a part needs, used with Those With At Least N Notes."),
    ("n17", "Outlines only the edges of holes: the empty areas the art closes in completely."),
    (
        "n18",
        "Outlines only the outer silhouette: holes inside the art are filled first, so their edges get no outline (Hole Boundaries Only wins when both are on).",
    ),
    ("n19", "Keeps the outline on one side of the art only."),
    ("n19.side", "Which side keeps its outline: above, below, before, after, or both of a pair."),
    ("n20", "Tapers the outline toward the ends of the selection: the thickness shrinks over the taper length."),
    ("n20.len", "Over how many cells from each end the thickness grows back to full."),
    ("n20.min", "The thickness at the very ends, as a share."),
    ("n21", "Shapes the outline's velocity and / or gate with an envelope over the selection's time."),
    (
        "n21.shape",
        "The envelope over the selection's time, from its start (left end) to its end (right end): rising, falling, a hill in the middle or a valley in the middle.",
    ),
    ("n21.vel", "Applies the envelope to the outline's velocity."),
    ("n21.gate", "Applies the envelope to the outline's gate."),
    ("n21.min", "The envelope's low point, as a share."),
];

/// The v1.2 functions (contract §022).
pub fn functions() -> Vec<FunctionSpec> {
    let f = |id, name, order| FunctionSpec { id, name, order };
    vec![
        f("n01", "Inner band", 110),
        f("n02", "Outer band", 120),
        f("n03", "Inner and outer bands", 130),
        f("n04", "Thickness by time", 140),
        f("n05", "Thickness by pitch", 150),
        f("n06", "Dash and gap pattern", 160),
        f("n07", "Corner rounding / bevel", 170),
        f("n08", "Chamfered steps", 180),
        f("n09", "Multi-ring contour bands", 190),
        f("n10", "Contour gradient by distance", 200),
        f("n11", "Nearest-source attribute inheritance", 210),
        f("n12", "Outline Subchannel distribution", 220),
        f("n13", "Outline thinning", 230),
        f("n14", "Outline thickening", 240),
        f("n15", "Boundary noise", 250),
        f("n16", "Connected components only", 260),
        f("n17", "Hole boundaries only", 270),
        f("n18", "Outer silhouette only", 280),
        f("n19", "One-sided border", 290),
        f("n20", "Taper at the ends", 300),
        f("n21", "Gate / velocity envelope along the outline", 310),
    ]
}

const SUB_BY: &[&str] = &["Ring", "Row", "Piece order", "Side of the art"];
const COMPONENTS: &[&str] =
    &["The largest", "The smallest", "Those with at least N notes", "The one with the first note"];
const SIDES: &[&str] = &["Above", "Below", "Before", "After", "Above and below", "Before and after"];
const ENVELOPES: &[&str] = &["Rise", "Fall", "Hill", "Valley"];
const MAX_RINGS: i64 = 16;

fn outline_spec() -> ToolSpec {
    let mut p = vec![
        choice("mode", "Outline", MODES, 0),
        int("thick_x", "Thickness along time (cells)", 0, MAX_THICK_X, 1),
        int("thick_y", "Thickness across pitch (rows)", 0, MAX_THICK_Y, 1),
        int("offset", "Offset from the art (cells and rows)", 0, MAX_OFFSET, 0),
        choice("res", "Resolution (one cell)", NOTE_VALUES, 10),
        ticks("res.ticks", "Custom cell (ticks)", 1, 1 << 24, 120),
        flag("quantize", "Quantize the art to the resolution first", false),
        choice("corners", "Corners", CORNERS, 0),
        int("simplify", "Simplification (cells)", 0, MAX_SIMPLIFY, 0),
        flag("cut_start", "Cut the outline before the first note", false),
        flag("cut_end", "Cut the outline after the last note", false),
        flag("keep", "Keep the art (carved where an inner outline lies)", true),
        choice("vel.mode", "Outline velocity", VELS, 0),
        float("vel.scale", "Velocity (of the nearest note)", 1.0, 200.0, 100.0, "%"),
        int("vel", "Fixed velocity", 1, 127, 100),
        int("sub_step", "Subchannel steps (outline)", -64, 64, 0),
        ticks("delay", "Outline delay", 0, 1 << 40, 0),
        float("gate", "Outline gate", 1.0, 100.0, 100.0, "%"),
        ticks("dash", "Dash (0: solid)", 0, 1 << 24, 0),
        ticks("gap", "Dash gap", 0, 1 << 24, 120),
        flag("n01", "Inner band", false),
        flag("n02", "Outer band", false),
        flag("n03", "Inner and outer bands", false),
        flag("n04", "Thickness by time", false),
        float("n04.from", "Thickness at the start", 0.0, 400.0, 100.0, "%"),
        float("n04.to", "Thickness at the end", 0.0, 400.0, 25.0, "%"),
        flag("n05", "Thickness by pitch", false),
        float("n05.low", "Thickness at the lowest key", 0.0, 400.0, 100.0, "%"),
        float("n05.high", "Thickness at the highest key", 0.0, 400.0, 25.0, "%"),
        flag("n06", "Dash and gap pattern", false),
        list("n06.cells", "Pattern (cells: on, off, on, off …)", 0, 4096, 16, &[2, 1]),
        flag("n07", "Corner rounding / bevel", false),
        float("n07.amount", "Rounding", 0.0, 100.0, 50.0, "%"),
        flag("n08", "Chamfered steps", false),
        int("n08.cells", "Step length (cells)", 1, 256, 2),
        int("n08.rows", "Step height (rows)", 1, 64, 2),
        flag("n09", "Multi-ring contour bands", false),
        int("n09.rings", "Rings", 1, MAX_RINGS, 3),
        int("n09.gap", "Space between rings (cells and rows)", 0, 32, 1),
        flag("n10", "Contour gradient by distance", false),
        float("n10.near", "Velocity nearest the art", 1.0, 200.0, 100.0, "%"),
        float("n10.far", "Velocity farthest away", 1.0, 200.0, 40.0, "%"),
        flag("n11", "Nearest-source attribute inheritance", false),
        ticks("n11.row", "One row counts as (ticks; 0 = one cell)", 0, 1 << 24, 0),
        flag("n11.exact", "Copy the velocity exactly", true),
        flag("n11.len", "Take the nearest note's length (repeated)", false),
        flag("n12", "Outline Subchannel distribution", false),
        choice("n12.by", "Distribute by", SUB_BY, 0),
        int("n12.count", "Subchannels", 1, 64, 2),
        int("n12.step", "Subchannel step", -64, 64, 1),
        flag("n13", "Outline thinning", false),
        float("n13.keep", "Keep", 0.0, 100.0, 50.0, "%"),
        seed("n13.seed"),
        flag("n14", "Outline thickening", false),
        int("n14.parts", "Split each piece into (0 = every cell)", 0, 64, 0),
        flag("n15", "Boundary noise", false),
        int("n15.cells", "Jitter (cells)", 0, 64, 1),
        seed("n15.seed"),
        flag("n16", "Connected components only", false),
        choice("n16.which", "Components", COMPONENTS, 0),
        int("n16.min", "At least (notes)", 1, 1 << 20, 4),
        flag("n17", "Hole boundaries only", false),
        flag("n18", "Outer silhouette only", false),
        flag("n19", "One-sided border", false),
        choice("n19.side", "Side", SIDES, 0),
        flag("n20", "Taper at the ends", false),
        int("n20.len", "Taper length (cells)", 1, 4096, 8),
        float("n20.min", "Thickness at the very ends", 0.0, 100.0, 0.0, "%"),
        flag("n21", "Gate / velocity envelope along the outline", false),
        choice("n21.shape", "Envelope", ENVELOPES, 2),
        flag("n21.vel", "Shape the velocity", true),
        flag("n21.gate", "Shape the gate", false),
        float("n21.min", "Envelope low point", 0.0, 100.0, 30.0, "%"),
    ];
    with_help(&mut p, NOTE_OUTLINE_HELP);
    ToolSpec {
        id: "note_outline",
        name: "Note Outline",
        family: Family::Geometry,
        summary: "Adds notes tracing the outline of the selected note art — outside it, inside its edge or both — with a thickness, an offset, simplification and a resolution, exactly on the notes' edges.",
        params: p,
        advanced: Vec::new(),
        functions: functions(),
        needs_selection: true,
        context: false,
    }
}

/// One art note's band geometry (cells along time, rows, cells and rows).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Geo {
    tx: u32,
    ty: u32,
    off: u32,
}

/// One piece's attributes.
#[derive(Clone, Copy, Debug)]
struct Attr {
    vel_scale: f64,
    vel: i64,
    sub: i64,
    delay: u64,
    gate: f64,
    dash: u64,
    gap: u64,
    /// n11: the nearest note's velocity, unscaled.
    exact: bool,
}

/// n11's settings.
#[derive(Clone, Copy, Debug)]
struct Inherit {
    /// Ticks one row counts as in the nearest-note search (0: one cell).
    row: u64,
    exact: bool,
    len: bool,
}

/// The v1.2 functions' settings (all off: the v0.9 outline exactly).
#[derive(Clone, Debug, Default)]
struct Fx {
    by_time: Option<(f64, f64)>,
    by_pitch: Option<(f64, f64)>,
    pattern: Vec<u64>,
    round: Option<f64>,
    steps: Option<(u64, usize)>,
    rings: Option<(u32, u32)>,
    gradient: Option<(f64, f64)>,
    inherit: Option<Inherit>,
    /// (by, count, step)
    subs: Option<(usize, u64, i64)>,
    thin: Option<(f64, u64)>,
    thicken: Option<u32>,
    noise: Option<(u64, u64)>,
    component: Option<(usize, usize)>,
    holes: bool,
    silhouette: bool,
    side: Option<usize>,
    taper: Option<(u64, f64)>,
    /// (shape, velocity, gate, low point)
    envelope: Option<(usize, bool, bool, f64)>,
}

impl Fx {
    fn reshapes(&self) -> bool {
        self.by_time.is_some() || self.by_pitch.is_some() || self.taper.is_some()
    }

    fn per_piece(&self) -> bool {
        !self.pattern.is_empty()
            || self.gradient.is_some()
            || self.inherit.is_some()
            || self.subs.is_some()
            || self.thin.is_some()
            || self.thicken.is_some()
            || self.noise.is_some()
            || self.envelope.is_some()
    }
}

/// What [`Outline::visit`] hands its sink: a kept piece of an art note, or
/// an outline piece (row, start, end, its nearest note, its attributes).
enum Ev<'a> {
    Keep(&'a TNote, u64, u64),
    Piece(usize, u64, u64, &'a TNote, Attr),
}

/// One distance layer of a slot's outline (a ring of n09, a unit layer of n10, or the whole outline).
#[derive(Debug)]
struct Layer {
    mask: RowMask,
    ring: u32,
    of: u32,
}

/// A slot's outline layers (and the inner part to carve from the kept art), in absolute ticks.
#[derive(Debug)]
struct SlotPlan {
    idx: Vec<usize>,
    layers: Vec<Layer>,
    inner: RowMask,
    /// The (simplified) art, for the boundary noise.
    art: RowMask,
    /// The slot's time span (n21).
    span: (u64, u64),
}

#[derive(Debug)]
struct Outline {
    outer: bool,
    inner: bool,
    geo: Geo,
    cell: u64,
    diamond: bool,
    simplify: u32,
    quantize: bool,
    cut_start: bool,
    cut_end: bool,
    keep: bool,
    fixed_vel: bool,
    attr: Attr,
    fx: Fx,
    tracks: Vec<SourceTrack>,
    ctx: Ctx,
    growth: Growth,
    /// The plan an exact count made, for the run that follows it on the same notes (by their fingerprint); the run
    /// takes it, so its memory is freed when the run ends.
    cache: Mutex<Option<(u64, Vec<SlotPlan>)>>,
}

/// A fingerprint of the source notes (FNV-1a over each note's place and
/// slot): the cached plan is reused only for the very same notes.
fn fingerprint(src: &Source) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    eat(src.notes.len() as u64);
    for n in &src.notes {
        eat(n.start);
        eat(n.dur);
        eat(u64::from(n.pitch) | u64::from(n.track) << 16);
    }
    h
}

/// Dashes of `[a, b)` on the absolute grid of `dash` ticks every
/// `dash + gap`: (first period, last period), none when empty.
fn dash_periods(a: u64, b: u64, dash: u64, gap: u64) -> Option<(u64, u64)> {
    let period = dash.saturating_add(gap).max(1);
    if b <= a || dash == 0 {
        return None;
    }
    let first = a / period + u64::from(a % period >= dash);
    let last = (b - 1) / period;
    (first <= last).then_some((first, last))
}

/// Pieces of `[s, e)` outside the sorted intervals `row`.
fn outside(row: &[(u64, u64)], s: u64, e: u64, mut f: impl FnMut(u64, u64) -> bool) -> bool {
    let mut at = s;
    let i = row.partition_point(|x| x.1 <= s);
    for &(a, b) in &row[i..] {
        if a >= e {
            break;
        }
        if a > at && !f(at, a) {
            return false;
        }
        at = at.max(b);
        if at >= e {
            return true;
        }
    }
    if at < e { f(at, e) } else { true }
}

/// Every row of `m` moved `dj` rows (up when positive), rows leaving the keyboard dropped.
fn shift_rows(m: &RowMask, dj: i64) -> RowMask {
    let n = m.row_count();
    let mut rows = vec![Vec::new(); n];
    for (p, r) in m.rows() {
        let q = p as i64 + dj;
        if q >= 0 && (q as usize) < n {
            rows[q as usize].extend_from_slice(r);
        }
    }
    RowMask::from_rows(rows)
}

/// The cells within `rows` rows above / below or `kx` ticks before / after
/// `m` (n19), `m` itself included for the time sides.
fn side_mask(m: &RowMask, sides: [bool; 4], kx: u64, rows: u32) -> RowMask {
    let [up, down, before, after] = sides;
    let mut out = RowMask::from_rows(vec![Vec::new(); m.row_count()]);
    for j in 1..=i64::from(rows.max(1)) {
        if up {
            out = out.union(&shift_rows(m, j));
        }
        if down {
            out = out.union(&shift_rows(m, -j));
        }
    }
    if before || after {
        let mut rows = vec![Vec::new(); m.row_count()];
        for (p, r) in m.rows() {
            rows[p].extend(r.iter().map(|&(a, b)| {
                (if before { a.saturating_sub(kx) } else { a }, if after { b.saturating_add(kx) } else { b })
            }));
        }
        out = out.union(&RowMask::from_rows(rows));
    }
    out
}

/// n08: every block of `rows` rows widened to the `step`-tick grid (the
/// union of its rows, snapped outward, on each of its rows).
fn coarsen(m: &RowMask, step: u64, rows: usize) -> RowMask {
    let n = m.row_count();
    let rows = rows.max(1);
    let step = step.max(1);
    let mut blocks: BTreeMap<usize, Vec<(u64, u64)>> = BTreeMap::new();
    for (p, r) in m.rows() {
        blocks
            .entry(p / rows)
            .or_default()
            .extend(r.iter().map(|&(a, b)| (a / step * step, b.div_ceil(step).saturating_mul(step))));
    }
    let mut out = vec![Vec::new(); n];
    for (blk, iv) in blocks {
        for q in blk * rows..((blk + 1) * rows).min(n) {
            out[q].extend_from_slice(&iv);
        }
    }
    RowMask::from_rows(out)
}

/// Makes the layers disjoint: a cell stays in the first (nearest) layer.
fn disjoint(ls: &mut [RowMask], t1: u64) {
    let mut seen: Option<RowMask> = None;
    for m in ls.iter_mut() {
        if let Some(s) = &seen {
            *m = m.subtract(s, 0, t1);
        }
        seen = Some(match seen {
            Some(s) => s.union(m),
            None => m.clone(),
        });
    }
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn join(parent: &mut [usize], a: usize, b: usize) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        parent[ra.max(rb)] = ra.min(rb);
    }
}

/// n17 / n18: the holes of `art` — the empty areas inside `[0, t1)` that
/// do not reach the keyboard's ends or the time outside (4-connected).
fn holes_of(art: &RowMask, t1: u64) -> RowMask {
    let comp = art.invert(0, t1);
    let n = comp.row_count();
    let mut rv: Vec<&[(u64, u64)]> = vec![&[]; n];
    for (p, r) in comp.rows() {
        rv[p] = r;
    }
    let mut base = vec![0usize; n + 1];
    for p in 0..n {
        base[p + 1] = base[p] + rv[p].len();
    }
    let mut parent: Vec<usize> = (0..base[n]).collect();
    for p in 0..n.saturating_sub(1) {
        let (a, b) = (rv[p], rv[p + 1]);
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if a[i].0 < b[j].1 && b[j].0 < a[i].1 {
                join(&mut parent, base[p] + i, base[p + 1] + j);
            }
            if a[i].1 < b[j].1 {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let mut out_root = vec![false; parent.len()];
    for p in 0..n {
        for (i, &(a, b)) in rv[p].iter().enumerate() {
            if p == 0 || p + 1 == n || a == 0 || b >= t1 {
                let r = find(&mut parent, base[p] + i);
                out_root[r] = true;
            }
        }
    }
    let mut rows = vec![Vec::new(); n];
    for p in 0..n {
        for (i, &iv) in rv[p].iter().enumerate() {
            let r = find(&mut parent, base[p] + i);
            if !out_root[r] {
                rows[p].push(iv);
            }
        }
    }
    RowMask::from_rows(rows)
}

/// n21's envelopes over `u` in [0, 1].
fn envelope(shape: usize, u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    match shape {
        0 => u,
        1 => 1.0 - u,
        2 => 1.0 - (2.0 * u - 1.0).abs(),
        _ => (2.0 * u - 1.0).abs(),
    }
}

/// A seeded unit number for a piece.
fn unit(seed: u64, salt: u64, p: usize, t: u64) -> f64 {
    Rng::new(hash(&[seed, salt, p as u64, t])).unit()
}

/// One art note of a row: start, end and its place in the source.
type ArtNote = (u64, u64, usize);

/// Each row's art notes in start order, and how many of them start by the tick asked last: the pieces of a row are
/// asked for in time order, so the next answer is near.
struct ArtRows(Vec<(Vec<ArtNote>, usize)>);

impl ArtRows {
    /// The last four notes of row `q` that start by tick `t` and the next one.
    fn around(&mut self, q: usize, t: u64) -> &[ArtNote] {
        let (row, at) = &mut self.0[q];
        if row.get(at.wrapping_sub(1)).is_some_and(|n| n.0 > t) {
            *at = 0;
        }
        let mut step = 1;
        while row.get(*at + step - 1).is_some_and(|n| n.0 <= t) {
            *at += step;
            step *= 2;
        }
        let end = row.len().min(*at + step);
        *at += row[*at..end].partition_point(|n| n.0 <= t);
        &row[at.saturating_sub(4)..(*at + 1).min(row.len())]
    }
}

impl Outline {
    fn shape(&self, x: u32, y: u32, diamond: bool) -> Shape {
        Shape { kx: u64::from(x).saturating_mul(self.cell), ky: y, diamond }
    }

    /// The band shape's two parts: a box, then a diamond (n07 rounding; otherwise one shape by the Corners choice).
    fn parts(&self, x: u32, y: u32) -> [Shape; 2] {
        match self.fx.round {
            Some(r) => {
                let (bx, by) = ((f64::from(x) * r).round() as u32, (f64::from(y) * r).round() as u32);
                [self.shape(x - bx.min(x), y - by.min(y), false), self.shape(bx.min(x), by.min(y), true)]
            }
            None => [self.shape(x, y, self.diamond), self.shape(0, 0, false)],
        }
    }

    /// Dilation by the band shape of `x` cells and `y` rows.
    fn dil(&self, m: &RowMask, x: u32, y: u32) -> RowMask {
        let [a, b] = self.parts(x, y);
        let m = if a.is_empty() { m.clone() } else { m.dilate(a) };
        if b.is_empty() { m } else { m.dilate(b) }
    }

    /// Erosion by the band shape of `x` cells and `y` rows inside `[t0, t1)`.
    fn ero(&self, m: &RowMask, x: u32, y: u32, t0: u64, t1: u64) -> RowMask {
        let [a, b] = self.parts(x, y);
        let m = if a.is_empty() { m.clone() } else { m.erode(a, t0, t1) };
        if b.is_empty() { m } else { m.erode(b, t0, t1) }
    }

    /// n04 / n05 / n20: the thickness factor of note `n` (eighths, at most 4).
    fn factor(&self, n: &TNote, t: (u64, u64), p: (u8, u8)) -> f64 {
        let fx = &self.fx;
        let mut f = 1.0;
        if let Some((a, b)) = fx.by_time {
            let mid = n.start as f64 + n.dur as f64 / 2.0;
            let u = if t.1 > t.0 { ((mid - t.0 as f64) / (t.1 - t.0) as f64).clamp(0.0, 1.0) } else { 0.0 };
            f *= a + (b - a) * u;
        }
        if let Some((a, b)) = fx.by_pitch {
            let u = if p.1 > p.0 { f64::from(n.pitch - p.0) / f64::from(p.1 - p.0) } else { 0.0 };
            f *= a + (b - a) * u;
        }
        if let Some((len, min)) = fx.taper {
            let d = n.start.saturating_sub(t.0).min(t.1.saturating_sub(n.end()));
            let u = (d as f64 / (len.saturating_mul(self.cell)).max(1) as f64).min(1.0);
            f *= min + (1.0 - min) * u;
        }
        ((f.clamp(0.0, 4.0)) * 8.0).round() / 8.0
    }

    /// Every note's band geometry (the functions' factors, then the Control Sweeps on it).
    fn geos(&self, src: &Source) -> Vec<Geo> {
        let sw =
            self.ctx.sweeps.as_deref().filter(|s| s.drives("thick_x") || s.drives("thick_y") || s.drives("offset"));
        if sw.is_none() && !self.fx.reshapes() {
            return vec![self.geo; src.notes.len()];
        }
        let t =
            (src.notes.iter().map(|n| n.start).min().unwrap_or(0), src.notes.iter().map(TNote::end).max().unwrap_or(0));
        let p = (
            src.notes.iter().map(|n| n.pitch).min().unwrap_or(0),
            src.notes.iter().map(|n| n.pitch).max().unwrap_or(0),
        );
        let places = sw.map(|_| note_places(src));
        src.notes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let mut g = self.geo;
                if self.fx.reshapes() {
                    let f = self.factor(n, t, p);
                    g.tx = (f64::from(g.tx) * f).round().clamp(0.0, MAX_THICK_X as f64) as u32;
                    g.ty = (f64::from(g.ty) * f).round().clamp(0.0, MAX_THICK_Y as f64) as u32;
                }
                if let (Some(sw), Some(pl)) = (sw, places.as_ref()) {
                    let pl = pl[i];
                    g = Geo {
                        tx: sw.int("thick_x", i64::from(g.tx), n, pl).clamp(0, MAX_THICK_X) as u32,
                        ty: sw.int("thick_y", i64::from(g.ty), n, pl).clamp(0, MAX_THICK_Y) as u32,
                        off: sw.int("offset", i64::from(g.off), n, pl).clamp(0, MAX_OFFSET) as u32,
                    };
                }
                g
            })
            .collect()
    }

    /// The outline of every slot.
    fn plan(&self, src: &Source) -> Result<Vec<SlotPlan>, TransformError> {
        let geos = self.geos(src);
        let mut plans = Vec::new();
        for (_, idx) in by_slot(src) {
            plans.push(self.slot(src, &idx, &geos)?);
        }
        Ok(plans)
    }

    /// n16: the notes of the chosen connected components of the slot's art (notes touching along time on a row, or
    /// overlapping on neighbouring rows, belong together).
    fn components(&self, src: &Source, idx: &[usize], which: usize, min: usize) -> Vec<usize> {
        let notes = &src.notes;
        let mut rows: BTreeMap<u8, Vec<usize>> = BTreeMap::new();
        for (l, &i) in idx.iter().enumerate() {
            rows.entry(notes[i].pitch).or_default().push(l);
        }
        let mut parent: Vec<usize> = (0..idx.len()).collect();
        // Each row's merged runs (start, end, a member).
        let mut runs: BTreeMap<u8, Vec<(u64, u64, usize)>> = BTreeMap::new();
        for (&p, ls) in &mut rows {
            ls.sort_by_key(|&l| (notes[idx[l]].start, notes[idx[l]].end()));
            let mut out: Vec<(u64, u64, usize)> = Vec::new();
            for &l in ls.iter() {
                let n = &notes[idx[l]];
                match out.last_mut() {
                    Some(r) if n.start <= r.1 => {
                        r.1 = r.1.max(n.end());
                        join(&mut parent, r.2, l);
                    }
                    _ => out.push((n.start, n.end(), l)),
                }
            }
            runs.insert(p, out);
        }
        for (&p, a) in &runs {
            let Some(b) = p.checked_add(1).and_then(|q| runs.get(&q)) else {
                continue;
            };
            let (mut i, mut j) = (0, 0);
            while i < a.len() && j < b.len() {
                if a[i].0 < b[j].1 && b[j].0 < a[i].1 {
                    join(&mut parent, a[i].2, b[j].2);
                }
                if a[i].1 < b[j].1 {
                    i += 1;
                } else {
                    j += 1;
                }
            }
        }
        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for l in 0..idx.len() {
            let r = find(&mut parent, l);
            groups.entry(r).or_default().push(idx[l]);
        }
        let first = |g: &Vec<usize>| g.iter().map(|&i| (notes[i].start, notes[i].pitch)).min().unwrap_or((0, 0));
        let pick: Vec<&Vec<usize>> = match which {
            0 => groups.values().max_by_key(|g| (g.len(), std::cmp::Reverse(first(g)))).into_iter().collect(),
            1 => groups.values().min_by_key(|g| (g.len(), first(g))).into_iter().collect(),
            2 => groups.values().filter(|g| g.len() >= min).collect(),
            _ => groups.values().min_by_key(|g| first(g)).into_iter().collect(),
        };
        let mut out: Vec<usize> = pick.into_iter().flatten().copied().collect();
        out.sort_unstable();
        out
    }

    /// One slot's outline layers and inner part (absolute ticks).
    fn slot(&self, src: &Source, idx: &[usize], geos: &[Geo]) -> Result<SlotPlan, TransformError> {
        let keys = src.keys;
        let cell = self.cell;
        let fx = &self.fx;
        let span = span_of(&src.notes, idx);
        let empty = |idx: &[usize]| SlotPlan {
            idx: idx.to_vec(),
            layers: Vec::new(),
            inner: RowMask::empty(keys),
            art: RowMask::empty(keys),
            span,
        };
        let chosen: Vec<usize> = match fx.component {
            Some((which, min)) => self.components(src, idx, which, min),
            None => idx.to_vec(),
        };
        let mut levels: BTreeMap<Geo, Vec<usize>> = BTreeMap::new();
        for &i in &chosen {
            levels.entry(geos[i]).or_default().push(i);
        }
        if levels.len() > MAX_LEVELS {
            return Err(TransformError::Invalid(format!(
                "The Control Sweeps give the outline {} different thickness / offset levels (at most {MAX_LEVELS}). Use fewer sweep levels.",
                levels.len()
            )));
        }
        let (rings, ring_gap) = fx.rings.unwrap_or((1, 0));
        let rings = rings.max(1);
        // The farthest band edge of a level (cells, rows).
        let far =
            |g: &Geo| (g.off + (rings - 1) * (g.tx + ring_gap) + g.tx, g.off + (rings - 1) * (g.ty + ring_gap) + g.ty);
        let (fx_max, fy_max) = levels.keys().map(far).fold((0, 0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
        let extra = fx.steps.map_or(0, |s| s.0.min(u64::from(u32::MAX)) as u32)
            + fx.noise.map_or(0, |n| n.0.min(u64::from(u32::MAX)) as u32);
        let reach = fx_max.max(fy_max) + self.simplify + extra;
        // Work shifted right of tick 0, so the outside before the art exists.
        let pad = u64::from(reach).saturating_add(1).saturating_mul(cell).saturating_add(1);
        let rect = |n: &TNote| {
            let (s, e) = if self.quantize {
                (n.start / cell * cell, n.end().div_ceil(cell).saturating_mul(cell))
            } else {
                (n.start, n.end())
            };
            (s.saturating_add(pad), e.saturating_add(pad))
        };
        let mask_of = |ids: &[usize]| {
            let mut rows = vec![Vec::new(); keys.keys()];
            for &i in ids {
                let n = &src.notes[i];
                if let Some(r) = rows.get_mut(usize::from(n.pitch)) {
                    r.push(rect(n));
                }
            }
            RowMask::from_rows(rows)
        };
        let mut art = mask_of(idx);
        let Some((_, end)) = art.extent() else {
            return Ok(empty(idx));
        };
        let hi = end.saturating_add(pad);
        let simple = Shape { kx: u64::from(self.simplify).saturating_mul(cell), ky: self.simplify, diamond: false };
        if self.simplify > 0 {
            // ∪ the art: at the keyboard's ends the erosion sees the outside rows, and a closing never removes art.
            art = art.dilate(simple).erode(simple, 0, hi).union(&art);
        }
        let silhouette = fx.silhouette && !fx.holes;
        let holes = (fx.holes || silhouette).then(|| holes_of(&art, hi));
        // The art the bands are measured from (holes filled for n18).
        let base = match (&holes, silhouette) {
            (Some(h), true) => art.union(h),
            _ => art.clone(),
        };
        let single = levels.len() == 1 && chosen.len() == idx.len();
        let unit_layers = fx.gradient.is_some() && fx.rings.is_none();
        let sub_layers = |g: &Geo| {
            if unit_layers { g.tx.max(g.ty).max(1) } else { 1 }
        };
        let of = if fx.rings.is_some() { rings } else { levels.keys().map(sub_layers).max().unwrap_or(1) };
        let mut outer_l = vec![RowMask::empty(keys); of as usize];
        let mut inner_l = vec![RowMask::empty(keys); of as usize];
        for (g, ids) in &levels {
            // The art this level grows from (all of it for one level).
            let own = if single {
                base.clone()
            } else {
                let m = if self.simplify > 0 { mask_of(ids).dilate(simple).intersect(&art) } else { mask_of(ids) };
                match (&holes, silhouette) {
                    (Some(h), true) => m.union(h),
                    _ => m,
                }
            };
            let l = sub_layers(g);
            for r in 0..rings {
                let nx = g.off + r * (g.tx + ring_gap);
                let ny = g.off + r * (g.ty + ring_gap);
                for j in 0..l {
                    let (x0, y0) = (nx + g.tx * j / l, ny + g.ty * j / l);
                    let (x1, y1) = (nx + g.tx * (j + 1) / l, ny + g.ty * (j + 1) / l);
                    let k = if fx.rings.is_some() { r } else { j } as usize;
                    if self.outer {
                        let near = self.dil(&base, x0, y0);
                        let band = self.dil(&own, x1, y1).subtract(&near, 0, hi);
                        outer_l[k] = outer_l[k].union(&band);
                    }
                    if self.inner {
                        let e0 = self.ero(&base, x0, y0, 0, hi);
                        let band = own.intersect(&e0).subtract(&self.ero(&base, x1, y1, 0, hi), 0, hi);
                        inner_l[k] = inner_l[k].union(&band);
                    }
                }
            }
        }
        if of > 1 {
            disjoint(&mut outer_l, hi);
            disjoint(&mut inner_l, hi);
        }
        if let Some(h) = &holes {
            if fx.holes {
                let near = self.dil(h, fx_max, fy_max);
                for m in &mut outer_l {
                    *m = m.intersect(h);
                }
                for m in &mut inner_l {
                    *m = m.intersect(&near);
                }
            } else {
                for m in &mut inner_l {
                    *m = m.intersect(&art);
                }
            }
        }
        if let Some(side) = fx.side {
            let sides = match side {
                0 => [true, false, false, false],
                1 => [false, true, false, false],
                2 => [false, false, true, false],
                3 => [false, false, false, true],
                4 => [true, true, false, false],
                _ => [false, false, true, true],
            };
            let kx = u64::from(fx_max.max(1)).saturating_mul(cell);
            let out_s = side_mask(&base, sides, kx, fy_max);
            // Inside the art the side is where the outside lies that way.
            let [u, d, b, a] = sides;
            let comp = base.invert(0, hi);
            let in_s = side_mask(&comp, [d, u, a, b], kx, fy_max);
            for m in &mut outer_l {
                *m = m.intersect(&out_s);
            }
            for m in &mut inner_l {
                *m = m.intersect(&in_s);
            }
        }
        if self.cut_start || self.cut_end {
            let (t0, t1) = span;
            let lo = if self.cut_start { t0.saturating_add(pad) } else { 0 };
            let up = if self.cut_end { t1.saturating_add(pad) } else { u64::MAX };
            for m in outer_l.iter_mut().chain(inner_l.iter_mut()) {
                *m = m.clip_time(lo, up);
            }
        }
        if let Some((cells, rows)) = fx.steps {
            let step = cells.saturating_mul(cell);
            for m in &mut outer_l {
                *m = coarsen(m, step, rows).subtract(&base, 0, hi.saturating_add(pad));
            }
            for m in &mut inner_l {
                *m = coarsen(m, step, rows).intersect(&art);
            }
            if of > 1 {
                disjoint(&mut outer_l, hi.saturating_add(pad));
                disjoint(&mut inner_l, hi.saturating_add(pad));
            }
        }
        let mut inner = RowMask::empty(keys);
        for m in &inner_l {
            inner = inner.union(m);
        }
        let layers = outer_l
            .iter()
            .zip(&inner_l)
            .enumerate()
            .map(|(k, (o, i))| Layer { mask: o.union(i).shift_back(pad), ring: k as u32, of })
            .collect();
        Ok(SlotPlan { idx: idx.to_vec(), layers, inner: inner.shift_back(pad), art: art.shift_back(pad), span })
    }

    /// The art note nearest to (row `p`, tick `t`): rows away × the row weight (one cell, or n11's) plus the time gap
    /// (0 inside a note); ties by fewer rows, then the earlier note.
    fn nearest(&self, rows: &mut ArtRows, p: usize, t: u64) -> usize {
        let weight = match self.fx.inherit {
            Some(h) if h.row > 0 => h.row,
            _ => self.cell,
        };
        let mut best: Option<(u64, usize, usize)> = None;
        let count = rows.0.len();
        for r in 0..count {
            let rd = (r as u64).saturating_mul(weight);
            if best.is_some_and(|b| rd > b.0) {
                break;
            }
            let up = (r > 0).then(|| p + r).filter(|&q| q < count);
            for q in [p.checked_sub(r), up].into_iter().flatten() {
                for &(start, end, k) in rows.around(q, t) {
                    let gap = start.saturating_sub(t).saturating_add(t.saturating_sub(end.saturating_sub(1)));
                    let c = (rd.saturating_add(gap), r, k);
                    if best.is_none_or(|b| c < b) {
                        best = Some(c);
                    }
                }
            }
        }
        best.map_or(0, |b| b.2)
    }

    /// A piece's attributes from its nearest note (the swept ones there).
    fn attr(&self, n: &TNote, place: Option<super::super::drivers::Place>) -> Attr {
        let mut a = self.attr;
        let (Some(sw), Some(pl)) = (self.ctx.sweeps.as_deref(), place) else {
            return a;
        };
        if sw.drives("vel.scale") {
            a.vel_scale = sw.float("vel.scale", a.vel_scale * 100.0, n, pl).clamp(1.0, 200.0) / 100.0;
        }
        if sw.drives("vel") {
            a.vel = sw.int("vel", a.vel, n, pl).clamp(1, 127);
        }
        if sw.drives("sub_step") {
            a.sub = sw.int("sub_step", a.sub, n, pl).clamp(-64, 64);
        }
        if sw.drives("delay") {
            a.delay = sw.int("delay", a.delay.min(i64::MAX as u64) as i64, n, pl).max(0) as u64;
        }
        if sw.drives("gate") {
            a.gate = sw.float("gate", a.gate * 100.0, n, pl).clamp(1.0, 100.0) / 100.0;
        }
        if sw.drives("dash") {
            a.dash = sw.int("dash", a.dash.min(i64::MAX as u64) as i64, n, pl).max(0) as u64;
        }
        if sw.drives("gap") {
            a.gap = sw.int("gap", a.gap.min(i64::MAX as u64) as i64, n, pl).max(0) as u64;
        }
        a
    }

    fn rows_of(&self, src: &Source, idx: &[usize]) -> ArtRows {
        let mut rows = vec![(Vec::new(), 0); src.keys.keys()];
        for &i in idx {
            let n = &src.notes[i];
            if let Some(r) = rows.get_mut(usize::from(n.pitch)) {
                r.0.push((n.start, n.end(), i));
            }
        }
        ArtRows(rows)
    }

    /// n15: a row's pieces (start order, with their layer) with their ends moved — outer pieces grow only into free
    /// space, inner pieces only shrink, and no two pieces overlap.
    fn roughen(&self, p: usize, pieces: &mut Vec<(u64, u64, u32)>, art: &[(u64, u64)]) {
        let Some((cells, seed)) = self.fx.noise else {
            return;
        };
        let k = cells.saturating_mul(self.cell) as f64;
        let mut out = Vec::with_capacity(pieces.len());
        let mut last = 0u64;
        for (i, &(a, b, l)) in pieces.iter().enumerate() {
            let inside = {
                let j = art.partition_point(|x| x.1 <= a);
                art.get(j).is_some_and(|x| x.0 < b)
            };
            let ja = ((unit(seed, 1, p, a) * 2.0 - 1.0) * k).round() as i128;
            let jb = ((unit(seed, 2, p, a) * 2.0 - 1.0) * k).round() as i128;
            let (lo, up) = if inside {
                (a, b)
            } else {
                let j = art.partition_point(|x| x.1 <= a);
                let prev = if j > 0 { art[j - 1].1 } else { 0 };
                let nxt = art.get(art.partition_point(|x| x.1 <= b)).map_or(u64::MAX, |x| x.0);
                (prev, nxt)
            };
            let next_piece = pieces.get(i + 1).map_or(u64::MAX, |x| x.0);
            let s = (i128::from(a) + ja).clamp(i128::from(lo.max(last)), i128::from(u64::MAX)) as u64;
            let e = (i128::from(b) + jb).clamp(0, i128::from(up.min(next_piece))) as u64;
            let (s, e) = if inside { (s.max(a), e.min(b)) } else { (s, e) };
            if e > s {
                out.push((s, e, l));
                last = e;
            }
        }
        *pieces = out;
    }

    /// Visits every note the plan makes: the kept art's pieces, then each outline piece (row, start, length, the
    /// nearest note, its attributes). Stops when `f` returns false.
    fn visit<'a>(&self, src: &'a Source, plans: &[SlotPlan], mut f: impl FnMut(Ev<'a>) -> bool) {
        let places = self.ctx.sweeps.as_deref().is_some_and(|s| !s.is_empty()).then(|| note_places(src));
        let fx = &self.fx;
        for plan in plans {
            if self.keep {
                for &i in &plan.idx {
                    let n = &src.notes[i];
                    if !outside(plan.inner.row(n.pitch), n.start, n.end(), |a, b| f(Ev::Keep(n, a, b))) {
                        return;
                    }
                }
            }
            if plan.layers.iter().all(|l| l.mask.is_empty()) {
                continue;
            }
            let mut rows = self.rows_of(src, &plan.idx);
            // Row by row over every layer (n15 needs a row's neighbours).
            let mut by_row: BTreeMap<usize, Vec<(u64, u64, u32)>> = BTreeMap::new();
            let of = plan.layers.first().map_or(1, |l| l.of);
            for layer in &plan.layers {
                for (p, row) in layer.mask.rows() {
                    by_row.entry(p).or_default().extend(row.iter().map(|&(a, b)| (a, b, layer.ring)));
                }
            }
            let mut order = 0u64;
            let (t0, t1) = plan.span;
            for (p, mut pieces) in by_row {
                pieces.sort_unstable();
                if fx.noise.is_some() {
                    self.roughen(p, &mut pieces, plan.art.row(p as u8));
                }
                for (a, b, ring) in pieces {
                    let k = self.nearest(&mut rows, p, a);
                    let n = &src.notes[k];
                    let mut at = self.attr(n, places.as_ref().map(|v| v[k]));
                    if let Some(h) = fx.inherit {
                        at.exact = h.exact;
                    }
                    if let Some((near, far)) = fx.gradient {
                        let u = if of > 1 { f64::from(ring) / f64::from(of - 1) } else { 0.0 };
                        let g = near + (far - near) * u;
                        at.vel_scale *= g;
                        at.vel = (at.vel as f64 * g).round().clamp(1.0, 127.0) as i64;
                    }
                    // The piece's notes: dashes, then n11's lengths, n14's
                    // splits.
                    let mut cuts: Vec<(u64, u64)> = Vec::new();
                    if !fx.pattern.is_empty() {
                        self.pattern_cut(a, b, &mut cuts);
                    } else if at.dash == 0 {
                        cuts.push((a, b));
                    } else if let Some((first, last)) = dash_periods(a, b, at.dash, at.gap) {
                        let period = at.dash.saturating_add(at.gap).max(1);
                        for q in first..=last {
                            let s = q.saturating_mul(period).max(a);
                            let e = q.saturating_mul(period).saturating_add(at.dash).min(b);
                            if s < e {
                                cuts.push((s, e));
                            }
                        }
                    }
                    if fx.inherit.is_some_and(|h| h.len) {
                        let d = n.dur.max(1);
                        cuts = cuts
                            .into_iter()
                            .flat_map(|(s, e)| {
                                (0..(e - s).div_ceil(d)).map(move |q| {
                                    let x = s + q * d;
                                    (x, (x + d).min(e))
                                })
                            })
                            .collect();
                    }
                    if let Some(parts) = fx.thicken {
                        cuts = cuts.into_iter().flat_map(|(s, e)| self.split(s, e, parts)).collect();
                    }
                    for (s, e) in cuts {
                        if let Some((keep, seed)) = fx.thin
                            && unit(seed, 3, p, s) >= keep
                        {
                            continue;
                        }
                        let mut at = at;
                        if let Some((by, count, step)) = fx.subs {
                            let key = match by {
                                0 => u64::from(ring),
                                1 => p as u64,
                                2 => order,
                                _ => {
                                    if p > usize::from(n.pitch) {
                                        0
                                    } else if p < usize::from(n.pitch) {
                                        1
                                    } else if s < n.start {
                                        2
                                    } else {
                                        3
                                    }
                                }
                            };
                            at.sub = (at.sub + (key % count.max(1)) as i64 * step).clamp(-4096, 4096);
                        }
                        if let Some((shape, v, g, min)) = fx.envelope {
                            let u = if t1 > t0 { (s.saturating_sub(t0)) as f64 / (t1 - t0) as f64 } else { 0.0 };
                            let e = min + (1.0 - min) * envelope(shape, u);
                            if v {
                                at.vel_scale *= e;
                                at.vel = (at.vel as f64 * e).round().clamp(1.0, 127.0) as i64;
                            }
                            if g {
                                at.gate = (at.gate * e).max(0.01);
                            }
                        }
                        order += 1;
                        if !f(Ev::Piece(p, s, e, n, at)) {
                            return;
                        }
                    }
                }
            }
        }
    }

    /// n06: the pieces of `[a, b)` inside the pattern's dashes (cells on, off, … on the absolute grid).
    fn pattern_cut(&self, a: u64, b: u64, out: &mut Vec<(u64, u64)>) {
        let segs: Vec<u64> = self.fx.pattern.iter().map(|&c| c.saturating_mul(self.cell)).collect();
        let period: u64 = segs.iter().fold(0u64, |s, &x| s.saturating_add(x));
        if period == 0 || segs.iter().step_by(2).all(|&x| x == 0) {
            out.push((a, b));
            return;
        }
        let mut base = a / period * period;
        while base < b {
            let mut at = base;
            for (i, &len) in segs.iter().enumerate() {
                let (s, e) = (at.max(a), at.saturating_add(len).min(b));
                if i % 2 == 0 && s < e {
                    out.push((s, e));
                }
                at = at.saturating_add(len);
            }
            base = base.saturating_add(period);
        }
    }

    /// n14: `[s, e)` in `parts` equal notes (0: cut at every cell).
    fn split(&self, s: u64, e: u64, parts: u32) -> Vec<(u64, u64)> {
        let len = e - s;
        if parts == 0 {
            let c = self.cell;
            let mut out = Vec::new();
            let mut x = s;
            while x < e {
                let y = ((x / c + 1).saturating_mul(c)).min(e);
                out.push((x, y));
                x = y;
            }
            return out;
        }
        let k = u64::from(parts).min(len).max(1);
        (0..k).map(|i| (s + len * i / k, s + len * (i + 1) / k)).collect()
    }

    /// The notes the plan makes (counted, nothing emitted).
    fn count(&self, src: &Source, plans: &[SlotPlan]) -> u64 {
        if self.fx.per_piece() {
            let mut total = 0u64;
            self.visit(src, plans, |_| {
                total += 1;
                true
            });
            return total;
        }
        let mut total = 0u64;
        let places = self.ctx.sweeps.as_deref().is_some_and(|s| !s.is_empty()).then(|| note_places(src));
        for plan in plans {
            if self.keep {
                for &i in &plan.idx {
                    let n = &src.notes[i];
                    outside(plan.inner.row(n.pitch), n.start, n.end(), |_, _| {
                        total += 1;
                        true
                    });
                }
            }
            if plan.layers.iter().all(|l| l.mask.is_empty()) {
                continue;
            }
            let mut rows = self.rows_of(src, &plan.idx);
            for layer in &plan.layers {
                for (p, row) in layer.mask.rows() {
                    for &(a, b) in row {
                        let at = if places.is_some() {
                            let k = self.nearest(&mut rows, p, a);
                            self.attr(&src.notes[k], places.as_ref().map(|v| v[k]))
                        } else {
                            self.attr
                        };
                        total = total.saturating_add(if at.dash == 0 {
                            1
                        } else {
                            dash_periods(a, b, at.dash, at.gap).map_or(0, |(f, l)| l - f + 1)
                        });
                    }
                }
            }
        }
        total
    }

    /// A loose bound of the output from the note count and span alone.
    fn loose(&self, n: u64, span: u64, keys: u64, reach: (u64, u64), levels: u64, dash: Option<u64>) -> u64 {
        let (ry, s) = reach;
        // Band intervals: each row's intervals come from the art intervals
        // (and the complement's) within the rows reached.
        let rows_reached = 2 * ry + 1;
        // Each of the simplification's two passes (the closing) can split intervals by the rows it reaches.
        let simp = (2 * s + 1).saturating_pow(2);
        let bands = n
            .saturating_add(4 * keys)
            .saturating_mul(rows_reached)
            .saturating_mul(simp)
            .saturating_mul(4)
            .saturating_mul(levels)
            .saturating_add(4 * keys);
        let kept = if self.keep { n.saturating_add(if self.inner { bands } else { 0 }) } else { 0 };
        let dashes = dash.map_or(0, |period| {
            let reach_x = (ry + s + 1).saturating_mul(self.cell).saturating_mul(2);
            keys.saturating_mul(span.saturating_add(reach_x) / period.max(1) + 1)
        });
        kept.saturating_add(bands).saturating_add(dashes)
    }
}

impl Kernel for Outline {
    fn growth(&self) -> Growth {
        self.growth
    }

    fn loose_bound(&self, _src: &Source) -> Option<u64> {
        match self.growth {
            Growth::Generate(m) => Some(m),
            _ => None,
        }
    }

    fn estimate_source(&self, src: &Source) -> Estimate {
        let n = src.notes.len() as u64;
        let loose = match self.growth {
            Growth::Generate(m) => m,
            _ => u64::MAX,
        };
        // Counted exactly from the masks (refusals come back from `run`); the run that follows reuses them.
        match self.plan(src) {
            Ok(plans) => {
                let count = self.count(src, &plans).min(loose);
                if let Ok(mut c) = self.cache.lock() {
                    *c = Some((fingerprint(src), plans));
                }
                Estimate::for_notes(n, count)
            }
            Err(_) => Estimate::for_notes(n, n),
        }
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let cached = self.cache.lock().ok().and_then(|mut c| c.take());
        let plans = match cached {
            Some((key, plans)) if key == fingerprint(src) => plans,
            _ => self.plan(src)?,
        };
        let tracks = &self.tracks;
        // V09-0143: the driver dimension is 0 for the kept art, 1 for the outline.
        self.visit(src, &plans, |ev| match ev {
            Ev::Keep(n, a, b) if (a, b) == (n.start, n.end()) => {
                out.set_dim(0);
                out.push(*n)
            }
            Ev::Keep(n, a, b) => {
                out.set_dim(0);
                out.emit(i128::from(a), i128::from(b - a), i64::from(n.pitch), i64::from(n.vel), n)
            }
            Ev::Piece(p, a, b, n, at) => {
                out.set_dim(1);
                let mut t = *n;
                if at.sub != 0 {
                    let s = sub_stepped(tracks, n, at.sub);
                    (t.sub, t.ch) = (s.sub, s.ch);
                }
                let vel = if at.exact {
                    i64::from(vel_scaled(n, at.vel_scale / self.attr.vel_scale))
                } else if self.fixed_vel {
                    at.vel
                } else {
                    i64::from(vel_scaled(n, at.vel_scale))
                };
                let len = (((b - a) as f64) * at.gate).round().max(1.0);
                out.emit(i128::from(a) + i128::from(at.delay), len as i128, p as i64, vel, &t)
            }
        });
        out.check()
    }
}

fn outline_build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let on = |k: &str| p.flag(k);
    let pct = |k: &str, hi: f64| p.float(k).clamp(0.0, hi) / 100.0;
    let mode = p.choice("mode").min(MODES.len() - 1);
    let (mut outer, mut inner) = (mode != 1, mode != 0);
    if on("n01") || on("n02") || on("n03") {
        outer = on("n02") || on("n03");
        inner = on("n01") || on("n03");
    }
    let fx = Fx {
        by_time: on("n04").then(|| (pct("n04.from", 400.0), pct("n04.to", 400.0))),
        by_pitch: on("n05").then(|| (pct("n05.low", 400.0), pct("n05.high", 400.0))),
        pattern: if on("n06") {
            p.list("n06.cells").into_iter().map(|c| c.max(0) as u64).collect()
        } else {
            Vec::new()
        },
        round: on("n07").then(|| pct("n07.amount", 100.0)),
        steps: on("n08").then(|| (p.int("n08.cells").clamp(1, 256) as u64, p.int("n08.rows").clamp(1, 64) as usize)),
        rings: on("n09").then(|| (p.int("n09.rings").clamp(1, MAX_RINGS) as u32, p.int("n09.gap").clamp(0, 32) as u32)),
        gradient: on("n10")
            .then(|| (p.float("n10.near").clamp(1.0, 200.0) / 100.0, p.float("n10.far").clamp(1.0, 200.0) / 100.0)),
        inherit: on("n11").then(|| Inherit {
            row: p.ticks("n11.row"),
            exact: p.flag("n11.exact"),
            len: p.flag("n11.len"),
        }),
        subs: on("n12").then(|| {
            (
                p.choice("n12.by").min(SUB_BY.len() - 1),
                p.int("n12.count").clamp(1, 64) as u64,
                p.int("n12.step").clamp(-64, 64),
            )
        }),
        thin: on("n13").then(|| (pct("n13.keep", 100.0), p.seed("n13.seed"))),
        thicken: on("n14").then(|| p.int("n14.parts").clamp(0, 64) as u32),
        noise: on("n15").then(|| (p.int("n15.cells").clamp(0, 64) as u64, p.seed("n15.seed"))),
        component: on("n16")
            .then(|| (p.choice("n16.which").min(COMPONENTS.len() - 1), p.int("n16.min").clamp(1, 1 << 20) as usize)),
        holes: on("n17"),
        silhouette: on("n18"),
        side: on("n19").then(|| p.choice("n19.side").min(SIDES.len() - 1)),
        taper: on("n20").then(|| (p.int("n20.len").clamp(1, 4096) as u64, pct("n20.min", 100.0))),
        envelope: on("n21").then(|| {
            (
                p.choice("n21.shape").min(ENVELOPES.len() - 1),
                p.flag("n21.vel"),
                p.flag("n21.gate"),
                pct("n21.min", 100.0),
            )
        }),
    };
    let geo = Geo {
        tx: p.int("thick_x").clamp(0, MAX_THICK_X) as u32,
        ty: p.int("thick_y").clamp(0, MAX_THICK_Y) as u32,
        off: p.int("offset").clamp(0, MAX_OFFSET) as u32,
    };
    let cell = note_value(p.choice("res"), p.ticks("res.ticks"), b.ctx).max(1);
    let k = Outline {
        outer,
        inner,
        geo,
        cell,
        diamond: p.choice("corners") == 1,
        simplify: p.int("simplify").clamp(0, MAX_SIMPLIFY) as u32,
        quantize: p.flag("quantize"),
        cut_start: p.flag("cut_start"),
        cut_end: p.flag("cut_end"),
        keep: p.flag("keep"),
        fixed_vel: p.choice("vel.mode") == 1,
        attr: Attr {
            vel_scale: p.float("vel.scale").clamp(1.0, 200.0) / 100.0,
            vel: p.int("vel").clamp(1, 127),
            sub: p.int("sub_step").clamp(-64, 64),
            delay: p.ticks("delay"),
            gate: p.float("gate").clamp(1.0, 100.0) / 100.0,
            dash: p.ticks("dash"),
            gap: p.ticks("gap"),
            exact: false,
        },
        fx,
        tracks: b.tracks.to_vec(),
        ctx: b.ctx.clone(),
        growth: Growth::Map,
        cache: Mutex::new(None),
    };
    // The loose bound over every level the Control Sweeps can reach.
    let swept_geo =
        b.ctx.sweeps.as_deref().is_some_and(|sw| sw.drives("thick_x") || sw.drives("thick_y") || sw.drives("offset"));
    let (ty_hi, off_hi, tx_hi, dash) = match b.ctx.sweeps.as_deref() {
        Some(sw) if !sw.is_empty() => {
            let hi = |key: &str, base: u32, max: i64| sw.int_bounds(key, i64::from(base)).1.clamp(0, max) as u64;
            let lo = |key: &str, base: u64| sw.int_bounds(key, base.min(i64::MAX as u64) as i64).0;
            let dash_on = k.attr.dash > 0 || sw.drives("dash");
            // The shortest dash period a swept dash / gap can reach.
            let period = (lo("dash", k.attr.dash).max(1) as u64).saturating_add(lo("gap", k.attr.gap).max(0) as u64);
            (
                hi("thick_y", geo.ty, MAX_THICK_Y),
                hi("offset", geo.off, MAX_OFFSET),
                hi("thick_x", geo.tx, MAX_THICK_X),
                dash_on.then_some(period),
            )
        }
        _ => (
            u64::from(geo.ty),
            u64::from(geo.off),
            u64::from(geo.tx),
            (k.attr.dash > 0).then(|| k.attr.dash.saturating_add(k.attr.gap)),
        ),
    };
    let s = b.stats;
    let span = s.max_end.saturating_sub(s.min_start);
    let fx = &k.fx;
    // The functions that thicken bands reach farther (factors up to 4, rings, steps).
    let grow = if fx.reshapes() { 4 } else { 1 };
    let (rings, ring_gap) = fx.rings.map_or((1, 0), |(r, g)| (u64::from(r), u64::from(g)));
    let ry = off_hi + rings * (ty_hi.max(tx_hi) * grow + ring_gap) + fx.steps.map_or(0, |s| s.0);
    let layers = rings.max(if fx.gradient.is_some() { ty_hi.max(tx_hi) * grow + 1 } else { 1 });
    let unbounded = !fx.pattern.is_empty() || fx.inherit.is_some_and(|h| h.len) || fx.thicken.is_some();
    let bound = if unbounded {
        u64::MAX / 4
    } else {
        k.loose(
            s.count as u64,
            span,
            b.ctx.keys.keys() as u64,
            (ry, u64::from(k.simplify)),
            (if swept_geo || fx.reshapes() { MAX_LEVELS as u64 } else { 1 }).saturating_mul(layers),
            dash,
        )
    };
    let mut k = k;
    k.growth = Growth::Generate(bound);
    boxed(k)
}
