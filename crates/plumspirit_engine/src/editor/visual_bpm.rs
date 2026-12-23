//! v1.4 Visual BPM Manipulation (P14-VBPM-03): give the song a new tempo curve — and optionally a new PPQN — while
//! every note, event and Conductor anchor keeps its elapsed time. The notes stretch and compress on the grid; what is
//! heard does not move (within the measured error, ≤ 1 ms for a strict Apply).
//!
//! The plan is a [`Timebase`] (the same undoable swap a PPQN change uses), so Apply, Undo and Redo exchange whole
//! stores in one step and Undo restores the document exactly. Every tick-bearing object maps through one [`RetimeMap`]
//! from the song's absolute time:
//!
//! * content (a track's own notes, an owned clip) placed **once** maps its
//!   local ticks through the song ticks of that placement:
//!   `l' = map(o + l) − map(o)` with `o = start − offset`; the placement becomes
//!   `start' = map(start)`, `offset' = map(start) − map(o)`,
//!   `length' = map(start + length) − map(start)`, so each note sounds at
//!   `map(o + l)` exactly;
//! * events, the track end, time signatures, markers, Master Volume points, the loop range and view origins map the
//!   same way; the tempo list is replaced by the target curve (never mapped twice);
//! * linked placements keep shared content when they need the same local
//!   notes and events. Divergent local maps get their own content when
//!   necessary. Loops keep their repeat rule on an exact shared integer grid.
//!   Otherwise each repeat is planned as a placement with its own local map.
//!   The planner checks how Track Properties affect what
//!   actually sounds. It refuses tick corrections without an exact scale and
//!   automation configurations before changing the document.
//!
//! [`VbpmReport::check`] is the strict Apply gate: the native clock and the MIDI export clock must both keep the
//! measured timestamps and note durations within 1 ms, unless the user chose an approximate result explicitly.

use super::autoclips::AutoClip;
use super::ppqn::{ContentPart, ProjectPart, Timebase, TrackPart, current_ppqn, swap_timebase};
use crate::model::TrackId;
use crate::model::clip::{ClipId, ClipPlacement, ContentId, ContentRef, LoopRegion, MAX_CLIP_RECORDS, OwnedContent};
use crate::model::conductor::{Conductor, Interp, TempoPoint, tempo_bpm_f64};
use crate::model::document::PlumDocument;
use crate::model::events::{EventStore, RawEvent, RawKind};
use crate::model::note_store::{NoteStore, NoteStoreBuilder};
use crate::model::placed::is_automation;
use crate::model::project::Bpm;
use crate::model::project::{MAX_MIDI_TEMPO_MICROS, TempoFidelity, TrackListView};
use crate::model::retime::NS_RATE;
use crate::model::retime::{
    Mapped, ONE_MS_FX, RetimeCursor, RetimeMap, RetimeReport, guaranteed_ppqn, validate_points,
};
use crate::model::tempo::{TempoMap, TempoValue};
use crate::model::timing::{Division, MAX_NATIVE_PPQN, MAX_SMF_PPQN};
use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};

/// What a Visual BPM change does (shown before Apply).
#[derive(Clone, Debug, Default)]
pub struct VbpmReport {
    pub from_ppqn: u32,
    pub to_ppqn: u32,
    pub notes: u64,
    pub events: u64,
    /// Time signatures, markers and Master Volume points moved.
    pub conductor_items: u64,
    /// Conductor entries that landed on the tick of an earlier one (merged).
    pub merged_conductor: u64,
    /// Explicit clip placements moved.
    pub clips: u64,
    /// Shared or looping placements kept as references to the same content.
    pub shared_placements: u64,
    /// Loop rules replaced by ordinary placements, and the extra placements.
    pub expanded_loops: u64,
    pub extra_loop_placements: u64,
    /// Additional contents needed for placements whose local timing differs.
    pub separated_contents: u64,
    /// Estimated retained bytes for the additional note and event stores.
    pub separated_content_bytes: usize,
    /// Target tempo points.
    pub target_points: u64,
    /// Target tempo points a Standard MIDI File cannot hold exactly (a tempo
    /// event is whole microseconds per quarter note, 1…16,777,215).
    pub smf_inexact_tempos: u64,
    /// Notes that would be zero ticks long and were given one tick.
    pub lengthened: u64,
    /// The song's last mapped time before and after (seconds).
    pub source_seconds: f64,
    pub target_seconds: f64,
    /// Source and target bounds of a selected span, in the song's PPQN.
    pub region: Option<VbpmRegion>,
    /// Smallest target BPM (for the PPQN suggestion).
    pub min_target_bpm: f64,
    pub retime: RetimeReport,
    /// The same timestamps timed by the tempo events a Standard MIDI File export writes (whole-microsecond tempos,
    /// ramps as generated steps): `None` when the export cannot be measured here (PPQN above 32,767 is rescaled on
    /// export; ramps needing approval).
    pub export: Option<RetimeReport>,
    /// Why `export` is `None`.
    pub export_note: Option<String>,
}

impl VbpmReport {
    /// The strict Apply gate (`approximate`: the user accepted larger errors).
    pub fn check(&self, approximate: bool) -> Result<(), String> {
        self.check_native(approximate)?;
        if approximate {
            return Ok(());
        }
        let export = self.export.as_ref().ok_or_else(|| {
            self.export_note.as_ref().map_or_else(
                || "MIDI export timing could not be verified.".to_string(),
                |reason| format!("MIDI export timing could not be verified. {reason}"),
            )
        })?;
        if export.within(ONE_MS_FX) {
            return Ok(());
        }
        Err(format!(
            "MIDI export exceeds the 1 ms limit: worst event {:.3} ms, worst note length {:.3} ms. Adjust the tempo curve or allow an approximate result.",
            export.max_err_ms(),
            export.max_gate_err_ms()
        ))
    }

    /// The timing gate for edits to the native project, including visual rebar.
    pub fn check_native(&self, approximate: bool) -> Result<(), String> {
        if self.retime.unrepresentable > 0 {
            return Err(format!(
                "{} time(s) fall beyond the target tempo map. Nothing was changed.",
                self.retime.unrepresentable
            ));
        }
        if approximate || self.retime.within(ONE_MS_FX) {
            return Ok(());
        }
        let mut why = format!(
            "The new grid cannot hold the song within 1 ms: worst event {:.3} ms, worst note length {:.3} ms",
            self.retime.max_err_ms(),
            self.retime.max_gate_err_ms()
        );
        if self.retime.collapsed_notes > 0 {
            why.push_str(&format!(
                ", {} note(s) shorter than one target tick",
                crate::midi::group_digits(self.retime.collapsed_notes)
            ));
        }
        why.push('.');
        if let Some(p) = guaranteed_ppqn(self.min_target_bpm, 1.0, true)
            && p > self.to_ppqn
        {
            why.push_str(&format!(
                " A PPQN of {} or more keeps native tick rounding within 1 ms at the slowest target tempo ({:.3} BPM).",
                crate::midi::group_digits(u64::from(p)),
                self.min_target_bpm
            ));
        }
        why.push_str(" Raise the PPQN, keep the target tempo faster, or allow an approximate result.");
        Err(why)
    }

