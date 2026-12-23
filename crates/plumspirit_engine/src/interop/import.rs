//! Foreign project import (PlumSpirit v1.1, V11-FMT-03 / V11-FMT-04): turns a Domino `.dms` or FL Studio `.flp` file
//! into a [`PlumDocument`] plus a [`ForeignReport`] that states, property by property, what was imported exactly, what
//! was converted, what rests on an unverified reading of the format, and what was not applied or not imported. Nothing
//! is dropped silently: whatever the document does not hold is a line in the report.
//!
//! The source file is only read. Notes go straight from the decoders'
//! streams into [`NoteStoreBuilder`]s; no per-note heap object is created.
//!
//! * **Domino**: one PlumSpirit Track per Domino track; notes keep position, key, velocity and gate in the song's own
//!   PPQ; the track's channel is the notes' channel; tempo events become the Conductor's tempo map. A track's notes are
//!   held packed (12 bytes each) until the track ends so that an unsorted track can be ordered.
//! * **FL Studio**: one Track per Channel Rack channel that plays notes. The playlist is flattened: every pattern clip
//!   contributes the notes that start inside its window, at their full length, moved to the clip's position. The note
//!   color (0–15) is the MIDI channel, which gives each color its own Subchannel. The merge reads pattern note records
//!   in place from the file (bounded buffers), in song order, so every Track's notes arrive sorted.
//!
//! The readings marked *assumed* in the report are listed with their evidence in `docs/v1_1/FORMAT_EVIDENCE.md`.

use super::dms::{self, DmsNote, DmsVisitor, Field};
use super::flp::{self, FlpNote, FlpValue, FlpVisitor, PlaylistItem};
use super::flp_auto;
use super::{Cancel, DecodeError, DecodeErrorKind, DecodeLimits, SourceFormat};
use crate::model::document::{PlumDocument, SmfFormat};
use crate::model::events::{EventStore, RawEvent, RawKind, meta};
use crate::model::note::{NoteAttrs, NoteOffKind};
use crate::model::note_store::{NoteStore, NoteStoreBuilder, NoteStoreError};
use crate::model::project::KeyRange;
use crate::model::timing::Division;
use crate::model::track::{Track, TrackId};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// How faithfully one property of the source reached the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fidelity {
    /// Identical values, verified layout.
    Exact,
    /// Changed in a defined way because PlumSpirit or MIDI stores it differently.
    Converted,
    /// Imported using a reading of the format that is not yet verified against the source program.
    Assumed,
    /// Present in the source, understood or not, and deliberately not applied.
    NotApplied,
    /// Present in the source and not brought into the document.
    NotImported,
}

impl Fidelity {
    pub fn label(self) -> &'static str {
        match self {
            Fidelity::Exact => "Exact",
            Fidelity::Converted => "Converted",
            Fidelity::Assumed => "Assumed",
            Fidelity::NotApplied => "Not applied",
            Fidelity::NotImported => "Not imported",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportLine {
    pub fidelity: Fidelity,
    pub subject: String,
    pub detail: String,
}

/// The audit of one foreign import (V11-FMT-04).
#[derive(Clone, Debug, PartialEq)]
pub struct ForeignReport {
    pub format: SourceFormat,
    /// The program version the file names, when it does.
    pub source_version: Option<String>,
    pub ppq: u32,
    pub source_tracks: u32,
    /// Note records in the file (FL Studio: in patterns, before the playlist repeats them).
    pub source_notes: u64,
    pub imported_tracks: u32,
    pub imported_notes: u64,
    pub lines: Vec<ReportLine>,
    pub seconds: f64,
}

impl ForeignReport {
    fn line(&mut self, fidelity: Fidelity, subject: &str, detail: String) {
        self.lines.push(ReportLine { fidelity, subject: subject.to_owned(), detail });
    }

    pub fn format_name(&self) -> &'static str {
        match self.format {
            SourceFormat::FlStudio => "FL Studio project",
            SourceFormat::Domino => "Domino project",
            SourceFormat::Spiderweb => "Spiderweb project",
        }
    }

    /// Lines that are not [`Fidelity::Exact`].
    pub fn attention(&self) -> usize {
        self.lines.iter().filter(|l| l.fidelity != Fidelity::Exact).count()
    }

    /// One sentence for the status bar.
    pub fn headline(&self) -> String {
        let n = self.attention();
        format!(
            "Imported {} notes on {} tracks from {} {}.{}",
            group_digits(self.imported_notes),
            self.imported_tracks,
            if self.format == SourceFormat::FlStudio { "an" } else { "a" },
            self.format_name(),
            match n {
                0 => String::new(),
                1 => " 1 item in the import report needs attention.".to_owned(),
                n => format!(" {n} items in the import report need attention."),
            }
        )
    }

    /// The whole report as plain text (shown in the import report window and written to the log).
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        s.push_str(&format!("{} import report\n", self.format_name()));
        if let Some(v) = &self.source_version {
            s.push_str(&format!("Source version: {v}\n"));
        }
        s.push_str(&format!(
            "PPQ {} · source: {} notes, {} tracks · imported: {} notes, {} tracks · {:.2} s\n",
            self.ppq,
            group_digits(self.source_notes),
            self.source_tracks,
            group_digits(self.imported_notes),
            self.imported_tracks,
            self.seconds
        ));
        for f in [Fidelity::NotImported, Fidelity::NotApplied, Fidelity::Assumed, Fidelity::Converted, Fidelity::Exact]
        {
            let mut any = false;
            for l in self.lines.iter().filter(|l| l.fidelity == f) {
                if !any {
                    s.push_str(&format!("\n{}\n", f.label()));
                    any = true;
                }
                s.push_str(&format!("  {}: {}\n", l.subject, l.detail));
            }
        }
        s
    }
}

/// `12345678` → `12,345,678`.
pub fn group_digits(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::with_capacity(d.len() + d.len() / 3);
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Cancellation and progress for a foreign import. `progress` rises to the file's length in bytes when the import
/// completes (Domino: compressed bytes read; FL Studio: half for the event pass, half for the playlist merge).
#[derive(Clone, Copy, Default)]
pub struct ForeignControl<'a> {
    pub cancel: Cancel<'a>,
    pub progress: Option<&'a AtomicU64>,
}

/// Positioned reads (the FL Studio merge reads note records in place).
pub trait ReadAt {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize>;
}

impl ReadAt for std::fs::File {
    #[cfg(unix)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(self, buf, offset)
    }
    #[cfg(windows)]
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        std::os::windows::fs::FileExt::seek_read(self, buf, offset)
    }
}

impl ReadAt for [u8] {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let Ok(o) = usize::try_from(offset) else {
            return Ok(0);
        };
        if o >= self.len() {
            return Ok(0);
        }
        let n = buf.len().min(self.len() - o);
        buf[..n].copy_from_slice(&self[o..o + n]);
        Ok(n)
    }
}

fn read_exact_at<F: ReadAt + ?Sized>(src: &F, mut offset: u64, mut buf: &mut [u8]) -> io::Result<()> {
    while !buf.is_empty() {
        match src.read_at(offset, buf) {
            Ok(0) => {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "The file ends inside a note record."));
            }
            Ok(n) => {
                offset += n as u64;
                buf = &mut buf[n..];
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Sequential reading over a [`ReadAt`] source, counting progress.
struct SeqReader<'a, F: ReadAt + ?Sized> {
    src: &'a F,
    pos: u64,
    progress: Option<&'a AtomicU64>,
}

impl<F: ReadAt + ?Sized> Read for SeqReader<'_, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.src.read_at(self.pos, buf)?;
        self.pos += n as u64;
        if let Some(p) = self.progress {
            p.store(self.pos / 2, Ordering::Relaxed);
        }
        Ok(n)
    }
}

/// Counts the bytes a plain reader delivers.
struct CountingReader<'a, R: Read> {
    inner: R,
    count: u64,
    progress: Option<&'a AtomicU64>,
}

impl<R: Read> Read for CountingReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.count += n as u64;
        if let Some(p) = self.progress {
            p.store(self.count, Ordering::Relaxed);
        }
        Ok(n)
    }
}

fn store_error(e: NoteStoreError) -> DecodeError {
    match e {
        NoteStoreError::OutOfMemory { .. } => {
            DecodeError::new(DecodeErrorKind::OutOfMemory, 0, "There is not enough memory to import this project.")
        }
        _ => DecodeError::new(DecodeErrorKind::Malformed, 0, "A note's end does not fit the project's time range."),
    }
}

fn event_error() -> DecodeError {
    DecodeError::new(DecodeErrorKind::OutOfMemory, 0, "The project's events do not fit in memory.")
}

fn push_meta(events: &mut EventStore, tick: u64, meta_type: u8, payload: &[u8]) -> Result<(), DecodeError> {
    let range = events.store_payload(payload).map_err(|_| event_error())?;
    events
        .push(RawEvent { tick, anchor: 0, kind: RawKind::Meta { meta_type, payload: range } })
        .map_err(|_| event_error())
}

/// Microseconds per quarter note for a tempo in thousandths of a BPM, and whether the value is exact.
fn micros_for_milli_bpm(milli_bpm: u64) -> Option<(u32, bool)> {
    if milli_bpm == 0 {
        return None;
    }
    let n = 60_000_000_000u64;
    let q = (n + milli_bpm / 2) / milli_bpm;
    let exact = n.is_multiple_of(milli_bpm);
    Some((q.clamp(1, 0xFF_FFFF) as u32, exact && (1..=0xFF_FFFF).contains(&q)))
}

fn tempo_payload(micros: u32) -> [u8; 3] {
    [(micros >> 16) as u8, (micros >> 8) as u8, micros as u8]
}

fn list_some(indices: &[u32]) -> String {
    let shown: Vec<String> = indices.iter().take(8).map(|i| (i + 1).to_string()).collect();
    if indices.len() > 8 { format!("{} and {} more", shown.join(", "), indices.len() - 8) } else { shown.join(", ") }
}

// ---------------------------------------------------------------- Domino

struct DmsTrackDone {
    name: Vec<u8>,
    notes: NoteStore,
    eot: Option<u64>,
}

#[derive(Default)]
struct DmsCur {
    name: Vec<u8>,
    channel: u8,
    notes: Vec<DmsNote>,
    sorted: bool,
    last: u32,
    max_end: u64,
    eot: Option<u32>,
    other_events: u64,
}

struct DmsBuild {
    cur: DmsCur,
    done: Vec<DmsTrackDone>,
    /// (tick, microseconds per quarter) from every track.
    tempos: Vec<(u64, u32)>,
    tempo_rounded: u64,
    tempo_unreadable: u64,
    error: Option<DecodeError>,
    index: u32,
    conductor_folded: bool,
    unsorted_tracks: Vec<u32>,
    channel_wrapped: Vec<u32>,
    velocity_raised: u64,
    disabled: Vec<u32>,
    volume: Vec<u32>,
    tick_adjust: Vec<u32>,
    gate_adjust: Vec<u32>,
    transpose: Vec<u32>,
    port: Vec<u32>,
    /// Event kind → occurrences (everything except notes, tempo and kind 2009).
    other_kinds: BTreeMap<u16, u64>,
    odd_notes: u64,
    eot_used: u32,
    eot_ignored: u32,
}

fn le_u32(d: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(d.try_into().ok()?))
}

impl DmsBuild {
    fn fail(&mut self, e: DecodeError) {
        if self.error.is_none() {
            self.error = Some(e);
        }
    }

    fn finish_track(&mut self) -> Result<(), DecodeError> {
        let mut cur = std::mem::take(&mut self.cur);
        let i = self.index;
        // Domino's own Conductor (always the first track) becomes PlumSpirit's
        // Conductor when it holds no notes and nothing else to keep.
        if i == 0 && cur.notes.is_empty() && cur.other_events == 0 {
            self.conductor_folded = true;
            return Ok(());
        }
        if !cur.sorted {
            cur.notes.sort_by_key(|n| n.position);
            self.unsorted_tracks.push(i);
        }
        let mut b = NoteStoreBuilder::new();
        for n in &cur.notes {
            let velocity = if n.velocity == 0 {
                self.velocity_raised += 1;
                1
            } else {
                n.velocity
            };
            let attrs = NoteAttrs::new(n.key, velocity, cur.channel, 0, NoteOffKind::NoteOff).map_err(|_| {
                DecodeError::new(DecodeErrorKind::Malformed, 0, "A note has a value outside the MIDI range.")
            })?;
            let idx = b.push(u64::from(n.position), attrs).map_err(store_error)?;
            b.set_duration(idx, u64::from(n.gate)).map_err(store_error)?;
        }
        drop(cur.notes);
        let eot = match cur.eot {
            Some(e) if u64::from(e) >= cur.max_end => {
                self.eot_used += 1;
                Some(u64::from(e))
            }
            Some(_) => {
                self.eot_ignored += 1;
                None
            }
            None => None,
        };
        self.done.push(DmsTrackDone { name: cur.name, notes: b.finish(&[]), eot });
        Ok(())
    }
}

impl DmsVisitor for DmsBuild {
    fn track_begin(&mut self, track: u32) {
        self.index = track;
        self.cur = DmsCur { sorted: true, ..DmsCur::default() };
    }

