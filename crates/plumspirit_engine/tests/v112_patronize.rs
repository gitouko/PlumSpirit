//! v1.1.2 V112-MID-PAT-01 / 02: lossless "MIDI patronization" (contract §014, §015, Walkthrough B §025). A MIDI file
//! with repeated identical note art is imported, converted, and proved equal three independent ways: the engine's own
//! placed-note comparison (`patronize::verify`), the exported bytes, and mido (Python) reading both exports.

mod common;

use common::mido::{mido_lines, scratch_dir};
use common::*;
use plumspirit_engine::editor::patronize::{self, Options, Report};
use plumspirit_engine::editor::patterns;
use plumspirit_engine::history::History;
use plumspirit_engine::midi::{export_to_bytes, import_bytes};
use plumspirit_engine::model::{ContentRef, PlumDocument};
use plumspirit_engine::native::{project_from_bytes, project_to_bytes};

const PPQ: u16 = 480;
const BAR: u64 = 4 * PPQ as u64;

/// A track from unordered events: sorted by tick (Note Offs before Note Ons
/// at one tick, otherwise in the order given), then End of Track at `end`.
fn track(mut evs: Vec<(u64, Vec<u8>)>, end: u64) -> Vec<u8> {
    let on = |e: &Vec<u8>| e[0] & 0xF0 == 0x90 && e[2] > 0;
    evs.sort_by_key(|(t, e)| (*t, on(e)));
    let mut t = TrackBytes::new();
    for (tick, e) in &evs {
        t.ev(*tick, e);
    }
    let last = evs.last().map_or(0, |e| e.0);
    t.eot(end.max(last))
}

fn note(evs: &mut Vec<(u64, Vec<u8>)>, at: u64, len: u64, ch: u8, key: u8, vel: u8) {
    evs.push((at, vec![0x90 | ch, key, vel]));
    evs.push((at + len, vec![0x80 | ch, key, 64]));
}

/// The "white x thing" of screenshot 4: an X of 2 × 8 notes in one bar.
fn x_bar(evs: &mut Vec<(u64, Vec<u8>)>, bar: u64, odd_velocity: bool) {
    for k in 0..8u64 {
        let s = bar * BAR + k * 240;
        let v = if odd_velocity && k == 3 { 99 } else { 100 };
        note(evs, s, 200, 0, 60 + k as u8, v);
        note(evs, s, 200, 0, 75 - k as u8, 100);
    }
}

/// Track 1: 12 bars — X ×5, a different bar, X ×4, an X whose one velocity differs, X. Track 2: a CC ramp, a program
/// change and a melody that never repeats. A tempo change on the Conductor.
fn source() -> Vec<u8> {
    let tr0 = {
        let mut t = TrackBytes::new();
        t.meta(0, 0x51, &[0x07, 0xA1, 0x20]).meta(0, 0x58, &[4, 2, 24, 8]);
        t.meta(BAR * 6, 0x51, &[0x06, 0x1A, 0x80]);
        t.eot(BAR * 12)
    };
    let tr1 = {
        let mut e = vec![(0, vec![0xC0, 5]), (0, vec![0xB0, 7, 100])];
        for b in 0..12u64 {
            match b {
                5 => {
                    for k in 0..4u64 {
                        note(&mut e, b * BAR + k * 480, 400, 0, 48 + k as u8, 90);
                    }
                }
                10 => x_bar(&mut e, b, true),
                _ => x_bar(&mut e, b, false),
            }
        }
        track(e, BAR * 12)
    };
    let tr2 = {
        let mut e = vec![(0, vec![0xC1, 33])];
        for k in 0..48u64 {
            e.push((k * 160, vec![0xB1, 74, (k * 2) as u8]));
        }
        for k in 0..30u64 {
            let s = k * 300 + (k % 7) * 13;
            note(&mut e, s, 150, 1, 40 + (k % 19) as u8, 70 + (k % 50) as u8);
        }
        track(e, BAR * 12)
    };
    smf(1, PPQ, &[tr0, tr1, tr2])
}

fn stored_notes(d: &PlumDocument) -> u64 {
    let own: u64 = d.tracks().iter().map(|t| t.notes.len() as u64).sum();
    let owned: u64 = d.clips().contents().iter().map(|c| c.notes.len() as u64).sum();
    own + owned
}