    /// The report as sentences for the window.
    pub fn lines(&self) -> Vec<String> {
        let g = |n: u64| crate::midi::group_digits(n);
        let mut out = vec![
            format!(
                "{} notes, {} events, {} Conductor entries and {} clip placements move; the tempo becomes {} point(s).",
                g(self.notes),
                g(self.events),
                g(self.conductor_items),
                g(self.clips),
                g(self.target_points)
            ),
            format!(
                "PPQN {} → {}. Song end {:.3} s → {:.3} s.",
                g(u64::from(self.from_ppqn)),
                g(u64::from(self.to_ppqn)),
                self.source_seconds,
                self.target_seconds
            ),
            format!(
                "Timing error: worst event {:.4} ms, worst note length {:.4} ms{}.",
                self.retime.max_err_ms(),
                self.retime.max_gate_err_ms(),
                match (self.retime.quantile_ns(0.5), self.retime.quantile_ns(0.95), self.retime.quantile_ns(0.99)) {
                    (Some(a), Some(b), Some(c)) =>
                        format!(" (p50 ≤ {:.4} ms, p95 ≤ {:.4} ms, p99 ≤ {:.4} ms)", a / 1e6, b / 1e6, c / 1e6),
                    _ => String::new(),
                }
            ),
        ];
        if let Some((src, dst, e)) = self.retime.worst_event {
            out.push(format!(
                "Worst event: tick {} → {} ({:+.4} ms).",
                g(src),
                g(dst),
                e as f64 / (1u128 << 32) as f64 / 1e6
            ));
        }
        if self.retime.collapsed_notes > 0 {
            out.push(format!(
                "{} note(s) would be shorter than one tick and are kept one tick long.",
                g(self.retime.collapsed_notes)
            ));
        }
        if self.merged_conductor > 0 {
            out.push(format!(
                "{} Conductor entr(ies) land on the tick of another and merge.",
                g(self.merged_conductor)
            ));
        }
        if self.shared_placements > 0 {
            out.push(format!(
                "{} linked or looping clip placements keep their shared content.",
                g(self.shared_placements)
            ));
        }
        if self.expanded_loops > 0 {
            out.push(format!(
                "{} looping clips become {} ordinary placements so each repeat keeps its timing.",
                g(self.expanded_loops),
                g(self.expanded_loops + self.extra_loop_placements)
            ));
        }
        if self.separated_contents > 0 {
            out.push(format!(
                "{} independent clip content copies preserve timing where linked placements need different local edits (about {} bytes for notes and events).",
                g(self.separated_contents),
                g(self.separated_content_bytes as u64)
            ));
        }
        if let Some(region) = self.region {
            out.push(format!(
                "Selected time: ticks {} to {} become ticks {} to {}.",
                g(region.start),
                g(region.source_end),
                g(region.start),
                g(region.target_end)
            ));
        }
        match (&self.export, &self.export_note) {
            (Some(e), _) => out.push(format!(
                "As a MIDI file (whole-microsecond tempos, ramps as steps): worst event {:.4} ms, worst note length {:.4} ms{}.",
                e.max_err_ms(),
                e.max_gate_err_ms(),
                if e.within(ONE_MS_FX) { "" } else { " — over 1 ms" }
            )),
            (None, Some(n)) => out.push(n.clone()),
            (None, None) => {}
        }
        if self.smf_inexact_tempos > 0 {
            out.push(format!(
                "{} target tempo(s) are not whole microseconds per quarter note: a MIDI file stores them rounded (the export reports the effect).",
                g(self.smf_inexact_tempos)
            ));
        }
        out
    }
}

/// The clock of the tempo events an export of the target curve writes.
struct ExportProbe {
    clock: TempoMap,
}

impl ExportProbe {
    /// `m` re-timed by the exported tempo events instead of the native curve.
    fn adjust(&self, map: &RetimeMap, m: Mapped) -> Mapped {
        let d = signed(self.clock.fx_at_tick(m.tick), map.target_fx(m.tick));
        Mapped { tick: m.tick, err_fx: m.err_fx.saturating_add(d) }
    }
}

fn signed(a: u128, b: u128) -> i128 {
    if a >= b { i128::try_from(a - b).unwrap_or(i128::MAX) } else { -i128::try_from(b - a).unwrap_or(i128::MAX) }
}

/// The tempo events a MIDI export of `cond` at `ppqn` writes, read back from
/// the exported bytes (an empty song with this Conductor).
fn export_probe(cond: &Conductor, ppqn: u32) -> Result<ExportProbe, String> {
    if ppqn > MAX_SMF_PPQN {
        return Err(format!(
            "A MIDI file holds at most {} PPQN. Choose a MIDI-compatible PPQN to check timing before Apply.",
            crate::midi::group_digits(u64::from(MAX_SMF_PPQN))
        ));
    }
    let mut tmp = PlumDocument::new_project(String::new(), Bpm::DEFAULT, ppqn);
    *tmp.conductor_mut() = cond.clone();
    let bytes = crate::midi::export_to_bytes(&tmp)
        .map_err(|e| format!("MIDI export of this tempo curve needs a conversion decision first ({e})."))?;
    let tempos = smf_tempos(&bytes).ok_or("The exported tempo track could not be read back.")?;
    Ok(ExportProbe { clock: TempoMap::from_tempos(NS_RATE, ppqn, &tempos) })
}

/// Check the resulting document's own export plan. The tempo probe above
/// only checks the clock; it cannot see the written tracks, clips or data.
fn midi_destination_issue(
    doc: &PlumDocument, timebase: &mut Timebase, map: &RetimeMap, probe: Option<&ExportProbe>, report: &mut VbpmReport,
    cancel: Option<&AtomicBool>,
) -> Result<Option<String>, String> {
    use crate::midi::{
        ExportError,
        export::{check_chunk_capacity, check_document_limits},
        plan_export,
    };
    let corrections = doc.tracks().iter().any(|track| track.props().corrects());
    if !corrections && report.check(false).is_err() {
        return Ok(None);
    }
    // Only the temporary copy sees the new timeline. Note/event store clones share their buffers.
    let mut result = doc.clone();
    swap_timebase(&mut result, timebase)?;
    let check = (|| {
        let plan = plan_export(&result);
        if corrections {
            measure_corrected_tracks(doc, &result, &plan, map, probe, report, cancel)?;
        }
        if report.check(false).is_err() {
            return Ok(None);
        }
        let limits = (|| {
            check_document_limits(&result)?;
            if let Some(blocker) = plan.blockers.first() {
                return Err(ExportError::Blocked(blocker.clone()));
            }
            if plan.needs_approval() {
                return Err(ExportError::Blocked("This MIDI export needs a separate conversion decision.".into()));
            }
            check_chunk_capacity(&result, &plan, cancel)
        })();
        Ok(limits.err().map(|e| e.to_string()))
    })();
    swap_timebase(&mut result, timebase)?;
    check
}

/// Compare the notes and messages as played with Track Properties applied. A retimed stored gate can yield a different
/// corrected note-off. A correction starting at a particular measure can also change membership.
fn measure_corrected_tracks(
    source: &PlumDocument, target: &PlumDocument, destination_plan: &crate::midi::ExportPlan, map: &RetimeMap,
    probe: Option<&ExportProbe>, report: &mut VbpmReport, cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    use crate::midi::{export::export_notes_as_stored, plan_export};
    let source_plan = plan_export(source);
    let measured = |from, tick| Mapped { tick, err_fx: signed(map.target_fx(tick), map.source_fx(from)) };
    for (i, (before, after)) in source.tracks().iter().zip(target.tracks()).enumerate() {
        if !before.props().corrects() {
            continue;
        }
        check_canceled(cancel)?;
        let mismatch = || {
            format!(
                "Track {}'s Track Properties would change which notes or messages play. Adjust its correction settings before applying Visual BPM.",
                i + 1,
            )
        };
        let mut notes = export_notes_as_stored(after, i, destination_plan);
        for (n, old) in export_notes_as_stored(before, i, &source_plan).enumerate() {
            if n.is_multiple_of(1024) {
                check_canceled(cancel)?;
            }
            let new = notes.next().ok_or_else(mismatch)?;
            if old.attrs != new.attrs || old.sub != new.sub {
                return Err(mismatch());
            }
            let start = measured(old.start_tick, new.start_tick);
            let end = measured(old.end_tick(), new.end_tick());
            report.retime.record_note(old.start_tick, old.end_tick(), start, end);
            if let (Some(probe), Some(export)) = (probe, report.export.as_mut()) {
                export.record_note(old.start_tick, old.end_tick(), probe.adjust(map, start), probe.adjust(map, end));
            }
        }
        if notes.next().is_some() {
            return Err(mismatch());
        }
        let mut events = destination_plan.events_of(after, i);
        for (n, (from, old)) in source_plan.events_of(before, i).enumerate() {
            if n.is_multiple_of(1024) {
                check_canceled(cancel)?;
            }
            let (to, new) = events.next().ok_or_else(mismatch)?;
            if old.kind != new.kind {
                return Err(mismatch());
            }
            let m = measured(from, to);
            report.retime.record_event(from, m);
            if let (Some(probe), Some(export)) = (probe, report.export.as_mut()) {
                export.record_event(from, probe.adjust(map, m));
            }
        }
        if events.next().is_some() {
            return Err(mismatch());
        }
    }
    Ok(())
}