    fn track_chunk(&mut self, track: u32, id: u16, data: &[u8]) {
        match (id, data.len()) {
            (1000, 2) if data != [0, 0] => self.port.push(track),
            (1001, 1) => {
                if data[0] > 15 {
                    self.channel_wrapped.push(track);
                }
                self.cur.channel = data[0] & 15;
            }
            (1002, _) => self.cur.name = data.to_vec(),
            (1006, 1) if data[0] != 100 => self.volume.push(track),
            (1012, 4) if data != [0; 4] => self.tick_adjust.push(track),
            (1015, 1) if data[0] == 0 => self.disabled.push(track),
            (1016, 4) if le_u32(data) != Some(100) => self.gate_adjust.push(track),
            (1017, 4) if data != [0; 4] => self.transpose.push(track),
            _ => {}
        }
    }

    fn note(&mut self, _track: u32, n: DmsNote) {
        if self.error.is_some() {
            return;
        }
        let c = &mut self.cur;
        if n.position < c.last {
            c.sorted = false;
        }
        c.last = n.position;
        c.max_end = c.max_end.max(u64::from(n.position) + u64::from(n.gate));
        if c.notes.len() == c.notes.capacity() && c.notes.try_reserve(c.notes.len().max(4096)).is_err() {
            self.fail(store_error(NoteStoreError::OutOfMemory { bytes: 0 }));
            return;
        }
        c.notes.push(n);
    }

    fn event(&mut self, _track: u32, kind: u16, fields: &[Field<'_>]) {
        let pos = fields.iter().find(|f| f.id == 1001).and_then(|f| le_u32(f.data));
        match kind {
            dms::EVENT_NOTE => {
                self.odd_notes += 1;
                self.cur.other_events += 1;
            }
            2008 => {
                // value: f32 BPM, either bare or wrapped as [u16 id][u32 4][f32].
                let bpm = fields.iter().find(|f| f.id == 2001).and_then(|f| match f.data.len() {
                    4 => Some(f32::from_le_bytes(f.data.try_into().ok()?)),
                    10 if f.data[2..6] == [4, 0, 0, 0] => Some(f32::from_le_bytes(f.data[6..10].try_into().ok()?)),
                    _ => None,
                });
                match (pos, bpm) {
                    (Some(p), Some(b)) if b.is_finite() && b > 0.0 => {
                        let milli = (f64::from(b) * 1000.0).round();
                        match micros_for_milli_bpm(milli as u64) {
                            Some((micros, exact)) => {
                                if !exact {
                                    self.tempo_rounded += 1;
                                }
                                self.tempos.push((u64::from(p), micros));
                            }
                            None => self.tempo_unreadable += 1,
                        }
                    }
                    _ => self.tempo_unreadable += 1,
                }
            }
            2009 => match (pos, fields.len()) {
                (Some(p), 1) => self.cur.eot = Some(self.cur.eot.map_or(p, |e| e.max(p))),
                _ => {
                    *self.other_kinds.entry(kind).or_default() += 1;
                    self.cur.other_events += 1;
                }
            },
            _ => {
                *self.other_kinds.entry(kind).or_default() += 1;
                self.cur.other_events += 1;
            }
        }
    }

    fn track_end(&mut self, _track: u32) {
        if self.error.is_none()
            && let Err(e) = self.finish_track()
        {
            self.fail(e);
        }
    }
}

fn dms_event_name(kind: u16) -> &'static str {
    match kind {
        2002 => "program change",
        2003 => "controller",
        2004 => "system exclusive",
        2005 => "text",
        2007 => "expression",
        2011 => "lyric",
        2012 => "cue point",
        2014 => "measure link",
        2015 => "time signature",
        2016 => "key signature",
        2017 => "marker",
        2018 => "key scale",
        2019 => "chord",
        _ => "unidentified event",
    }
}

/// Imports a Domino project from `file` (positioned at its first byte).
pub fn import_dms<R: Read>(
    file: R, limits: &DecodeLimits, control: ForeignControl<'_>,
) -> Result<(PlumDocument, ForeignReport), DecodeError> {
    let started = Instant::now();
    let mut b = DmsBuild {
        cur: DmsCur::default(),
        done: Vec::new(),
        tempos: Vec::new(),
        tempo_rounded: 0,
        tempo_unreadable: 0,
        error: None,
        index: 0,
        conductor_folded: false,
        unsorted_tracks: Vec::new(),
        channel_wrapped: Vec::new(),
        velocity_raised: 0,
        disabled: Vec::new(),
        volume: Vec::new(),
        tick_adjust: Vec::new(),
        gate_adjust: Vec::new(),
        transpose: Vec::new(),
        port: Vec::new(),
        other_kinds: BTreeMap::new(),
        odd_notes: 0,
        eot_used: 0,
        eot_ignored: 0,
    };
    let reader = CountingReader { inner: file, count: 0, progress: control.progress };
    let summary = dms::decode(reader, limits, control.cancel, &mut b)?;
    if let Some(e) = b.error.take() {
        return Err(e);
    }
    let ppq = u32::from(summary.ppq.unwrap_or(0));
    if ppq == 0 {
        return Err(DecodeError::new(
            DecodeErrorKind::Malformed,
            0,
            "The Domino project does not state its time base (PPQ).",
        ));
    }
    let mut report = ForeignReport {
        format: SourceFormat::Domino,
        source_version: None,
        ppq,
        source_tracks: summary.tracks,
        source_notes: summary.notes + b.odd_notes,
        imported_tracks: 0,
        imported_notes: 0,
        lines: Vec::new(),
        seconds: 0.0,
    };
    b.tempos.sort_by_key(|t| t.0);
    let mut tracks = Vec::with_capacity(b.done.len().max(1));
    let mut imported_notes = 0u64;
    if b.done.is_empty() {
        b.done.push(DmsTrackDone { name: Vec::new(), notes: NoteStoreBuilder::new().finish(&[]), eot: None });
    }
    for (slot, t) in b.done.into_iter().enumerate() {
        let mut events = EventStore::new();
        if !t.name.is_empty() {
            push_meta(&mut events, 0, meta::TRACK_NAME, &t.name)?;
        }
        if slot == 0 {
            for &(tick, micros) in &b.tempos {
                push_meta(&mut events, tick, meta::TEMPO, &tempo_payload(micros))?;
            }
        }
        imported_notes += t.notes.len() as u64;
        tracks.push(Track::from_parts(TrackId(slot as u32), t.notes, events, t.eot));
    }
    report.imported_tracks = tracks.len() as u32;
    report.imported_notes = imported_notes;
    let doc = PlumDocument::from_parts(SmfFormat::Parallel, Division::ppqn(ppq), tracks, Vec::new());

    // ---- the audit
    report.line(
        Fidelity::Exact,
        "Notes",
        format!(
            "{} notes keep their position, key, velocity and gate in the song's own {} PPQ.",
            group_digits(summary.notes),
            ppq
        ),
    );
    report.line(Fidelity::Exact, "Channels", "Each track's notes use the track's MIDI channel.".to_owned());
    if b.conductor_folded {
        report.line(
            Fidelity::Exact,
            "Conductor",
            "Domino's Conductor track became PlumSpirit's Conductor; it is not a separate track.".to_owned(),
        );
    }
    if !b.tempos.is_empty() {
        report.line(
            if b.tempo_rounded == 0 { Fidelity::Exact } else { Fidelity::Converted },
            "Tempo",
            if b.tempo_rounded == 0 {
                format!("{} tempo events.", b.tempos.len())
            } else {
                format!(
                    "{} tempo events; {} were rounded to MIDI's whole microseconds per quarter note.",
                    b.tempos.len(),
                    b.tempo_rounded
                )
            },
        );
    }
    if b.tempo_unreadable > 0 {
        report.line(
            Fidelity::NotImported,
            "Tempo",
            format!("{} tempo events have a value that could not be read.", b.tempo_unreadable),
        );
    }
    if b.eot_used > 0 {
        report.line(
            Fidelity::Assumed,
            "Track end",
            format!(
                "Event 2009 (one per track, after the last note) is read as the end of the track on {} tracks.",
                b.eot_used
            ),
        );
    }
    if b.eot_ignored > 0 {
        report.line(
            Fidelity::NotApplied,
            "Track end",
            format!("Event 2009 lies before the last note on {} tracks and was ignored.", b.eot_ignored),
        );
    }
    if !b.unsorted_tracks.is_empty() {
        report.line(
            Fidelity::Converted,
            "Note order",
            format!(
                "Notes were not stored in time order on tracks {}; they were ordered by position (ties keep file order).",
                list_some(&b.unsorted_tracks)
            ),
        );
    }
    if b.velocity_raised > 0 {
        report.line(
            Fidelity::Converted,
            "Velocity",
            format!(
                "{} notes with velocity 0 were given velocity 1 (MIDI has no velocity-0 note).",
                group_digits(b.velocity_raised)
            ),
        );
    }
    if !b.channel_wrapped.is_empty() {
        report.line(
            Fidelity::Converted,
            "Channels",
            format!("Tracks {} name a channel above 16; the low four bits were used.", list_some(&b.channel_wrapped)),
        );
    }
    if b.odd_notes > 0 {
        report.line(
            Fidelity::NotImported,
            "Notes",
            format!(
                "{} note records have an unexpected layout or a key or velocity outside 0–127.",
                group_digits(b.odd_notes)
            ),
        );
    }
    for (what, list, meaning) in [
        (
            "Track flag 1015",
            &b.disabled,
            "\"enabled\" in community notes; 0 here. Whether Domino mutes these tracks is unverified, so they are imported audible",
        ),
        ("Track value 1006", &b.volume, "\"volume\" in community notes; not 100 here"),
        ("Tick adjust", &b.tick_adjust, "track value 1012 is not 0"),
        ("Gate adjust", &b.gate_adjust, "track value 1016 is not 100"),
        ("Transpose", &b.transpose, "track value 1017 is not 0"),
        ("Output port", &b.port, "track value 1000 is not 0; PlumSpirit has one port"),
    ] {
        if !list.is_empty() {
            report.line(
                Fidelity::NotApplied,
                what,
                format!("{} tracks ({}): {}.", list.len(), list_some(list), meaning),
            );
        }
    }
    for (kind, n) in &b.other_kinds {
        report.line(
            Fidelity::NotImported,
            "Events",
            format!("{} × event {} ({}).", group_digits(*n), kind, dms_event_name(*kind)),
        );
    }
    if summary.trailing_bytes > 0 {
        report.line(
            Fidelity::NotImported,
            "File",
            format!("{} bytes after the compressed data were ignored.", summary.trailing_bytes),
        );
    }
    report.line(
        Fidelity::NotImported,
        "Song settings",
        "Song name, copyright and Domino's view / editing settings are not imported.".to_owned(),
    );
    report.seconds = started.elapsed().as_secs_f64();
    Ok((doc, report))
}

// ---------------------------------------------------------------- FL Studio

#[derive(Default)]
struct FlChannel {
    kind: Option<u8>,
    name: Option<String>,
    plugin: Option<String>,
    /// V112-FLP-AUT-01: an automation channel's points (event 234).
    points: Option<Vec<flp_auto::Point>>,
    /// V112-FLP-AUT-01: a MIDI Out channel's state (event 213; the first one after its plugin name).
    midi_out: Option<flp_auto::MidiOut>,
    state_seen: bool,
}

#[derive(Default)]
struct FlPattern {
    name: Option<String>,
    /// (file offset of the first record, records)
    blobs: Vec<(u64, u64)>,
    sorted: bool,
    last_pos: u32,
    notes: u64,
}

#[derive(Default)]
struct FlScan {
    utf16: bool,
    channel: Option<u16>,
    pattern: Option<u16>,
    channels: BTreeMap<u16, FlChannel>,
    patterns: BTreeMap<u16, FlPattern>,
    items: Vec<PlaylistItem>,
    orphan_blobs: u32,
    time_sig: (Option<u8>, Option<u8>),
    racks: BTreeMap<u16, u64>,
    max_key: u16,
    other_plugins: BTreeMap<String, u32>,
    /// V112-FLP-AUT-01: automation links (event 227) and payloads of 227 /
    /// 234 that are not the layout read from FL Studio 12.3.
    auto_links: Vec<flp_auto::Link>,
    odd_links: u32,
    odd_points: u32,
    error: Option<DecodeError>,
}

impl FlScan {
    fn text(&self, d: &[u8]) -> String {
        let s: String = if self.utf16 && d.len().is_multiple_of(2) {
            let units: Vec<u16> = d.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&units)
        } else {
            d.iter().map(|&c| c as char).collect()
        };
        s.trim_end_matches('\0').trim().to_owned()
    }
}

