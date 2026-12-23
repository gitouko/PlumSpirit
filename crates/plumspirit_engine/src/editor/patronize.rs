//! v1.1.2 V112-MID-PAT-01 / V112-MID-PAT-02 — "MIDI patronization": exact repetition found in a track's own notes
//! becomes **one** stored content placed many times (linked clips, optionally registered as Patterns).
//!
//! This is a structural optimisation, never a musical rewrite:
//!
//! * **Lossless only.** A window is a run of whole bars (`window_bars`, bar lines from the Conductor's meter). Two
//!   windows match only when every note — relative start, length, the full attribute word (key, velocity, MIDI channel,
//!   release velocity and kind, mute bits), subchannel and note group — is equal, in store order. Hashes only
//!   pre-filter: every member is compared note by note against its definition. No quantising, transposing or velocity
//!   normalising exists here.
//! * **No cut notes.** A window that a note crosses (starts inside, ends after it — or starts before and sounds into
//!   it) is ineligible and stays as it is.
//! * **Controllers stay put.** Program, bank, CC, pitch bend, pressure and every other preserved event remain in the
//!   track's own (absolute) event lane; the Conductor (tempo, meter, markers) is untouched. Only notes move.
//! * **Bounded.** Two streaming passes per track and window size; memory is one small record per window plus each
//!   definition's notes. No O(N²) comparison: candidates are grouped by (hash, note count).
//! * **Worth it or not at all.** A group of `k` identical windows of `m`
//!   notes is kept only when `(k − 1)·m·NOTE_BYTES > k·PLACEMENT_BYTES +
//!   CONTENT_BYTES` (an estimate of `.lup` bytes) — no explosion of tiny
//!   patterns; irreducible note art gives an empty plan, never a claim.
//! * **Proved before it is offered.** [`verify`] compares every note every track plays (song tick, length, attributes,
//!   subchannel, group) before and after, plus the events; tests also compare the exported MIDI bytes and an
//!   independent Python parser. Undo restores the original in one step.

use super::clips::{ClipEditError, new_clip_id, new_content_id, put, set_clips};
use super::patterns::{self, Pattern, PatternMember};
use super::target::NoteTarget;
use crate::history::Operation;
use crate::model::patch::RankSetBuilder;
use crate::model::placed::{PlacedLane, PlacedNotes};
use crate::model::{ClipId, ClipPlacement, ContentId, ContentRef, NoteRecord, NoteStore, OwnedContent, PlumDocument};
use crate::view::grid::MeterMap;
use std::collections::HashMap;

/// Estimated `.lup` bytes of one stored note (start, length, attributes).
pub const NOTE_BYTES: u64 = 10;
/// Estimated bytes of one placement.
pub const PLACEMENT_BYTES: u64 = 40;
/// Estimated bytes of one owned content (header, name).
pub const CONTENT_BYTES: u64 = 64;
#[derive(Clone, Debug)]
pub struct Options {
    /// Window sizes tried, in bars; the one saving most is used.
    pub window_bars: Vec<u32>,
    /// Tracks to convert (`None`: every track whose only clip is its own).
    pub tracks: Option<Vec<usize>>,
    /// Register each definition in the Pattern library (until it is full).
    pub register_patterns: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { window_bars: vec![1, 2, 4, 8], tracks: None, register_patterns: true }
    }
}