/// Every tempo meta event (tick, µs/quarter) of a Standard MIDI File.
fn smf_tempos(b: &[u8]) -> Option<Vec<(u64, TempoValue)>> {
    fn vlq(b: &[u8], i: &mut usize) -> Option<u64> {
        let mut v = 0u64;
        for _ in 0..4 {
            let c = *b.get(*i)?;
            *i += 1;
            v = (v << 7) | u64::from(c & 0x7F);
            if c & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    if b.get(0..4)? != b"MThd" {
        return None;
    }
    let n = usize::from(u16::from_be_bytes([*b.get(10)?, *b.get(11)?]));
    let mut pos = 14usize;
    let mut out = Vec::new();
    for _ in 0..n {
        if b.get(pos..pos + 4)? != b"MTrk" {
            return None;
        }
        let len = u32::from_be_bytes(b.get(pos + 4..pos + 8)?.try_into().ok()?) as usize;
        let end = pos.checked_add(8)?.checked_add(len)?;
        let (mut i, mut t, mut run) = (pos + 8, 0u64, 0u8);
        while i < end {
            t = t.checked_add(vlq(b, &mut i)?)?;
            let mut st = *b.get(i)?;
            if st & 0x80 != 0 {
                i += 1;
            } else {
                st = run;
            }
            match st {
                0xFF => {
                    let ty = *b.get(i)?;
                    i += 1;
                    let l = vlq(b, &mut i)? as usize;
                    if ty == 0x51 && l == 3 {
                        let d = b.get(i..i + 3)?;
                        let us = u32::from_be_bytes([0, d[0], d[1], d[2]]);
                        out.push((t, TempoValue::Micros(us.max(1))));
                    }
                    i += l;
                }
                0xF0 | 0xF7 => {
                    let l = vlq(b, &mut i)? as usize;
                    i += l;
                }
                0x80..=0xEF => {
                    run = st;
                    i += if (0xC0..=0xDF).contains(&st) { 1 } else { 2 };
                }
                _ => return None,
            }
        }
        pos = end;
    }
    out.sort_by_key(|x| x.0);
    Some(out)
}

/// A prepared Visual BPM change: apply with `Operation::SetTimebase`.
#[derive(Debug)]
pub struct VbpmPlan {
    pub timebase: Timebase,
    pub report: VbpmReport,
}

/// The song-time map of one content: `l → map(o + l) − map(o)`.
struct ContentMap<'a> {
    origin: i128,
    base: i128,
    map: &'a RetimeMap,
    probe: Option<&'a ExportProbe>,
    boundaries: BTreeMap<u64, ClipBoundary>,
    integer_scale: Option<u64>,
}

struct ContentTick {
    local: u64,
    song: Option<(u64, Mapped)>,
}

fn placement_origin(p: &ClipPlacement) -> i128 {
    i128::from(p.start) - i128::from(p.offset)
}

/// Preserve the tick-grid position of hidden material before song zero.
/// The elapsed-time map applies to every tick at or after zero.
fn hidden_ticks(map: &RetimeMap, ticks: u64) -> i128 {
    let from = i128::from(map.source_ppqn());
    let to = i128::from(map.target_ppqn());
    (i128::from(ticks) * to + from / 2) / from
}

/// Several clip windows can round to the same target boundary. Only source
/// events rounding to that boundary can change sides under a monotone map.
#[derive(Default)]
struct ClipBoundary {
    latest_start: u64,
    first_after_closed_end: Option<u64>,
    latest_end: u64,
}

impl ContentMap<'_> {
    fn add_window(&mut self, before: (u64, u64), after: (u64, u64), bounded: bool) {
        if before.0 != 0 {
            let start = self.boundaries.entry(after.0).or_default();
            start.latest_start = start.latest_start.max(before.0);
        }
        if bounded {
            let end = self.boundaries.entry(after.1).or_default();
            let after_closed_end = before.1.saturating_add(1);
            let first = end.first_after_closed_end.get_or_insert(after_closed_end);
            *first = (*first).min(after_closed_end);
            end.latest_end = end.latest_end.max(before.1);
        }
    }

    fn check_window(&self, source: u64, mapped: u64, automation: bool, item: &str) -> Result<(), String> {
        let Some(boundary) = self.boundaries.get(&mapped) else {
            return Ok(());
        };
        let crosses_end = if automation {
            // Automation plays the end tick itself. A later event can round
            // onto it. Ordinary notes and events exclude the end tick.
            boundary.first_after_closed_end.is_some_and(|end| source >= end)
        } else {
            source < boundary.latest_end
        };
        if source < boundary.latest_start || crosses_end {
            return Err(format!(
                "Rounding the clip window would change whether a {item} at content tick {} plays. Raise the PPQN or adjust the tempo curve.",
                crate::midi::group_digits(source)
            ));
        }
        Ok(())
    }

    fn song(
        &self, c: &mut RetimeCursor<'_>, l: u64, rep: &mut RetimeReport, exp: Option<&mut RetimeReport>, record: bool,
    ) -> Result<ContentTick, String> {
        let song = self.origin + i128::from(l);
        let (target, song) = if song < 0 {
            let distance = u64::try_from(-song).map_err(|_| "The clip offset exceeds the tick range.")?;
            (-hidden_ticks(self.map, distance), None)
        } else {
            let source = u64::try_from(song).map_err(|_| "A tick is beyond what PlumSpirit can store.")?;
            let mapped = self.target_tick(c, source)?;
            if record {
                self.record_event(source, mapped, rep, exp);
            }
            (i128::from(mapped.tick), Some((source, mapped)))
        };
        let local =
            u64::try_from(target - self.base).map_err(|_| "Retimed content is beyond what PlumSpirit can store.")?;
        Ok(ContentTick { local, song })
    }

    fn target_tick(&self, c: &mut RetimeCursor<'_>, s: u64) -> Result<Mapped, String> {
        let m = match self.integer_scale {
            Some(scale) => Mapped { tick: scale_tick(s, scale)?, err_fx: 0 },
            None => c.map_tick(s),
        };
        if m.unrepresentable() {
            return Err(format!(
                "Tick {} is beyond the target tempo map. Nothing was changed.",
                crate::midi::group_digits(s)
            ));
        }
        Ok(m)
    }

    fn record_event(&self, s: u64, m: Mapped, rep: &mut RetimeReport, exp: Option<&mut RetimeReport>) {
        rep.record_event(s, m);
        if let (Some(p), Some(e)) = (self.probe, exp) {
            e.record_event(s, p.adjust(self.map, m));
        }
    }

    fn track_event_tick(&self, c: &mut RetimeCursor<'_>, tick: u64, report: &mut VbpmReport) -> Result<u64, String> {
        let mapped = self.target_tick(c, tick)?;
        self.record_event(tick, mapped, &mut report.retime, report.export.as_mut());
        Ok(mapped.tick)
    }
}