impl FlpVisitor for FlScan {
    fn event(&mut self, _offset: u64, id: u8, value: FlpValue<'_>) {
        match (id, value) {
            (flp::EV_VERSION, FlpValue::Data(d)) => {
                let t: String = d.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect();
                let mut parts = t.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
                let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
                // FL Studio stores text as UTF-16 from 11.5 on.
                self.utf16 = major > 11 || (major == 11 && minor >= 5);
            }
            (flp::EV_CHANNEL_NEW, FlpValue::Word(w)) => {
                self.channel = Some(w);
                self.channels.entry(w).or_default();
            }
            (flp::EV_CHANNEL_TYPE, FlpValue::Byte(b)) => {
                if let Some(c) = self.channel.and_then(|c| self.channels.get_mut(&c)) {
                    c.kind = Some(b);
                }
            }
            (flp::EV_CHANNEL_NAME, FlpValue::Data(d)) => {
                let t = self.text(d);
                if let Some(c) = self.channel.and_then(|c| self.channels.get_mut(&c))
                    && c.name.is_none()
                    && !t.is_empty()
                {
                    c.name = Some(t);
                }
            }
            (flp::EV_PLUGIN_NAME, FlpValue::Data(d)) => {
                let t = self.text(d);
                if t.is_empty() {
                    return;
                }
                match self.channel.and_then(|c| self.channels.get_mut(&c)) {
                    Some(c) if c.plugin.is_none() => c.plugin = Some(t),
                    _ => *self.other_plugins.entry(t).or_default() += 1,
                }
            }
            (flp_auto::EV_AUTOMATION_LINK, FlpValue::Data(d)) => match flp_auto::Link::parse(d) {
                Some(l) if self.auto_links.len() < 1 << 16 => self.auto_links.push(l),
                Some(_) => {}
                None => self.odd_links += 1,
            },
            (flp_auto::EV_AUTOMATION_POINTS, FlpValue::Data(d)) => {
                if let Some(c) = self.channel.and_then(|c| self.channels.get_mut(&c))
                    && c.kind == Some(5)
                    && c.points.is_none()
                {
                    match flp_auto::parse_points(d) {
                        Some(p) => c.points = Some(p),
                        None => self.odd_points += 1,
                    }
                }
            }
            (flp_auto::EV_PLUGIN_STATE, FlpValue::Data(d)) => {
                if let Some(c) = self.channel.and_then(|c| self.channels.get_mut(&c))
                    && c.plugin.as_deref() == Some("MIDI Out")
                    && !c.state_seen
                {
                    c.state_seen = true;
                    c.midi_out = flp_auto::parse_midi_out(d);
                }
            }
            (flp::EV_PATTERN_NEW, FlpValue::Word(w)) => self.pattern = Some(w),
            (flp::EV_PATTERN_NAME, FlpValue::Data(d)) => {
                let t = self.text(d);
                if let Some(p) = self.pattern {
                    self.patterns.entry(p).or_default().name = Some(t);
                }
            }
            (flp::EV_TIMESIG_NUM, FlpValue::Byte(b)) => self.time_sig.0 = Some(b),
            (flp::EV_TIMESIG_BEAT, FlpValue::Byte(b)) => self.time_sig.1 = Some(b),
            _ => {}
        }
    }

    fn notes_blob(&mut self, pattern: Option<u16>, offset: u64, records: u64) {
        match pattern {
            Some(p) => {
                let e = self.patterns.entry(p).or_default();
                if e.blobs.is_empty() {
                    e.sorted = true;
                }
                e.blobs.push((offset, records));
                e.notes += records;
            }
            None => self.orphan_blobs += 1,
        }
    }

    fn note(&mut self, pattern: Option<u16>, n: &FlpNote) {
        if let Some(e) = pattern.and_then(|p| self.patterns.get_mut(&p)) {
            if n.position < e.last_pos {
                e.sorted = false;
            }
            e.last_pos = n.position;
        }
        *self.racks.entry(n.rack_channel).or_default() += 1;
        self.max_key = self.max_key.max(n.key);
    }

    fn playlist_item(&mut self, _index: u64, item: &PlaylistItem) {
        if self.items.len() == self.items.capacity() && self.items.try_reserve(self.items.len().max(1024)).is_err() {
            if self.error.is_none() {
                self.error = Some(store_error(NoteStoreError::OutOfMemory { bytes: 0 }));
            }
            return;
        }
        self.items.push(*item);
    }
}

/// A pattern's notes for the merge: read in place from a single sorted blob,
/// or held sorted in memory (several blobs, or a blob that is not in time order).
enum PatternNotes {
    File { offset: u64, records: u64 },
    Memory(Vec<FlpNote>),
}

impl PatternNotes {
    fn len(&self) -> u64 {
        match self {
            PatternNotes::File { records, .. } => *records,
            PatternNotes::Memory(v) => v.len() as u64,
        }
    }
}

const NOTE: usize = flp::NOTE_RECORD;
const STREAM_BUF_MIN: usize = 32;
const STREAM_BUF_MAX: usize = 2730;

/// One playlist item being merged: a cursor over its pattern's notes.
struct Stream {
    pattern: usize,
    next: u64,
    /// song tick = note position + shift
    shift: i64,
    /// Notes at or after this pattern tick are outside the clip.
    window_end: u64,
    buf: Vec<u8>,
    buf_first: u64,
    buf_count: u64,
    grow: usize,
    peek: FlpNote,
}

fn read_note<F: ReadAt + ?Sized>(
    src: &F, notes: &PatternNotes, s: &mut Stream,
) -> Result<Option<FlpNote>, DecodeError> {
    if s.next >= notes.len() {
        return Ok(None);
    }
    match notes {
        PatternNotes::Memory(v) => Ok(Some(v[s.next as usize])),
        PatternNotes::File { offset, records } => {
            if s.next < s.buf_first || s.next >= s.buf_first + s.buf_count {
                let want = (s.grow as u64).min(records - s.next) as usize;
                s.grow = (s.grow * 2).min(STREAM_BUF_MAX);
                s.buf.resize(want * NOTE, 0);
                let at = offset + s.next * NOTE as u64;
                read_exact_at(src, at, &mut s.buf).map_err(|e| DecodeError::from_io(e, at))?;
                s.buf_first = s.next;
                s.buf_count = want as u64;
            }
            let i = (s.next - s.buf_first) as usize * NOTE;
            let rec: &[u8; NOTE] = s.buf[i..i + NOTE].try_into().expect("24");
            Ok(Some(FlpNote::from_bytes(rec)))
        }
    }
}

