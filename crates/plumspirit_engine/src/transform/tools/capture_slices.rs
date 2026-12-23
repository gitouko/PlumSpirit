//! Capture Slices (v1.2 contract §025, `capture_slices`; Piano Roll; the four shared functions only): the selected
//! (base) notes are cut at the **reference track's** boundaries — the starts and / or ends of its notes inside the
//! selection's span — so the base takes the reference's slicing geometry without its keys or rhythm being copied. The
//! reference is the track immediately below or above the edited one (or one chosen by its number). Every piece keeps
//! its note's key, velocity, Subchannel, group and release; nothing moves; notes outside the selection are untouched.
//!
//! * Boundaries: each reference note's start and end (or starts only, or ends only), merged when several notes share a
//!   tick (overlapping reference notes give the union of their boundaries); every tick inside a note count (only its
//!   inside is cut).
//! * A base note is cut at every boundary strictly inside it; a boundary closer than Shortest Piece to the note's start
//!   or end (or to the previous cut) is skipped, so no piece is shorter than that (a note ending exactly on a boundary
//!   is not cut there; zero-length pieces never occur).
//! * Crossing notes (starting before the reference's first note or ending after its last) are cut like the others (only
//!   inside the reference's span there are boundaries), or left whole.
//! * The run's message reports the counts: notes cut, pieces made, the boundaries used; when the reference is empty
//!   nothing changes and the message says so.

use super::super::param::*;
use super::super::registry::{BuildCtx, Family, ToolDef, ToolSpec};
use super::super::{Growth, Kernel, Output, Source, TNote, TransformError};
use super::boxed;
use crate::midi::group_digits;
use std::sync::Arc;

pub const CAPTURE_SLICES: ToolDef = ToolDef { id: "capture_slices", spec, build };

const REFS: &[&str] = &["Track below", "Track above", "Track number"];
const EDGES: &[&str] = &["Starts and ends", "Starts only", "Ends only"];
const CROSS: &[&str] = &["Cut them too", "Leave them whole"];

fn spec() -> ToolSpec {
    let mut p = vec![
        choice("ref", "Reference", REFS, 0),
        int("ref.track", "Reference track number", 1, 65_536, 1),
        choice("edges", "Boundaries", EDGES, 0),
        ticks("min", "Shortest piece", 1, 1 << 30, 1),
        choice("cross", "Notes crossing the reference's span", CROSS, 0),
    ];
    with_help(&mut p, HELP);
    ToolSpec {
        id: "capture_slices",
        name: "Capture Slices",
        family: Family::Editor,
        summary: "Cuts the selected notes at the boundaries of the notes on the track below (or above): the selection takes the reference's slicing, keeping its own keys and attributes.",
        params: p,
        advanced: Vec::new(),
        functions: Vec::new(),
        needs_selection: true,
        context: false,
    }
}

const HELP: &[(&str, &str)] = &[
    (
        "ref",
        "The track whose note boundaries cut the selection: the one right below or above the edited track, or one chosen by its number.",
    ),
    ("ref.track", "The reference track's number (1 is the first track), used with Track Number."),
    (
        "edges",
        "Which boundaries of the reference notes cut: their starts and ends, only their starts, or only their ends.",
    ),
    ("min", "No piece is shorter than this: a boundary closer to a note's start, end or the previous cut is skipped."),
    (
        "cross",
        "Selected notes that start before the reference's first note or end after its last: cut at the boundaries inside them, or left whole.",
    ),
];

#[derive(Debug)]
struct Capture {
    min: u64,
    cut_crossing: bool,
}

impl Kernel for Capture {
    fn growth(&self) -> Growth {
        // Each note gets at most every boundary: counted in estimate_source.
        Growth::Generate(u64::MAX / 4)
    }

    fn estimate_source(&self, src: &Source) -> super::super::preflight::Estimate {
        let n = src.notes.len() as u64;
        let b = bounds(src);
        let mut total = 0u64;
        for note in &src.notes {
            total = total.saturating_add(self.cuts(note, &b, span(src)).len() as u64 + 1);
        }
        super::super::preflight::Estimate::for_notes(n, total)
    }