fn map_notes(
    store: &NoteStore, cm: &ContentMap, c: &mut RetimeCursor<'_>, report: &mut VbpmReport, cancel: Option<&AtomicBool>,
) -> Result<NoteStore, String> {
    let mut b = NoteStoreBuilder::new();
    for (index, v) in store.iter().enumerate() {
        if index.is_multiple_of(1024) {
            check_canceled(cancel)?;
        }
        let start = cm.song(c, v.start_tick, &mut report.retime, None, false)?;
        cm.check_window(v.start_tick, start.local, false, "note")?;
        let mut end = cm.song(c, v.end_tick(), &mut report.retime, None, false)?;
        if v.duration_ticks > 0 && end.local == start.local {
            // The approximate result writes a one-tick gate. Measure that
            // endpoint and separately keep the collapsed original in the
            // strict gate. A source note with a zero gate stays zero.
            end.local = end
                .local
                .checked_add(1)
                .filter(|&t| t < u64::MAX)
                .ok_or("A note's minimum gate would exceed the supported tick range.")?;
            report.lengthened += 1;
            if start.song.is_some()
                && let Some((source, mapped)) = &mut end.song
            {
                mapped.tick = mapped
                    .tick
                    .checked_add(1)
                    .filter(|&t| t < u64::MAX)
                    .ok_or("A note's minimum gate would exceed the supported song range.")?;
                mapped.err_fx = signed(cm.map.target_fx(mapped.tick), cm.map.source_fx(*source));
                report.retime.collapsed_notes += 1;
                if let Some(export) = report.export.as_mut() {
                    export.collapsed_notes += 1;
                }
            }
        }
        if let (Some((s0, ms)), Some((e0, me))) = (start.song, end.song) {
            report.retime.record_note(s0, e0, ms, me);
            if let (Some(p), Some(e)) = (cm.probe, report.export.as_mut()) {
                e.record_note(s0, e0, p.adjust(cm.map, ms), p.adjust(cm.map, me));
            }
        }
        let dur = end.local - start.local;
        let i = b.push(start.local, v.attrs).map_err(|e| e.to_string())?;
        b.set_duration(i, dur).map_err(|e| e.to_string())?;
        if v.sub.0 != 0 {
            b.set_sub(i, v.sub);
        }
        if v.group != 0 {
            b.set_group(i, v.group);
        }
    }
    report.notes += store.len() as u64;
    let mut out = b.finish(&[]);
    if store.selected_count() > 0 {
        out.select_ranks(&store.selected_ranks()).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

#[derive(Clone, Copy)]
enum EventScope {
    OwnedClip,
    Track,
    TrackCopy,
}

fn is_channel(event: &RawEvent) -> bool {
    matches!(event.kind, RawKind::Channel { .. })
}

fn map_events(
    events: &EventStore, cm: &ContentMap, c: &mut RetimeCursor<'_>, report: &mut VbpmReport, scope: EventScope,
    cancel: Option<&AtomicBool>,
) -> Result<EventStore, String> {
    let automation = !cm.boundaries.is_empty() && is_automation(events);
    let mut index: usize = 0;
    let out = events.retimed(|event| {
        if index.is_multiple_of(1024) {
            check_canceled(cancel)?;
        }
        index += 1;
        let channel = is_channel(event);
        if !channel {
            // Track metadata and SysEx are emitted from the host at their
            // song ticks. The linked placements play only channel messages.
            match scope {
                EventScope::Track => return cm.track_event_tick(c, event.tick, report).map(Some),
                EventScope::TrackCopy => return Ok(None),
                EventScope::OwnedClip => {}
            }
        }
        let tick = cm.song(c, event.tick, &mut report.retime, report.export.as_mut(), true)?.local;
        if channel {
            cm.check_window(event.tick, tick, automation, "MIDI channel event")?;
        }
        Ok(Some(tick))
    })?;
    report.events += out.len() as u64;
    Ok(out)
}

/// Describes a placement for refusals.
fn clip_name(doc: &PlumDocument, p: &ClipPlacement) -> String {
    let track = doc
        .tracks()
        .iter()
        .position(|t| t.id() == p.track)
        .map_or_else(|| "a track".to_string(), |i| format!("track {}", i + 1));
    match &p.name {
        Some(n) => format!("clip “{n}” on {track}"),
        None => format!("a clip on {track} at tick {}", crate::midi::group_digits(p.start)),
    }
}

/// Proves `song_tick' = song_tick * factor` across all step boundaries, with the same tempo values available to the SMF
/// encoder. No per-repeat scan is needed to establish that a local content tick uses the same map in each placement.
/// Ramps need a separate check of their encoded approximation.
fn integer_step_scale(from: u32, source: &[TempoPoint], to: u32, target: &[TempoPoint]) -> Option<u64> {
    fn micros(p: &TempoPoint) -> Option<u64> {
        if p.interp != Interp::Step {
            return None;
        }
        match p.value {
            TempoValue::Micros(n) if (1..=MAX_MIDI_TEMPO_MICROS).contains(&n) => Some(n.into()),
            TempoValue::Bpm(b) => {
                let t = b.to_micros_per_quarter();
                (t.fidelity == TempoFidelity::Exact).then_some(t.micros.into())
            }
            _ => None,
        }
    }
    if source.len() != target.len() {
        return None;
    }
    let src_rate = micros(source.first()?)? * u64::from(to);
    let dst_rate = micros(target.first()?)? * u64::from(from);
    if !src_rate.is_multiple_of(dst_rate) {
        return None;
    }
    let scale = src_rate / dst_rate;
    for (s, t) in source.iter().zip(target) {
        if s.tick.checked_mul(scale) != Some(t.tick)
            || (micros(t)? * u64::from(from)).checked_mul(scale) != Some(micros(s)? * u64::from(to))
        {
            return None;
        }
    }
    Some(scale)
}

fn scale_tick(tick: u64, scale: u64) -> Result<u64, String> {
    tick.checked_mul(scale)
        .filter(|&t| t < u64::MAX)
        .ok_or_else(|| "The scaled linked or looping clip reaches beyond the supported tick range.".into())
}

fn scale_placement(p: &mut ClipPlacement, factor: u64) -> Result<(), String> {
    let scale = |t| scale_tick(t, factor);
    p.start = scale(p.start)?;
    p.offset = scale(p.offset)?;
    p.length = p.length.map(scale).transpose()?;
    if let Some(len) = p.length {
        p.start
            .checked_add(len)
            .filter(|&t| t < u64::MAX)
            .ok_or_else(|| "The scaled clip extends beyond the song's tick range.".to_string())?;
        p.offset
            .checked_add(len)
            .filter(|&t| t < u64::MAX)
            .ok_or_else(|| "The scaled clip extends beyond the content's tick range.".to_string())?;
    }
    if let Some(r) = p.looping {
        let start = scale(r.start)?;
        let end = scale(r.end())?;
        p.looping = Some(LoopRegion { start, len: end - start });
    }
    Ok(())
}

/// How a content maps, together with its transformed placements.
fn content_map<'a>(
    doc: &PlumDocument, mut ps: Vec<ClipPlacement>, c: &mut RetimeCursor<'_>, map: &'a RetimeMap,
    probe: Option<&'a ExportProbe>, report: &mut VbpmReport, integer_scale: Option<u64>,
) -> Result<(ContentMap<'a>, Vec<ClipPlacement>), String> {
    let uses_shared_grid = ps.len() > 1 || ps.first().is_some_and(|p| p.looping.is_some());
    if (uses_shared_grid || ps.first().is_some_and(|p| placement_origin(p) < 0))
        && let Some(factor) = integer_scale
    {
        for p in &mut ps {
            scale_placement(p, factor)?;
        }
        if uses_shared_grid {
            report.shared_placements += ps.len() as u64;
        }
        return Ok((
            ContentMap { origin: 0, base: 0, map, probe, boundaries: BTreeMap::new(), integer_scale: Some(factor) },
            ps,
        ));
    }
    let Some(p) = ps.first() else {
        return Ok((
            ContentMap { origin: 0, base: 0, map, probe, boundaries: BTreeMap::new(), integer_scale: None },
            ps,
        ));
    };
    debug_assert!(ps.iter().all(|p| !p.loops()));
    let origin = placement_origin(p);
    debug_assert!(ps.iter().all(|p| placement_origin(p) == origin));
    let base = if origin < 0 {
        -hidden_ticks(map, (-origin) as u64)
    } else {
        let base = c.map_tick(origin as u64);
        if base.unrepresentable() {
            return Err(format!("{} is beyond the target tempo map.", clip_name(doc, p)));
        }
        i128::from(base.tick)
    };
    let mut cm = ContentMap { origin, base, map, probe, boundaries: BTreeMap::new(), integer_scale: None };
    for p in &mut ps {
        if p.start == 0 && p.offset == 0 && p.length.is_none() {
            continue;
        }
        let moved = place(p, &cm, c, report)?;
        cm.add_window(p.content_window(), moved.content_window(), p.length.is_some());
        *p = moved;
    }
    Ok((cm, ps))
}

struct RetimedContent<'a> {
    map: ContentMap<'a>,
    notes: NoteStore,
    events: EventStore,
    placements: Vec<ClipPlacement>,
    recipes: Vec<AutoClip>,
}