/// Index of the first note at or after pattern tick `tick`.
fn lower_bound<F: ReadAt + ?Sized>(src: &F, notes: &PatternNotes, tick: u64) -> Result<u64, DecodeError> {
    match notes {
        PatternNotes::Memory(v) => Ok(v.partition_point(|n| u64::from(n.position) < tick) as u64),
        PatternNotes::File { offset, records } => {
            let (mut lo, mut hi) = (0u64, *records);
            let mut b = [0u8; 4];
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let at = offset + mid * NOTE as u64;
                read_exact_at(src, at, &mut b).map_err(|e| DecodeError::from_io(e, at))?;
                if u64::from(u32::from_le_bytes(b)) < tick {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            Ok(lo)
        }
    }
}

#[derive(Default)]
struct FlCounts {
    velocity_zero: u64,
    velocity_high: u64,
    color_high: u64,
    key_out: u64,
    fine_pitch: u64,
    pan: u64,
    mod_xy: u64,
    grouped: u64,
    flags: BTreeMap<u16, u64>,
    release: u64,
}

/// Imports an FL Studio project. `file` is read twice: once in order (events,
/// playlist, pattern locations) and once in place for the merge.
pub fn import_flp<F: ReadAt + ?Sized>(
    file: &F, file_len: u64, limits: &DecodeLimits, control: ForeignControl<'_>,
) -> Result<(PlumDocument, ForeignReport), DecodeError> {
    let started = Instant::now();
    let mut scan = FlScan::default();
    let reader = SeqReader { src: file, pos: 0, progress: control.progress };
    let summary = flp::decode(reader, limits, control.cancel, &mut scan)?;
    if let Some(e) = scan.error.take() {
        return Err(e);
    }
    let ppq = u32::from(summary.header.ppq);
    if ppq == 0 {
        return Err(DecodeError::new(
            DecodeErrorKind::Malformed,
            12,
            "The FL Studio project does not state its time base (PPQ).",
        ));
    }
    let keys = if scan.max_key > 127 { KeyRange::Extended256 } else { KeyRange::Standard };

    // Pattern note sources, by slot.
    let mut slot_of: BTreeMap<u16, usize> = BTreeMap::new();
    let mut sources: Vec<PatternNotes> = Vec::new();
    let mut in_memory_patterns = 0u32;
    for (&id, p) in &scan.patterns {
        if p.blobs.is_empty() {
            continue;
        }
        let src = if p.sorted && p.blobs.len() == 1 {
            PatternNotes::File { offset: p.blobs[0].0, records: p.blobs[0].1 }
        } else {
            in_memory_patterns += 1;
            let mut v: Vec<FlpNote> = Vec::new();
            v.try_reserve_exact(p.notes as usize).map_err(|_| store_error(NoteStoreError::OutOfMemory { bytes: 0 }))?;
            let mut rec = [0u8; NOTE];
            for &(offset, records) in &p.blobs {
                for k in 0..records {
                    let at = offset + k * NOTE as u64;
                    read_exact_at(file, at, &mut rec).map_err(|e| DecodeError::from_io(e, at))?;
                    v.push(FlpNote::from_bytes(&rec));
                }
            }
            v.sort_by_key(|n| n.position);
            PatternNotes::Memory(v)
        };
        slot_of.insert(id, sources.len());
        sources.push(src);
    }

    // Rack channels that play notes → tracks, in rack order.
    let rack_list: Vec<u16> = scan.racks.keys().copied().collect();
    let mut builders: Vec<NoteStoreBuilder> = rack_list.iter().map(|_| NoteStoreBuilder::new()).collect();
    // The MIDI channels each track's notes use (V112-FLP-AUT-01).
    let mut masks: Vec<u16> = vec![0; rack_list.len()];
    let track_of = |rack: u16| rack_list.binary_search(&rack).ok();

    // Playlist items in position order (file order breaks ties).
    let mut order: Vec<u32> = (0..scan.items.len() as u32).collect();
    let items_sorted = scan.items.windows(2).all(|w| w[0].position <= w[1].position);
    if !items_sorted {
        order.sort_by_key(|&i| scan.items[i as usize].position);
    }
    let mut channel_clips = 0u64;
    let mut missing_pattern_clips = 0u64;
    let mut inconsistent_trims = 0u64;
    let mut counts = FlCounts::default();
    let mut imported = 0u64;
    let mut streams: Vec<Option<Stream>> = Vec::new();
    let mut free: Vec<u32> = Vec::new();
    // (song start, item order, stream slot)
    let mut heap: BinaryHeap<Reverse<(u64, u32, u32)>> = BinaryHeap::new();
    let mut next_item = 0usize;
    let total_items = order.len().max(1) as u64;

    loop {
        // Activate every item that can contribute a note at or before the earliest queued start.
        while next_item < order.len() {
            let it = &scan.items[order[next_item] as usize];
            if let Some(Reverse((start, _, _))) = heap.peek()
                && u64::from(it.position) > *start
            {
                break;
            }
            let ord = next_item as u32;
            next_item += 1;
            if next_item & 0x3f == 0 {
                control.cancel.check(0)?;
                if let Some(p) = control.progress {
                    let half = file_len / 2;
                    p.store(half + (half as u128 * next_item as u128 / total_items as u128) as u64, Ordering::Relaxed);
                }
            }
            let Some(pat) = it.pattern() else {
                channel_clips += 1;
                continue;
            };
            let Some(&slot) = slot_of.get(&pat) else {
                missing_pattern_clips += 1;
                continue;
            };
            let from = u64::from(it.start_offset.max(0) as u32);
            let mut to = from + u64::from(it.length);
            if it.end_offset >= 0 {
                let e = u64::from(it.end_offset as u32);
                if it.start_offset < 0 || e != to {
                    inconsistent_trims += 1;
                    to = to.min(e);
                }
            } else if it.start_offset >= 0 {
                inconsistent_trims += 1;
            }
            let first = lower_bound(file, &sources[slot], from)?;
            let mut s = Stream {
                pattern: slot,
                next: first,
                shift: i64::from(it.position) - from as i64,
                window_end: to,
                buf: Vec::new(),
                buf_first: 0,
                buf_count: 0,
                grow: STREAM_BUF_MIN,
                peek: FlpNote::default(),
            };
            if let Some(n) = read_note(file, &sources[slot], &mut s)?
                && u64::from(n.position) < s.window_end
            {
                s.peek = n;
                let start = (i64::from(n.position) + s.shift) as u64;
                let id = match free.pop() {
                    Some(i) => {
                        streams[i as usize] = Some(s);
                        i
                    }
                    None => {
                        streams.push(Some(s));
                        (streams.len() - 1) as u32
                    }
                };
                heap.push(Reverse((start, ord, id)));
            }
        }
        let Some(Reverse((start, ord, id))) = heap.pop() else {
            if next_item >= order.len() {
                break;
            }
            continue;
        };
        let s = streams[id as usize].as_mut().expect("queued stream");
        let n = s.peek;
        // ---- emit
        if let Some(t) = track_of(n.rack_channel) {
            let key_ok = n.key <= 255 && (n.key <= 127 || keys == KeyRange::Extended256);
            if key_ok {
                let velocity = match n.velocity {
                    0 => {
                        counts.velocity_zero += 1;
                        1
                    }
                    128..=255 => {
                        counts.velocity_high += 1;
                        127
                    }
                    v => v,
                };
                if n.midi_channel > 15 {
                    counts.color_high += 1;
                }
                if n.release > 127 {
                    counts.release += 1;
                }
                if n.fine_pitch != 120 {
                    counts.fine_pitch += 1;
                }
                if n.pan != 64 {
                    counts.pan += 1;
                }
                if n.mod_x != 128 || n.mod_y != 128 {
                    counts.mod_xy += 1;
                }
                if n.group != 0 {
                    counts.grouped += 1;
                }
                *counts.flags.entry(n.flags).or_default() += 1;
                let attrs = NoteAttrs::new_wide(
                    n.key as u8,
                    velocity,
                    n.midi_channel & 15,
                    n.release.min(127),
                    NoteOffKind::NoteOff,
                )
                .map_err(|_| {
                    DecodeError::new(DecodeErrorKind::Malformed, 0, "A note has a value outside the MIDI range.")
                })?;
                masks[t] |= 1 << (n.midi_channel & 15);
                let b = &mut builders[t];
                let idx = b.push(start, attrs).map_err(store_error)?;
                b.set_duration(idx, u64::from(n.length)).map_err(store_error)?;
                imported += 1;
                if imported & 0xf_ffff == 0 {
                    control.cancel.check(0)?;
                }
            } else {
                counts.key_out += 1;
            }
        }
        // ---- advance
        s.next += 1;
        let slot = s.pattern;
        match read_note(file, &sources[slot], s)? {
            Some(nn) if u64::from(nn.position) < s.window_end => {
                s.peek = nn;
                heap.push(Reverse(((i64::from(nn.position) + s.shift) as u64, ord, id)));
            }
            _ => {
                streams[id as usize] = None;
                free.push(id);
            }
        }
    }

    // ---- V112-FLP-AUT-01: automation clips → controller and tempo events
    let mut auto = {
        let channels: BTreeMap<u16, flp_auto::Channel> = scan
            .channels
            .iter_mut()
            .map(|(&id, c)| {
                let track = track_of(id);
                (
                    id,
                    flp_auto::Channel {
                        kind: c.kind,
                        name: c.name.clone(),
                        plugin: c.plugin.clone(),
                        track,
                        midi_channels: track.map_or(0, |t| masks[t]),
                        midi_out: c.midi_out.take(),
                        points: c.points.take(),
                    },
                )
            })
            .collect();
        flp_auto::build(&flp_auto::Input {
            ppq,
            items: &scan.items,
            channels: &channels,
            links: &scan.auto_links,
            project_milli_bpm: summary.tempo_milli_bpm,
            odd_links: scan.odd_links,
            odd_points: scan.odd_points,
        })
    };
    control.cancel.check(0)?;
    let mut added = std::mem::take(&mut auto.per_track);

    // ---- tracks
    let mut tracks = Vec::with_capacity(builders.len().max(1));
    if builders.is_empty() {
        builders.push(NoteStoreBuilder::new());
    }
    let tempo = summary.tempo_milli_bpm.and_then(|m| micros_for_milli_bpm(u64::from(m)));
    // v1.2: FL Studio's project time signature is "beats per bar" (17) and "steps per beat" (18) — its beat is always
    // the PPQ's quarter note, so the meter is n/4 and the steps only set FL's step grid (DTYD: 4 beats, 8 steps; bars
    // on 4 × PPQ ticks, as its clips are placed).
    let meter = match scan.time_sig {
        (Some(n), _) if n > 0 => Some((n, 2u8)),
        _ => None,
    };
    for (slot, b) in builders.into_iter().enumerate() {
        let mut events = EventStore::new();
        let name = rack_list.get(slot).map(|rack| {
            let c = scan.channels.get(rack);
            c.and_then(|c| c.name.clone())
                .or_else(|| c.and_then(|c| c.plugin.clone()))
                .unwrap_or_else(|| format!("Channel {}", rack + 1))
        });
        if let Some(name) = &name {
            push_meta(&mut events, 0, meta::TRACK_NAME, name.as_bytes())?;
        }
        if slot == 0 {
            if let Some((micros, _)) = tempo {
                push_meta(&mut events, 0, meta::TEMPO, &tempo_payload(micros))?;
            }
            if let Some((n, pow)) = meter {
                push_meta(&mut events, 0, meta::TIME_SIGNATURE, &[n, pow, 24, 8])?;
            }
        }
        for (tick, e) in added.remove(&slot).unwrap_or_default() {
            match e {
                flp_auto::Added::Event(ev) => events.push(ev).map_err(|_| event_error())?,
                flp_auto::Added::Tempo(micros) => push_meta(&mut events, tick, meta::TEMPO, &tempo_payload(micros))?,
            }
        }
        tracks.push(Track::from_parts(TrackId(slot as u32), b.finish(&[]), events, None));
    }
    let imported_tracks = tracks.len() as u32;
    let mut doc = PlumDocument::from_parts(SmfFormat::Parallel, Division::ppqn(ppq), tracks, Vec::new());
    doc.project_mut().keys = keys;
    // V112-FLP-ARR-01: the patterns as linked Patterns (one stored content per pattern and channel, one clip per
    // playlist clip), proved equal to the flattened notes above before it replaces them.
    let flat_end = doc.duration_ticks();
    let link = link_fl_patterns(
        file,
        &doc,
        &FlLinkInput { scan: &scan, sources: &sources, slot_of: &slot_of, rack_list: &rack_list, keys },
        &control,
    )?;
    let (linked, link_failure) = match link {
        Ok((linked_doc, info)) => {
            doc = linked_doc;
            (Some(info), None)
        }
        Err(why) => (None, Some(why)),
    };
    // V112-AUT-CLIP-01: the automation clips as Automation Clips placed on
    // the Track List (after linking, on whichever document is kept).
    let autoclips = flp_auto::attach(&mut doc, &auto.autoclips);

    // ---- the audit
    let mut report = ForeignReport {
        format: SourceFormat::FlStudio,
        source_version: summary.version.clone(),
        ppq,
        source_tracks: u32::from(summary.header.channels),
        source_notes: summary.note_records,
        imported_tracks,
        imported_notes: imported,
        lines: Vec::new(),
        seconds: 0.0,
    };
    let pattern_clips = scan.items.len() as u64 - channel_clips - missing_pattern_clips;
    report.line(Fidelity::Exact, "Time base", fl_time_base(ppq));
    report.line(
        Fidelity::Exact,
        "Pattern notes",
        format!(
            "{} note records in {} patterns keep their key, length and position inside the pattern ({} PPQ).",
            group_digits(summary.note_records),
            sources.len(),
            ppq
        ),
    );
    match &linked {
        Some(info) => {
            report.line(
                Fidelity::Exact,
                "Playlist",
                format!(
                    "{} pattern clips became {} linked clips of {} patterns ({} stored pattern parts, {} notes stored once) on {} tracks, one per Channel Rack channel that plays notes; they play {} notes, checked note by note against the flattened playlist. Editing a pattern changes every clip of it (Edit → Make Pattern Unique separates one; Edit → Expand Patterns to Notes flattens).",
                    group_digits(pattern_clips),
                    group_digits(info.placements as u64),
                    group_digits(info.patterns as u64),
                    group_digits(info.contents as u64),
                    group_digits(info.stored_notes),
                    imported_tracks,
                    group_digits(imported)
                ),
            );
            if info.registered < info.patterns {
                report.line(
                    Fidelity::NotApplied,
                    "Patterns",
                    format!(
                        "{} patterns are linked clips but not in the Pattern Picker (its limit is {}).",
                        info.patterns - info.registered,
                        crate::editor::patterns::MAX_PATTERNS
                    ),
                );
            }
            if info.odd_windows > 0 {
                report.line(
                    Fidelity::Converted,
                    "Patterns",
                    format!(
                        "{} clips use a different window of their pattern than its other clips: they share its notes but are not listed as its instances.",
                        group_digits(info.odd_windows)
                    ),
                );
            }
            let end = doc.duration_ticks();
            if end != flat_end {
                report.line(
                    Fidelity::Converted,
                    "Song end",
                    format!(
                        "The song ends where the last playlist clip ends (tick {end}), not at the last note (tick {flat_end})."
                    ),
                );
            }
            report.line(
                Fidelity::NotApplied,
                "Playlist tracks",
                "Clips are on the track of their Channel Rack channel; FL Studio's playlist track rows are not kept.".to_owned(),
            );
        }
        None => report.line(
            Fidelity::Converted,
            "Playlist",
            format!(
                "{} pattern clips were flattened into {} notes on {} tracks, one per Channel Rack channel that plays notes. Patterns are not linked after the import{}: editing one copy does not change the others.",
                group_digits(pattern_clips),
                group_digits(imported),
                imported_tracks,
                match &link_failure {
                    Some(why) => format!(" ({why}; kept as plain notes)"),
                    None => String::new(),
                }
            ),
        ),
    }
    report.line(
        Fidelity::Assumed,
        "Clip windows",
        "A trimmed pattern clip plays the notes that start inside its window, at their full length.".to_owned(),
    );
    report.line(
        Fidelity::Assumed,
        "MIDI channels",
        "The note color (1–16) is used as the MIDI channel, so each color is a Subchannel.".to_owned(),
    );
    match (summary.tempo_milli_bpm, tempo) {
        (Some(m), Some((_, exact))) => report.line(
            if exact { Fidelity::Exact } else { Fidelity::Converted },
            "Tempo",
            format!(
                "{}.{:03} BPM at the start{}.",
                m / 1000,
                m % 1000,
                if exact { "" } else { ", rounded to MIDI's whole microseconds per quarter note" }
            ),
        ),
        _ => report.line(Fidelity::NotImported, "Tempo", "The project does not state a tempo.".to_owned()),
    }
    match (scan.time_sig, meter) {
        ((Some(n), steps), Some(_)) => report.line(
            Fidelity::Exact,
            "Time signature",
            match steps {
                Some(s) => format!(
                    "{n}/4 at the start (FL Studio: {n} beats per bar, {s} steps per beat; the steps set FL's step grid only)."
                ),
                None => format!("{n}/4 at the start (FL Studio: {n} beats per bar)."),
            },
        ),
        ((Some(n), _), None) => report.line(
            Fidelity::NotApplied,
            "Time signature",
            format!("{n} beats per bar cannot be written as a MIDI time signature."),
        ),
        _ => {}
    }
    if keys == KeyRange::Extended256 {
        report.line(
            Fidelity::Converted,
            "Keys",
            "The project has keys above 127, so it opens in 256-Key Mode.".to_owned(),
        );
    }
    if !items_sorted {
        report.line(
            Fidelity::Converted,
            "Playlist",
            "Playlist clips were not stored in time order; they were ordered by position.".to_owned(),
        );
    }
    if in_memory_patterns > 0 {
        report.line(
            Fidelity::Converted,
            "Note order",
            format!("{in_memory_patterns} patterns did not store their notes in time order; they were ordered by position (ties keep file order)."),
        );
    }
    for (n, text) in [
        (counts.velocity_zero, "notes with velocity 0 were given velocity 1 (MIDI has no velocity-0 note)"),
        (counts.velocity_high, "notes with velocity above 127 were given velocity 127"),
        (counts.color_high, "notes have a color above 16; the low four bits were used"),
        (counts.release, "notes have a release above 127; 127 was used"),
    ] {
        if n > 0 {
            report.line(Fidelity::Converted, "Notes", format!("{} {text}.", group_digits(n)));
        }
    }
    for (n, text) in [
        (counts.fine_pitch, "notes have a fine pitch"),
        (counts.pan, "notes have a pan"),
        (counts.mod_xy, "notes have Mod X / Mod Y values"),
        (counts.grouped, "notes belong to FL Studio note groups"),
    ] {
        if n > 0 {
            report.line(
                Fidelity::NotImported,
                "Note properties",
                format!("{} {text}; PlumSpirit notes do not hold it.", group_digits(n)),
            );
        }
    }
    let odd_flags: u64 = counts.flags.iter().filter(|(f, _)| **f != 0x4000 && **f != 0).map(|(_, n)| *n).sum();
    if odd_flags > 0 {
        report.line(
            Fidelity::NotImported,
            "Note properties",
            format!(
                "{} notes carry note flags (slide, portamento or others) that are not interpreted.",
                group_digits(odd_flags)
            ),
        );
    }
    if counts.key_out > 0 {
        report.line(
            Fidelity::NotImported,
            "Notes",
            format!("{} notes have a key above 255.", group_digits(counts.key_out)),
        );
    }
    if inconsistent_trims > 0 {
        report.line(
            Fidelity::Assumed,
            "Clip windows",
            format!("{inconsistent_trims} clips store a window that disagrees with their length; the shorter reading was used."),
        );
    }
    match &autoclips {
        Ok((events, _)) if !auto.autoclips.is_empty() => report.line(
            Fidelity::Exact,
            "Automation Clips",
            format!(
                "Their curves are stored as {} controller events, at the exact ticks where each value changes; a clip whose window starts inside its curve starts at the curve's value there.",
                group_digits(*events)
            ),
        ),
        Err(why) => report.line(
            Fidelity::NotImported,
            "Automation Clips",
            format!("The automation clips could not be placed: {why}"),
        ),
        _ => {}
    }
    for (f, subject, detail) in auto.lines {
        let fidelity = match f {
            0 => Fidelity::Exact,
            1 => Fidelity::Converted,
            2 => Fidelity::Assumed,
            _ => Fidelity::NotImported,
        };
        report.line(fidelity, subject, detail);
    }
    if channel_clips > 0 {
        // Channel clips by their channel's type (21: 4 audio clip, 5 automation clip — those are reported above).
        let (mut audio, mut other) = (0u64, 0u64);
        for it in scan.items.iter().filter(|i| i.pattern().is_none()) {
            match scan.channels.get(&it.item_index).and_then(|c| c.kind) {
                Some(5) => {}
                Some(4) => audio += 1,
                _ => other += 1,
            }
        }
        if audio > 0 {
            report.line(
                Fidelity::NotImported,
                "Playlist",
                format!("{} audio clips (PlumSpirit edits MIDI).", group_digits(audio)),
            );
        }
        if other > 0 {
            report.line(
                Fidelity::NotImported,
                "Playlist",
                format!("{} audio or automation clips.", group_digits(other)),
            );
        }
    }
    if missing_pattern_clips > 0 {
        report.line(
            Fidelity::NotImported,
            "Playlist",
            format!("{} clips place a pattern that has no notes.", group_digits(missing_pattern_clips)),
        );
    }
    if scan.orphan_blobs > 0 || summary.unrecognized_note_blobs > 0 {
        report.line(
            Fidelity::NotImported,
            "Pattern notes",
            format!(
                "{} note blocks could not be assigned to a pattern or have an unknown record size.",
                scan.orphan_blobs + summary.unrecognized_note_blobs
            ),
        );
    }
    if summary.unrecognized_playlist_blobs > 0 {
        report.line(Fidelity::NotImported, "Playlist", "A playlist block has an unknown item size.".to_owned());
    }
    let placed: std::collections::BTreeSet<u16> = scan.items.iter().filter_map(|i| i.pattern()).collect();
    let unplaced: Vec<String> = scan
        .patterns
        .iter()
        .filter(|(id, p)| !p.blobs.is_empty() && !placed.contains(id))
        .map(|(id, p)| p.name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| id.to_string()))
        .collect();
    if !unplaced.is_empty() {
        report.line(
            Fidelity::NotImported,
            "Patterns",
            format!(
                "{} patterns are not placed in the playlist, so their notes are not in the song: {}.",
                unplaced.len(),
                unplaced.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
            ),
        );
    }
    let silent = scan.channels.len() as u64 - rack_list.iter().filter(|r| scan.channels.contains_key(r)).count() as u64;
    if silent > 0 {
        report.line(
            Fidelity::NotImported,
            "Channel Rack",
            format!("{silent} channels play no notes and have no track."),
        );
    }
    let mut plugins: BTreeMap<String, u32> = scan.other_plugins.clone();
    for c in scan.channels.values() {
        if let Some(p) = &c.plugin {
            *plugins.entry(p.clone()).or_default() += 1;
        }
    }
    if !plugins.is_empty() {
        let list: Vec<String> =
            plugins.iter().take(12).map(|(n, c)| if *c > 1 { format!("{n} × {c}") } else { n.clone() }).collect();
        report.line(
            Fidelity::NotImported,
            "Instruments and effects",
            format!("Plugins, samples, mixer and their sound are not imported ({}). PlumSpirit plays the notes with its own SoundFont or MIDI output.", list.join(", ")),
        );
    }
    report.line(
        Fidelity::NotImported,
        "Other project data",
        "Markers and colors are not imported; automation clips are listed above.".to_owned(),
    );
    report.seconds = started.elapsed().as_secs_f64();
    if let Some(p) = control.progress {
        p.store(file_len, Ordering::Relaxed);
    }
    Ok((doc, report))
}