fn convert(d: &mut PlumDocument, h: &mut History, opts: &Options) -> Report {
    let (op, report) = patronize::plan(d, opts).unwrap();
    if let Some(op) = op {
        h.apply(d, op).unwrap();
        d.validate_clips().unwrap();
    }
    report
}

#[test]
fn repeated_art_becomes_one_shared_definition_proved_three_ways() {
    let src = source();
    let (orig, _) = import_bytes(&src).unwrap();
    let mut d = orig.clone();
    let mut h = History::default();
    let export_before = export_to_bytes(&orig).unwrap();
    let report = convert(&mut d, &mut h, &Options::default());
    eprintln!("{}", report.summary());
    // The X bar: 10 identical bars of 16 notes on track 1 (bars 0–4, 6–9, 11);
    // the changed-velocity bar 10 and the different bar 5 stay as notes.
    assert_eq!(report.window_bars, 1);
    assert_eq!(report.definitions, 1);
    assert_eq!(report.instances, 10);
    assert_eq!(report.tracks_converted, 1);
    assert!(report.tracks_skipped.iter().any(|(i, _)| *i == 2), "track 2 does not repeat");
    assert_eq!(report.notes_before, 12 * 16 - 16 + 4 + 30);
    assert_eq!(stored_notes(&d), report.notes_after);
    assert_eq!(report.notes_after, 16 + 16 + 4 + 30, "the X stored once");
    // 1. The engine's comparison of every played note and event.
    patronize::verify(&orig, &d).unwrap();
    // 2. Exported bytes are identical.
    let export_after = export_to_bytes(&d).unwrap();
    assert_eq!(export_before, export_after, "export is byte-identical");
    // 3. An independent parser (mido) reads both the same.
    let dir = scratch_dir("v112-patronize");
    let (a, b) = (dir.join("before.mid"), dir.join("after.mid"));
    std::fs::write(&a, &export_before).unwrap();
    std::fs::write(&b, &export_after).unwrap();
    if let Some(lines) = mido_lines(&[a, b]) {
        assert_eq!(lines[0], lines[1], "mido: the same events");
        assert!(lines[0].contains("on "), "mido read notes");
    }
    // Linked: one content, ten placements; registered as a pattern.
    let lib = patterns::library(&d);
    assert_eq!(lib.patterns.len(), 1);
    let p = &lib.patterns[0];
    let c = ContentRef::Owned(p.members[0].content);
    assert_eq!(d.clips().placements_of(c).len(), 10);
    assert_eq!(patterns::instances(&d, p).len(), 10);
    // .lup round trip keeps it (and exports the same again).
    let bytes = project_to_bytes(&d).unwrap();
    let (back, _) = project_from_bytes(&bytes).unwrap();
    patronize::verify(&orig, &back).unwrap();
    assert_eq!(export_to_bytes(&back).unwrap(), export_before);
    // Undo restores the original in one step.
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), orig.state_fingerprint());
    assert_eq!(export_to_bytes(&d).unwrap(), export_before);
}

#[test]
fn editing_the_definition_changes_every_instance_and_make_unique_splits_one() {
    let (mut d, _) = import_bytes(&source()).unwrap();
    let mut h = History::default();
    convert(&mut d, &mut h, &Options::default());
    let lib = patterns::library(&d);
    let p = lib.patterns[0].clone();
    let starts = patterns::instances(&d, &p);
    let op = patterns::make_unique(&d, p.id, starts[3]).unwrap();
    h.apply(&mut d, op).unwrap();
    let lib = patterns::library(&d);
    assert_eq!(lib.patterns.len(), 2);
    assert_eq!(patterns::instances(&d, &lib.patterns[0]).len(), 9);
    assert_eq!(patterns::instances(&d, &lib.patterns[1]), vec![starts[3]]);
    h.undo(&mut d).unwrap();
    assert_eq!(patterns::instances(&d, &patterns::library(&d).patterns[0]).len(), 10);
}