/// What a conversion would do (shown before it is applied).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The window size chosen (bars); 0 when nothing is worth converting.
    pub window_bars: u32,
    pub tracks_converted: usize,
    /// Tracks left alone and why (layers, clips, nothing repeated).
    pub tracks_skipped: Vec<(usize, String)>,
    pub windows: u64,
    /// Windows a note crosses (never cut).
    pub windows_crossed: u64,
    /// Windows that became pattern instances.
    pub windows_matched: u64,
    /// Shared definitions (one stored content each).
    pub definitions: u64,
    pub instances: u64,
    /// Stored notes before / after.
    pub notes_before: u64,
    pub notes_after: u64,
    /// Estimated stored bytes before / after (notes, placements, contents).
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Definitions registered in the Pattern library.
    pub patterns_registered: u64,
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Report {
    pub fn summary(&self) -> String {
        if self.definitions == 0 {
            return "No exact repetition worth converting was found: the notes stay as they are.".into();
        }
        let mut s = format!(
            "{} ({}-bar windows) on {}: {} now share {}. Stored notes {} → {} (about {} → {} bytes).",
            plural(self.definitions, "repeated motif", "repeated motifs"),
            self.window_bars,
            plural(self.tracks_converted as u64, "track", "tracks"),
            plural(self.windows_matched, "window", "windows"),
            plural(self.definitions, "stored definition", "stored definitions"),
            self.notes_before,
            self.notes_after,
            self.bytes_before,
            self.bytes_after,
        );
        if self.windows_crossed > 0 {
            s.push_str(&format!(
                " {} crossed by a held note stayed as notes.",
                plural(self.windows_crossed, "window", "windows")
            ));
        }
        if self.patterns_registered > 0 {
            s.push_str(&format!(
                " {} added to the Pattern Picker.",
                plural(self.patterns_registered, "pattern", "patterns")
            ));
        }
        s
    }
}

/// One window of a track (pass 1).
#[derive(Clone, Copy)]
struct Win {
    start: u64,
    /// The window's end (its last bar line).
    end: u64,
    /// First note rank and note count.
    lo: usize,
    n: usize,
    hash: u64,
    crossed: bool,
}

/// A verified group of identical windows on one track.
struct Group {
    /// The definition's notes, relative to the window start.
    notes: Vec<NoteRecord>,
    /// Member windows (indices into the track's windows), ascending.
    members: Vec<usize>,
}

struct TrackPlan {
    track: usize,
    wins: Vec<Win>,
    groups: Vec<Group>,
}