    fn run(&self, src: &Source, out: &mut Output) -> Result<(), TransformError> {
        let b = bounds(src);
        let sp = span(src);
        let (mut cut, mut pieces) = (0u64, 0u64);
        for note in &src.notes {
            let cuts = self.cuts(note, &b, sp);
            if cuts.is_empty() {
                if !out.push(*note) {
                    return out.check();
                }
                pieces += 1;
                continue;
            }
            cut += 1;
            let mut at = note.start;
            for c in cuts.iter().copied().chain(std::iter::once(note.end())) {
                if !out.emit(i128::from(at), i128::from(c - at), i64::from(note.pitch), i64::from(note.vel), note) {
                    return out.check();
                }
                pieces += 1;
                at = c;
            }
        }
        let has_ref = src.aux.first().is_some_and(|r| !r.is_empty());
        out.message = Some(if !has_ref {
            "Capture Slices: the reference track has no notes; nothing was cut.".into()
        } else {
            format!(
                "Capture Slices: {} of {} notes cut into {} pieces at {} reference boundaries.",
                group_digits(cut),
                group_digits(src.notes.len() as u64),
                group_digits(pieces),
                group_digits(b.len() as u64)
            )
        });
        out.check()
    }
}

/// The reference's span (its first start to its last end).
fn span(src: &Source) -> (u64, u64) {
    let r: &[TNote] = src.aux.first().map(Vec::as_slice).unwrap_or(&[]);
    (r.iter().map(|n| n.start).min().unwrap_or(0), r.iter().map(TNote::end).max().unwrap_or(u64::MAX))
}

/// The reference boundaries (sorted, unique): the prepared `aux` layer 1 holds them as one-tick markers.
fn bounds(src: &Source) -> Vec<u64> {
    let mut v: Vec<u64> = src.aux.get(1).map(|m| m.iter().map(|n| n.start).collect()).unwrap_or_default();
    v.sort_unstable();
    v.dedup();
    v
}

impl Capture {
    /// The cut ticks of `note` (strictly inside it, at least `min` apart).
    fn cuts(&self, note: &TNote, b: &[u64], sp: (u64, u64)) -> Vec<u64> {
        let crossing = note.start < sp.0 || note.end() > sp.1;
        if crossing && !self.cut_crossing {
            return Vec::new();
        }
        let (s, e) = (note.start, note.end());
        let i = b.partition_point(|&t| t <= s);
        let mut out = Vec::new();
        let mut last = s;
        for &t in &b[i..] {
            if t >= e {
                break;
            }
            if t - last >= self.min && e - t >= self.min {
                out.push(t);
                last = t;
            }
        }
        out
    }
}

/// The reference track's notes (aux 0) and their boundaries as markers
/// (aux 1: one marker per boundary tick, by the Boundaries choice).
pub fn prepare(
    doc: &crate::model::PlumDocument, scopes: &[super::super::TrackScope], p: &Params, src: &mut Source, limit: usize,
    ctx: Option<&super::super::Ctx>,
) -> Result<(), TransformError> {
    let Some((active, shift)) = super::super::source::edit_place(scopes, ctx) else {
        return Ok(());
    };
    let reference = match p.choice("ref") {
        0 => active + 1,
        1 => active.wrapping_sub(1),
        _ => (p.int("ref.track").max(1) - 1) as usize,
    };
    if reference == active {
        return Err(TransformError::Invalid("The reference must be another track than the one being edited.".into()));
    }
    if doc.track(reference).is_none() {
        return Err(TransformError::Invalid(match p.choice("ref") {
            0 => "There is no track below the edited one to capture slices from.".into(),
            1 => "There is no track above the edited one to capture slices from.".into(),
            _ => format!("There is no track {} to capture slices from.", p.int("ref.track")),
        }));
    }
    let layer = src.placed_layer_slots(doc, reference, limit, shift)?;
    let edges = p.choice("edges");
    let mut marks = crate::memory::try_vec::<TNote>(layer.len() * if edges == 0 { 2 } else { 1 })
        .ok_or_else(|| TransformError::out_of_memory(layer.len()))?;
    for n in &layer {
        let mut add = |t: u64| {
            let mut m = *n;
            m.start = t;
            m.dur = 1;
            marks.push(m);
        };
        if edges != 2 {
            add(n.start);
        }
        if edges != 1 {
            add(n.end());
        }
    }
    src.aux = Arc::new(vec![layer, marks]);
    Ok(())
}

fn build(p: &Params, _b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    boxed(Capture { min: p.ticks("min").max(1), cut_crossing: p.choice("cross") == 0 })
}