#[test]
fn irreducible_art_is_left_alone_with_an_honest_report() {
    let tr = {
        let mut e = Vec::new();
        for k in 0..200u64 {
            note(&mut e, k * 97, 50, 0, 30 + (k * 7 % 61) as u8, 1 + (k % 126) as u8);
        }
        track(e, 200 * 97 + 100)
    };
    let (orig, _) = import_bytes(&smf(1, PPQ, &[tr])).unwrap();
    let (op, report) = patronize::plan(&orig, &Options::default()).unwrap();
    assert!(op.is_none());
    assert_eq!(report.definitions, 0);
    assert!(report.summary().starts_with("No exact repetition"));
}

#[test]
fn notes_across_a_window_are_never_cut_and_near_matches_are_not_matched() {
    // Eight identical bars, but bar 3's last note is held into bar 4.
    let tr = {
        let mut e = Vec::new();
        for b in 0..8u64 {
            for k in 0..8u64 {
                let len = if b == 3 && k == 7 { 600 } else { 200 };
                note(&mut e, b * BAR + k * 240, len, 0, 60 + k as u8, 100);
            }
        }
        track(e, 8 * BAR)
    };
    let (orig, _) = import_bytes(&smf(1, PPQ, &[tr])).unwrap();
    let mut d = orig.clone();
    let mut h = History::default();
    let r = convert(&mut d, &mut h, &Options { window_bars: vec![1], ..Options::default() });
    // Bars 3 (the held note) and 4 (it sounds into) are crossed: 6 instances.
    assert_eq!(r.windows_crossed, 2);
    assert_eq!(r.instances, 6);
    patronize::verify(&orig, &d).unwrap();
    assert_eq!(export_to_bytes(&orig).unwrap(), export_to_bytes(&d).unwrap());
}

#[test]
fn conversion_is_deterministic() {
    let (orig, _) = import_bytes(&source()).unwrap();
    let mut a = orig.clone();
    let mut b = orig.clone();
    let (mut ha, mut hb) = (History::default(), History::default());
    let ra = convert(&mut a, &mut ha, &Options::default());
    let rb = convert(&mut b, &mut hb, &Options::default());
    assert_eq!(ra, rb);
    assert_eq!(a.state_fingerprint(), b.state_fingerprint());
    assert_eq!(project_to_bytes(&a).unwrap(), project_to_bytes(&b).unwrap());
}

/// A 100,000-note synthetic fixture (Black MIDI-style repeated art on 8 channels / tracks): conversion time, stored
/// notes and `.lup` size before and after, proved equal. Measured numbers go to docs/v1_1_2/PATRONIZE.md.
#[test]
fn a_100k_note_fixture_shrinks_and_stays_exact() {
    let mut tracks = vec![{
        let mut t = TrackBytes::new();
        t.meta(0, 0x51, &[0x03, 0xD0, 0x90]);
        t.eot(0)
    }];
    for tr in 0..8u8 {
        // 125 bars × 100 notes = 12,500 notes per track; 4 distinct bars cycle.
        let mut e = Vec::new();
        for b in 0..125u64 {
            let variant = (b % 4) as u8;
            for k in 0..100u64 {
                let key = 20 + ((k * 3 + u64::from(variant) * 11 + u64::from(tr)) % 90) as u8;
                note(&mut e, b * BAR + k * 19, 17, tr, key, 64 + variant);
            }
        }
        tracks.push(track(e, 125 * BAR));
    }
    let src = smf(1, PPQ, &tracks);
    let (orig, _) = import_bytes(&src).unwrap();
    assert_eq!(stored_notes(&orig), 100_000);
    let lup_before = project_to_bytes(&orig).unwrap().len();
    let mut d = orig.clone();
    let mut h = History::default();
    let t0 = std::time::Instant::now();
    let r = convert(&mut d, &mut h, &Options::default());
    let took = t0.elapsed();
    let t1 = std::time::Instant::now();
    patronize::verify(&orig, &d).unwrap();
    let verify_took = t1.elapsed();
    let lup_after = project_to_bytes(&d).unwrap().len();
    eprintln!(
        "100k: {} | plan+apply {took:?}, verify {verify_took:?}, stored notes {} -> {}, .lup {lup_before} -> {lup_after} bytes",
        r.summary(),
        r.notes_before,
        r.notes_after
    );
    // The scoring picks 4-bar windows: 8 definitions + 248 placements (≈50 KB) beat 32 one-bar definitions + 1,000
    // placements (≈74 KB). The 125th bar (alone in its window) stays as notes.
    assert_eq!(r.window_bars, 4);
    assert_eq!(r.definitions, 8);
    assert_eq!(r.instances, 248);
    assert_eq!(r.notes_after, 8 * 400 + 8 * 100);
    assert_eq!(stored_notes(&d), r.notes_after);
    assert!(lup_after < lup_before / 4, "{lup_before} -> {lup_after}");
    assert_eq!(export_to_bytes(&orig).unwrap(), export_to_bytes(&d).unwrap());
}

