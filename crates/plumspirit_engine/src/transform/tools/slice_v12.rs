//! v1.2 V12-SLICE-A11-A25 (owner DOCX item 13: "15 more advanced functions, 25 functions total"; contract §027):
//! Slice's fifteen new functions, ids `n11` … `n25` (the contract's a11 – a25; `aN` keys stay frozen for the v0.8
//! functions a1 – a10, D-012).
//!
//! Functions that **create cut boundaries**: n11 onset threshold, n12 the reference track's onsets, n13 groove offsets,
//! n14 real-time intervals, n15 a per-note rhythm pattern, n16 local density, n17 gate proportions, n18 a per-note
//! expression, n19 chord synchronisation, n23 a cycled boundary list. Functions that **filter or resolve boundaries**:
//! n24 region segmentation (tails outside the region stay whole), n25 hybrid precedence (cuts closer than a gap merge,
//! the winner's class switching over time), n20 mirroring. Functions that **post-process the pieces**: n22 gate
//! redistribution, n21 velocity envelope.
//!
//! Order (fixed, documented in the window): a1 – a7 / grid and the new boundary functions → n24 → n25 → n20 → pieces →
//! a10 halving → n22 → n21 → a8 / a9 (group, alternate subchannel). Cuts are deduplicated, so running a boundary
//! function twice adds nothing (idempotent per boundary); every piece keeps the source note's channel, release
//! velocity, flags and (unless a8 / a9) its group and subchannel.

use super::super::param::{Curve, ParamSpec, Params, choice, curve, flag, float, int, list, text, ticks};
use super::super::registry::{BuildCtx, FunctionSpec};
use super::super::{Growth, Kernel, Output, Source, TransformError};
use super::edit::SliceCfg;
use crate::editor::expr::Expr;
use crate::memory::{is_short, note_shortage, take_shortage, try_push};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The preflight counts at most this many new cuts per note (a long note may get more; the run cuts it to its end).
const TYPICAL_CUTS: u64 = 4096;

pub const IDS: [&str; 15] =
    ["n11", "n12", "n13", "n14", "n15", "n16", "n17", "n18", "n19", "n20", "n21", "n22", "n23", "n24", "n25"];

/// The function declarations (window order 11 – 25).
pub fn functions() -> Vec<FunctionSpec> {
    let f = |id, name, order| FunctionSpec { id, name, order };
    vec![
        f("n11", "Onset-threshold cuts", 110),
        f("n12", "Reference-track onset cuts", 120),
        f("n13", "Groove-offset grid cuts", 130),
        f("n14", "Real-time interval cuts", 140),
        f("n15", "Rhythm-pattern cuts", 150),
        f("n16", "Density-adaptive cuts", 160),
        f("n17", "Gate-proportional cuts", 170),
        f("n18", "Per-note expression cuts", 180),
        f("n19", "Chord-synchronized cuts", 190),
        f("n20", "Mirrored cut distribution", 400),
        f("n21", "Slice velocity envelope", 600),
        f("n22", "Piece gate redistribution", 550),
        f("n23", "Boundary-list cycling", 200),
        f("n24", "Region segmentation (keep tails)", 300),
        f("n25", "Hybrid cut precedence", 350),
    ]
}

pub const REF_TRACKS: &[&str] = &["Track below", "Track above"];
pub const CHORD_MODES: &[&str] =
    &["Cut at the other chord notes' ends", "All chord notes take the shortest one's cuts"];
pub const MIRROR_AROUND: &[&str] = &["Each note's middle", "The selection's middle"];
pub const GATE_MODES: &[&str] =
    &["Gate % of each piece", "Equal pieces (same count)", "Accelerando (pieces shrink)", "Ritardando (pieces grow)"];
pub const PRECEDENCE: &[&str] = &["Grid and lists first", "New functions first"];

