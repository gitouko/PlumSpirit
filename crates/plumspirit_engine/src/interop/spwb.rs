//! v1.4 (parity S42): Spiderweb projects — `.spwb` (gzip-packed JSON, 1.6 and later) and the older plain `.json`
//! (Spiderweb 1.8.3 `files/project.py`, read as data). The shapes are made into notes by PlumSpirit's port of
//! Spiderweb's note engine (`crate::spiderweb`, pinned at f7fd766): settings newer than that port are not known to it
//! and are counted, never guessed. The tempo line (holds, lines, S-curves, formulas) and time signatures come along; a
//! linked MIDI file is only named (it stays a file of its own).

use super::import::{Fidelity, ForeignControl, ForeignReport, ReportLine, group_digits};
use super::{DecodeError, DecodeErrorKind, SourceFormat};
use crate::codec::gzip_decompress;
use crate::history::{History, Operation};
use crate::json::{self, Value};
use crate::model::PlumDocument;
use crate::model::conductor::Interp;
use crate::model::project::KeyRange;
use crate::model::{Bpm, TempoValue};
use crate::spiderweb::output::{Channels, render_board, to_generated};
use crate::spiderweb::{self, fnum};
use crate::transform::paste::{self, ChannelRule, PasteSpec};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// A project without a PPQ box: Spiderweb's default.
pub const DEFAULT_PPQ: u32 = 960;

/// A packed project that unpacks to more than this is refused (Spiderweb's `MOST_UNPACKED`).
pub const MOST_UNPACKED: usize = 1 << 30;

/// Spiderweb's slowest and fastest tempos (a MIDI file's range).
pub const MIN_BPM: f64 = 60_000_000.0 / 16_777_215.0;
pub const MAX_BPM: f64 = 60_000_000.0;

/// How a tempo part goes to the next point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Hold,
    Line,
    /// An S-curve (eased both ends).
    S,
    /// A formula part (its formula is not run here: a straight line).
    Formula,
}

/// One point of the project's tempo line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpwbTempo {
    pub beat: f64,
    pub bpm: f64,
    pub part: Part,
    /// The BPM changes on the doubling scale (exponential) instead of straight.
    pub exp: bool,
}

/// What a project holds.
#[derive(Clone, Debug, PartialEq)]
pub struct SpwbProject {
    pub app_version: String,
    pub ppq: Option<u32>,
    /// Keys: 128, or 256 (up to key 255).
    pub keys: i64,
    pub tempo: Vec<SpwbTempo>,
    /// Ticks between the tempo changes of a curved part.
    pub every: u32,
    /// `(beat, numerator, denominator)`, the first on beat 0.
    pub sigs: Vec<(f64, u8, u32)>,
    pub shapes: Vec<Value>,
    /// Shapes this port could not read (broken, or a kind it doesn't know).
    pub lost_shapes: usize,
    /// The linked MIDI file's path as saved (and its path beside the project).
    pub linked_midi: Option<(String, Option<String>)>,
    pub edo31: bool,
}