/// The last repeat ends before its window does (no End of Track padding):
/// the song must not grow — export, song end and the .lup stay exact.
#[test]
fn the_last_instance_does_not_lengthen_the_song() {
    let tr = {
        let mut e = Vec::new();
        for b in 0..4u64 {
            for k in 0..8u64 {
                note(&mut e, b * BAR + k * 120, 100, 0, 60 + k as u8, 100);
            }
        }
        track(e, 0)
    };
    let (orig, _) = import_bytes(&smf(1, PPQ, &[tr])).unwrap();
    let mut d = orig.clone();
    let mut h = History::default();
    let r = convert(&mut d, &mut h, &Options::default());
    assert_eq!(r.instances, 4);
    patronize::verify(&orig, &d).unwrap();
    assert_eq!(orig.duration_ticks(), d.duration_ticks(), "song end unchanged");
    assert_eq!(export_to_bytes(&orig).unwrap(), export_to_bytes(&d).unwrap());
}

/// The proof is not a rubber stamp: one changed note — in the shared
/// definition (all ten instances) or on the track — is reported.
#[test]
fn verify_reports_any_difference() {
    use plumspirit_engine::editor::target::NoteTarget;
    use plumspirit_engine::history::Operation;
    use plumspirit_engine::model::NoteRecord;
    let (orig, _) = import_bytes(&source()).unwrap();
    let mut d = orig.clone();
    let mut h = History::default();
    convert(&mut d, &mut h, &Options::default());
    patronize::verify(&orig, &d).unwrap();
    let content = patterns::library(&d).patterns[0].members[0].content;
    let host = 1; // the X track (track 0 holds only the Conductor's events)
    let def = d.clips().contents().iter().find(|c| c.id == content).unwrap();
    let mut record: NoteRecord = def.notes.iter().next().unwrap().record();
    record.start_tick += 7;
    let mut e = d.clone();
    h.apply(&mut e, Operation::InsertNote { track: NoteTarget::Content { host, content }, record }).unwrap();
    let err = patronize::verify(&orig, &e).unwrap_err();
    assert!(err.contains("differs"), "{err}");
    h.undo(&mut e).unwrap();
    patronize::verify(&orig, &e).unwrap();
}

/// A track that already has clips (or layers) is left alone and named in
/// the report; the other tracks are still converted.
#[test]
fn tracks_with_clips_are_skipped_with_a_reason() {
    use plumspirit_engine::editor::clips;
    let (orig, _) = import_bytes(&source()).unwrap();
    let mut d = orig.clone();
    let mut h = History::default();
    let op = clips::add_clip(&d, 2, 8 * BAR, BAR).unwrap();
    h.apply(&mut d, op).unwrap();
    let (_, r) = patronize::plan(&d, &Options::default()).unwrap();
    assert!(r.tracks_skipped.iter().any(|(i, why)| *i == 2 && why.contains("clips")), "{:?}", r.tracks_skipped);
    assert_eq!(r.tracks_converted, 1);
}

/// Reversible after saving: convert → .lup → reopen → Expand Patterns to Notes gives back exactly the original notes
/// (and export bytes), with the patterns gone from the library; Expand is one undo step.
#[test]
fn expand_reverses_the_conversion_after_a_save() {
    let (orig, _) = import_bytes(&source()).unwrap();
    let mut d = orig.clone();
    let mut h = History::default();
    convert(&mut d, &mut h, &Options::default());
    let (mut back, _) = project_from_bytes(&project_to_bytes(&d).unwrap()).unwrap();
    let mut h = History::default();
    let before_expand = back.state_fingerprint();
    let (op, r) = patronize::expand(&back, None).unwrap();
    eprintln!("{}", r.summary());
    assert_eq!(r.clips_expanded, 10);
    assert_eq!(r.notes_written, 10 * 16);
    assert_eq!(r.patterns_removed, 1);
    h.apply(&mut back, op.unwrap()).unwrap();
    back.validate_clips().unwrap();
    patronize::verify(&orig, &back).unwrap();
    assert_eq!(stored_notes(&back), stored_notes(&orig));
    assert!(back.clips().contents().is_empty());
    assert!(patterns::library(&back).patterns.is_empty());
    assert_eq!(export_to_bytes(&back).unwrap(), export_to_bytes(&orig).unwrap());
    h.undo(&mut back).unwrap();
    assert_eq!(back.state_fingerprint(), before_expand);
}