/// What the linking of FL Studio patterns needs from the scan.
struct FlLinkInput<'a> {
    scan: &'a FlScan,
    sources: &'a [PatternNotes],
    slot_of: &'a BTreeMap<u16, usize>,
    rack_list: &'a [u16],
    keys: KeyRange,
}

/// What the linked layout holds (for the report).
struct FlLinkInfo {
    patterns: usize,
    contents: usize,
    placements: usize,
    registered: usize,
    stored_notes: u64,
    /// Clips whose window differs from their pattern's usual one.
    odd_windows: u64,
}

/// A playlist clip's window in its pattern, `[from, to)` — exactly as the flattening merge reads it (a trim that
/// disagrees with the length: the shorter reading).
fn fl_window(it: &PlaylistItem) -> (u64, u64) {
    let from = u64::from(it.start_offset.max(0) as u32);
    let mut to = from + u64::from(it.length);
    if it.end_offset >= 0 {
        let e = u64::from(it.end_offset as u32);
        if it.start_offset < 0 || e != to {
            to = to.min(e);
        }
    }
    (from, to)
}

/// A pattern note as a PlumSpirit note (the flattening's mapping), or `None` for a key the project cannot hold.
fn fl_attrs(n: &FlpNote, keys: KeyRange) -> Option<NoteAttrs> {
    let key_ok = n.key <= 255 && (n.key <= 127 || keys == KeyRange::Extended256);
    if !key_ok {
        return None;
    }
    let velocity = match n.velocity {
        0 => 1,
        128..=255 => 127,
        v => v,
    };
    NoteAttrs::new_wide(n.key as u8, velocity, n.midi_channel & 15, n.release.min(127), NoteOffKind::NoteOff).ok()
}

/// Every note of a pattern source, in its order.
fn each_pattern_note<F: ReadAt + ?Sized>(
    file: &F, src: &PatternNotes, mut f: impl FnMut(&FlpNote),
) -> Result<(), DecodeError> {
    match src {
        PatternNotes::Memory(v) => v.iter().for_each(f),
        PatternNotes::File { offset, records } => {
            const BLOCK: u64 = 4096;
            let mut buf = vec![0u8; NOTE * BLOCK as usize];
            let mut k = 0u64;
            while k < *records {
                let n = (*records - k).min(BLOCK);
                let at = offset + k * NOTE as u64;
                let b = &mut buf[..n as usize * NOTE];
                read_exact_at(file, at, b).map_err(|e| DecodeError::from_io(e, at))?;
                for rec in b.chunks_exact(NOTE) {
                    let mut r = [0u8; NOTE];
                    r.copy_from_slice(rec);
                    f(&FlpNote::from_bytes(&r));
                }
                k += n;
            }
        }
    }
    Ok(())
}

/// V112-FLP-ARR-01: the FL Studio patterns and playlist as linked Patterns — one owned content per (pattern, Channel
/// Rack channel) with the pattern's notes once, one clip per playlist clip and channel (the clip's position and
/// window), each pattern in the Pattern library under its FL name. `Ok(Err(why))`: it cannot be built or does not play
/// exactly like `flat` (the flattened playlist) — the caller keeps `flat`.
fn link_fl_patterns<F: ReadAt + ?Sized>(
    file: &F, flat: &PlumDocument, input: &FlLinkInput<'_>, control: &ForeignControl<'_>,
) -> Result<Result<(PlumDocument, FlLinkInfo), String>, DecodeError> {
    use crate::editor::patterns::{self, MAX_PATTERNS, Pattern, PatternMember};
    use crate::model::note::SubchannelId;
    use crate::model::track::{Subchannel, SubchannelTable};
    use crate::model::{ClipId, ClipPlacement, ClipTable, ContentId, ContentRef, OwnedContent};
    let rack_index = |r: u16| input.rack_list.binary_search(&r).ok();
    // Only patterns a playlist clip plays (an unplaced pattern's notes are not in the song, as the report says).
    let placed: std::collections::BTreeSet<usize> = input
        .scan
        .items
        .iter()
        .filter(|it| {
            let (from, to) = fl_window(it);
            to > from
        })
        .filter_map(|it| it.pattern().and_then(|p| input.slot_of.get(&p)).copied())
        .collect();
    // Contents: (slot, track) → notes, in pattern order.
    let mut parts: BTreeMap<(usize, usize), NoteStoreBuilder> = BTreeMap::new();
    let mut stored = 0u64;
    for &slot in &placed {
        control.cancel.check(0)?;
        let mut err = None;
        each_pattern_note(file, &input.sources[slot], |n| {
            if err.is_some() {
                return;
            }
            let (Some(t), Some(attrs)) = (rack_index(n.rack_channel), fl_attrs(n, input.keys)) else {
                return;
            };
            let b = parts.entry((slot, t)).or_default();
            match b.push(u64::from(n.position), attrs).and_then(|i| b.set_duration(i, u64::from(n.length))) {
                Ok(()) => stored += 1,
                Err(e) => err = Some(e),
            }
        })?;
        if let Some(e) = err {
            return Ok(Err(format!("a pattern's notes cannot be stored ({e})")));
        }
    }
    if parts.len() >= crate::model::clip::MAX_CLIP_RECORDS {
        return Ok(Err("too many pattern parts".into()));
    }
    // Content ids in (slot, track) order; each track's channels.
    let mut content_of: BTreeMap<(usize, usize), ContentId> = BTreeMap::new();
    let mut contents: Vec<OwnedContent> = Vec::with_capacity(parts.len());
    let mut channels = vec![0u16; input.rack_list.len()];
    for (k, ((slot, t), b)) in parts.into_iter().enumerate() {
        let id = ContentId(k as u32 + 1);
        let mut c = OwnedContent::new(id);
        c.notes = b.finish(&[]);
        channels[t] |= c.notes.channels_used();
        let pid = input.slot_of.iter().find(|(_, s)| **s == slot).map_or(0, |(p, _)| *p);
        let pname = input
            .scan
            .patterns
            .get(&pid)
            .and_then(|p| p.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("Pattern {pid}"));
        let tname = flat.track(t).map_or_else(String::new, |tr| tr.display_name(t));
        c.name = Some(format!("{pname} · {tname}").chars().take(crate::model::clip::MAX_CLIP_NAME_CHARS).collect());
        content_of.insert((slot, t), id);
        contents.push(c);
    }
    // Each track's subchannels from the channels its parts use (as a
    // flattened track infers them); the parts' notes are assigned to them.
    let mut tables: Vec<SubchannelTable> = Vec::with_capacity(channels.len());
    for (t, &used) in channels.iter().enumerate() {
        let list: Vec<u8> = (0..16u8).filter(|c| used & (1 << c) != 0).collect();
        if list.len() <= 1 {
            let ch = list.first().copied().unwrap_or_else(|| flat.track(t).map_or(0, |tr| tr.props().default_channel));
            tables.push(SubchannelTable::single(ch));
            continue;
        }
        let mut map = [0u32; 16];
        let mut entries = Vec::with_capacity(list.len());
        for (i, &ch) in list.iter().enumerate() {
            map[usize::from(ch)] = i as u32;
            let mut sc = Subchannel::new(SubchannelId(i as u32), ch);
            sc.name = Some(format!("Ch {}", u16::from(ch) + 1));
            entries.push(sc);
        }
        for ((_, ct), id) in &content_of {
            if *ct == t
                && let Some(c) = contents.iter_mut().find(|c| c.id == *id)
            {
                c.notes.assign_subs_by_channel(&map);
            }
        }
        match SubchannelTable::from_entries(entries) {
            Ok(table) => tables.push(table),
            Err(e) => return Ok(Err(e)),
        }
    }
    // Clips: one per playlist clip and part, in position order.
    let mut order: Vec<usize> = (0..input.scan.items.len()).collect();
    order.sort_by_key(|&i| input.scan.items[i].position);
    let mut placements: Vec<ClipPlacement> = Vec::new();
    let mut windows: BTreeMap<usize, BTreeMap<(u64, u64), u64>> = BTreeMap::new();
    let mut clip_windows: Vec<(usize, u64, u64, u64)> = Vec::new();
    for (k, &i) in order.iter().enumerate() {
        if k & 0xfff == 0 {
            control.cancel.check(0)?;
        }
        let it = &input.scan.items[i];
        let Some(&slot) = it.pattern().and_then(|p| input.slot_of.get(&p)) else {
            continue;
        };
        let (from, to) = fl_window(it);
        if to <= from {
            continue;
        }
        *windows.entry(slot).or_default().entry((from, to - from)).or_default() += 1;
        clip_windows.push((slot, u64::from(it.position), from, to - from));
        for (&(s, t), &cid) in content_of.range((slot, 0)..=(slot, usize::MAX)) {
            debug_assert_eq!(s, slot);
            if placements.len() >= crate::model::clip::MAX_CLIP_RECORDS {
                return Ok(Err("too many playlist clips".into()));
            }
            placements.push(ClipPlacement {
                id: ClipId::Placed(placements.len() as u32 + 1),
                track: TrackId(t as u32),
                content: ContentRef::Owned(cid),
                start: u64::from(it.position),
                offset: from,
                length: Some(to - from),
                muted: false,
                name: None,
                color: None,
                looping: None,
                layer: None,
                revision: 0,
            });
        }
    }
    // The document: the flattened one (its Conductor, tracks and events) with no notes of the tracks' own.
    let mut doc = flat.clone();
    for (t, table) in tables.into_iter().enumerate() {
        if let Some(tr) = doc.track_mut(t) {
            tr.notes = NoteStore::new();
            tr.set_subchannels(table);
        }
    }
    let n_contents = contents.len();
    let n_placements = placements.len();
    let table =
        match ClipTable::from_parts(contents, placements, Vec::new(), n_placements as u32 + 1, n_contents as u32 + 1) {
            Ok(t) => t,
            Err(e) => return Ok(Err(e)),
        };
    *doc.clips_mut() = table;
    if let Err(e) = doc.validate_clips() {
        return Ok(Err(format!("{e:?}")));
    }
    // The Pattern library: each FL pattern with its parts as members, at its
    // most used window (ties: the earliest clip's).
    let mut lib = patterns::library(&doc);
    let mut registered = 0usize;
    let mut odd = 0u64;
    let mut slots: Vec<(u16, usize)> =
        input.slot_of.iter().filter(|(_, s)| placed.contains(s)).map(|(p, s)| (*p, *s)).collect();
    slots.sort_unstable();
    for (pid, slot) in slots {
        let members: Vec<(usize, ContentId)> =
            content_of.range((slot, 0)..=(slot, usize::MAX)).map(|(&(_, t), &c)| (t, c)).collect();
        if members.is_empty() {
            continue;
        }
        let first_window = clip_windows.iter().find(|w| w.0 == slot).map(|w| (w.2, w.3));
        let (offset, length) = match windows.get(&slot) {
            Some(ws) => {
                let best = ws.values().copied().max().unwrap_or(0);
                let pick = first_window
                    .filter(|w| ws.get(w) == Some(&best))
                    .or_else(|| ws.iter().find(|(_, n)| **n == best).map(|(w, _)| *w))
                    .unwrap_or((0, 1));
                odd += ws.iter().filter(|(w, _)| **w != pick).map(|(_, n)| *n).sum::<u64>();
                pick
            }
            None => {
                // Not placed: its whole extent from tick 0.
                let end = members
                    .iter()
                    .filter_map(|(_, c)| doc.clips().content(*c))
                    .filter_map(|c| c.notes.max_end())
                    .max()
                    .unwrap_or(1);
                (0, end.max(1))
            }
        };
        if lib.patterns.len() >= MAX_PATTERNS {
            continue;
        }
        let name = input
            .scan
            .patterns
            .get(&pid)
            .and_then(|p| p.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("Pattern {pid}"));
        let id = lib.next.max(1);
        lib.next = id + 1;
        lib.patterns.push(Pattern {
            id,
            name,
            color: None,
            members: members
                .iter()
                .map(|&(t, c)| PatternMember { track: TrackId(t as u32), content: c, at: 0, offset, length })
                .collect(),
        });
        registered += 1;
    }
    let n_patterns = placed.len();
    if !lib.patterns.is_empty() {
        match patterns::with_library(&doc.project().metadata, &lib) {
            Ok(m) => doc.project_mut().metadata = m,
            Err(e) => return Ok(Err(e.0)),
        }
    }
    // The proof: every track plays exactly the flattened notes and events.
    control.cancel.check(0)?;
    if let Err(e) = crate::editor::patronize::verify_notes(flat, &doc) {
        return Ok(Err(format!("the linked layout differs from the playlist: {e}")));
    }
    Ok(Ok((
        doc,
        FlLinkInfo {
            patterns: n_patterns,
            contents: n_contents,
            placements: n_placements,
            registered,
            stored_notes: stored,
            odd_windows: odd,
        },
    )))
}