/// Reads a project file's bytes: gzip-packed or plain (a UTF-8 BOM skipped).
pub fn read(bytes: &[u8]) -> Result<SpwbProject, String> {
    const NOT: &str = "This is not a Spiderweb project (.spwb or a project .json).";
    let text = if bytes.starts_with(&[0x1f, 0x8b]) {
        gzip_decompress(bytes, MOST_UNPACKED)
            .ok_or("The Spiderweb project is damaged or unpacks to more than 1 GiB, so it was not opened.")?
    } else {
        bytes.to_vec()
    };
    let text = String::from_utf8(text).map_err(|_| NOT.to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let data = json::parse(text).map_err(|_| NOT.to_string())?;
    if !matches!(data, Value::Obj(_))
        || !["shapes", "version", "app_version"].iter().any(|k| data.has(k))
        || data.get("shapes").is_some_and(|s| s.as_arr().is_none())
    {
        return Err(NOT.into());
    }
    let ppq = data.get("ppq").and_then(fnum).filter(|p| p.is_finite() && *p >= 1.0 && *p <= 65_535.0).map(|p| p as u32);
    let keys = if data.get("keys").and_then(fnum) == Some(256.0) { 256 } else { 128 };
    let t = data.get("tempo");
    let mut tempo: Vec<SpwbTempo> =
        t.and_then(|t| t.get("points")).and_then(Value::as_arr).unwrap_or(&[]).iter().filter_map(point).collect();
    tempo.sort_by(|a, b| a.beat.total_cmp(&b.beat));
    if tempo.is_empty() {
        // (before the tempo line: the project's BPM box)
        let bpm = data.get("bpm").and_then(fnum).filter(|b| b.is_finite() && *b > 0.0).unwrap_or(120.0);
        tempo.push(SpwbTempo { beat: 0.0, bpm: bpm.clamp(MIN_BPM, MAX_BPM), part: Part::Hold, exp: false });
    }
    let every =
        t.and_then(|t| t.get("every")).and_then(fnum).filter(|e| (1.0..=65_535.0).contains(e)).map_or(24, |e| e as u32);
    let mut sigs: Vec<(f64, u8, u32)> = Vec::new();
    for s in t.and_then(|t| t.get("sigs")).and_then(Value::as_arr).unwrap_or(&[]) {
        let Some(a) = s.as_arr().filter(|a| a.len() >= 3) else {
            continue;
        };
        let (Some(b), Some(n), Some(d)) = (fnum(&a[0]), fnum(&a[1]), fnum(&a[2])) else {
            continue;
        };
        let d = d as u32;
        if b.is_finite() && b >= 0.0 && (1.0..=255.0).contains(&n) && d.is_power_of_two() && d <= 128 {
            sigs.retain(|x| (x.0 - b).abs() > 1e-9);
            sigs.push((b, n as u8, d));
        }
    }
    sigs.sort_by(|a, b| a.0.total_cmp(&b.0));
    if sigs.first().is_none_or(|s| s.0 != 0.0) {
        let beats = data.get("beats").and_then(fnum).filter(|b| (1.0..=255.0).contains(b)).unwrap_or(4.0);
        sigs.insert(0, (0.0, beats as u8, 4));
    }
    let raw = data.get("shapes").and_then(Value::as_arr).unwrap_or(&[]);
    let shapes: Vec<Value> = raw.iter().filter_map(spiderweb::clean_shape).collect();
    let linked_midi = data.get("loaded").and_then(|l| {
        let path = l.get("path")?.as_str()?.to_string();
        let rel = l.get("rel").and_then(Value::as_str).map(str::to_string);
        (!path.is_empty()).then_some((path, rel))
    });
    Ok(SpwbProject {
        app_version: data.get("app_version").and_then(Value::as_str).unwrap_or("").to_string(),
        ppq,
        keys,
        tempo,
        every,
        sigs,
        lost_shapes: raw.len() - shapes.len(),
        shapes,
        linked_midi,
        edo31: data.get("edo31").is_some_and(Value::truthy),
    })
}

/// One tempo point `[beat, bpm, kind, text, scale, …]` (`tempo.py` `_clean_one`).
fn point(p: &Value) -> Option<SpwbTempo> {
    let a = p.as_arr()?;
    let (beat, bpm) = (fnum(a.first()?)?, fnum(a.get(1)?)?);
    if !(beat.is_finite() && bpm.is_finite()) || beat < 0.0 || bpm <= 0.0 {
        return None;
    }
    let part = match a.get(2).and_then(Value::as_str).unwrap_or("hold") {
        "line" | "out" | "in" => Part::Line,
        "s" => Part::S,
        "formula" => Part::Formula,
        _ => Part::Hold,
    };
    Some(SpwbTempo {
        beat,
        bpm: bpm.clamp(MIN_BPM, MAX_BPM),
        part,
        exp: a.get(4).and_then(Value::as_str) == Some("exp"),
    })
}

/// A tempo point in ticks: `(tick, bpm, ramps linearly to the next)`.
pub type TickTempo = (u64, f64, bool);

/// The tempo line in ticks at `ppq`: holds as they are, straight lines as linear ramps, other parts (exponential,
/// S-curves) in steps every `every` ticks, formulas as straight lines. Returns the points and how many formula parts
/// were made straight. Points on one tick: the later one wins (a part arriving and the next leaving).
pub fn tempo_ticks(p: &SpwbProject, ppq: u32) -> (Vec<TickTempo>, usize) {
    let tick = |b: f64| (b * f64::from(ppq)).round().clamp(0.0, (u64::MAX >> 2) as f64) as u64;
    let mut out: Vec<TickTempo> = Vec::new();
    let put = |out: &mut Vec<TickTempo>, t: u64, bpm: f64, linear: bool| {
        if out.last().is_some_and(|l| l.0 == t) {
            out.pop();
        }
        out.push((t, bpm, linear));
    };
    if p.tempo.first().is_some_and(|f| f.beat > 0.0) {
        put(&mut out, 0, 120.0, false);
    }
    let mut formulas = 0;
    for (i, a) in p.tempo.iter().enumerate() {
        let t0 = tick(a.beat);
        let next = p.tempo.get(i + 1).filter(|b| tick(b.beat) > t0);
        match (a.part, next) {
            (Part::Hold, _) | (_, None) => put(&mut out, t0, a.bpm, false),
            (Part::Line | Part::Formula, Some(_)) if !a.exp => {
                formulas += usize::from(a.part == Part::Formula);
                put(&mut out, t0, a.bpm, true);
            }
            (part, Some(b)) => {
                formulas += usize::from(part == Part::Formula);
                let t1 = tick(b.beat);
                let step = u64::from(p.every.max(1));
                let mut t = t0;
                while t < t1 {
                    let u = (t - t0) as f64 / (t1 - t0) as f64;
                    let u = if part == Part::S { u * u * (3.0 - 2.0 * u) } else { u };
                    let v = if a.exp { a.bpm * (b.bpm / a.bpm).powf(u) } else { a.bpm + (b.bpm - a.bpm) * u };
                    put(&mut out, t, v.clamp(MIN_BPM, MAX_BPM), false);
                    t = t.saturating_add(step);
                }
            }
        }
    }
    (out, formulas)
}

/// `(tick, numerator, denominator)` at `ppq`.
pub fn sig_ticks(p: &SpwbProject, ppq: u32) -> Vec<(u64, u8, u32)> {
    let mut out: Vec<(u64, u8, u32)> = Vec::new();
    for &(b, n, d) in &p.sigs {
        let t = (b * f64::from(ppq)).round().max(0.0) as u64;
        if out.last().is_some_and(|l| l.0 == t) {
            out.pop();
        }
        out.push((t, n, d));
    }
    out
}

/// v1.4 (parity S42): a Spiderweb project as a new document: its shapes made into notes (one Track, a Subchannel per
/// Spiderweb channel slot), its tempo line and time signatures; the import report says what was converted.
pub fn import_spwb(
    bytes: &[u8], name: &str, control: ForeignControl<'_>,
) -> Result<(PlumDocument, ForeignReport), DecodeError> {
    let started = Instant::now();
    let malformed = |m: String| DecodeError::new(DecodeErrorKind::Malformed, 0, m);
    let p = read(bytes).map_err(malformed)?;
    control.cancel.check(0)?;
    let ppq = p.ppq.unwrap_or(DEFAULT_PPQ);
    let mut lines: Vec<ReportLine> = Vec::new();
    let mut line = |f: Fidelity, subject: &str, detail: String| {
        lines.push(ReportLine { fidelity: f, subject: subject.to_owned(), detail })
    };
    let never = AtomicBool::new(false);
    let cancel = control.cancel.0.unwrap_or(&never);
    let (rendered, slots) = render_board(&p.shapes, ppq, p.keys, Channels::default(), cancel).ok_or_else(|| {
        match crate::memory::take_shortage() {
            Some(m) => DecodeError::new(DecodeErrorKind::OutOfMemory, 0, &m),
            None => DecodeError::new(DecodeErrorKind::Cancelled, 0, "The import was canceled."),
        }
    })?;
    let (art, _) = to_generated(&rendered, slots, false, p.keys);
    let mut doc = PlumDocument::new_project(name.to_owned(), Bpm::DEFAULT, ppq);
    if p.keys > 128 {
        doc.project_mut().keys = KeyRange::Extended256;
    }
    let mut h = History::default();
    let bad = |e: String| malformed(format!("The Spiderweb project could not be built: {e}"));
    if !art.notes.is_empty() {
        let dest = doc.track(0).map(|t| t.id()).ok_or_else(|| bad("no track".into()))?;
        let mut spec = PasteSpec::new(dest, 0);
        spec.channel = ChannelRule::Next { skip_10: true };
        spec.prefix = "Spiderweb".into();
        let plan = paste::plan(&doc, &art, &spec);
        if let Some(e) = plan.error.clone() {
            return Err(bad(e));
        }
        let op = paste::build(&doc, &art, &spec, &plan, "Spiderweb Project").map_err(|e| bad(e.user_message()))?;
        h.apply(&mut doc, op).map_err(|e| bad(format!("{e:?}")))?;
    }
    control.cancel.check(0)?;
    // The tempo line and time signatures.
    let (tempo, formulas) = tempo_ticks(&p, ppq);
    let mut points = Vec::with_capacity(tempo.len());
    for &(t, bpm, linear) in &tempo {
        let v = Bpm::parse(&format!("{bpm:.6}")).map_err(|e| bad(format!("{bpm} BPM: {e:?}")))?;
        points.push((t, TempoValue::Bpm(v), if linear { Interp::Linear } else { Interp::Step }));
    }
    let edit = doc.conductor().prepare_tempo_points(&points, true).map_err(|e| bad(format!("{e:?}")))?;
    h.apply(&mut doc, Operation::Conductor { edit, label: "Tempo" }).map_err(|e| bad(format!("{e:?}")))?;
    for (t, n, d) in sig_ticks(&p, ppq) {
        let edit = doc
            .conductor()
            .prepare_set_signature(None, t, n, d.trailing_zeros() as u8)
            .map_err(|e| bad(format!("{e:?}")))?;
        h.apply(&mut doc, Operation::Conductor { edit, label: "Meter" }).map_err(|e| bad(format!("{e:?}")))?;
    }
    let notes = art.notes.len() as u64;
    line(
        Fidelity::Assumed,
        "Shapes",
        format!(
            "{} shape(s) made into {} note(s) by PlumSpirit's port of Spiderweb's note engine (pinned at f7fd766); settings added in later Spiderweb versions are not known to it, so a shape using them can differ from Spiderweb {}.",
            group_digits(p.shapes.len() as u64),
            group_digits(notes),
            if p.app_version.is_empty() { "1.6 or later".to_owned() } else { p.app_version.clone() }
        ),
    );
    line(
        Fidelity::Converted,
        "Channels",
        format!(
            "{slots} Spiderweb channel slot(s) became Subchannels of one Track on MIDI channels 1–9 and 11–16, as Spiderweb exports them."
        ),
    );
    if p.lost_shapes > 0 {
        line(
            Fidelity::NotImported,
            "Shapes",
            format!(
                "{} shape(s) could not be read (damaged, or a kind this port does not know).",
                group_digits(p.lost_shapes as u64)
            ),
        );
    }
    let paged = p.shapes.iter().filter(|s| s.get("fx_lost").is_some()).count();
    if paged > 0 {
        line(
            Fidelity::NotImported,
            "Note pages",
            format!(
                "{} shape(s) have note pages or steps this port does not make (a formula pattern along a Copy along a path; glue or color steps among the pages): their notes are made without them.",
                group_digits(paged as u64)
            ),
        );
    }
    let from_notes = p.shapes.iter().filter(|s| s.get("fx_notes").is_some()).count();
    if from_notes > 0 {
        line(
            Fidelity::Converted,
            "Grown / turned copies",
            format!(
                "{} shape(s) copy along a path with growing or turning copies: they are made from the notes (rows stretched, notes turned), where Spiderweb draws a drawn shape's copies again (sharper edges).",
                group_digits(from_notes as u64)
            ),
        );
    }
    let hz_funnels = p.shapes.iter().filter(|s| s.get("hz_lost").is_some()).count();
    if hz_funnels > 0 {
        line(
            Fidelity::NotImported,
            "Hz bass funnels",
            format!(
                "{} funnel(s) are Hz bass funnels (Spiderweb 1.8.3): their notes are made as plain spam / long funnels, without the Hz bass repeats.",
                group_digits(hz_funnels as u64)
            ),
        );
    }
    let patterned = p.shapes.iter().filter(|s| s.get("pattern_lost").is_some()).count();
    if patterned > 0 {
        line(
            Fidelity::NotImported,
            "Inside fill patterns",
            format!(
                "{} shape(s) have a Nested or Ripples inside fill this port does not make: they are made as a plain Fill / Spam (PlumSpirit's Custom Shape generator has both: c26 Nested Fill and c27 Ripples).",
                group_digits(patterned as u64)
            ),
        );
    }
    let ranged = p.shapes.iter().filter(|s| s.get("range_lost").is_some()).count();
    if ranged > 0 {
        line(
            Fidelity::NotImported,
            "Gate ranges",
            format!(
                "{} shape(s) have a spam gate Range this port does not make: their notes use the first gate all along.",
                group_digits(ranged as u64)
            ),
        );
    }
    if p.ppq.is_none() {
        line(Fidelity::Assumed, "PPQ", format!("The project names no PPQ: {DEFAULT_PPQ}, Spiderweb's default."));
    } else {
        line(Fidelity::Exact, "PPQ", format!("{ppq} PPQ."));
    }
    let curved =
        p.tempo.windows(2).filter(|w| matches!(w[0].part, Part::S) || (w[0].part != Part::Hold && w[0].exp)).count();
    line(
        Fidelity::Exact,
        "Tempo",
        format!("{} tempo point(s); straight lines are linear ramps.", group_digits(tempo.len() as u64)),
    );
    if curved > 0 {
        line(
            Fidelity::Converted,
            "Tempo curves",
            format!(
                "{curved} S-curve or doubling-scale part(s) are steps every {} tick(s), as Spiderweb writes them; bend handles are not applied.",
                p.every
            ),
        );
    }
    if formulas > 0 {
        line(
            Fidelity::NotApplied,
            "Tempo formulas",
            format!("{formulas} formula part(s) became straight lines (their formulas are not run)."),
        );
    }
    line(Fidelity::Exact, "Time signatures", format!("{} time signature(s).", p.sigs.len()));
    if let Some((path, rel)) = &p.linked_midi {
        line(
            Fidelity::NotImported,
            "Linked MIDI",
            format!(
                "The project plays the MIDI file {}{} under its shapes; it is not merged: open or import it on its own.",
                path,
                rel.as_ref().map(|r| format!(" ({r} beside the project)")).unwrap_or_default()
            ),
        );
    }
    if p.edo31 {
        line(
            Fidelity::NotApplied,
            "31-EDO",
            "The project plays in 31-EDO; PlumSpirit plays the keys in the usual tuning.".into(),
        );
    }
    let report = ForeignReport {
        format: SourceFormat::Spiderweb,
        source_version: (!p.app_version.is_empty()).then(|| format!("Spiderweb {}", p.app_version)),
        ppq,
        source_tracks: slots as u32,
        source_notes: notes,
        imported_tracks: doc.track_count() as u32,
        imported_notes: notes,
        lines,
        seconds: started.elapsed().as_secs_f64(),
    };
    Ok((doc, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gzip member with one stored DEFLATE block (as a test fixture).
    pub(crate) fn gzip_stored(data: &[u8]) -> Vec<u8> {
        let mut v = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255];
        for (k, chunk) in data.chunks(65_535).enumerate() {
            let last = (k + 1) * 65_535 >= data.len();
            v.push(u8::from(last));
            let n = chunk.len() as u16;
            v.extend_from_slice(&n.to_le_bytes());
            v.extend_from_slice(&(!n).to_le_bytes());
            v.extend_from_slice(chunk);
        }
        v.extend_from_slice(&[0, 0, 0, 0]);
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v
    }

    const PROJECT: &str = r#"{"version": 2, "app_version": "1.8.3", "ppq": 480, "keys": 128,
        "tempo": {"points": [[0, 100, "line"], [4, 200, "hold"], [8, 50, "s"], [9, 60, "hold"]],
                  "every": 120, "sigs": [[0, 3, 4], [12, 7, 8]]},
        "shapes": [{"kind": "line", "pts": [[0, 60], [1, 64]]}, {"kind": "nope", "pts": [[0, 1]]}],
        "loaded": {"path": "C:/music/song.mid", "rel": "song.mid"}}"#;

    #[test]
    fn a_packed_project_reads_like_its_plain_text() {
        let plain = read(PROJECT.as_bytes()).unwrap();
        let packed = read(&gzip_stored(PROJECT.as_bytes())).unwrap();
        assert_eq!(plain, packed);
        assert_eq!(plain.ppq, Some(480));
        assert_eq!(plain.shapes.len(), 1);
        assert_eq!(plain.lost_shapes, 1);
        assert_eq!(plain.sigs, vec![(0.0, 3, 4), (12.0, 7, 8)]);
        assert_eq!(plain.linked_midi, Some(("C:/music/song.mid".into(), Some("song.mid".into()))));
        // A damaged pack, a shape file and plain text are refused.
        let mut bad = gzip_stored(PROJECT.as_bytes());
        let n = bad.len();
        bad[n - 1] ^= 1;
        assert!(read(&bad).is_err());
        assert!(read(br#"{"kind": "line"}"#).is_err());
        assert!(read(b"hello").is_err());
    }

    #[test]
    fn a_project_opens_as_a_document_with_its_notes_tempo_and_meter() {
        let (doc, r) = import_spwb(&gzip_stored(PROJECT.as_bytes()), "song", ForeignControl::default()).unwrap();
        assert_eq!(doc.division(), crate::model::Division::ppqn(480));
        // The line from key 60 to 64 over one beat: one note per key.
        let t = &doc.tracks()[0];
        let mut keys: Vec<u8> = t.notes.iter().map(|v| v.attrs.pitch()).collect();
        keys.sort_unstable();
        assert_eq!(keys, vec![60, 61, 62, 63, 64]);
        // Spiderweb's first channel slot plays on MIDI channel 1.
        assert!(t.notes.iter().all(|v| v.attrs.channel() == 0));
        let c = doc.conductor();
        assert_eq!(c.tempo_points()[0].interp, Interp::Linear);
        assert_eq!(c.tempo_points()[1].tick, 1920);
        assert_eq!(c.time_signatures().len(), 2);
        assert_eq!(c.time_signatures()[1].tick, 5760);
        assert_eq!(r.format, SourceFormat::Spiderweb);
        let text = r.to_text();
        assert!(text.contains("Linked MIDI") && text.contains("could not be read"), "{text}");
        // A plain .json project with no tempo line and no PPQ.
        let (d2, r2) = import_spwb(
            br#"{"version": 1, "bpm": 140, "shapes": [{"kind": "line", "pts": [[0, 50], [0.5, 50]]}]}"#,
            "old",
            ForeignControl::default(),
        )
        .unwrap();
        assert_eq!(d2.division(), crate::model::Division::ppqn(DEFAULT_PPQ));
        assert!((d2.conductor().tempo_points()[0].bpm_f64() - 140.0).abs() < 1e-9);
        assert!(r2.to_text().contains("names no PPQ"));
    }

    /// v1.4 (Spiderweb 1.8.3): a shape's note pages run in their order;
    /// Chop is made, a page this port does not make is reported.
    #[test]
    fn note_pages_chop_the_notes_and_unknown_pages_are_reported() {
        let text = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[0, 50], [0.5, 50]],
            "fx": [{"tool": "chop", "cfg": {"len": 0.125, "steps": 1, "pieces": [[0, 1, 100]]}},
                   {"tool": "trim", "cfg": {"keep": 50}},
                   {"tool": "chop", "cfg": {"len": 1}, "off": true},
                   {"tool": "path", "cfg": {"pts": [[1, 1]], "pattern": {"f": "sin(x)"}}}]}]}"#;
        let (doc, r) = import_spwb(text, "paged", ForeignControl::default()).unwrap();
        let mut spans: Vec<(u64, u64)> = doc.tracks()[0].notes.iter().map(|v| (v.start_tick, v.end_tick())).collect();
        spans.sort_unstable();
        // Chopped into 60-tick pieces (touching: one run of 240 ticks), then the run trimmed to its first half; the
        // switched-off page does nothing.
        assert_eq!(spans, vec![(0, 60), (60, 120)]);
        assert!(r.to_text().contains("Note pages"), "{}", r.to_text());
    }

    /// v1.4 (parity S05 / S42, Spiderweb 1.8.3 `gliss.py`): a Glissando run
    /// shape opens as its notes (white keys from C4 to C5, one 1/32 each).
    #[test]
    fn glissando_runs_open_as_their_notes() {
        let text = br#"{"version": 3, "ppq": 480, "shapes": [{"kind": "gliss", "pts": [[0, 60], [1, 72]],
            "gliss": {"grids": "halves", "step": "auto"}}]}"#;
        let (doc, r) = import_spwb(text, "gliss", ForeignControl::default()).unwrap();
        let mut got: Vec<(u64, u64, u8)> = doc
            .tracks()
            .iter()
            .flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.end_tick(), v.attrs.pitch())))
            .collect();
        got.sort_unstable();
        let keys: Vec<u8> = got.iter().map(|n| n.2).collect();
        assert_eq!(keys, vec![60, 62, 64, 65, 67, 69, 71, 72]);
        assert!(got.iter().all(|n| n.1 - n.0 == 60));
        assert!(!r.to_text().contains("could not be read"), "{}", r.to_text());
    }

    /// v1.4 (parity S04 / S42, Spiderweb 1.8.3 `funnel.funnel_grid`): a funnel saved by 1.8.3 (a "gate" and a gate
    /// Range instead of gate0 / gate1): with one whole-tick gate it makes the same notes as the older format; with a
    /// Range the gates grow from the line start to the wall; an Hz bass funnel is reported.
    #[test]
    fn spiderweb_183_funnels_use_their_gate_and_range() {
        let notes = |shape: &str| -> (Vec<(u64, u64, u8)>, String) {
            let text = format!(r#"{{"version": 3, "ppq": 480, "shapes": [{shape}]}}"#);
            let (doc, r) = import_spwb(text.as_bytes(), "funnel", ForeignControl::default()).unwrap();
            let mut v: Vec<(u64, u64, u8)> = doc
                .tracks()
                .iter()
                .flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.end_tick(), v.attrs.pitch())))
                .collect();
            v.sort_unstable();
            (v, r.to_text())
        };
        let geo = r#""kind": "funnel", "pts": [[0, 60], [2, 60], [2, 54], [2, 66]],
            "starts": [{"line": 0, "at": 0, "ends": [{"pts": [[0, 0], [0.7, 0.06], [0.94, 0.3], [1, 1]], "sharp": []},
                                                    {"pts": [[0, 0], [0.7, 0.06], [0.94, 0.3], [1, 1]], "sharp": []}]}],
            "fill": "spam", "wall": "in""#;
        let (new, _) = notes(&format!("{{{geo}, \"gate\": 0.25}}"));
        let (old, _) = notes(&format!("{{{geo}, \"gate0\": 0.25, \"gate1\": 0.25}}"));
        assert!(!new.is_empty());
        assert_eq!(new, old);
        // A Range from 1/8 to 1/2 beat: the notes on the line's key grow toward the wall.
        let (ranged, _) = notes(&format!("{{{geo}, \"gate\": 0.125, \"range\": {{\"to\": 0.5}}}}"));
        let row: Vec<u64> = ranged.iter().filter(|n| n.2 == 60).map(|n| n.1 - n.0).collect();
        assert!(row.len() > 3, "{row:?}");
        assert!(row.first() < row.last(), "{row:?}");
        assert!(row.windows(2).all(|w| w[0] <= w[1]), "{row:?}");
        let (_, report) = notes(&format!("{{{geo}, \"gate\": 0.25, \"hz\": {{\"tone\": 1}}}}"));
        assert!(report.contains("Hz bass funnels"), "{report}");
    }

    /// v1.4 (parity S42, Spiderweb 1.8.3 `engine.before_step`): a flip after a Chop page — the page runs on the drawing
    /// flipped back (a falling line here), its result flipped within its own box: the same as the unflipped shape
    /// chopped, then mirrored left–right.
    #[test]
    fn a_flip_after_a_page_mirrors_the_pages_result() {
        let notes = |text: &[u8]| -> Vec<(u64, u64, u8)> {
            let (doc, r) = import_spwb(text, "flip", ForeignControl::default()).unwrap();
            assert!(!r.to_text().contains("Note pages"), "{}", r.to_text());
            let mut v: Vec<(u64, u64, u8)> = doc
                .tracks()
                .iter()
                .flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.end_tick(), v.attrs.pitch())))
                .collect();
            v.sort_unstable();
            v
        };
        let flipped = notes(
            br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[0, 50], [1, 54]],
            "fx": [{"tool": "chop", "cfg": {"len": 0.0625, "steps": 1, "pieces": [[0, 1, 100], [1, 3, 100]]}},
                   {"tool": "flip", "axis": "time"}]}]}"#,
        );
        let plain = notes(
            br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[1, 50], [0, 54]],
            "fx": [{"tool": "chop", "cfg": {"len": 0.0625, "steps": 1, "pieces": [[0, 1, 100], [1, 3, 100]]}}]}]}"#,
        );
        let lo = plain.iter().map(|n| n.0).min().unwrap();
        let hi = plain.iter().map(|n| n.1).max().unwrap();
        let mut mirrored: Vec<(u64, u64, u8)> = plain.iter().map(|&(s, e, k)| (lo + hi - e, lo + hi - s, k)).collect();
        mirrored.sort_unstable();
        assert_eq!(flipped, mirrored);
        // (and it differs from chopping the drawn rising line directly)
        let direct = notes(
            br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[0, 50], [1, 54]],
            "fx": [{"tool": "chop", "cfg": {"len": 0.0625, "steps": 1, "pieces": [[0, 1, 100], [1, 3, 100]]}}]}]}"#,
        );
        assert_ne!(flipped, direct);
    }

    /// v1.4 (parity S42, Spiderweb 1.8.3 `fx.velocities`): velocities drawn after a Chop page go on the chopped notes
    /// by where each starts along the shape's time (10 → 127 over 0 … 480: 10, 39.25, 68.5, 97.75 → rounded half to
    /// even).
    #[test]
    fn velocity_lines_drawn_after_a_page_set_the_notes_velocities() {
        let text = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[0, 50], [1, 50]],
            "fx": [{"tool": "chop", "cfg": {"len": 0.25, "steps": 1, "pieces": [[0, 1, 100]]}},
                   {"tool": "vel", "pts": [[0, 10], [1, 127]]}]}]}"#;
        let (doc, r) = import_spwb(text, "vel", ForeignControl::default()).unwrap();
        let mut got: Vec<(u64, u8)> =
            doc.tracks().iter().flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.attrs.velocity()))).collect();
        got.sort_unstable();
        assert_eq!(got, vec![(0, 10), (120, 39), (240, 68), (360, 98)]);
        assert!(!r.to_text().contains("Note pages"), "{}", r.to_text());
    }

    /// v1.4 (parity S07, Spiderweb 1.8.3 `gaterange.py`): a spam-filled box whose gate goes from 1/4 to 1/2 beat in
    /// Steps (halves only): the gate is 120 ticks until y passes 50/121 of the way (u = 0.413, tick
    /// 397) and 240 after; the note under way there runs its gate out.
    #[test]
    fn a_gate_range_changes_the_spam_gate_across_the_shape() {
        let text = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "custom",
            "pts": [[0, 59.5], [2, 59.5], [0, 60.5]],
            "strokes": [{"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]}],
            "fill": "spam", "gate": 0.25, "range": {"to": 0.5, "halves": true}}]}"#;
        let (doc, r) = import_spwb(text, "range", ForeignControl::default()).unwrap();
        let mut got: Vec<(u64, u64, u8)> = doc
            .tracks()
            .iter()
            .flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.end_tick(), v.attrs.pitch())))
            .collect();
        got.sort_unstable();
        assert_eq!(
            got,
            vec![(0, 120, 60), (120, 240, 60), (240, 360, 60), (360, 480, 60), (480, 720, 60), (720, 960, 60)]
        );
        assert!(!r.to_text().contains("gate Range"), "{}", r.to_text());
        // v1.4 P43: Each key row by itself (the whole graph over the row's one stretch, 0 … 960) and Exact ends
        // (`exact_squares`), worked by hand: gates 120 … 240 ticks (121 equal stretches of y, no Steps): 120, 135, 152,
        // 171, 192, 217 (the last sticks out to 987); Exact takes the 27 ticks too many off as evenly as can be (each
        // note down to its room over 120: 0, 5, 6, 5, 6, 5) so they end at 960.
        let ranged = |extra: &str| -> (Vec<(u64, u64)>, String) {
            let text = format!(
                r#"{{"version": 1, "ppq": 480, "shapes": [{{"kind": "custom",
                "pts": [[0, 59.5], [2, 59.5], [0, 60.5]],
                "strokes": [{{"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]}}],
                "fill": "spam", "gate": 0.25, "range": {{"to": 0.5{extra}}}}}]}}"#
            );
            let (doc, r) = import_spwb(text.as_bytes(), "rows", ForeignControl::default()).unwrap();
            let mut v: Vec<(u64, u64)> =
                doc.tracks().iter().flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.end_tick()))).collect();
            v.sort_unstable();
            (v, r.to_text())
        };
        let plain = vec![(0, 120), (120, 255), (255, 407), (407, 578), (578, 770), (770, 987)];
        let (time, _) = ranged("");
        assert_eq!(time, plain);
        let (rows, r) = ranged(r#", "rows": true"#);
        assert_eq!(rows, plain);
        assert!(!r.contains("gate Range"), "{r}");
        let (exact, r) = ranged(r#", "exact": true"#);
        assert_eq!(exact, vec![(0, 120), (120, 250), (250, 396), (396, 562), (562, 748), (748, 960)]);
        assert!(!r.contains("gate Range"), "{r}");
    }

    /// v1.4 (parity S01, Spiderweb 1.8.3 `pen.py`): a line drawn with a wide pen (Thickness 3, round at 0.25 beats per
    /// key, flat ends) makes one note on each key the band covers.
    #[test]
    fn wide_pen_lines_make_a_ribbon() {
        let text = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[0, 50], [1, 50]],
            "thick": 3, "pk": 0.25, "pen": {"ends": "flat"}}]}"#;
        let (doc, _) = import_spwb(text, "wide", ForeignControl::default()).unwrap();
        let mut got: Vec<(u64, u64, u8)> = doc
            .tracks()
            .iter()
            .flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.end_tick(), v.attrs.pitch())))
            .collect();
        got.sort_unstable_by_key(|x| x.2);
        assert_eq!(got, vec![(0, 480, 49), (0, 480, 50), (0, 480, 51)]);
    }

    /// v1.4 (parity S23, Spiderweb 1.8.3 `copypath.py`): a Copy along a path page copies the shape's notes up to B one
    /// copy every beat (the corner sliding from A to B); a flip before any page changes nothing.
    #[test]
    fn copy_along_a_path_pages_copy_the_notes_up_to_b() {
        let text = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[0, 50], [1, 50]],
            "fx": [{"tool": "flip", "axis": "time"},
                   {"tool": "path", "cfg": {"pts": [[4, 4]], "every": 1, "half": false}}]}]}"#;
        let (doc, r) = import_spwb(text, "path", ForeignControl::default()).unwrap();
        let mut got: Vec<(u64, u8)> =
            doc.tracks().iter().flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.attrs.pitch()))).collect();
        got.sort_unstable();
        assert_eq!(got, vec![(0, 50), (480, 51), (960, 53), (1440, 54)]);
        assert!(!r.to_text().contains("Note pages"), "{}", r.to_text());
        // v1.4 P44: turned copies are made from the notes, and said so.
        let turned = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[0, 50], [1, 50]],
            "fx": [{"tool": "path", "cfg": {"pts": [[4, 4]], "every": 1, "half": false, "turn": [0, 90]}}]}]}"#;
        let (_, r) = import_spwb(turned, "turned", ForeignControl::default()).unwrap();
        let text = r.to_text();
        assert!(text.contains("Grown / turned copies") && !text.contains("Note pages"), "{text}");
    }

    /// Tiles keep their colors; unsupported Nested modes use a reported plain fill.
    #[test]
    fn tiles_fills_are_made_and_nested_blend_is_reported() {
        let text = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "custom",
            "pts": [[0, 39.5], [4, 39.5], [0, 63.5]], "fill": "fill",
            "strokes": [{"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]}],
            "tiles": {"of": {"name": "Box", "strokes": [{"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]}]},
                      "keys": 4, "length": 1, "gap_keys": 2, "gap": 0, "colours": 3, "by": "rows"}}]}"#;
        let (doc, r) = import_spwb(text, "tiles", ForeignControl::default()).unwrap();
        let notes: Vec<(u64, u64, u8, u32)> = doc
            .tracks()
            .iter()
            .flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.end_tick(), v.attrs.pitch(), v.sub.0)))
            .collect();
        // Rows of tiles 4 keys high with 2-key gaps: keys 48, 49 (a gap row
        // between tiles on 44..47 and 50..53) make nothing.
        let keys: std::collections::BTreeSet<u8> = notes.iter().map(|n| n.2).collect();
        assert!(!keys.contains(&48) && !keys.contains(&49) && keys.contains(&50), "{keys:?}");
        // The tile rows take colors in turn (3 colors by rows).
        let colors: std::collections::BTreeSet<u32> = notes.iter().map(|n| n.3).collect();
        assert_eq!(colors.len(), 3, "{colors:?}");
        assert!(!r.to_text().contains("Inside fill patterns"), "{}", r.to_text());
        let nested = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "custom",
            "pts": [[0, 39.5], [4, 39.5], [0, 63.5]], "fill": "fill",
            "strokes": [{"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]}],
            "areas": [[0.5, 0.5, 2]], "nested": {"steps": 3, "way": "blend"}}]}"#;
        let (doc, r) = import_spwb(nested, "nested", ForeignControl::default()).unwrap();
        assert!(r.to_text().contains("Inside fill patterns"), "{}", r.to_text());
        // Made as the plain fill: every key 40..=63 one note, one color.
        let n: Vec<(u64, u64, u8)> = doc
            .tracks()
            .iter()
            .flat_map(|t| t.notes.iter().map(|v| (v.start_tick, v.end_tick(), v.attrs.pitch())))
            .collect();
        assert_eq!(n.len(), 24);
        assert!(n.iter().all(|x| x.0 == 0 && x.1 == 1920));
    }

    #[test]
    fn nested_scaling_imports_the_pinned_fill_and_spam_notes() {
        // Counts and row 50 were captured from pinned 1.8.3 custom_notes_groups.
        let plain = r#"{"steps":3,"last":0.25,"colours":3}"#;
        let skip = r#"{"steps":3,"last":0.25,"colours":3,"skip":true}"#;
        let drawing = r#"{"steps":3,"last":0.25,"colours":3,"angle":25,"turn":15,"spacing":35,
            "at":[0.45,0.6],"of":{"strokes":[{"kind":"poly","pts":[[0,0],[1,0],[0.5,1],[0,0]]}]}}"#;
        type Note = (u64, u64, usize);
        let cases: [(&str, &str, usize, &[Note]); 3] = [
            ("fill", plain, 68, &[(0, 360, 0), (360, 720, 1), (720, 1200, 2), (1200, 1560, 1), (1560, 1920, 0)]),
            (
                "spam",
                skip,
                248,
                &[
                    (0, 120, 0),
                    (120, 240, 0),
                    (240, 360, 0),
                    (720, 840, 1),
                    (840, 960, 1),
                    (960, 1080, 1),
                    (1080, 1200, 1),
                    (1560, 1680, 0),
                    (1680, 1800, 0),
                    (1800, 1920, 0),
                ],
            ),
            ("fill", drawing, 66, &[(0, 794, 0), (794, 938, 1), (938, 1025, 2), (1025, 1455, 1), (1455, 1920, 0)]),
        ];
        for (fill, nested, total, expected) in cases {
            let project = format!(
                r#"{{"version":1,"ppq":480,"shapes":[{{"kind":"custom",
                "pts":[[0,39.5],[4,39.5],[0,63.5]],"fill":"{fill}","gate":0.25,"ends":"round",
                "strokes":[{{"kind":"poly","pts":[[0,0],[1,0],[1,1],[0,1],[0,0]]}}],
                "areas":[[0.5,0.5,0]],"nested":{nested}}}]}}"#
            );
            let (doc, report) = import_spwb(project.as_bytes(), "nested", ForeignControl::default()).unwrap();
            let report = report.to_text();
            assert!(!report.contains("Inside fill patterns"), "{report}");
            assert_eq!(doc.note_count(), total, "{fill}: {nested}");
            let mut row: Vec<_> = doc
                .tracks()
                .iter()
                .flat_map(|track| track.notes.iter())
                .filter(|note| note.attrs.pitch() == 50)
                .map(|note| (note.start_tick, note.end_tick(), note.sub.0))
                .collect();
            row.sort_unstable();
            let mut slots = Vec::new();
            let notes: Vec<Note> = row
                .into_iter()
                .map(|(start, end, slot)| {
                    let order = slots.iter().position(|&seen| seen == slot).unwrap_or_else(|| {
                        slots.push(slot);
                        slots.len() - 1
                    });
                    (start, end, order)
                })
                .collect();
            assert_eq!(notes, expected, "{fill}: {nested}");
        }
    }

    /// v1.4 (Spiderweb 1.8.3 `wrap.py`): an upright Wrapped slices page cuts
    /// each key row into slices (Even: equal widths) on colours in turn.
    #[test]
    fn wrapped_slices_cut_each_row_and_colour_the_slices() {
        let text = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[0, 50], [1, 50]],
            "fx": [{"tool": "trim", "cfg": {"mode": "wrap", "slices": 4, "colours": 2, "round": 0}}]}]}"#;
        let p = read(text).unwrap();
        let (notes, tracks) = crate::spiderweb::notes_tracks(&p.shapes[0], 480, 128);
        let spans: Vec<(i64, i64)> = notes.iter().map(|n| (n[0], n[1])).collect();
        assert_eq!(spans, vec![(0, 120), (120, 240), (240, 360), (360, 480)]);
        // Two colours in turn (slice k: the shape's colour + k mod 2).
        assert_eq!(tracks, Some(vec![0, 1, 0, 1]));
        // v1.4 P42: a tilted wrap is made too (`wrap.tilted`): not reported,
        // and its pieces still tile the row without gaps or overlaps.
        let tilted = br#"{"version": 1, "ppq": 480, "shapes": [{"kind": "line", "pts": [[0, 50], [1, 50]],
            "fx": [{"tool": "trim", "cfg": {"mode": "wrap", "slices": 4, "angle": 30}}]}]}"#;
        let (_, r) = import_spwb(tilted, "tilted", ForeignControl::default()).unwrap();
        assert!(!r.to_text().contains("Note pages"), "{}", r.to_text());
        let p = read(tilted).unwrap();
        let (notes, _) = crate::spiderweb::notes_tracks(&p.shapes[0], 480, 128);
        let mut spans: Vec<(i64, i64)> = notes.iter().map(|n| (n[0], n[1])).collect();
        spans.sort_unstable();
        assert_eq!(spans.first().map(|s| s.0), Some(0));
        assert_eq!(spans.last().map(|s| s.1), Some(480));
        assert!(spans.windows(2).all(|w| w[0].1 == w[1].0), "{spans:?}");
    }

    #[test]
    fn the_tempo_line_becomes_ramps_holds_and_steps() {
        let p = read(PROJECT.as_bytes()).unwrap();
        let (t, formulas) = tempo_ticks(&p, 480);
        assert_eq!(formulas, 0);
        assert_eq!(t[0], (0, 100.0, true));
        assert_eq!(t[1], (1920, 200.0, false));
        // The S-curve from 50 to 60 over one beat in steps of 120 ticks.
        assert_eq!(t[2], (3840, 50.0, false));
        assert_eq!(t.len(), 2 + 4 + 1);
        assert!(t[3].1 > 50.0 && t[3].1 < 55.0);
        assert_eq!(*t.last().unwrap(), (4320, 60.0, false));
        assert_eq!(sig_ticks(&p, 480), vec![(0, 3, 4), (5760, 7, 8)]);
        // No tempo line: the BPM box; a line starting later: 120 before it.
        let q = read(br#"{"version": 1, "bpm": 150, "shapes": []}"#).unwrap();
        assert_eq!(tempo_ticks(&q, 96).0, vec![(0, 150.0, false)]);
        let r = read(br#"{"version": 2, "tempo": {"points": [[2, 90]]}, "shapes": []}"#).unwrap();
        assert_eq!(tempo_ticks(&r, 96).0, vec![(0, 120.0, false), (192, 90.0, false)]);
    }
}

/// v1.4 (parity S43): a Spiderweb share code (`SPIDERWEB1:…`, copied shapes) as a PlumSpirit paste: the shapes made
/// into notes by the ported engine at `ppq` on a `keys`-row board, from the earliest note on (it lands at the paste
/// position), each Spiderweb channel slot on its own MIDI channel. `Err` (a sentence) for a text without a share code,
/// a drawing, a damaged or newer code, or more than `max_notes` notes (the user's clipboard limit).
pub fn share_to_clipboard(
    text: &str, ppq: u32, keys: i64, max_notes: u64, cancel: &AtomicBool,
) -> Result<(crate::editor::interchange::Origin, crate::editor::Clipboard), String> {
    use crate::model::{NoteAttrs, NoteOffKind, NoteRecord, SubchannelId};
    use crate::spiderweb::share;
    let got = share::unpack(text).map_err(|e| e.to_string())?;
    if spiderweb::gets(&got, "kind") == Some("drawing") {
        return Err("That share code is a drawing: open it in the Custom Shape Drawer (Import).".into());
    }
    let shapes = share::read_shapes(&got).map_err(|e| e.to_string())?;
    if shapes.is_empty() {
        return Err("The share code holds no shapes.".into());
    }
    let ppq = ppq.max(1);
    let (rendered, _) = render_board(&shapes, ppq, keys, Channels::default(), cancel)
        .ok_or_else(|| crate::memory::take_shortage().unwrap_or_else(|| "The paste was canceled.".into()))?;
    let t0 = rendered.iter().filter(|n| n[1] > n[0]).map(|n| n[0]).min().unwrap_or(0);
    let mut recs = crate::memory::try_vec(rendered.len()).ok_or("There is not enough memory to paste these shapes.")?;
    let mut wide = false;
    for n in rendered.iter().filter(|n| n[1] > n[0] && (0..keys.min(256)).contains(&n[2])) {
        if recs.len() as u64 >= max_notes {
            return Err(format!(
                "The shared shapes make more than {} notes, the most notes one paste may add ({}).",
                group_digits(max_notes),
                crate::transform::preflight::LIMIT_SETTING
            ));
        }
        wide |= n[2] > 127;
        let ch = crate::spiderweb::engine::slot_channel(n[4].max(0) as usize);
        let attrs = NoteAttrs::new(n[2] as u8, n[3].clamp(1, 127) as u8, ch, 64, NoteOffKind::NoteOff)
            .map_err(|e| format!("A shared note cannot be pasted ({e})."))?;
        recs.push(NoteRecord {
            start_tick: (n[0] - t0).max(0) as u64,
            duration_ticks: (n[1] - n[0]) as u64,
            attrs,
            sub: SubchannelId(0),
            group: 0,
        });
    }
    if recs.is_empty() {
        return Err("The shared shapes make no notes.".into());
    }
    recs.sort_by_key(|r| (r.start_tick, r.attrs.pitch()));
    let origin = crate::editor::interchange::Origin {
        division: crate::model::Division::ppqn(ppq),
        keys: if wide { KeyRange::Extended256 } else { KeyRange::Standard },
        anchor: 0,
    };
    Ok((origin, crate::editor::Clipboard::from_channel_records(recs)))
}

#[cfg(test)]
mod share_tests {
    use super::*;

    #[test]
    fn a_share_code_pastes_as_notes_from_the_earliest_one() {
        let shapes = vec![json::parse(r#"{"kind":"line","pts":[[2,60],[3,64]],"gate":0.25}"#).unwrap()];
        let shapes: Vec<Value> = shapes.iter().filter_map(spiderweb::clean_shape).collect();
        assert_eq!(shapes.len(), 1);
        let code = spiderweb::share::shapes_line(&shapes);
        let never = AtomicBool::new(false);
        let text = format!("look: {code} (from a forum)");
        let (o, clip) = share_to_clipboard(&text, 480, 128, 1_000, &never).unwrap();
        assert_eq!(o.division, crate::model::Division::ppqn(480));
        let r = clip.records();
        assert!(!r.is_empty());
        let first = r[0].start_tick;
        assert_eq!(first, 0, "from the earliest note");
        let keys: std::collections::BTreeSet<u8> = r.iter().map(|n| n.attrs.pitch()).collect();
        assert!(keys.contains(&60) && keys.contains(&64), "{keys:?}");
        assert!(r.iter().all(|n| {
            let t = n.start_tick;
            t <= 480
        }));
        // Errors are sentences.
        let e = share_to_clipboard("no code here", 480, 128, 1_000, &never).unwrap_err();
        assert!(e.ends_with('.'), "{e}");
        let e = share_to_clipboard(&code, 480, 128, 0, &never).unwrap_err();
        assert!(e.contains("notes") && e.ends_with('.'), "{e}");
    }
}