fn fnv(h: &mut u64, v: u64) {
    for b in v.to_le_bytes() {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
}

/// The identity of a note relative to its window start (everything playback
/// and export can observe, plus subchannel and group).
fn key(r: &NoteRecord, at: u64) -> (u64, u64, u32, u32, u32) {
    (r.start_tick - at, r.duration_ticks, r.attrs.raw(), r.sub.0, r.group)
}

/// Window boundaries `[b0 = 0, b1, …]` of `window_bars` bars up to `end`.
fn boundaries(meter: &MeterMap, window_bars: u32, end: u64) -> Result<Vec<u64>, ClipEditError> {
    let mut out = vec![0u64];
    let mut t = 0u64;
    while t < end {
        let next = meter
            .advance_bars(t, u64::from(window_bars))
            .filter(|&n| n > t)
            .ok_or_else(|| ClipEditError("The song's bars cannot be measured here.".into()))?;
        if !crate::memory::try_push(&mut out, next) {
            return Err(ClipEditError(
                "There is not enough memory to scan a song this long for patterns. Nothing was changed.".into(),
            ));
        }
        t = next;
    }
    Ok(out)
}

/// Pass 1: each window's rank range, hash and whether a note crosses it.
fn scan(notes: &NoteStore, bounds: &[u64]) -> Vec<Win> {
    let mut wins: Vec<Win> = bounds
        .windows(2)
        .map(|b| Win { start: b[0], end: b[1], lo: 0, n: 0, hash: 0xCBF2_9CE4_8422_2325, crossed: false })
        .collect();
    if wins.is_empty() {
        return wins;
    }
    let mut w = 0usize;
    for (rank, v) in notes.iter().enumerate() {
        while w + 1 < wins.len() && v.start_tick >= bounds[w + 1] {
            w += 1;
        }
        let r = v.record();
        let win = &mut wins[w];
        if win.n == 0 {
            win.lo = rank;
        }
        win.n += 1;
        let (a, b, c, d, e) = key(&r, win.start);
        for x in [a, b, u64::from(c), u64::from(d), u64::from(e)] {
            fnv(&mut win.hash, x);
        }
        let end = r.start_tick.saturating_add(r.duration_ticks);
        if end > bounds[w + 1] {
            // Crosses its own window's end: this window and every one it
            // sounds into are ineligible.
            win.crossed = true;
            let mut k = w + 1;
            while k < wins.len() && bounds[k] < end {
                wins[k].crossed = true;
                k += 1;
            }
        }
    }
    wins
}

/// Pass 2: groups of windows with equal (hash, count), verified note by note
/// against the first member (the definition). Collisions split, never merge.
fn group(notes: &NoteStore, wins: &[Win]) -> Vec<Group> {
    let mut by: HashMap<(u64, usize), Vec<usize>> = HashMap::new();
    for (i, w) in wins.iter().enumerate() {
        if w.n > 0 && !w.crossed {
            by.entry((w.hash, w.n)).or_default().push(i);
        }
    }
    let mut cands: Vec<Vec<usize>> = by.into_values().filter(|v| v.len() >= 2).collect();
    cands.sort_by_key(|v| v[0]);
    if cands.is_empty() {
        return Vec::new();
    }
    // Which candidate list each window belongs to.
    let mut member_of: HashMap<usize, usize> = HashMap::new();
    for (g, v) in cands.iter().enumerate() {
        for &w in v {
            member_of.insert(w, g);
        }
    }
    // Stream the notes once; collect each window's keys only while inside a
    // candidate window (the definition: its first member's notes).
    let mut defs: Vec<Option<Vec<NoteRecord>>> = vec![None; cands.len()];
    // Per candidate: the equivalence classes (definition notes, members).
    let mut classes: Vec<Vec<(Vec<NoteRecord>, Vec<usize>)>> = vec![Vec::new(); cands.len()];
    let mut cur: Vec<NoteRecord> = Vec::new();
    let mut it = notes.iter();
    let mut rank = 0usize;
    for (wi, w) in wins.iter().enumerate() {
        let Some(&g) = member_of.get(&wi) else {
            continue;
        };
        // Skip to the window's first note.
        while rank < w.lo {
            it.next();
            rank += 1;
        }
        cur.clear();
        for _ in 0..w.n {
            let Some(v) = it.next() else { break };
            rank += 1;
            let mut r = v.record();
            r.start_tick -= w.start;
            cur.push(r);
        }
        if defs[g].is_none() {
            defs[g] = Some(cur.clone());
        }
        let eq = |a: &[NoteRecord], b: &[NoteRecord]| {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| key(x, 0) == key(y, 0))
        };
        match classes[g].iter_mut().find(|(d, _)| eq(d, &cur)) {
            Some((_, m)) => m.push(wi),
            None => classes[g].push((cur.clone(), vec![wi])),
        }
    }
    let mut out: Vec<Group> = classes
        .into_iter()
        .flatten()
        .filter(|(_, m)| m.len() >= 2)
        .map(|(notes, members)| Group { notes, members })
        .filter(|g| worth(g.members.len() as u64, g.notes.len() as u64))
        .collect();
    out.sort_by_key(|g| g.members[0]);
    out
}

/// The scoring metric (bytes saved vs. placements and contents added).
pub fn worth(k: u64, m: u64) -> bool {
    (k - 1) * m * NOTE_BYTES > k * PLACEMENT_BYTES + CONTENT_BYTES
}

fn plan_track(
    doc: &PlumDocument, track: usize, meter: &MeterMap, window_bars: u32,
) -> Result<TrackPlan, ClipEditError> {
    let t = doc.track(track).ok_or_else(|| ClipEditError("That track no longer exists.".into()))?;
    let end = t.notes.max_end().unwrap_or(0);
    let bounds = boundaries(meter, window_bars, end)?;
    let wins = scan(&t.notes, &bounds);
    let groups = group(&t.notes, &wins);
    Ok(TrackPlan { track, wins, groups })
}