/// The controls (switches included).
pub fn specs() -> Vec<ParamSpec> {
    vec![
        flag("n11", "Onset-threshold cuts", false),
        int("n11.min", "Notes starting together", 2, 64, 3),
        flag("n12", "Reference-track onset cuts", false),
        choice("n12.track", "Reference", REF_TRACKS, 0),
        flag("n12.ends", "Also at the reference notes' ends", false),
        flag("n13", "Groove-offset grid cuts", false),
        ticks("n13.every", "Grid", 1, 1 << 40, 240),
        list("n13.offsets", "Offsets per line (ticks)", -3840, 3840, 64, &[0, 40]),
        flag("n14", "Real-time interval cuts", false),
        int("n14.ms", "Every (milliseconds)", 1, 600_000, 100),
        flag("n15", "Rhythm-pattern cuts", false),
        list("n15.pattern", "Piece lengths (ticks)", 1, 1 << 30, 256, &[120, 240]),
        flag("n16", "Density-adaptive cuts", false),
        int("n16.per", "Notes per cut", 1, 64, 2),
        int("n16.min", "Fewest cuts", 0, 64, 0),
        int("n16.max", "Most cuts", 0, 256, 8),
        flag("n17", "Gate-proportional cuts", false),
        list("n17.permille", "Cut at (‰ of the gate)", 1, 999, 64, &[250, 500, 750]),
        flag("n18", "Per-note expression cuts", false),
        text("n18.expr", "Cuts per note =", 300, "len / 240"),
        flag("n19", "Chord-synchronized cuts", false),
        choice("n19.mode", "Chord rule", CHORD_MODES, 0),
        ticks("n19.tol", "Together within", 0, 1 << 20, 0),
        flag("n20", "Mirrored cut distribution", false),
        choice("n20.around", "Mirror around", MIRROR_AROUND, 0),
        flag("n21", "Slice velocity envelope", false),
        curve("n21.curve", "Envelope", Curve::identity()),
        float("n21.from", "First piece", 0.0, 200.0, 60.0, "%"),
        float("n21.to", "Last piece", 0.0, 200.0, 100.0, "%"),
        flag("n22", "Piece gate redistribution", false),
        choice("n22.mode", "Redistribution", GATE_MODES, 0),
        float("n22.gate", "Gate", 1.0, 100.0, 50.0, "%"),
        flag("n23", "Boundary-list cycling", false),
        list("n23.lengths", "Piece lengths in turn (ticks)", 1, 1 << 30, 256, &[480, 240, 240]),
        flag("n24", "Region segmentation (keep tails)", false),
        float("n24.from", "Region from", 0.0, 100.0, 25.0, "%"),
        float("n24.to", "Region to", 0.0, 100.0, 75.0, "%"),
        flag("n25", "Hybrid cut precedence", false),
        ticks("n25.gap", "Merge cuts closer than", 0, 1 << 30, 30),
        choice("n25.first", "Before the switch", PRECEDENCE, 0),
        float("n25.split", "Switch at", 0.0, 100.0, 50.0, "%"),
    ]
}

/// Tooltips of the new controls (B1-0066).
pub const HELP: &[(&str, &str)] = &[
    (
        "n11",
        "Cuts every note where at least the set number of selected notes start at the same tick (accents, chords).",
    ),
    ("n11.min", "How many notes must start together for their tick to cut the notes sounding through it."),
    ("n12", "Cuts at the start ticks of the notes on the track below or above, so this track takes their rhythm."),
    ("n12.track", "Which neighboring track gives the cut positions."),
    ("n12.ends", "Also cut where the reference track's notes end."),
    ("n13", "A grid whose lines are each pushed by an offset from a cycled list (a swing or groove)."),
    ("n13.every", "Distance between the groove grid's lines before the offsets."),
    ("n13.offsets", "Ticks added to the 1st, 2nd, 3rd … line in turn (the list repeats)."),
    (
        "n14",
        "Cuts at equal real-time intervals that follow the song's tempo map (slower tempo, longer pieces in ticks).",
    ),
    ("n14.ms", "The interval in milliseconds."),
    ("n15", "Cuts every note into pieces of the listed lengths in turn, counted from its own start."),
    ("n15.pattern", "The piece lengths in ticks (the list repeats)."),
    ("n16", "Gives a note more equal cuts where more selected notes start during it (busy passages are sliced finer)."),
    ("n16.per", "How many notes starting during a note add one cut."),
    ("n16.min", "The fewest cuts a note gets."),
    ("n16.max", "The most cuts a note gets."),
    ("n17", "Cuts each note at fixed shares of its own length."),
    ("n17.permille", "Where to cut, in thousandths of the note's length (500 = the middle)."),
    ("n18", "Cuts each note into equal pieces; a formula gives the number of cuts."),
    (
        "n18.expr",
        "Variables: len (ticks), beats, pitch, vel, i (the note's place in time, 0 = first), n (selected notes), sub (subchannel position). Example: pitch % 4 + 1.",
    ),
    ("n19", "Notes that start together share their cuts, so a chord's pieces line up."),
    (
        "n19.mode",
        "Cut each chord note where the others end, or give every chord note the cuts of the chord's shortest note.",
    ),
    ("n19.tol", "Notes whose starts are at most this far apart count as one chord."),
    ("n20", "Mirrors every note's cut positions, so its pieces are symmetric."),
    ("n20.around", "Mirror around each note's own middle or around the middle of the selection."),
    ("n21", "Gives the pieces of each note velocities along an envelope from the first piece to the last."),
    ("n21.curve", "The envelope from the first piece (left) to the last (right)."),
    ("n21.from", "The first piece's velocity, as a share of the note's."),
    ("n21.to", "The last piece's velocity, as a share of the note's."),
    ("n22", "Reshapes the pieces' lengths after cutting: a gate, equal pieces, or pieces that shrink or grow."),
    ("n22.mode", "How the pieces' lengths are reshaped (the number of pieces stays)."),
    ("n22.gate", "Each piece sounds for this share of its slot (Gate % mode)."),
    ("n23", "Boundaries every listed length in turn from the selection's start, the same for every note."),
    ("n23.lengths", "The lengths between boundaries in ticks (the list repeats)."),
    ("n24", "Keeps only the cuts inside a part of the selection; notes reaching outside keep their tails whole."),
    ("n24.from", "Where the region starts, as a share of the selection's length."),
    ("n24.to", "Where the region ends, as a share of the selection's length."),
    (
        "n25",
        "When two cuts are closer than the gap, one wins: the grid and lists or the new functions, switching at a point in time.",
    ),
    ("n25.gap", "Cuts closer than this are merged into the winning one."),
    ("n25.first", "Which cuts win before the switch point (the other ones win after it)."),
    ("n25.split", "Where the precedence switches, as a share of the selection's length."),
];