/// The PPQ values FL Studio's own Project General Settings offer.
pub const FL_STANDARD_PPQ: [u32; 11] = [24, 48, 72, 96, 120, 144, 168, 192, 384, 768, 960];

/// v1.2 (Savrien: the "PPQ mod" saved in the FLP): the report line for the project header's PPQ. A modified header
/// (1920, 2048, 4096, 65535 …) is read as stated: FL Studio places bars, notes and clips in it.
pub fn fl_time_base(ppq: u32) -> String {
    if FL_STANDARD_PPQ.contains(&ppq) {
        format!("{ppq} PPQ, from the project header.")
    } else {
        format!(
            "{} PPQ, from a modified project header (FL Studio's own setting offers 24–960): positions and lengths are read in it, so bars, beats and the tempo play as in FL Studio.",
            group_digits(u64::from(ppq))
        )
    }
}

/// Imports the foreign project at `path`, recognised by its content.
/// `Ok(None)`: the file is not a supported foreign project.
pub fn import_path(
    path: &Path, limits: &DecodeLimits, control: ForeignControl<'_>,
) -> Result<Option<(PlumDocument, ForeignReport)>, DecodeError> {
    let io_err = |e| DecodeError::from_io(e, 0);
    let mut file = std::fs::File::open(path).map_err(io_err)?;
    let len = file.metadata().map_err(io_err)?.len();
    let mut head = [0u8; 22];
    let mut got = 0;
    while got < head.len() {
        match file.read(&mut head[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(io_err(e)),
        }
    }
    if spiderweb_named(path, &head[..got]) {
        let mut all = Vec::with_capacity(len.min(1 << 30) as usize);
        all.extend_from_slice(&head[..got]);
        file.read_to_end(&mut all).map_err(io_err)?;
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        return super::spwb::import_spwb(&all, &name, control).map(Some);
    }
    match super::detect(&head[..got]) {
        Some(SourceFormat::Domino) => {
            let file = std::fs::File::open(path).map_err(io_err)?;
            import_dms(std::io::BufReader::with_capacity(1 << 16, file), limits, control).map(Some)
        }
        Some(SourceFormat::FlStudio) => import_flp(&file, len, limits, control).map(Some),
        // (by content alone gzip / JSON is never a Spiderweb project)
        Some(SourceFormat::Spiderweb) | None => Ok(None),
    }
}

/// v1.4 (parity S42): a Spiderweb project — a `.spwb` file packed with gzip (or plain), or a `.json` file whose text
/// starts like an object. Unlike the other formats the name is consulted: gzip alone is also a `.gz` archive.
fn spiderweb_named(path: &Path, head: &[u8]) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let text = head.strip_prefix(b"\xef\xbb\xbf").unwrap_or(head);
    let object = text.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'{');
    (ext == "spwb" && (head.starts_with(&[0x1f, 0x8b]) || object)) || (ext == "json" && object)
}