fn saved(p: &TrackPlan) -> i64 {
    p.groups
        .iter()
        .map(|g| {
            let (k, m) = (g.members.len() as i64, g.notes.len() as i64);
            (k - 1) * m * NOTE_BYTES as i64 - k * PLACEMENT_BYTES as i64 - CONTENT_BYTES as i64
        })
        .sum()
}

/// Whether track `i` can be converted: its notes play only through its own
/// primary clip at the identity (no other clip, no layer).
fn eligible(doc: &PlumDocument, i: usize) -> Result<(), String> {
    let t = doc.track(i).ok_or("That track no longer exists.")?;
    let ps = doc.placements_on(i);
    let identity = ps.len() == 1
        && ps[0].id == ClipId::Primary(t.id())
        && ps[0].start == 0
        && ps[0].offset == 0
        && ps[0].length.is_none()
        && !ps[0].loops()
        && !ps[0].muted;
    if !identity {
        return Err("it already has clips or layers".into());
    }
    if t.notes.is_empty() {
        return Err("it has no notes".into());
    }
    Ok(())
}

/// Plans the conversion: the operation (one undo step) and its report, or
/// `Ok(None)` with the report when nothing is worth converting.
pub fn plan(doc: &PlumDocument, opts: &Options) -> Result<(Option<Operation>, Report), ClipEditError> {
    if doc.division().musical_ppqn().is_none() {
        return Err(ClipEditError("Patterns need bars: this song uses SMPTE time, so it is left as it is.".into()));
    }
    let meter = MeterMap::new(doc.division(), &doc.meter_events(0));
    let tracks: Vec<usize> = opts.tracks.clone().unwrap_or_else(|| (0..doc.track_count()).collect());
    let mut report = Report::default();
    let mut todo = Vec::new();
    for &i in &tracks {
        match eligible(doc, i) {
            Ok(()) => todo.push(i),
            Err(why) => report.tracks_skipped.push((i, why)),
        }
    }
    // The window size that saves most over all tracks (ties: the smaller).
    let mut best: Option<(i64, u32, Vec<TrackPlan>)> = None;
    let mut sizes = opts.window_bars.clone();
    sizes.sort_unstable();
    sizes.dedup();
    for &wb in sizes.iter().filter(|&&w| w > 0) {
        let plans = todo.iter().map(|&i| plan_track(doc, i, &meter, wb)).collect::<Result<Vec<_>, _>>()?;
        let s: i64 = plans.iter().map(saved).sum();
        if best.as_ref().is_none_or(|(b, _, _)| s > *b) {
            best = Some((s, wb, plans));
        }
    }
    for &i in &todo {
        report.notes_before += doc.track(i).map_or(0, |t| t.notes.len() as u64);
    }
    report.notes_after = report.notes_before;
    report.bytes_before = report.notes_before * NOTE_BYTES;
    report.bytes_after = report.bytes_before;
    let Some((_, wb, plans)) = best.filter(|(s, _, _)| *s > 0) else {
        for &i in &todo {
            report.tracks_skipped.push((i, "nothing repeats exactly".into()));
        }
        return Ok((None, report));
    };
    report.window_bars = wb;
    let mut layout = doc.clips().layout();
    let mut contents: Vec<OwnedContent> = Vec::new();
    let mut ops: Vec<Operation> = Vec::new();
    let mut lib = patterns::library(doc);
    for p in &plans {
        report.windows += p.wins.len() as u64;
        report.windows_crossed += p.wins.iter().filter(|w| w.crossed).count() as u64;
        if p.groups.is_empty() {
            report.tracks_skipped.push((p.track, "nothing repeats exactly".into()));
            continue;
        }
        report.tracks_converted += 1;
        let t = doc.track(p.track).expect("planned");
        let name = t
            .name()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(String::from)
            .unwrap_or_else(|| format!("Track {}", p.track + 1));
        let track_end = t.content_end_tick();
        // Ranks to erase from the track's own notes, ascending.
        let mut erase: Vec<(usize, usize)> = Vec::new();
        for (gi, g) in p.groups.iter().enumerate() {
            let cid = new_content_id(&mut layout)?;
            let mut c = OwnedContent::new(cid);
            c.notes = NoteStore::from_sorted_records(&g.notes, false)
                .map_err(|e| ClipEditError(format!("A pattern's notes cannot be stored: {e}")))?;
            let label = format!("{name} motif {}", gi + 1);
            c.name = Some(label.chars().take(crate::model::clip::MAX_CLIP_NAME_CHARS).collect());
            // One length for every instance (a Pattern's instances match by
            // length): the shortest member window (bars may differ across a
            // meter change), never past the track's own end — a clip's
            // window counts toward the song end, so a longer last instance
            // would lengthen the song and move End of Track in the export.
            // No note passes any member window or the track end, so nothing
            // is cut.
            let len = g
                .members
                .iter()
                .map(|&wi| {
                    let w = p.wins[wi];
                    (w.end - w.start).min(track_end.saturating_sub(w.start))
                })
                .min()
                .unwrap_or(1)
                .max(1);
            for &wi in &g.members {
                let w = p.wins[wi];
                erase.push((w.lo, w.n));
                let id = new_clip_id(&mut layout)?;
                put(
                    &mut layout,
                    ClipPlacement {
                        id,
                        track: t.id(),
                        content: ContentRef::Owned(cid),
                        start: w.start,
                        offset: 0,
                        length: Some(len),
                        muted: false,
                        name: None,
                        color: None,
                        looping: None,
                        layer: None,
                        revision: 0,
                    },
                );
                report.instances += 1;
                report.windows_matched += 1;
            }
            report.definitions += 1;
            report.notes_after -= ((g.members.len() - 1) * g.notes.len()) as u64;
            if opts.register_patterns && lib.patterns.len() < patterns::MAX_PATTERNS {
                let id = lib.next.max(1);
                lib.next = id + 1;
                lib.patterns.push(Pattern {
                    id,
                    name: label,
                    color: None,
                    members: vec![PatternMember { track: t.id(), content: cid, at: 0, offset: 0, length: len }],
                });
                report.patterns_registered += 1;
            }
            contents.push(c);
        }
        erase.sort_unstable();
        let mut b = RankSetBuilder::default();
        for (lo, n) in erase {
            b.push_run(lo, n);
        }
        ops.push(Operation::EraseNotes { track: NoteTarget::Track(p.track), ranks: b.finish() });
    }
    report.bytes_after =
        report.notes_after * NOTE_BYTES + report.instances * PLACEMENT_BYTES + report.definitions * CONTENT_BYTES;
    if report.definitions == 0 {
        return Ok((None, report));
    }
    ops.push(set_clips(layout, contents, "Convert to Patterns"));
    if report.patterns_registered > 0 {
        ops.push(Operation::SetMetadata {
            table: Box::new(patterns::with_library(&doc.project().metadata, &lib)?),
            label: "Convert to Patterns",
        });
    }
    Ok((Some(Operation::Group { ops, label: "Convert to Patterns" }), report))
}