/// Whether any new function is on.
pub fn any_on(p: &Params) -> bool {
    IDS.iter().any(|k| p.flag(k))
}

/// n12: loads the track below / above as the reference layer (`Source::aux[0]`), like Displacement Map's map track.
pub fn prepare(
    doc: &crate::model::PlumDocument, scopes: &[super::super::TrackScope], p: &Params, src: &mut Source, limit: usize,
    ctx: Option<&super::super::Ctx>,
) -> Result<(), TransformError> {
    if !p.flag("n12") {
        return Ok(());
    }
    let Some((active, shift)) = super::super::source::edit_place(scopes, ctx) else {
        return Ok(());
    };
    let base = if p.choice("n12.track") == 0 { active + 1 } else { active.wrapping_sub(1) };
    if doc.track(base).is_none() {
        return Err(TransformError::Invalid(
            "Reference-track onset cuts need a track below (or above) the one being edited.".into(),
        ));
    }
    let layer = src.placed_layer_slots(doc, base, limit, shift)?;
    src.aux = Arc::new(vec![layer]);
    Ok(())
}

#[derive(Clone, Debug)]
struct New {
    n11: Option<usize>,
    n12: Option<bool>,
    n13: Option<(u64, Vec<i64>)>,
    n14: Option<f64>,
    n15: Option<Vec<u64>>,
    n16: Option<(usize, u64, u64)>,
    n17: Option<Vec<u64>>,
    n18: Option<Expr>,
    n19: Option<(usize, u64)>,
    n20: Option<usize>,
    n21: Option<(Curve, f64, f64)>,
    n22: Option<(usize, f64)>,
    n23: Option<Vec<u64>>,
    n24: Option<(f64, f64)>,
    n25: Option<(u64, usize, f64)>,
}

struct SliceV12 {
    cfg: SliceCfg,
    new: New,
    ppq: u64,
    tempo: Option<Arc<crate::model::TempoMap>>,
}