/// The format of the file at `path`, by content.
pub fn detect_path(path: &Path) -> Option<SourceFormat> {
    let mut head = [0u8; 22];
    let mut f = std::fs::File::open(path).ok()?;
    let mut got = 0;
    while got < head.len() {
        match f.read(&mut head[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(_) => return None,
        }
    }
    if spiderweb_named(path, &head[..got]) {
        return Some(SourceFormat::Spiderweb);
    }
    super::detect(&head[..got])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::note_store::NoteView;

    fn chunk(out: &mut Vec<u8>, id: u16, payload: &[u8]) {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
    }

    fn dms_note(pos: u32, key: u8, vel: u8, gate: u32) -> Vec<u8> {
        let mut e = Vec::new();
        chunk(&mut e, 1001, &pos.to_le_bytes());
        chunk(&mut e, 2001, &[key]);
        chunk(&mut e, 2002, &[vel]);
        chunk(&mut e, 2003, &gate.to_le_bytes());
        e
    }

    fn dms_tempo(pos: u32, bpm: f32) -> Vec<u8> {
        let mut v = vec![0u8, 0, 4, 0, 0, 0];
        v.extend_from_slice(&bpm.to_le_bytes());
        let mut e = Vec::new();
        chunk(&mut e, 1001, &pos.to_le_bytes());
        chunk(&mut e, 2001, &v);
        e
    }

    /// (name, channel, enabled, events as (kind, payload))
    fn dms_file(ppq: u16, tracks: &[(&str, u8, u8, Vec<(u16, Vec<u8>)>)]) -> Vec<u8> {
        let mut body = Vec::new();
        chunk(&mut body, 1002, &ppq.to_le_bytes());
        for (name, channel, enabled, events) in tracks {
            let mut t = Vec::new();
            chunk(&mut t, 1001, &[*channel]);
            chunk(&mut t, 1002, name.as_bytes());
            chunk(&mut t, 1015, &[*enabled]);
            for (kind, payload) in events {
                chunk(&mut t, *kind, payload);
            }
            chunk(&mut body, 1003, &t);
        }
        let mut f = dms::MAGIC.to_vec();
        f.extend_from_slice(&(body.len() as u32).to_le_bytes());
        f.extend_from_slice(&crate::codec::zlib_compress(&body));
        f
    }

    /// The notes a track plays (its own and its clips'), as the song plays them — in time order, simultaneous notes by
    /// their values (a linked layout does not store an order between clips).
    fn notes_of(doc: &PlumDocument, track: usize) -> Vec<(u64, u64, u8, u8, u8)> {
        use crate::model::placed::{PlacedLane, PlacedNotes};
        let lanes: Vec<PlacedLane> =
            doc.placed_contents(track).iter().filter(|pc| !pc.placement.muted).map(PlacedLane::of).collect();
        let mut v: Vec<(u64, u64, u8, u8, u8)> = PlacedNotes::new(&lanes)
            .map(|n| (n.start_tick, n.duration_ticks, n.attrs.pitch(), n.attrs.velocity(), n.attrs.channel()))
            .collect();
        v.sort_unstable();
        v
    }

    /// The track's own notes (DMS imports: no clips).
    fn own_notes_of(doc: &PlumDocument, track: usize) -> Vec<(u64, u64, u8, u8, u8)> {
        doc.tracks()[track]
            .notes
            .iter()
            .map(|n: NoteView| (n.start_tick, n.duration_ticks, n.attrs.pitch(), n.attrs.velocity(), n.attrs.channel()))
            .collect()
    }

    #[test]
    fn a_domino_project_becomes_tracks_notes_and_a_conductor_tempo_map() {
        let f = dms_file(
            192,
            &[
                (
                    "Conductor",
                    0,
                    1,
                    vec![
                        (2008, dms_tempo(0, 120.0)),
                        (2008, dms_tempo(768, 150.0)),
                        (2009, {
                            let mut e = Vec::new();
                            chunk(&mut e, 1001, &1536u32.to_le_bytes());
                            e
                        }),
                    ],
                ),
                (
                    "Lead",
                    3,
                    1,
                    vec![
                        (2001, dms_note(0, 60, 100, 96)),
                        (2001, dms_note(0, 60, 100, 96)),
                        (2001, dms_note(96, 127, 1, 0)),
                    ],
                ),
                (
                    "Bass",
                    15,
                    0,
                    // stored out of order, with a velocity-0 note
                    vec![
                        (2001, dms_note(400, 30, 0, 10)),
                        (2001, dms_note(100, 31, 5, 20)),
                        (2002, dms_note(48, 1, 1, 1)),
                    ],
                ),
            ],
        );
        let (doc, r) = import_dms(&f[..], &DecodeLimits::default(), ForeignControl::default()).unwrap();
        assert_eq!(doc.tracks().len(), 2, "the Conductor is not a track");
        assert_eq!(doc.tracks()[0].name(), Some("Lead"));
        assert_eq!(doc.tracks()[1].name(), Some("Bass"));
        assert_eq!(own_notes_of(&doc, 0), vec![(0, 96, 60, 100, 3), (0, 96, 60, 100, 3), (96, 0, 127, 1, 3)]);
        assert_eq!(own_notes_of(&doc, 1), vec![(100, 20, 31, 5, 15), (400, 10, 30, 1, 15)]);
        let tempo = doc.conductor().tempo_points();
        assert_eq!(tempo.len(), 2);
        assert_eq!(tempo[1].tick, 768);
        assert!((doc.conductor().tempo_points()[0].bpm_f64() - 120.0).abs() < 1e-9);
        assert_eq!((r.source_tracks, r.imported_tracks, r.source_notes, r.imported_notes), (3, 2, 5, 5));
        let text = r.to_text();
        for needle in [
            "Track flag 1015",
            "1 × event 2002 (program change)",
            "velocity 0 were given velocity 1",
            "not stored in time order on tracks 3",
            "Conductor track became PlumSpirit's Conductor",
        ] {
            assert!(text.contains(needle), "report lacks {needle:?}:\n{text}");
        }
        assert!(r.headline().starts_with("Imported 5 notes on 2 tracks from a Domino project."));
    }

    fn fl_note(pos: u32, rack: u16, key: u16, len: u32, vel: u8, color: u8) -> FlpNote {
        FlpNote {
            position: pos,
            flags: 0x4000,
            rack_channel: rack,
            length: len,
            key,
            fine_pitch: 120,
            pan: 64,
            velocity: vel,
            midi_channel: color,
            mod_x: 128,
            mod_y: 128,
            ..FlpNote::default()
        }
    }

    fn fl_item(position: u32, pattern: u16, length: u32, start: i32, end: i32) -> PlaylistItem {
        PlaylistItem {
            position,
            pattern_base: 20480,
            item_index: 20480 + pattern,
            length,
            track_rvidx: 198,
            unknown1: 120,
            flags: 64,
            unknown2: 0x8080_8080,
            start_offset: start,
            end_offset: end,
            ..PlaylistItem::default()
        }
    }

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().chain([0]).flat_map(|u| u.to_le_bytes()).collect()
    }

    fn fl_file(patterns: &[(u16, Vec<FlpNote>)], items: &[PlaylistItem]) -> Vec<u8> {
        let mut ev: Vec<(u8, Vec<u8>)> = vec![
            (flp::EV_VERSION, b"12.3.0.72\0".to_vec()),
            (flp::EV_TIMESIG_NUM, vec![3]),
            (flp::EV_TIMESIG_BEAT, vec![4]),
            (flp::EV_TEMPO, 320_000u32.to_le_bytes().to_vec()),
        ];
        for (id, notes) in patterns {
            ev.push((flp::EV_PATTERN_NEW, id.to_le_bytes().to_vec()));
            ev.push((flp::EV_PATTERN_NOTES, notes.iter().flat_map(|n| n.to_bytes()).collect()));
        }
        for (c, name) in [(0u16, None), (1, Some("Piano")), (2, None)] {
            ev.push((flp::EV_CHANNEL_NEW, c.to_le_bytes().to_vec()));
            ev.push((flp::EV_CHANNEL_TYPE, vec![2]));
            ev.push((flp::EV_PLUGIN_NAME, utf16("MIDI Out")));
            if let Some(n) = name {
                ev.push((flp::EV_CHANNEL_NAME, utf16(n)));
            }
        }
        ev.push((flp::EV_PLAYLIST, items.iter().flat_map(|i| i.to_bytes()).collect()));
        flp::write_events(96, 3, &ev)
    }

    /// v1.2 (Savrien, DTYD and the GM Blacking Pack): FL Studio's time signature is beats per bar and steps per beat,
    /// and a modified header PPQ is the time base FL Studio places everything in.
    #[test]
    fn fl_steps_per_beat_and_a_modified_header_ppq_keep_fl_studios_timing() {
        for ppq in [960u16, 1920, 2048, 4096, 65535] {
            let q = u32::from(ppq);
            let mut ev: Vec<(u8, Vec<u8>)> = vec![
                (flp::EV_VERSION, b"20.8.4.2576\0".to_vec()),
                (flp::EV_TIMESIG_NUM, vec![4]),
                (flp::EV_TIMESIG_BEAT, vec![8]),
                (flp::EV_TEMPO, 310_000u32.to_le_bytes().to_vec()),
                (flp::EV_PATTERN_NEW, 1u16.to_le_bytes().to_vec()),
                (
                    flp::EV_PATTERN_NOTES,
                    [fl_note(0, 1, 60, q, 100, 0), fl_note(4 * q, 1, 62, q, 100, 0)]
                        .iter()
                        .flat_map(|n| n.to_bytes())
                        .collect(),
                ),
            ];
            for c in [0u16, 1] {
                ev.push((flp::EV_CHANNEL_NEW, c.to_le_bytes().to_vec()));
                ev.push((flp::EV_CHANNEL_TYPE, vec![2]));
                ev.push((flp::EV_PLUGIN_NAME, utf16("MIDI Out")));
            }
            ev.push((flp::EV_PLAYLIST, fl_item(8 * q, 1, 8 * q, -1, -1).to_bytes().to_vec()));
            let f = flp::write_events(ppq, 3, &ev);
            let (doc, r) =
                import_flp(&f[..], f.len() as u64, &DecodeLimits::default(), ForeignControl::default()).unwrap();
            assert_eq!(doc.division(), Division::ppqn(q), "{ppq}");
            // 4 beats per bar of the PPQ's quarter notes: 4/4, not 4/8.
            assert_eq!(doc.conductor().meter_events(), vec![(0, 4, 2)], "{ppq}");
            // The clip at bar 3 (8 quarters) starts at 8 × PPQ ticks, and
            // its second note one bar (4 quarters) later.
            let mut starts: Vec<u64> = Vec::new();
            for i in 0..doc.track_count() {
                for pc in doc.placed_contents(i) {
                    for n in pc.notes.iter() {
                        starts.push(pc.placement.start + n.start_tick - pc.window().0);
                    }
                }
            }
            starts.sort_unstable();
            assert_eq!(starts, vec![8 * u64::from(q), 12 * u64::from(q)], "{ppq}");
            // 310 BPM: one quarter is 60 / 310 s at every PPQ.
            let tm = crate::model::tempo::TempoMap::for_document(&doc, 48_000);
            let sec = tm.seconds_at_tick(u64::from(q) * 310);
            assert!((sec - 60.0).abs() < 1e-3, "{ppq}: {sec}");
            let text = r.lines.iter().map(|l| format!("{}: {}", l.subject, l.detail)).collect::<Vec<_>>().join("\n");
            assert!(text.contains("4/4 at the start (FL Studio: 4 beats per bar, 8 steps per beat"), "{text}");
            if ppq == 960 {
                assert!(text.contains("Time base: 960 PPQ, from the project header."), "{text}");
            } else {
                assert!(text.contains("from a modified project header"), "{text}");
            }
        }
    }

    #[test]
    fn an_fl_studio_playlist_is_flattened_in_song_order_with_trims_and_repeats() {
        // pattern 1: rack 1 and rack 2 notes; pattern 2: one rack-1 note.
        let p1 = vec![
            fl_note(0, 1, 60, 48, 100, 0),
            fl_note(0, 2, 40, 500, 0, 5),
            fl_note(96, 1, 62, 10, 200, 15),
            fl_note(192, 1, 64, 10, 90, 1),
        ];
        let p2 = vec![fl_note(10, 1, 72, 5, 1, 2)];
        let items = [
            fl_item(0, 1, 288, -1, -1),    // whole pattern at 0
            fl_item(50, 2, 96, 0, 96),     // pattern 2 at 50 → note at 60
            fl_item(1000, 1, 96, 96, 192), // window [96,192): only the note at 96 → 1000
            fl_item(1000, 2, 96, 0, 96),   // → 1010
            fl_item(2000, 1, 96, 0, 96),   // window [0,96): notes at 0 on both racks
        ];
        let f = fl_file(&[(1, p1), (2, p2)], &items);
        let (doc, r) = import_flp(&f[..], f.len() as u64, &DecodeLimits::default(), ForeignControl::default()).unwrap();
        assert_eq!(doc.tracks().len(), 2);
        assert_eq!(doc.tracks()[0].name(), Some("Piano"));
        assert_eq!(doc.tracks()[1].name(), Some("MIDI Out"));
        assert_eq!(
            notes_of(&doc, 0),
            vec![
                (0, 48, 60, 100, 0),
                (60, 5, 72, 1, 2),
                (96, 10, 62, 127, 15),
                (192, 10, 64, 90, 1),
                (1000, 10, 62, 127, 15),
                (1010, 5, 72, 1, 2),
                (2000, 48, 60, 100, 0),
            ]
        );
        // the long note keeps its full length past the clip window
        assert_eq!(notes_of(&doc, 1), vec![(0, 500, 40, 1, 5), (2000, 500, 40, 1, 5)]);
        assert!((doc.conductor().tempo_points()[0].bpm_f64() - 320.0).abs() < 1e-9);
        assert_eq!(doc.conductor().meter_events(), vec![(0, 3, 2)]);
        assert_eq!((r.source_notes, r.imported_notes, r.imported_tracks), (5, 9, 2));
        // V112-FLP-ARR-01: linked — pattern 1 is stored once per channel
        // (2 parts), pattern 2 once; 5 clips → 8 placements; no own notes.
        assert!(doc.tracks().iter().all(|t| t.notes.is_empty()), "{}", r.to_text());
        assert_eq!(doc.clips().contents().len(), 3);
        let placed = doc.clips().explicit_placements();
        assert_eq!(placed.len(), 8);
        let lib = crate::editor::patterns::library(&doc);
        assert_eq!(lib.patterns.len(), 2);
        assert_eq!(lib.patterns[0].members.len(), 2, "pattern 1 has two channels");
        // Its usual window is the whole pattern... no: windows [0,288),
        // [96,192), [0,96) once each → the first clip's: [0,288).
        assert_eq!((lib.patterns[0].members[0].offset, lib.patterns[0].members[0].length), (0, 288));
        assert_eq!(crate::editor::patterns::instances(&doc, &lib.patterns[0]), vec![0]);
        // Pattern 2: both clips use [0,96) → two instances at 50 and 1000.
        assert_eq!(crate::editor::patterns::instances(&doc, &lib.patterns[1]), vec![50, 1000]);
        // Linked: one content plays at every clip of the pattern.
        let c = lib.patterns[1].members[0].content;
        assert_eq!(doc.clips().placements_of(crate::model::ContentRef::Owned(c)).len(), 2);
        // Expand Patterns to Notes gives the flattened notes back.
        let (op, _) = crate::editor::patronize::expand(&doc, None).unwrap();
        let mut flat = doc.clone();
        let mut h = crate::history::History::default();
        h.apply(&mut flat, op.unwrap()).unwrap();
        assert_eq!(own_notes_of(&flat, 1), vec![(0, 500, 40, 1, 5), (2000, 500, 40, 1, 5)]);
        assert_eq!(notes_of(&flat, 0), notes_of(&doc, 0));
        let text = r.to_text();
        for needle in [
            "5 pattern clips became 8 linked clips of 2 patterns (3 stored pattern parts, 5 notes stored once) on 2 tracks",
            "2 notes with velocity 0 were given velocity 1",
            "2 notes with velocity above 127 were given velocity 127",
            "1 channels play no notes",
            "MIDI Out × 3",
            "320.000 BPM",
            "3/4 at the start",
        ] {
            assert!(text.contains(needle), "report lacks {needle:?}:\n{text}");
        }
    }

    #[test]
    fn unsorted_patterns_channel_clips_and_wide_keys_are_handled_and_reported() {
        // not in time order → held in memory and ordered; key 130 → 256-Key Mode
        let p1 = vec![fl_note(50, 0, 130, 4, 64, 0), fl_note(10, 0, 20, 4, 64, 0), fl_note(10, 0, 21, 4, 64, 0)];
        let mut clip = fl_item(0, 0, 96, -1, -1);
        clip.item_index = 7; // a channel (audio / automation) clip
        let f = fl_file(&[(1, p1), (9, vec![fl_note(0, 0, 1, 1, 1, 0)])], &[fl_item(5, 1, 96, -1, -1), clip]);
        let (doc, r) = import_flp(&f[..], f.len() as u64, &DecodeLimits::default(), ForeignControl::default()).unwrap();
        assert_eq!(doc.project().keys, KeyRange::Extended256);
        assert_eq!(notes_of(&doc, 0), vec![(15, 4, 20, 64, 0), (15, 4, 21, 64, 0), (55, 4, 130, 64, 0)]);
        let text = r.to_text();
        for needle in [
            "256-Key Mode",
            "1 patterns did not store their notes in time order",
            "1 audio or automation clips",
            "1 patterns are not placed in the playlist",
        ] {
            assert!(text.contains(needle), "report lacks {needle:?}:\n{text}");
        }
    }

    /// V112-FLP-AUT-01: automation clips without a link are named and counted, never guessed onto a controller; audio
    /// clips are counted apart.
    #[test]
    fn automation_and_audio_clips_are_reported_by_their_channel_type() {
        let mut ev: Vec<(u8, Vec<u8>)> = vec![
            (flp::EV_VERSION, b"20.8.0.2115\0".to_vec()),
            (flp::EV_PATTERN_NEW, 1u16.to_le_bytes().to_vec()),
            (flp::EV_PATTERN_NOTES, [fl_note(0, 0, 60, 96, 100, 0)].iter().flat_map(|n| n.to_bytes()).collect()),
        ];
        for (c, kind, name) in [(0u16, 2u8, "Piano"), (1, 5, "Volume ramp"), (2, 4, "Vocals")] {
            ev.push((flp::EV_CHANNEL_NEW, c.to_le_bytes().to_vec()));
            ev.push((flp::EV_CHANNEL_TYPE, vec![kind]));
            ev.push((flp::EV_CHANNEL_NAME, utf16(name)));
        }
        let mut auto1 = fl_item(0, 0, 96, -1, -1);
        auto1.item_index = 1;
        let mut auto2 = fl_item(96, 0, 96, -1, -1);
        auto2.item_index = 1;
        let mut audio = fl_item(0, 0, 96, -1, -1);
        audio.item_index = 2;
        let items = [fl_item(0, 1, 96, -1, -1), auto1, auto2, audio];
        ev.push((flp::EV_PLAYLIST, items.iter().flat_map(|i| i.to_bytes()).collect()));
        let f = flp::write_events(96, 3, &ev);
        let (doc, r) = import_flp(&f[..], f.len() as u64, &DecodeLimits::default(), ForeignControl::default()).unwrap();
        let text = r.to_text();
        assert!(text.contains("2 automation clips (Volume ramp × 2) are linked to no parameter"), "{text}");
        assert!(text.contains("1 audio clips"), "{text}");
        // Nothing invented: no controller events on any track.
        for t in doc.tracks() {
            assert!(
                t.events.events().iter().all(|e| !matches!(e.kind, crate::model::events::RawKind::Channel { .. })),
                "no CC was made up"
            );
        }
        assert_eq!(notes_of(&doc, 0), vec![(0, 96, 60, 100, 0)]);
    }

    /// V112-FLP-AUT-01: automation clips become controller and tempo events — channel volume → CC 7, channel pitch →
    /// Pitch Bend, an active MIDI Out control → its CC — on the MIDI channels the target's notes use; everything
    /// without a MIDI equivalent is reported, not guessed.
    #[test]
    fn fl_automation_clips_become_controller_and_tempo_events() {
        use super::flp_auto::{self, Control, Link, MidiOut, points_bytes};
        use crate::editor::controllers::ControllerKind;
        let v = |bpm: f64| (bpm - 60.0) / 462.0;
        let mut ev: Vec<(u8, Vec<u8>)> =
            vec![(flp::EV_VERSION, b"12.3.0.72\0".to_vec()), (flp::EV_TEMPO, 140_000u32.to_le_bytes().to_vec())];
        for (source, param, target) in [
            (3u16, 0u16, 0u16),
            (4, 4, 0),
            (5, 0x8001, 0),
            (5, 0x8002, 0),
            (6, 5, flp_auto::PROJECT),
            (7, 2, flp_auto::PROJECT),
            (3, 0, 1),
        ] {
            ev.push((flp_auto::EV_AUTOMATION_LINK, Link { source, param, target }.to_bytes()));
        }
        ev.push((flp::EV_PATTERN_NEW, 1u16.to_le_bytes().to_vec()));
        ev.push((
            flp::EV_PATTERN_NOTES,
            [fl_note(0, 0, 60, 96, 100, 0), fl_note(96, 0, 64, 96, 100, 2)].iter().flat_map(|n| n.to_bytes()).collect(),
        ));
        let state = MidiOut {
            channel: 0,
            controls: vec![
                Control {
                    index: 0,
                    controller: 74,
                    active: true,
                    kind: 0,
                    min: 0,
                    max: 127,
                    name: "VCF".into(),
                    short: String::new(),
                },
                Control {
                    index: 1,
                    controller: 1,
                    active: false,
                    kind: 0,
                    min: 0,
                    max: 127,
                    name: "Modulation wheel".into(),
                    short: "Mod".into(),
                },
            ],
        };
        let curves = [
            (3u16, "Lead - Channel volume", vec![(0.0, 0.0, 0.0), (4.0, 1.0, 0.0)]),
            (4, "Lead - Channel pitch", vec![(0.0, 0.5, 0.0), (2.0, 1.0, 0.0), (0.0, 0.5, 0.0)]),
            (5, "Lead - VCF", vec![(0.0, 0.0, 0.0), (1.0, 1.0, 0.0)]),
            (6, "Tempo", vec![(0.0, v(140.0), 0.0), (4.0, v(140.0), 0.0), (0.0, v(200.0), 0.0)]),
            (7, "Master pitch", vec![(0.0, 0.5, 0.0), (1.0, 1.0, 0.0)]),
            (8, "Loose", vec![(0.0, 0.5, 0.0)]),
        ];
        for (c, name) in [(0u16, "Lead"), (1, "Pad")] {
            ev.push((flp::EV_CHANNEL_NEW, c.to_le_bytes().to_vec()));
            ev.push((flp::EV_CHANNEL_TYPE, vec![2]));
            ev.push((flp::EV_PLUGIN_NAME, utf16("MIDI Out")));
            ev.push((flp::EV_CHANNEL_NAME, utf16(name)));
            ev.push((flp_auto::EV_PLUGIN_STATE, flp_auto::midi_out_bytes(&state)));
        }
        for (c, name, pts) in &curves {
            ev.push((flp::EV_CHANNEL_NEW, c.to_le_bytes().to_vec()));
            ev.push((flp::EV_CHANNEL_TYPE, vec![5]));
            ev.push((flp::EV_CHANNEL_NAME, utf16(name)));
            ev.push((flp_auto::EV_AUTOMATION_POINTS, points_bytes(pts)));
        }
        let auto = |c: u16, at: u32, len: u32, window: Option<(f32, f32)>| {
            let mut it = fl_item(at, 0, len, -1, -1);
            it.item_index = c;
            if let Some((a, b)) = window {
                it.start_offset = a.to_bits() as i32;
                it.end_offset = b.to_bits() as i32;
            }
            it
        };
        let items = [
            fl_item(0, 1, 768, -1, -1),
            auto(3, 0, 384, None),
            auto(3, 384, 192, Some((2.0, 4.0))),
            auto(4, 0, 288, None),
            auto(5, 0, 96, None),
            auto(6, 0, 768, None),
            auto(7, 0, 96, None),
            auto(8, 0, 96, None),
        ];
        ev.push((flp::EV_PLAYLIST, items.iter().flat_map(|i| i.to_bytes()).collect()));
        let f = flp::write_events(96, 9, &ev);
        let (doc, r) = import_flp(&f[..], f.len() as u64, &DecodeLimits::default(), ForeignControl::default()).unwrap();
        let text = r.to_text();
        // The instrument track and one automation track (the FL playlist
        // track the automation clips are on), named after its clip.
        assert_eq!(doc.track_count(), 2, "{text}");
        // What the automation track plays (and MIDI export writes).
        use crate::model::placed::{PlacedEvents, PlacedLane};
        let lanes: Vec<PlacedLane> = doc.placed_contents(1).iter().map(PlacedLane::of).collect();
        let played: Vec<(u64, RawEvent)> =
            PlacedEvents::new(doc.track(1).unwrap().events.events(), &lanes).map(|(t, e)| (t, *e)).collect();
        let stream = |kind: ControllerKind, ch: u8| -> Vec<(u64, u16)> {
            played.iter().filter_map(|(t, e)| kind.value_of(e, ch).map(|v| (*t, v))).collect()
        };
        let state = |s: &[(u64, u16)], t: u64| -> Option<u16> { s.iter().rev().find(|e| e.0 <= t).map(|e| e.1) };
        // Volume: a ramp to 127 over 4 beats, then the trimmed clip from
        // the curve's beat 2 to beat 4; on both note channels only. At every
        // tick the value is FL Studio's (value × 128) for that position.
        let vol = stream(ControllerKind::Cc(7), 0);
        assert_eq!(vol, stream(ControllerKind::Cc(7), 2), "{text}");
        assert!(stream(ControllerKind::Cc(7), 1).is_empty(), "only the notes' channels");
        let fl = |beat: f64| ((beat / 4.0).clamp(0.0, 1.0) * 128.0).round().min(127.0) as u16;
        for t in 0..700u64 {
            let beat = if t < 384 { t as f64 / 96.0 } else { 2.0 + (t - 384) as f64 / 96.0 };
            let want = if t >= 576 { 127 } else { fl(beat) };
            assert_eq!(state(&vol, t), Some(want), "tick {t}");
        }
        assert_eq!(vol.iter().filter(|e| e.0 == 384).count(), 1, "one value at the clip start");
        // Pitch: up from the center to the top, back to the center at beat 2.
        let bend = stream(ControllerKind::PitchBend, 0);
        assert_eq!(bend.first(), Some(&(0, 8192)));
        assert_eq!(bend.last(), Some(&(192, 8192)), "{bend:?}");
        assert!(bend.iter().any(|&(t, v)| t == 186 && v > 16_000), "{bend:?}");
        // The active control's CC; the switched-off one writes nothing.
        let vcf = stream(ControllerKind::Cc(74), 2);
        assert_eq!(vcf.first(), Some(&(0, 0)));
        assert_eq!(vcf.last(), Some(&(96, 127)));
        assert!(stream(ControllerKind::Cc(1), 0).is_empty());
        // The clips are Automation Clips on the Track List.
        let lib = crate::editor::autoclips::library(&doc);
        assert_eq!(lib.clips.len(), 3, "{lib:?}");
        let vol_clip = lib.clips.iter().find(|c| c.name == "Lead - Channel volume").unwrap();
        assert_eq!(crate::editor::autoclips::placements(&doc, vol_clip).len(), 2);
        assert_eq!(
            crate::editor::autoclips::placements(&doc, vol_clip)[1].offset,
            192,
            "the second clip's window starts at the curve's beat 2"
        );
        // Tempo: 140 BPM confirmed at the start, 200 BPM from beat 4.
        let tempos: Vec<(u64, u32)> =
            doc.conductor().tempo_points().iter().map(|p| (p.tick, p.bpm_f64().round() as u32)).collect();
        assert_eq!(tempos, vec![(0, 140), (384, 200)], "{text}");
        assert!(text.contains("1 tempo automation clips became 1 tempo changes"), "{text}");
        for want in [
            "4 FL automation clips became 4 placements of 3 PlumSpirit Automation Clips on 1 automation tracks",
            "channel volume → CC 7",
            "1 automation clips (Master pitch) drive Master pitch",
            "1 automation clips (Lead - VCF) drive a MIDI Out control that is switched off",
            "2 automation clips (Lead - Channel volume × 2) drive a channel that plays no notes",
            "1 automation clips (Loose) are linked to no parameter",
            "'Send pan, volume and pitch'",
        ] {
            assert!(text.contains(want), "{want}: {text}");
        }
        // The notes are unchanged by the automation.
        assert_eq!(doc.placed_note_counts(), vec![2, 0]);
        assert!(
            doc.track(1).unwrap().name().is_some_and(|n| n.starts_with("Automation (FL playlist track")),
            "{:?}",
            doc.track(1).unwrap().name()
        );
    }

    #[test]
    fn many_overlapping_clips_merge_like_a_plain_sort() {
        // 300 clips of a 500-note pattern at pseudo-random positions and trims.
        let pattern: Vec<FlpNote> = (0..500u32)
            .map(|i| {
                fl_note(i * 7 / 3, (i % 3) as u16, 30 + (i % 60) as u16, 1 + i % 9, 1 + (i % 120) as u8, (i % 16) as u8)
            })
            .collect();
        let mut s = 99u64;
        let mut rnd = |m: u64| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (s >> 33) % m
        };
        let mut items: Vec<PlaylistItem> = (0..300)
            .map(|_| {
                let from = rnd(900) as i32;
                let len = 1 + rnd(400) as u32;
                fl_item(rnd(5000) as u32, 1, len, from, from + len as i32)
            })
            .collect();
        items.sort_by_key(|i| i.position);
        let mut expect: Vec<Vec<(u64, u64, u8, u8, u8)>> = vec![Vec::new(); 3];
        for it in &items {
            for n in &pattern {
                if (n.position as i32) >= it.start_offset && (n.position as i32) < it.end_offset {
                    expect[n.rack_channel as usize].push((
                        u64::from(it.position + n.position - it.start_offset as u32),
                        u64::from(n.length),
                        n.key as u8,
                        n.velocity,
                        n.midi_channel,
                    ));
                }
            }
        }
        let f = fl_file(&[(1, pattern)], &items);
        let (doc, r) = import_flp(&f[..], f.len() as u64, &DecodeLimits::default(), ForeignControl::default()).unwrap();
        let mut total = 0;
        for (t, e) in expect.iter_mut().enumerate() {
            e.sort_unstable(); // simultaneous notes of different clips: by value
            assert_eq!(notes_of(&doc, t), *e, "track {t}");
            total += e.len() as u64;
        }
        assert_eq!(r.imported_notes, total);
        // Linked (not the flattened fallback): one part per channel, a clip
        // per playlist clip and channel; .lup keeps it.
        assert!(doc.tracks().iter().all(|t| t.notes.is_empty()), "{}", r.to_text());
        assert_eq!(doc.clips().contents().len(), 3);
        let bytes = crate::native::project_to_bytes(&doc).unwrap();
        let (back, _) = crate::native::project_from_bytes(&bytes).unwrap();
        crate::editor::patronize::verify(&doc, &back).unwrap();
        assert_eq!(crate::editor::patterns::library(&back).patterns.len(), 1);
    }

    #[test]
    fn foreign_imports_stop_on_cancel_and_reject_other_files() {
        let f = fl_file(&[(1, vec![fl_note(0, 0, 1, 1, 1, 0)])], &[fl_item(0, 1, 96, -1, -1)]);
        let flag = std::sync::atomic::AtomicBool::new(true);
        let c = ForeignControl { cancel: Cancel(Some(&flag)), progress: None };
        let many: Vec<FlpNote> = (0..3000).map(|i| fl_note(i, 0, 1, 1, 1, 0)).collect();
        let big = fl_file(&[(1, many)], &(0..200).map(|i| fl_item(i, 1, 4000, -1, -1)).collect::<Vec<_>>());
        assert_eq!(
            import_flp(&big[..], big.len() as u64, &DecodeLimits::default(), c).unwrap_err().kind,
            DecodeErrorKind::Cancelled
        );
        assert_eq!(
            import_dms(&f[..], &DecodeLimits::default(), ForeignControl::default()).unwrap_err().kind,
            DecodeErrorKind::NotThisFormat
        );
        assert_eq!(group_digits(1_234_567), "1,234,567");
        assert_eq!(group_digits(999), "999");
        assert_eq!(micros_for_milli_bpm(120_000), Some((500_000, true)));
        assert_eq!(micros_for_milli_bpm(320_000), Some((187_500, true)));
        assert_eq!(micros_for_milli_bpm(133_333).map(|m| m.1), Some(false));
    }

    /// V13-PERF-ERRORS (contract §049): truncated, flipped, inserted and removed bytes in an FL Studio and a Domino
    /// project never panic the readers; what they do read is a valid document.
    #[test]
    fn mutated_foreign_projects_never_panic() {
        let p1 = vec![fl_note(0, 1, 60, 96, 100, 0), fl_note(96, 2, 64, 48, 90, 3)];
        let items = vec![fl_item(0, 1, 96, 0, 96), fl_item(500, 1, 96, 48, 96)];
        let flp_base = fl_file(&[(1, p1)], &items);
        let dms_base = dms_file(
            96,
            &[
                ("Conductor", 0, 1, vec![(2008, dms_tempo(0, 140.0))]),
                ("Lead", 1, 1, vec![(2001, dms_note(0, 60, 100, 48)), (2001, dms_note(48, 62, 90, 48))]),
            ],
        );
        let mut seed = 0x13_5EED_u64;
        let mut rnd = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n.max(1)
        };
        let limits = DecodeLimits::default();
        for (fl, base) in [(true, &flp_base), (false, &dms_base)] {
            for k in 0..1_500 {
                let mut f = base.clone();
                // every 64th case a truncation at a stepped place, else a mutation
                if k % 64 == 0 {
                    f.truncate(base.len() * (k / 64) / 24);
                } else {
                    let i = rnd(f.len() as u64) as usize;
                    match rnd(4) {
                        0 => f.truncate(i),
                        1 => f[i] = rnd(256) as u8,
                        2 => f.insert(i, rnd(256) as u8),
                        _ => {
                            f.remove(i);
                        }
                    }
                }
                let r = std::panic::catch_unwind(|| {
                    let got = if fl {
                        import_flp(&f[..], f.len() as u64, &limits, ForeignControl::default())
                    } else {
                        import_dms(&f[..], &limits, ForeignControl::default())
                    };
                    if let Ok((doc, _)) = got {
                        for t in doc.tracks() {
                            t.notes.validate().unwrap();
                        }
                    }
                });
                assert!(r.is_ok(), "{} case {k} panicked", if fl { "FLP" } else { "DMS" });
            }
        }
    }
}