type Played = (u64, u64, u32, u32, u32);

fn lanes(doc: &PlumDocument, i: usize) -> Vec<PlacedLane> {
    doc.placed_contents(i).iter().filter(|pc| !pc.placement.muted).map(PlacedLane::of).collect()
}

/// The next chord (every played note starting at one tick), sorted — the
/// order of equal starts across clips is not observable.
fn next_chord(it: &mut std::iter::Peekable<impl Iterator<Item = Played>>, out: &mut Vec<Played>) -> bool {
    out.clear();
    let Some(first) = it.next() else {
        return false;
    };
    out.push(first);
    while let Some(n) = it.next_if(|n| n.0 == first.0) {
        out.push(n);
    }
    out.sort_unstable();
    true
}

/// Proof of a conversion: every track plays exactly the same notes — song tick, length, attribute word (key, velocity,
/// channel, release, mute), subchannel, group; muted clips left out — and keeps its events; the Conductor is unchanged.
/// Streams chord by chord (memory: the largest chord). `Err` names the first difference.
pub fn verify(before: &PlumDocument, after: &PlumDocument) -> Result<(), String> {
    verify_with(before, after, true)
}

/// [`verify`] without the song-length check: for a layout whose clips may end after their last note (an FL Studio
/// playlist clip's length), where the notes and events must still be identical.
pub fn verify_notes(before: &PlumDocument, after: &PlumDocument) -> Result<(), String> {
    verify_with(before, after, false)
}