pub(super) fn build(cfg: SliceCfg, p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let on = |k: &str| p.flag(k);
    let pos_list = |k: &str| -> Vec<u64> { p.list(k).into_iter().filter(|&x| x > 0).map(|x| x as u64).collect() };
    let n18 = if on("n18") {
        let src = p.text("n18.expr");
        Some(
            Expr::parse_vars(&src, &["len", "beats", "pitch", "vel", "i", "n", "sub"])
                .map_err(|e| TransformError::Invalid(format!("Per-note expression cuts: {e}")))?,
        )
    } else {
        None
    };
    let new = New {
        n11: on("n11").then(|| p.int("n11.min").max(2) as usize),
        n12: on("n12").then(|| p.flag("n12.ends")),
        n13: on("n13").then(|| (p.ticks("n13.every").max(1), p.list("n13.offsets"))),
        n14: on("n14").then(|| p.int("n14.ms").max(1) as f64 / 1000.0),
        n15: on("n15").then(|| pos_list("n15.pattern")).filter(|v| !v.is_empty()),
        n16: on("n16").then(|| {
            (p.int("n16.per").max(1) as usize, p.int("n16.min").max(0) as u64, p.int("n16.max").max(0) as u64)
        }),
        n17: on("n17").then(|| {
            p.list("n17.permille").into_iter().filter(|&x| (1..1000).contains(&x)).map(|x| x as u64).collect()
        }),
        n18,
        n19: on("n19").then(|| (p.choice("n19.mode"), p.ticks("n19.tol"))),
        n20: on("n20").then(|| p.choice("n20.around")),
        n21: on("n21").then(|| (p.curve("n21.curve"), p.float("n21.from") / 100.0, p.float("n21.to") / 100.0)),
        n22: on("n22").then(|| (p.choice("n22.mode"), p.float("n22.gate") / 100.0)),
        n23: on("n23").then(|| pos_list("n23.lengths")).filter(|v| !v.is_empty()),
        n24: on("n24").then(|| {
            let (a, z) = (p.float("n24.from") / 100.0, p.float("n24.to") / 100.0);
            (a.min(z), a.max(z))
        }),
        n25: on("n25").then(|| (p.ticks("n25.gap"), p.choice("n25.first"), p.float("n25.split") / 100.0)),
    };
    Ok(Box::new(SliceV12 { cfg, new, ppq: b.ctx.ppq.max(1), tempo: b.ctx.tempo.clone() }))
}

/// Cuts strictly inside `(s, e)` from sorted `ticks`.
fn inside(ticks: &[u64], s: u64, e: u64) -> impl Iterator<Item = u64> + '_ {
    let a = ticks.partition_point(|&t| t <= s);
    ticks[a..].iter().copied().take_while(move |&t| t < e)
}

impl SliceV12 {
    fn secs(&self, tick: u64) -> f64 {
        match &self.tempo {
            Some(t) => t.seconds_at_tick(tick),
            None => tick as f64 / self.ppq as f64 * 0.5,
        }
    }