struct ContentCopy {
    content: OwnedContent,
    recipes: Vec<AutoClip>,
}

struct PlacementOrder {
    track: TrackId,
    output: (u64, ClipId),
    source: (u64, ClipId),
}

struct ContentPlanner<'map, 'run> {
    map: &'map RetimeMap,
    probe: Option<&'map ExportProbe>,
    cursor: &'run mut RetimeCursor<'map>,
    report: &'run mut VbpmReport,
    cancel: Option<&'run AtomicBool>,
    integer_scale: Option<u64>,
    next_clip: u32,
    next_content: u32,
    next_recipe: u32,
    loop_copy_budget: u64,
    additions: Vec<ContentCopy>,
    repeat_parents: HashMap<ClipId, ClipId>,
    placement_order: Vec<PlacementOrder>,
}

fn compared_events(events: &EventStore, channel_only: bool) -> impl Iterator<Item = &RawEvent> {
    events.events().iter().filter(move |event| !channel_only || is_channel(event))
}

fn retimed_content_key(notes: &NoteStore, events: &EventStore, channel_only: bool) -> (u64, u64) {
    let mut hash = DefaultHasher::new();
    for event in compared_events(events, channel_only) {
        event.hash(&mut hash);
    }
    (notes.content_hash(), hash.finish())
}

impl<'map> ContentPlanner<'map, '_> {
    fn expand_loops(
        &mut self, doc: &PlumDocument, source: (&NoteStore, &EventStore), placements: Vec<ClipPlacement>,
        recipes: &[&AutoClip],
    ) -> Result<Vec<ClipPlacement>, String> {
        if self.integer_scale.is_some() || !placements.iter().any(ClipPlacement::loops) {
            return Ok(placements);
        }
        if is_automation(source.1) && recipes.is_empty() {
            return Err("A nonlinear Visual BPM change of looping automation needs an editable clip recipe.".into());
        }
        let extra = placements.iter().map(|p| p.repeat_count() - 1).sum::<u64>();
        let placement_count =
            doc.clips().explicit_placements().len() as u64 + self.report.extra_loop_placements + extra;
        if placement_count > MAX_CLIP_RECORDS as u64 {
            return Err("Splitting the loops would exceed the project's clip placement limit.".into());
        }
        // Until equivalence is proved, each repeat can require its own complete local store: ask for that room first.
        // Exact shared-grid loops never enter this path.
        let copied_bytes = (source.0.len() as u64)
            .saturating_mul(crate::transform::preflight::TEMP_BYTES_PER_NOTE)
            .saturating_add(std::mem::size_of_val(source.1.events()) as u64)
            .saturating_add(
                recipes
                    .iter()
                    .map(|recipe| {
                        (std::mem::size_of::<AutoClip>()
                            + std::mem::size_of_val(recipe.points.as_slice())
                            + recipe.name.len()) as u64
                    })
                    .sum::<u64>(),
            );
        self.loop_copy_budget = self.loop_copy_budget.saturating_add(copied_bytes.saturating_mul(extra));
        if !crate::memory::room_for::<u8>(self.loop_copy_budget) {
            return Err(format!(
                "Splitting the loops may need {} additional bytes, more than this PC has left. Shorten the loops or choose an exact shared grid.",
                crate::midi::group_digits(self.loop_copy_budget)
            ));
        }

        let mut out = Vec::with_capacity(placements.len() + extra as usize);
        for p in placements {
            if !p.loops() {
                out.push(p);
                continue;
            }
            self.report.expanded_loops += 1;
            for k in 0..p.repeat_count() {
                check_canceled(self.cancel)?;
                let mut repeat = p.iteration(k).ok_or("A loop repeat exceeds the tick range.")?;
                if k != 0 {
                    repeat.id = ClipId::Placed(self.next_clip);
                    self.next_clip =
                        self.next_clip.checked_add(1).ok_or("The project has run out of clip identifiers.")?;
                    if !p.muted {
                        self.repeat_parents.insert(repeat.id, p.id);
                    }
                }
                out.push(repeat);
            }
        }
        self.report.extra_loop_placements += extra;
        Ok(out)
    }

    fn map_group(
        &mut self, doc: &PlumDocument, source: (&NoteStore, &EventStore), placements: Vec<ClipPlacement>,
        scope: EventScope, recipes: &[&AutoClip],
    ) -> Result<RetimedContent<'map>, String> {
        let order_start = self.placement_order.len();
        if self.integer_scale.is_none() {
            self.placement_order.extend(placements.iter().filter_map(|p| {
                if p.muted || p.id == ClipId::Primary(p.track) {
                    return None;
                }
                let parent = self.repeat_parents.get(&p.id).copied().unwrap_or(p.id);
                Some(PlacementOrder { track: p.track, source: (p.start, parent), output: (0, p.id) })
            }));
        }
        let (map, placements) =
            content_map(doc, placements, self.cursor, self.map, self.probe, self.report, self.integer_scale)?;
        for (order, p) in self.placement_order[order_start..]
            .iter_mut()
            .zip(placements.iter().filter(|p| !p.muted && p.id != ClipId::Primary(p.track)))
        {
            order.output.0 = p.start;
        }
        check_canceled(self.cancel)?;
        let notes = map_notes(source.0, &map, self.cursor, self.report, self.cancel)?;
        let events = map_events(source.1, &map, self.cursor, self.report, scope, self.cancel)?;
        let mut recipes: Vec<_> = recipes.iter().map(|&recipe| recipe.clone()).collect();
        let mut tick = |at| map.song(self.cursor, at, &mut self.report.retime, None, false).map(|tick| tick.local);
        for recipe in &mut recipes {
            for point in &mut recipe.points {
                point.at = tick(point.at)?;
            }
            recipe.length = tick(recipe.length)?.max(1);
        }
        Ok(RetimedContent { map, notes, events, placements, recipes })
    }

    fn retime(
        &mut self, doc: &PlumDocument, reference: ContentRef, source: (&NoteStore, &EventStore), recipes: &[&AutoClip],
    ) -> Result<RetimedContent<'map>, String> {
        let placements = doc.clips().placements_of(reference);
        let mut placements = self.expand_loops(doc, source, placements, recipes)?;
        let mut groups = BTreeMap::<i128, Vec<ClipPlacement>>::new();
        if self.integer_scale.is_none() && placements.len() > 1 {
            let preferred = match reference {
                ContentRef::Track(track) => placements.iter().find(|p| p.id == ClipId::Primary(track)),
                ContentRef::Owned(_) => None,
            }
            .unwrap_or(&placements[0]);
            let origin = placement_origin(preferred);
            if placements.iter().any(|p| placement_origin(p) != origin) {
                if is_automation(source.1) && recipes.is_empty() {
                    return Err(format!(
                        "{} has linked automation placements with different local time maps but no editable clip recipe.",
                        clip_name(doc, preferred)
                    ));
                }
                for p in std::mem::take(&mut placements) {
                    let other = placement_origin(&p);
                    if other == origin {
                        placements.push(p);
                    } else {
                        groups.entry(other).or_default().push(p);
                    }
                }
            }
        }
        let track = matches!(reference, ContentRef::Track(_));
        let scope = if track { EventScope::Track } else { EventScope::OwnedClip };
        let mut first = self.map_group(doc, source, placements, scope, recipes)?;
        if groups.is_empty() {
            if self.integer_scale.is_none() && first.placements.len() > 1 {
                self.report.shared_placements += first.placements.len() as u64;
            }
            return Ok(first);
        }

        let initial = retimed_content_key(&first.notes, &first.events, track);
        let mut identical = HashMap::from([(initial, vec![None::<usize>])]);
        let mut uses = HashMap::<ContentRef, u64>::from([(reference, first.placements.len() as u64)]);
        for placements in groups.into_values() {
            let scope = if track { EventScope::TrackCopy } else { EventScope::OwnedClip };
            let mut copy = self.map_group(doc, source, placements, scope, recipes)?;
            let key = retimed_content_key(&copy.notes, &copy.events, track);
            let candidates = identical.entry(key).or_default();
            let found = candidates.iter().find(|&&index| {
                let (notes, events, recipes) = index.map_or((&first.notes, &first.events, &first.recipes), |i| {
                    let existing = &self.additions[i];
                    (&existing.content.notes, &existing.content.events, &existing.recipes)
                });
                // Recipes come from the same originals. Only their time
                // coordinates and assigned identifiers can differ here.
                compared_events(events, track).eq(compared_events(&copy.events, track))
                    && notes.iter().eq(copy.notes.iter())
                    && recipes
                        .iter()
                        .map(|r| (r.length, &r.points))
                        .eq(copy.recipes.iter().map(|r| (r.length, &r.points)))
            });
            let target = if let Some(&index) = found {
                index.map_or(reference, |i| ContentRef::Owned(self.additions[i].content.id))
            } else {
                let id = ContentId(self.next_content);
                self.next_content = self
                    .next_content
                    .checked_add(1)
                    .ok_or_else(|| "The project has run out of clip content identifiers.".to_string())?;
                let mut independent = OwnedContent::new(id);
                if let ContentRef::Owned(from) = reference
                    && let Some(original) = doc.clips().content(from)
                {
                    independent.name = original.name.clone();
                    independent.color = original.color;
                }
                independent.notes = copy.notes;
                independent.events = copy.events;
                for recipe in &mut copy.recipes {
                    recipe.content = id;
                    recipe.id = self.next_recipe;
                    self.next_recipe = self
                        .next_recipe
                        .checked_add(1)
                        .ok_or("The project has run out of automation clip identifiers.")?;
                }
                // The raw payload arena is shared with the original content.
                self.report.separated_content_bytes = self
                    .report
                    .separated_content_bytes
                    .saturating_add(independent.notes.heap_bytes())
                    .saturating_add(std::mem::size_of_val(independent.events.events()));
                candidates.push(Some(self.additions.len()));
                self.additions.push(ContentCopy { content: independent, recipes: copy.recipes });
                self.report.separated_contents += 1;
                ContentRef::Owned(id)
            };
            *uses.entry(target).or_default() += copy.placements.len() as u64;
            first.placements.extend(copy.placements.into_iter().map(|p| ClipPlacement { content: target, ..p }));
        }
        self.report.shared_placements += uses.values().filter(|&&count| count > 1).sum::<u64>();
        Ok(first)
    }

    fn check_placement_order(&mut self) -> Result<(), String> {
        // Playback uses the placement's start and then ID to order messages on the same tick. The primary lane always
        // sorts first. A mapped tie must keep the original order, including the parent IDs of repeats, or two
        // controllers on a seam could swap precedence.
        self.placement_order.sort_unstable_by_key(|entry| (entry.track, entry.output));
        for pair in self.placement_order.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if a.track == b.track && a.output.0 == b.output.0 && a.source > b.source {
                return Err("Visual BPM would reorder playback at a shared clip start. Adjust the tempo or clip starts, or use an exact shared grid.".into());
            }
        }
        Ok(())
    }
}