fn verify_with(before: &PlumDocument, after: &PlumDocument, length: bool) -> Result<(), String> {
    if before.track_count() != after.track_count() {
        return Err("the number of tracks changed".into());
    }
    let (ca, cb) = (before.conductor(), after.conductor());
    if ca.tempo_points() != cb.tempo_points()
        || ca.time_signatures() != cb.time_signatures()
        || ca.markers() != cb.markers()
    {
        return Err("the Conductor changed".into());
    }
    for i in 0..before.track_count() {
        let (la, lb) = (lanes(before, i), lanes(after, i));
        let mut a = PlacedNotes::new(&la).map(|r| key(&r, 0)).peekable();
        let mut b = PlacedNotes::new(&lb).map(|r| key(&r, 0)).peekable();
        let (mut ca, mut cb) = (Vec::new(), Vec::new());
        let mut n = 0u64;
        loop {
            let (ma, mb) = (next_chord(&mut a, &mut ca), next_chord(&mut b, &mut cb));
            if ca != cb {
                return Err(format!(
                    "track {} differs after {n} notes: {:?} became {:?}",
                    i + 1,
                    ca.first(),
                    cb.first()
                ));
            }
            if !ma && !mb {
                break;
            }
            n += ca.len() as u64;
        }
        let ea = before.track(i).map(|t| t.events.events());
        let eb = after.track(i).map(|t| t.events.events());
        if ea != eb {
            return Err(format!("track {}'s events changed", i + 1));
        }
    }
    if length && before.duration_ticks() != after.duration_ticks() {
        return Err(format!(
            "the song's length changed ({} → {} ticks)",
            before.duration_ticks(),
            after.duration_ticks()
        ));
    }
    Ok(())
}

/// What [`expand`] would do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExpandReport {
    pub tracks_expanded: usize,
    /// Clips that became notes again (each repeat of a looping clip counts once with its clip).
    pub clips_expanded: u64,
    pub notes_written: u64,
    /// Clips left as they are (muted, layers, or a content with its own controller events).
    pub clips_kept: u64,
    pub tracks_skipped: Vec<(usize, String)>,
    /// Pattern entries removed because their contents are gone.
    pub patterns_removed: u64,
}

impl ExpandReport {
    pub fn summary(&self) -> String {
        if self.clips_expanded == 0 {
            return "No pattern or clip could be expanded to notes here.".into();
        }
        let mut s = format!(
            "{} on {} became {} of the track's own notes again.",
            plural(self.clips_expanded, "clip", "clips"),
            plural(self.tracks_expanded as u64, "track", "tracks"),
            plural(self.notes_written, "note", "notes"),
        );
        if self.clips_kept > 0 {
            s.push_str(&format!(
                " {} stayed as clips (muted, layers, or with their own controller events).",
                plural(self.clips_kept, "clip", "clips")
            ));
        }
        if self.patterns_removed > 0 {
            s.push_str(&format!(" {} left the Pattern Picker.", plural(self.patterns_removed, "pattern", "patterns")));
        }
        s
    }
}