    /// The first tick at or after `secs` seconds (binary search on the monotone tempo map).
    fn tick_at(&self, secs: f64, mut lo: u64, mut hi: u64) -> u64 {
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.secs(mid) < secs {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }
}

impl Kernel for SliceV12 {
    fn growth(&self) -> Growth {
        Growth::Generate(self.cfg.total.saturating_add((self.cfg.stats.count as u64).saturating_mul(TYPICAL_CUTS + 1)))
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let notes = &src.notes;
        let nw = &self.new;
        let st = &self.cfg.stats;
        let (sel0, sel1) = (st.min_start, st.max_end.max(st.min_start + 1));
        let span = (sel1 - sel0) as f64;
        // Time order of the notes (start, pitch, then input order).
        let mut order: Vec<usize> = (0..notes.len()).collect();
        order.sort_by_key(|&i| (notes[i].start, notes[i].pitch, i));
        let mut rank = vec![0usize; notes.len()];
        for (r, &i) in order.iter().enumerate() {
            rank[i] = r;
        }
        let mut starts: Vec<u64> = notes.iter().map(|n| n.start).collect();
        starts.sort_unstable();
        // n11: ticks where at least `min` notes start.
        let accents: Vec<u64> = match nw.n11 {
            Some(min) => {
                let mut v = Vec::new();
                let mut k = 0;
                while k < starts.len() {
                    let j = starts[k..].partition_point(|&t| t == starts[k]) + k;
                    if j - k >= min {
                        v.push(starts[k]);
                    }
                    k = j;
                }
                v
            }
            None => Vec::new(),
        };
        // n12: the reference track's onsets (and ends).
        let reference: Vec<u64> = match nw.n12 {
            Some(ends) => {
                let mut v: Vec<u64> = Vec::new();
                if let Some(layer) = src.aux.first() {
                    for r in layer {
                        v.push(r.start);
                        if ends {
                            v.push(r.end());
                        }
                    }
                }
                v.sort_unstable();
                v.dedup();
                v
            }
            None => Vec::new(),
        };
        // n23: global boundaries from the selection's start.
        let cycled: Vec<u64> = match &nw.n23 {
            Some(l) => {
                let mut v = Vec::new();
                let mut t = sel0;
                let mut k = 0;
                while t < sel1 && v.len() < 1 << 20 {
                    t = t.saturating_add(l[k % l.len()]);
                    k += 1;
                    v.push(t);
                }
                v
            }
            None => Vec::new(),
        };
        // n19: chords (notes starting within the tolerance, same track).
        let chord_of: Vec<Vec<usize>> = match nw.n19 {
            Some((_, tol)) => {
                let mut by: BTreeMap<u16, Vec<usize>> = BTreeMap::new();
                for &i in &order {
                    by.entry(notes[i].track).or_default().push(i);
                }
                let mut of = vec![Vec::new(); notes.len()];
                for v in by.values() {
                    let mut a = 0;
                    while a < v.len() {
                        let mut z = a + 1;
                        while z < v.len() && notes[v[z]].start - notes[v[a]].start <= tol {
                            z += 1;
                        }
                        for &i in &v[a..z] {
                            of[i] = v[a..z].to_vec();
                        }
                        a = z;
                    }
                }
                of
            }
            None => Vec::new(),
        };
        let mid_sel = sel0 as f64 + span / 2.0;
        // The full cut set of note `i` (old functions = class 0, new = 1).
        let cuts_of = |i: usize| -> (Vec<u64>, Vec<u64>) {
            let n = &notes[i];
            let (s, e) = (n.start, n.end());
            let old = self.cfg.cuts(n);
            let mut new: Vec<u64> = Vec::new();
            let push = |t: u64, v: &mut Vec<u64>| {
                if t > s && t < e && !try_push(v, t) {
                    note_shortage(v.len() as u64);
                }
            };
            new.extend(inside(&accents, s, e));
            new.extend(inside(&reference, s, e));
            if let Some((every, offs)) = &nw.n13 {
                let mut k = s / every;
                loop {
                    let base = k.saturating_mul(*every);
                    if base >= e.saturating_add(3840) || is_short() {
                        break;
                    }
                    let off = if offs.is_empty() { 0 } else { offs[(k as usize) % offs.len()] };
                    let t = base as i128 + i128::from(off);
                    if t > 0 {
                        push(t as u64, &mut new);
                    }
                    k += 1;
                }
            }
            if let Some(dt) = nw.n14 {
                let t0 = self.secs(s);
                let mut j = 1.0;
                while !is_short() {
                    let t = self.tick_at(t0 + j * dt, s, e);
                    if t >= e {
                        break;
                    }
                    push(t, &mut new);
                    j += 1.0;
                }
            }
            if let Some(pat) = &nw.n15 {
                let mut t = s;
                let mut k = 0;
                while !is_short() {
                    t = t.saturating_add(pat[k % pat.len()]);
                    k += 1;
                    if t >= e {
                        break;
                    }
                    push(t, &mut new);
                }
            }
            let equal = |k: u64, v: &mut Vec<u64>| {
                // More cuts than ticks would only repeat them.
                let k = k.min(e - s);
                for j in 1..=k {
                    let t = s + (u128::from(e - s) * u128::from(j) / u128::from(k + 1)) as u64;
                    push(t, v);
                }
            };
            if let Some((per, lo, hi)) = nw.n16 {
                let inner = inside(&starts, s, e).count();
                equal(((inner / per) as u64).clamp(lo, hi.max(lo)), &mut new);
            }
            if let Some(pm) = &nw.n17 {
                for &m in pm {
                    push(s + (e - s) * m / 1000, &mut new);
                }
            }
            if let Some(ex) = &nw.n18 {
                let vars = [
                    (e - s) as f64,
                    (e - s) as f64 / self.ppq as f64,
                    f64::from(n.pitch),
                    f64::from(n.vel),
                    rank[i] as f64,
                    notes.len() as f64,
                    self.cfg.sub_index(n) as f64,
                ];
                if let Ok(v) = ex.eval_vars(&vars) {
                    equal(v.round().max(0.0) as u64, &mut new);
                }
            }
            if let Some((mode, _)) = nw.n19
                && let Some(chord) = chord_of.get(i)
                && chord.len() > 1
            {
                if mode == 0 {
                    for &j in chord {
                        if j != i {
                            push(notes[j].end(), &mut new);
                        }
                    }
                } else {
                    // The shortest chord note's own cuts, at the same offsets.
                    let &j = chord.iter().min_by_key(|&&j| (notes[j].dur, j)).unwrap();
                    if j != i {
                        let m = &notes[j];
                        for c in self.cfg.cuts(m) {
                            push(s + (c - m.start), &mut new);
                        }
                        push(s + m.dur, &mut new);
                    }
                }
            }
            new.extend(inside(&cycled, s, e));
            (old, new)
        };
        for &i in &order {
            let n = &notes[i];
            let (s, e) = (n.start, n.end());
            let (mut old, mut new) = cuts_of(i);
            if let Some(short) = take_shortage() {
                return Err(TransformError::TooLarge(short));
            }
            // n24: only cuts inside the region (tails stay whole).
            if let Some((a, z)) = nw.n24 {
                let (ra, rz) = (sel0 as f64 + a * span, sel0 as f64 + z * span);
                old.retain(|&t| (t as f64) >= ra && (t as f64) <= rz);
                new.retain(|&t| (t as f64) >= ra && (t as f64) <= rz);
            }
            old.sort_unstable();
            old.dedup();
            new.sort_unstable();
            new.dedup();
            // n25: cuts of the two classes closer than the gap merge into
            // the winning class's cut.
            let mut cuts: Vec<u64> = if let Some((gap, first, split)) = nw.n25 {
                let split_t = sel0 as f64 + split * span;
                let mut all: Vec<(u64, u8)> =
                    old.iter().map(|&t| (t, 0u8)).chain(new.iter().map(|&t| (t, 1u8))).collect();
                all.sort_unstable();
                let mut kept: Vec<(u64, u8)> = Vec::with_capacity(all.len());
                for (t, c) in all {
                    match kept.last_mut() {
                        Some(last) if t - last.0 < gap.max(1) && last.1 != c => {
                            let early = (t as f64) < split_t;
                            let winner = if early == (first == 0) { 0 } else { 1 };
                            if c == winner {
                                *last = (t, c);
                            }
                        }
                        Some(last) if t == last.0 => {}
                        _ => kept.push((t, c)),
                    }
                }
                kept.into_iter().map(|x| x.0).collect()
            } else {
                old.extend(new);
                old
            };
            // n20: mirrored positions.
            if let Some(around) = nw.n20 {
                let m2: i128 =
                    if around == 0 { i128::from(s) + i128::from(e) } else { (mid_sel * 2.0).round() as i128 };
                let mirrored: Vec<u64> = cuts
                    .iter()
                    .filter_map(|&t| {
                        let r = m2 - i128::from(t);
                        (r > i128::from(s) && r < i128::from(e)).then_some(r as u64)
                    })
                    .collect();
                cuts.extend(mirrored);
            }
            cuts.truncate(1 << 17);
            let mut pieces = self.cfg.halve(self.cfg.pieces(n, cuts));
            // n22: reshape the pieces (count kept).
            if let Some((mode, gate)) = nw.n22 {
                let k = pieces.len() as u64;
                let len = e - s;
                pieces = match mode {
                    0 => pieces
                        .into_iter()
                        .map(|(x, y)| (x, x + (((y - x) as f64 * gate).round() as u64).max(1).min(y - x)))
                        .collect(),
                    1 => (0..k).map(|j| (s + len * j / k, s + len * (j + 1) / k)).collect(),
                    _ => {
                        // Weights k, k-1 … 1 (shrinking) or 1 … k (growing).
                        let total = k * (k + 1) / 2;
                        let mut acc = 0u64;
                        (0..k)
                            .map(|j| {
                                let w = if mode == 2 { k - j } else { j + 1 };
                                let a = s + (u128::from(len) * u128::from(acc) / u128::from(total)) as u64;
                                acc += w;
                                let z = s + (u128::from(len) * u128::from(acc) / u128::from(total)) as u64;
                                (a, z.max(a + 1).min(e))
                            })
                            .collect()
                    }
                };
            }
            let k = pieces.len();
            let vel = |j: usize| -> i64 {
                match &nw.n21 {
                    Some((c, a, z)) => {
                        let u = if k <= 1 { 0.0 } else { j as f64 / (k - 1) as f64 };
                        let f = a + (z - a) * c.eval(u);
                        (f64::from(n.vel) * f).round().clamp(1.0, 127.0) as i64
                    }
                    None => i64::from(n.vel),
                }
            };
            self.cfg.emit(
                n,
                pieces.into_iter().enumerate().filter(|(_, (x, y))| y > x).map(|(j, (x, y))| (x, y, vel(j))),
                out,
            );
            out.check()?;
        }
        Ok(())
    }
}