/// Deterministic across threads too (contract §014).
#[test]
fn conversion_is_deterministic_across_threads() {
    let (orig, _) = import_bytes(&source()).unwrap();
    let here = patronize::plan(&orig, &Options::default()).unwrap().1;
    let d = orig.clone();
    let there = std::thread::spawn(move || patronize::plan(&d, &Options::default()).unwrap().1).join().unwrap();
    assert_eq!(here, there);
}

/// Stress measurement (contract §015/§023): 1M and 10M notes, run when `PLUMSPIRIT_STRESS=1` (release build
/// recommended). Each size: import time, plan+apply, verify, stored notes, .lup bytes before/after, export equality,
/// peak RSS. Numbers go to docs/v1_1_2/PATRONIZE.md.
#[test]
fn stress_1m_and_10m_notes_when_requested() {
    if std::env::var_os("PLUMSPIRIT_STRESS").is_none_or(|v| v != "1") {
        eprintln!("PLUMSPIRIT_STRESS=1 not set: the 1M/10M measurement is skipped");
        return;
    }
    for total in [1_000_000u64, 10_000_000] {
        let tracks_n = 16u64;
        let per_bar = 250u64;
        let bars = total / tracks_n / per_bar;
        let mut tracks = vec![{
            let mut t = TrackBytes::new();
            t.meta(0, 0x51, &[0x03, 0xD0, 0x90]);
            t.eot(0)
        }];
        for tr in 0..tracks_n {
            let mut e = Vec::with_capacity((bars * per_bar * 2) as usize);
            for b in 0..bars {
                // 6 distinct bars cycling, plus one unique bar every 50.
                let variant = if b % 50 == 49 { 100 + b } else { b % 6 };
                for k in 0..per_bar {
                    let key = 10 + ((k * 7 + variant * 13 + tr) % 100) as u8;
                    note(&mut e, b * BAR + k * 7, 5, (tr % 16) as u8, key, 1 + (variant % 120) as u8);
                }
            }
            tracks.push(track(e, bars * BAR));
        }
        let src = smf(1, PPQ, &tracks);
        drop(tracks);
        let t0 = std::time::Instant::now();
        let (orig, _) = import_bytes(&src).unwrap();
        let import = t0.elapsed();
        drop(src);
        let lup_before = project_to_bytes(&orig).unwrap().len();
        let mut d = orig.clone();
        let mut h = History::new(plumspirit_engine::history::HistoryLimits {
            max_bytes: 4 << 30,
            ..plumspirit_engine::history::HistoryLimits::default()
        });
        let t1 = std::time::Instant::now();
        let r = convert(&mut d, &mut h, &Options::default());
        let plan = t1.elapsed();
        let t2 = std::time::Instant::now();
        patronize::verify(&orig, &d).unwrap();
        let verify = t2.elapsed();
        let lup_after = project_to_bytes(&d).unwrap().len();
        let t3 = std::time::Instant::now();
        let same = export_to_bytes(&orig).unwrap() == export_to_bytes(&d).unwrap();
        let export = t3.elapsed();
        assert!(same, "export differs at {total}");
        let rss = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("VmHWM"))
                    .map(|l| l.split_whitespace().nth(1).unwrap_or("?").to_string())
            })
            .unwrap_or_else(|| "?".into());
        eprintln!(
            "STRESS {total} notes: import {import:?}; plan+apply {plan:?}; verify {verify:?}; export x2 {export:?}; stored notes {} -> {}; .lup {lup_before} -> {lup_after} bytes; peak RSS {rss} kB; {}",
            r.notes_before,
            r.notes_after,
            r.summary()
        );
        assert_eq!(stored_notes(&d), r.notes_after);
    }
}