/// Plans a Visual BPM change of `doc` to the `target` tempo curve (native semantics: step points hold, linear points
/// ramp in BPM linearly in ticks) at `to_ppqn`. The plan is computed against this exact document; nothing in it is
/// changed.
pub fn plan_visual_bpm(doc: &PlumDocument, target: &[TempoPoint], to_ppqn: u32) -> Result<VbpmPlan, String> {
    plan_curve(doc, target, to_ppqn, None, None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VbpmRegion {
    pub start: u64,
    pub source_end: u64,
    pub target_end: u64,
}

/// An edit confined to a source-tick selection, at the project's current PPQN. `replacement` starts at local tick zero.
/// The resumed tempo and the suffix keep their old rates, with the suffix shifted by the new span's tick length.
pub fn regional_tempo_curve(
    doc: &PlumDocument, range: (u64, u64), replacement: &[TempoPoint],
) -> Result<(Vec<TempoPoint>, VbpmRegion), String> {
    let (start, end) = range;
    if end <= start {
        return Err("Select a time range at least one tick long.".into());
    }
    let ppqn = current_ppqn(doc)?;
    let source = doc.conductor().tempo_points();
    let map = RetimeMap::new(ppqn, source, ppqn, replacement)
        .map_err(|e| format!("The selected tempo curve is not valid: {e}."))?;
    let duration = map.source_fx(end) - map.source_fx(start);
    let span = map.cursor().nearest(duration);
    if span.tick == 0 || span.unrepresentable() {
        return Err("The selected span cannot be represented at the current PPQN and tempo.".into());
    }
    let target_end =
        start.checked_add(span.tick).filter(|&t| t < u64::MAX).ok_or("The selected span exceeds the tick range.")?;

    let mut curve: Vec<TempoPoint> = source.iter().take_while(|p| p.tick < start).cloned().collect();
    let local_end = replacement.partition_point(|p| p.tick < span.tick);
    let (resume, resume_interp) = tempo_at_boundary(source, end)?;
    let mut entry = replacement[0].value;
    if curve.last().is_some_and(|p| p.interp == Interp::Linear) && curve.len() < source.len() {
        let (incoming, _) = tempo_at_boundary(source, start)?;
        if tempo_bpm_f64(entry) != tempo_bpm_f64(incoming) {
            return Err("A ramp enters the selection. Start the replacement at its incoming BPM to preserve the earlier tempo curve.".into());
        }
        entry = incoming;
    } else if curve.len() == source.len()
        && let Some(last) = curve.last_mut()
    {
        // A last point with no successor holds its tempo, even when marked Linear.
        last.interp = Interp::Step;
    }
    let outgoing_ramp = replacement[local_end - 1].interp == Interp::Linear && local_end < replacement.len();
    if outgoing_ramp && tempo_bpm_f64(tempo_at_boundary(replacement, span.tick)?.0) != tempo_bpm_f64(resume) {
        return Err("The replacement ramp reaches the end of the selection. Match the original tempo at that boundary or end with a step.".into());
    }
    for (i, p) in replacement[..local_end].iter().enumerate() {
        let value = if i == 0 { entry } else { p.value };
        let interp = if i + 1 == local_end && !outgoing_ramp { Interp::Step } else { p.interp };
        curve.push(crate::model::retime::point(start + p.tick, value, interp));
    }
    curve.push(crate::model::retime::point(target_end, resume, resume_interp));
    for p in source.iter().filter(|p| p.tick > end) {
        let mut q = p.clone();
        q.tick = target_end.checked_add(p.tick - end).ok_or("The shifted suffix exceeds the tick range.")?;
        curve.push(q);
    }
    Ok((curve, VbpmRegion { start, source_end: end, target_end }))
}

/// The point's exact stored tempo at a boundary, or the interpolated BPM when the boundary falls inside a ramp.
fn tempo_at_boundary(points: &[TempoPoint], tick: u64) -> Result<(TempoValue, Interp), String> {
    let i = points.partition_point(|p| p.tick <= tick) - 1;
    let p = &points[i];
    let Some(next) = points.get(i + 1).filter(|_| p.interp == Interp::Linear) else {
        return Ok((p.value, Interp::Step));
    };
    if p.tick == tick {
        return Ok((p.value, Interp::Linear));
    }
    let part = (tick - p.tick) as f64 / (next.tick - p.tick) as f64;
    let b = p.bpm_f64() + part * (next.bpm_f64() - p.bpm_f64());
    let bpm =
        Bpm::parse(&format!("{b:.16e}")).map_err(|_| "A tempo ramp's boundary BPM is outside the native range.")?;
    Ok((TempoValue::Bpm(bpm), Interp::Linear))
}

pub fn plan_regional_visual_bpm(
    doc: &PlumDocument, range: (u64, u64), replacement: &[TempoPoint],
) -> Result<VbpmPlan, String> {
    let (target, region) = regional_tempo_curve(doc, range, replacement)?;
    plan_curve(doc, &target, current_ppqn(doc)?, Some(region), None)
}

/// Cancellable plan for the Visual BPM window. A selected range uses the
/// current project PPQN and a replacement curve local to the selection.
pub fn preview_visual_bpm(
    doc: &PlumDocument, target: &[TempoPoint], to_ppqn: u32, range: Option<(u64, u64)>, cancel: &AtomicBool,
) -> Result<VbpmPlan, String> {
    check_canceled(Some(cancel))?;
    if let Some(range) = range {
        let (curve, region) = regional_tempo_curve(doc, range, target)?;
        return plan_curve(doc, &curve, current_ppqn(doc)?, Some(region), Some(cancel));
    }
    plan_curve(doc, target, to_ppqn, None, Some(cancel))
}

fn check_canceled(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        Err("Visual BPM preview was canceled.".into())
    } else {
        Ok(())
    }
}

fn plan_curve(
    doc: &PlumDocument, target: &[TempoPoint], to_ppqn: u32, region: Option<VbpmRegion>, cancel: Option<&AtomicBool>,
) -> Result<VbpmPlan, String> {
    check_canceled(cancel)?;
    let from = current_ppqn(doc).map_err(|e| e.replace("Change PPQN", "Visual BPM"))?;
    if to_ppqn == 0 || to_ppqn > MAX_NATIVE_PPQN {
        return Err(format!("Enter a PPQN from 1 to {}.", crate::midi::group_digits(u64::from(MAX_NATIVE_PPQN))));
    }
    if !doc.conductor().timing_editable() {
        return Err("Visual BPM needs one tempo map; a Format 2 project keeps a tempo per sequence.".into());
    }
    validate_points(target).map_err(|e| format!("The target tempo curve is not valid: {e}."))?;
    let map = RetimeMap::new(from, doc.conductor().tempo_points(), to_ppqn, target)
        .map_err(|e| format!("The tempo curves are not valid: {e}."))?;
    let integer_scale = integer_step_scale(from, doc.conductor().tempo_points(), to_ppqn, target);
    let info = doc.project();
    // Data Visual BPM does not retime yet: refused, never silently skipped. v1.4 (D14-008 lifted for song-time lanes):
    // Automation lanes move with their events (checked here, mapped below); content lanes and tick-rate LFOs are still
    // refused.
    let _ = super::automation::retime_clips(&info.metadata, Ok)?;
    let mut autolib = super::autoclips::library_of(&info.metadata);
    let mut recipe_indices = HashMap::<ContentId, Vec<usize>>::new();
    for (index, recipe) in autolib.clips.iter().enumerate() {
        recipe_indices.entry(recipe.content).or_default().push(index);
    }
    // v1.4: with a PPQN change the Pattern library's templates (musical
    // ticks, not song time) are rescaled as Change PPQN does it.
    if integer_scale.is_none()
        && let Some(t) = doc.tracks().iter().position(|t| t.props().tick_correction != 0)
    {
        return Err(format!(
            "Track {} has a tick correction; set it to 0 first (a tempo curve would move a constant correction differently along the song). Nothing was changed.",
            t + 1
        ));
    }
    let mut report = VbpmReport {
        from_ppqn: from,
        to_ppqn,
        target_points: target.len() as u64,
        min_target_bpm: map.target_map().min_bpm(u64::from(to_ppqn)),
        region,
        ..VbpmReport::default()
    };
    for p in target {
        if let TempoValue::Bpm(b) = p.value
            && b.to_micros_per_quarter().fidelity != TempoFidelity::Exact
        {
            report.smf_inexact_tempos += 1;
        }
    }
    // The export's own tempo events, measured from the start (P14-VBPM-02).
    let probe = {
        let cond = doc.conductor();
        let mut tempo = target.to_vec();
        let mut next = cond.next_id();
        for p in tempo.iter_mut() {
            p.id = next;
            p.implicit = false;
            next += 1;
        }
        Conductor::from_parts(cond.scope(), tempo, cond.time_signatures().to_vec(), Vec::new(), next)
            .map_err(|m| format!("The target tempo curve is not valid ({m})."))
            .and_then(|c| export_probe(&c, to_ppqn))
    };
    let probe = match probe {
        Ok(p) => {
            report.export = Some(RetimeReport::new());
            Some(p)
        }
        Err(n) => {
            report.export_note = Some(n);
            None
        }
    };
    if let Some(region) = region {
        for (source, tick) in [(region.start, region.start), (region.source_end, region.target_end)] {
            let mapped = Mapped { tick, err_fx: signed(map.target_fx(tick), map.source_fx(source)) };
            report.retime.record_event(source, mapped);
            if let (Some(probe), Some(export)) = (probe.as_ref(), report.export.as_mut()) {
                export.record_event(source, probe.adjust(&map, mapped));
            }
        }
    }
    let mut c = map.cursor();
    let mut planner = ContentPlanner {
        map: &map,
        probe: probe.as_ref(),
        cursor: &mut c,
        report: &mut report,
        cancel,
        integer_scale,
        next_clip: doc.clips().next_ids().0,
        next_content: doc.clips().next_ids().1,
        next_recipe: autolib.next,
        loop_copy_budget: 0,
        additions: Vec::new(),
        repeat_parents: HashMap::new(),
        placement_order: Vec::new(),
    };
    let mut tracks = Vec::with_capacity(doc.tracks().len());
    let mut moved: Vec<ClipPlacement> = Vec::new();
    for t in doc.tracks() {
        let RetimedContent { map: cm, notes, events, placements, .. } =
            planner.retime(doc, ContentRef::Track(t.id()), (&t.notes, &t.events), &[])?;
        let end = t.end_of_track_tick.map(|e| cm.track_event_tick(planner.cursor, e, planner.report)).transpose()?;
        moved.extend(placements);
        let mut props = t.props().clone();
        if props.tick_correction != 0 {
            let factor = integer_scale.expect("nonlinear tick corrections were refused");
            let ticks = i128::from(props.tick_correction) * i128::from(factor);
            props.tick_correction = i64::try_from(ticks).map_err(|_| "The scaled tick correction is too large.")?;
            props.validate(info.keys)?;
        }
        tracks.push(TrackPart { id: t.id(), notes, events, props, end });
    }
    let mut contents = Vec::with_capacity(doc.clips().contents().len());
    for oc in doc.clips().contents() {
        let indices = recipe_indices.get(&oc.id).map_or(&[][..], Vec::as_slice);
        let source_recipes: Vec<_> = indices.iter().map(|&index| &autolib.clips[index]).collect();
        let RetimedContent { notes, events, placements, recipes, .. } =
            planner.retime(doc, ContentRef::Owned(oc.id), (&oc.notes, &oc.events), &source_recipes)?;
        contents.push(ContentPart { id: oc.id, notes, events });
        for (&index, recipe) in indices.iter().zip(recipes) {
            autolib.clips[index] = recipe;
        }
        moved.extend(placements);
    }
    planner.check_placement_order()?;
    let next_clip = planner.next_clip;
    autolib.next = planner.next_recipe;
    let mut additions = Vec::with_capacity(planner.additions.len());
    for copy in planner.additions {
        additions.push(copy.content);
        autolib.clips.extend(copy.recipes);
    }
    let last_src = doc.duration_ticks();
    if report.shared_placements > 0
        && let Some(factor) = integer_scale
    {
        scale_tick(last_src, factor)?;
    }
    // New repeats join the existing placements in table order. An identity
    // primary needs an explicit record only if it carries a name or color.
    moved.sort_unstable_by_key(|p| p.id);
    moved.retain(|p| !(matches!(p.id, ClipId::Primary(_)) && p.is_identity() && p.name.is_none() && p.color.is_none()));
    report.clips = moved.len() as u64;
    let conductor = map_conductor(doc.conductor(), target, &mut c, &mut report)?;
    let mut tick = |t: u64| -> Result<u64, String> {
        let m = c.map_tick(t);
        if m.unrepresentable() {
            Err("A view position is beyond the target tempo map. Nothing was changed.".into())
        } else {
            Ok(m.tick)
        }
    };
    let lanes = super::automation::retime_clips(&info.metadata, &mut tick)?;
    let loop_range = match info.looping.range {
        Some((a, b)) => {
            let (a, b) = (tick(a)?, tick(b)?);
            Some((a, b.max(a + 1)))
        }
        None => None,
    };
    let ppt = |p: f64| crate::view::clamp_zoom(p * f64::from(from) / f64::from(to_ppqn));
    let mut zoom_regions = info.zoom_regions.clone();
    for z in &mut zoom_regions {
        z.origin_tick = tick(z.origin_tick)?;
        z.ppt_bits = ppt(z.pixels_per_tick()).to_bits();
    }
    let track_list = match info.track_list {
        Some(v) => Some(TrackListView {
            origin_tick: tick(v.origin_tick)?,
            ppt_bits: ppt(v.pixels_per_tick()).to_bits(),
            row_bits: v.row_bits,
        }),
        None => None,
    };
    report.source_seconds = map.source_fx(last_src) as f64 / (1u128 << 32) as f64 / 1e9;
    let end_q = map.map_tick(last_src).tick;
    report.target_seconds = map.target_fx(end_q) as f64 / (1u128 << 32) as f64 / 1e9;
    let lanes = if autolib.clips.is_empty() {
        lanes
    } else {
        Some(super::autoclips::with_library(lanes.as_ref().unwrap_or(&info.metadata), &autolib).map_err(|e| e.0)?)
    };
    let lanes = if to_ppqn != from {
        let (f, t) = (u128::from(from), u128::from(to_ppqn));
        let scaled = super::patterns::rescale_library(lanes.as_ref().unwrap_or(&info.metadata), |x| {
            u64::try_from((u128::from(x) * t + f / 2) / f).map_err(|_| {
                "A pattern reaches beyond what PlumSpirit can store at that PPQN. Nothing was changed.".to_string()
            })
        })?;
        scaled.or(lanes)
    } else {
        lanes
    };
    let mut timebase = Timebase {
        division: Division::ppqn(to_ppqn),
        conductor,
        tracks,
        contents,
        placements: Some(moved),
        clip_layout: None,
        project: Some(ProjectPart { loop_range, zoom_regions, track_list, metadata: lanes }),
    };
    if !additions.is_empty() || report.extra_loop_placements != 0 {
        timebase.add_retimed_clips(doc.clips().layout(), next_clip, additions)?;
    }
    check_canceled(cancel)?;
    if let Some(issue) = midi_destination_issue(doc, &mut timebase, &map, probe.as_ref(), &mut report, cancel)? {
        report.export = None;
        report.export_note = Some(issue);
    }
    check_canceled(cancel)?;
    Ok(VbpmPlan { timebase, report })
}

/// The placement of a content mapped with `cm` (see the module docs).
fn place(
    p: &ClipPlacement, cm: &ContentMap, c: &mut RetimeCursor<'_>, report: &mut VbpmReport,
) -> Result<ClipPlacement, String> {
    let mut q = p.clone();
    let mut anchor = |source| cm.song(c, source, &mut report.retime, report.export.as_mut(), true);
    let start = anchor(p.offset)?;
    q.start = start.song.expect("a placement has a nonnegative song start").1.tick;
    q.offset = start.local;
    if let Some(length) = p.length {
        let source_end = p
            .offset
            .checked_add(length)
            .ok_or_else(|| "The end of the clip is beyond the tick range PlumSpirit can store.".to_string())?;
        let end = anchor(source_end)?.local;
        if end <= start.local {
            return Err(
                "The clip window would collapse to zero ticks. Raise the PPQN or adjust the tempo curve.".into()
            );
        }
        q.length = Some(end - start.local);
    }
    Ok(q)
}

/// The Conductor with the target tempo curve and every other entry mapped.
fn map_conductor(
    cond: &Conductor, target: &[TempoPoint], c: &mut RetimeCursor<'_>, report: &mut VbpmReport,
) -> Result<Conductor, String> {
    fn merge<T>(v: Vec<T>, tick: impl Fn(&T) -> u64, merged: &mut u64) -> Vec<T> {
        let mut out: Vec<T> = Vec::with_capacity(v.len());
        for x in v {
            if out.last().is_some_and(|p| tick(p) == tick(&x)) {
                out.pop();
                *merged += 1;
            }
            out.push(x);
        }
        out
    }
    let mut map = |t: u64, rep: &mut RetimeReport| -> u64 {
        let m = c.map_tick(t);
        rep.record_event(t, m);
        m.tick
    };
    let mut next = cond.next_id();
    let tempo: Vec<TempoPoint> = target
        .iter()
        .map(|p| {
            let mut q = p.clone();
            q.id = next;
            q.implicit = false;
            next += 1;
            q
        })
        .collect();
    let mut meter = cond.time_signatures().to_vec();
    for m in &mut meter {
        m.tick = map(m.tick, &mut report.retime);
    }
    let mut master = cond.master_volume().to_vec();
    for m in &mut master {
        m.tick = map(m.tick, &mut report.retime);
    }
    let mut markers = cond.markers().to_vec();
    for m in &mut markers {
        m.start = map(m.start, &mut report.retime);
        if let Some(e) = m.end {
            let e = map(e, &mut report.retime);
            m.end = Some(if e > m.start { e } else { m.start + 1 });
        }
    }
    markers.sort_by_key(|m| (m.start, m.id));
    report.conductor_items += (meter.len() + master.len() + markers.len()) as u64;
    let meter = merge(meter, |m| m.tick, &mut report.merged_conductor);
    let master = merge(master, |m| m.tick, &mut report.merged_conductor);
    Conductor::from_parts_with_master(cond.scope(), tempo, meter, markers, master, next)
        .map_err(|m| format!("The retimed Conductor is not valid ({m}). Nothing was changed."))
}