/// V112-MID-PAT-02 "Expand Patterns to Notes": the reverse of [`plan`], also after saving and reopening. Every unmuted
/// clip of an owned content on the track (not a layer, its content without controller events of its own) becomes the
/// track's own notes again — exactly the notes it plays, each repeat of a looping clip included — and the clip is
/// removed; Pattern entries left without contents leave the library. One undo step. A track is left alone (and named)
/// when its own clip is not at the identity (its notes would not play where they are written).
pub fn expand(
    doc: &PlumDocument, tracks: Option<&[usize]>,
) -> Result<(Option<Operation>, ExpandReport), ClipEditError> {
    use crate::editor::PreparedEdit;
    let all: Vec<usize> = (0..doc.track_count()).collect();
    let tracks = tracks.unwrap_or(&all);
    let mut report = ExpandReport::default();
    let mut layout = doc.clips().layout();
    let mut ops = Vec::new();
    let mut removed: Vec<ClipId> = Vec::new();
    for &i in tracks {
        let Some(t) = doc.track(i) else { continue };
        let ps = doc.placements_on(i);
        let primary = ClipId::Primary(t.id());
        let mut chosen: Vec<ClipId> = Vec::new();
        for p in ps.iter().filter(|p| p.id != primary) {
            let plain = !p.muted
                && !p.is_layer()
                && matches!(p.content, ContentRef::Owned(c)
                    if doc.clips().content(c).is_some_and(|c| c.events.is_empty()));
            if plain {
                chosen.push(p.id);
            } else {
                report.clips_kept += 1;
            }
        }
        if chosen.is_empty() {
            continue;
        }
        let at_identity = ps
            .iter()
            .any(|p| p.id == primary && p.start == 0 && p.offset == 0 && p.length.is_none() && !p.loops() && !p.muted);
        if !at_identity {
            report.clips_kept += chosen.len() as u64;
            report.tracks_skipped.push((i, "its own clip is moved, trimmed or muted".into()));
            continue;
        }
        chosen.sort_unstable();
        let lanes: Vec<PlacedLane> = doc
            .placed_contents(i)
            .iter()
            .filter(|pc| chosen.binary_search(&pc.placement.id).is_ok())
            .map(PlacedLane::of)
            .collect();
        let records: Vec<NoteRecord> = PlacedNotes::new(&lanes).collect();
        report.tracks_expanded += 1;
        report.clips_expanded += chosen.len() as u64;
        report.notes_written += records.len() as u64;
        removed.extend(chosen);
        if !records.is_empty() {
            ops.push(Operation::Prepared {
                edit: PreparedEdit::InsertSelected {
                    host: ContentRef::Track(t.id()),
                    base_revision: t.notes.revision(),
                    records: std::sync::Arc::new(records),
                    subs_track: t.id(),
                    new_subs: Vec::new(),
                },
                label: "Expand Patterns to Notes",
            });
        }
    }
    if report.clips_expanded == 0 {
        return Ok((None, report));
    }
    // One pass (not one scan per clip): the clips go, then every owned content no remaining placement uses.
    removed.sort_unstable();
    layout.placements.retain(|p| removed.binary_search(&p.id).is_err());
    let mut used: Vec<ContentId> = layout
        .placements
        .iter()
        .filter_map(|p| match p.content {
            ContentRef::Owned(c) => Some(c),
            ContentRef::Track(_) => None,
        })
        .collect();
    used.sort_unstable();
    used.dedup();
    layout.contents.retain(|c| used.binary_search(c).is_ok());
    ops.push(set_clips(layout.clone(), Vec::new(), "Expand Patterns to Notes"));
    let mut lib = patterns::library(doc);
    let before = lib.patterns.len();
    lib.patterns.retain(|p| p.members.iter().all(|m| layout.contents.binary_search(&m.content).is_ok()));
    report.patterns_removed = (before - lib.patterns.len()) as u64;
    if report.patterns_removed > 0 {
        ops.push(Operation::SetMetadata {
            table: Box::new(patterns::with_library(&doc.project().metadata, &lib)?),
            label: "Expand Patterns to Notes",
        });
    }
    Ok((Some(Operation::Group { ops, label: "Expand Patterns to Notes" }), report))
}
