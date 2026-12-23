//! v1.5: operations and the musical clipboard have no size ceiling of their own; the limits a user switches on are
//! exact; every large edit is whole and can be undone.

mod tool_support;

use plumspirit_engine::editor::interchange::{self, ClipBlock, Music, Origin};
use plumspirit_engine::editor::{Clipboard, EditControl, clips};
use plumspirit_engine::history::{History, HistoryError, HistoryLimits, Operation};
use plumspirit_engine::model::project::KeyRange;
use plumspirit_engine::model::{Bpm, ClipId, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument, SubchannelId};
use plumspirit_engine::transform::registry::{BuildCtx, registry};
use plumspirit_engine::transform::rng::Rng;
use plumspirit_engine::transform::run::{build_operation, collect_in, run_kernel, run_kernel_owned, take_operation};
use plumspirit_engine::transform::{
    Ctx, Limits, ParamSet, ParamValue, Source, TrackScope, TransformError, TransformRun, tool,
};
use tool_support::random_value;

const SCOPE: TrackScope = TrackScope { index: 0, all: false, content: None };

/// `n` selected notes in chords of seven, attributes from the index.
fn doc(n: u64) -> PlumDocument {
    let mut d = PlumDocument::new_project("v15".into(), Bpm::DEFAULT, 960);
    let records: Vec<NoteRecord> = (0..n).map(note).collect();
    let notes = &mut d.track_mut(0).unwrap().notes;
    notes.insert_sorted_batch(&records, true).unwrap();
    d
}

fn note(i: u64) -> NoteRecord {
    let attrs = NoteAttrs::new(
        (30 + i * 5 % 60) as u8,
        (1 + i * 11 % 127) as u8,
        (i % 16) as u8,
        (i % 128) as u8,
        if i % 3 == 0 { NoteOffKind::NoteOnZero } else { NoteOffKind::NoteOff },
    );
    NoteRecord::new(i / 7 * 120, 1 + i * 37 % 600, attrs.unwrap())
}

fn records(d: &PlumDocument) -> Vec<NoteRecord> {
    d.track(0).unwrap().notes.iter().map(|v| v.record()).collect()
}

fn run_with(
    d: &PlumDocument, id: &str, set: &[(&str, ParamValue)], limits: Limits,
) -> Result<TransformRun, TransformError> {
    let def = tool(id).unwrap();
    let mut values = ParamSet::defaults(&(def.spec)().params);
    for (k, v) in set {
        values.set(k, v.clone());
    }
    let ctx = Ctx { limits, ..Ctx::simple(960) };
    let src = collect_in(def, d, &[SCOPE], &values, limits.source_cap(), Some(&ctx))?;
    let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
    let kernel = def.kernel(&values, &b)?;
    run_kernel_owned(kernel.as_ref(), src, def.boundary(&values), &limits, None)
}

/// Results written over the source equal results written beside it, for every
/// tool that offers it, at sizes around the working part.
#[test]
fn in_place_runs_equal_ordinary_runs() {
    let mut covered = 0;
    for n in [1u64, 5_000, 40_000] {
        let d = doc(n);
        let ctx = Ctx::simple(960);
        for def in registry() {
            for seed in 0..4u64 {
                let spec = (def.spec)();
                let mut values = ParamSet::defaults(&spec.params);
                if seed > 0 {
                    let mut r = Rng::new(seed * 7919 + n);
                    for p in &spec.params {
                        if r.chance(0.3)
                            && let Some(v) = random_value(p, &mut r, KeyRange::Standard)
                        {
                            values.set(p.key, v);
                        }
                    }
                }
                let limits = Limits::preview(Some(256 << 20));
                let collect = || collect_in(def, &d, &[SCOPE], &values, usize::MAX, Some(&ctx));
                let Ok(src) = collect() else { continue };
                let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
                let Ok(kernel) = def.kernel(&values, &b) else {
                    continue;
                };
                if kernel.per_note().is_none() {
                    continue;
                }
                let boundary = def.boundary(&values);
                let a = run_kernel(kernel.as_ref(), &src, boundary, &limits, None);
                let b = run_kernel_owned(kernel.as_ref(), src, boundary, &limits, None);
                match (a, b) {
                    (Ok(a), Ok(b)) => {
                        assert_eq!(a.notes, b.notes, "{} {seed}", def.id);
                        assert_eq!(a.stats, b.stats, "{} {seed}", def.id);
                        assert_eq!(a.events, b.events, "{} {seed}", def.id);
                        assert_eq!(a.source_count, b.source_count);
                        assert_eq!(a.summary(), b.summary());
                        covered += usize::from(n == 40_000);
                    }
                    (Err(a), Err(b)) => assert_eq!(a.user_message(), b.user_message()),
                    (a, b) => panic!("{}: {:?} / {:?}", def.id, a.is_ok(), b.is_ok()),
                }
            }
        }
    }
    assert!(covered >= 10, "{covered} in-place runs compared");
}

/// The user's limits hold at exactly their number, count the whole operation
/// and change nothing when they stop it; switched off they are not there.
#[test]
fn chosen_limits_are_exact_and_refuse_whole_operations() {
    let d = doc(30_000);
    let limited =
        |source: Option<u64>, notes: Option<u64>| Limits { max_source: source, max_notes: notes, ..Limits::default() };
    // Source: at the limit, one under it.
    let up = [("semis", ParamValue::Int(1))];
    assert!(run_with(&d, "transpose", &up, limited(Some(30_000), None)).is_ok());
    match run_with(&d, "transpose", &up, limited(Some(29_999), None)) {
        Err(TransformError::TooLarge(m)) => {
            assert!(m.contains("30,000") && m.contains("29,999") && m.contains("Settings"), "{m}")
        }
        other => panic!("{:?}", other.map(|r| r.notes.len())),
    }
    // Output, for a tool that maps in place and one that adds notes.
    for (id, out) in [("transpose", 30_000), ("duplicate", 60_000)] {
        let ok = run_with(&d, id, &up, limited(None, Some(out))).unwrap();
        assert_eq!(ok.notes.len() as u64, out);
        match run_with(&d, id, &up, limited(None, Some(out - 1))) {
            Err(TransformError::TooLarge(m)) => assert!(m.contains("Settings"), "{m}"),
            other => panic!("{id}: {:?}", other.map(|r| r.notes.len())),
        }
        assert!(run_with(&d, id, &up, Limits::default()).is_ok());
    }
    // Each limit by itself: the other one does not reach over.
    assert!(run_with(&d, "duplicate", &[], limited(Some(30_000), None)).is_ok());
}

/// A preview whose estimate is above the memory left waits for Apply.
#[test]
fn a_preview_is_held_back_but_an_apply_is_tried() {
    let d = doc(2_000);
    let small = Limits::preview(Some(100_000));
    match run_with(&d, "duplicate", &[], small) {
        Err(TransformError::Held(m)) => assert!(m.contains("memory left"), "{m}"),
        other => panic!("{:?}", other.map(|r| r.notes.len())),
    }
    let apply = Limits { hold: false, ..small };
    let run = run_with(&d, "duplicate", &[], apply).unwrap();
    assert_eq!(run.notes.len(), 4_000);
    assert!(run.warning.is_some());
}

/// Moving a run's notes into the edit makes the same edit as copying them, and a refused edit leaves them in the run.
#[test]
fn moved_and_copied_notes_make_the_same_edit() {
    for id in ["transpose", "duplicate", "stretch"] {
        let set = [("semis", ParamValue::Int(2)), ("factor", ParamValue::Float(150.0))];
        let (mut a, mut b) = (doc(9_000), doc(9_000));
        let mut run = run_with(&a, id, &set, Limits::default()).unwrap();
        let copied = build_operation(&mut b, &run, "t").unwrap();
        let moved = take_operation(&mut a, &mut run, "t").unwrap();
        assert!(run.notes.is_empty());
        let (mut ha, mut hb) = (History::default(), History::default());
        ha.apply(&mut a, moved).unwrap();
        hb.apply(&mut b, copied).unwrap();
        assert_eq!(records(&a), records(&b), "{id}");
        ha.undo(&mut a).unwrap();
        assert_eq!(records(&a), records(&doc(9_000)), "{id}");
        ha.redo(&mut a).unwrap();
        assert_eq!(records(&a), records(&b), "{id}");
    }
    // Unchanged and stale runs keep their notes.
    let mut d = doc(9_000);
    let mut same = run_with(&d, "transpose", &[], Limits::default()).unwrap();
    let r = take_operation(&mut d, &mut same, "t");
    assert!(matches!(r, Err(TransformError::Unchanged)));
    assert_eq!(same.notes.len(), 9_000);
    let mut run = run_with(&d, "transpose", &[("semis", ParamValue::Int(1))], Limits::default()).unwrap();
    d.track_mut(0).unwrap().notes.insert(note(3), false).unwrap();
    let r = take_operation(&mut d, &mut run, "t");
    assert!(matches!(r, Err(TransformError::Stale)));
    assert_eq!(run.notes.len(), 9_000);
}

/// A step larger than the memory the history keeps is still undone and redone;
/// only a step the system has no room for is handed back, untouched.
#[test]
fn an_edit_of_any_size_can_be_undone() {
    let mut d = doc(100_000);
    let before = records(&d);
    let mut h = History::new(HistoryLimits { max_bytes: 10_000, max_entries: 100 });
    h.reset(true);
    let delete = || Operation::DeleteSelected { track: 0.into() };
    h.apply(&mut d, delete()).unwrap();
    assert!(h.bytes() > 10_000 && records(&d).is_empty());
    h.undo(&mut d).unwrap().unwrap();
    assert_eq!(records(&d), before);
    assert!(h.is_at_saved_state());
    h.redo(&mut d).unwrap().unwrap();
    assert!(records(&d).is_empty());
    h.undo(&mut d).unwrap().unwrap();
    d.track_mut(0).unwrap().notes.select_all();
    h.set_step_room(Some(10_000));
    match h.apply(&mut d, delete()) {
        Err(HistoryError::TooLarge { needed, limit, .. }) => {
            assert!(needed > 10_000 && limit == 10_000)
        }
        other => panic!("{:?}", other.map(|_| ())),
    }
    assert_eq!(records(&d), before);
}

/// Tools read all of their context: more than the 2^20 notes v1.4.2 stopped at.
#[test]
fn context_is_read_whole() {
    let n = (1u64 << 20) + 5_000;
    let mut d = doc(n);
    let notes = &mut d.track_mut(0).unwrap().notes;
    notes.clear_selection();
    notes.select_range(0, 1, false);
    let selected = notes.selected_count();
    let src = Source::collect(&d, &[SCOPE], usize::MAX).unwrap();
    let src = src.with_context_between(&d, 0, u64::MAX);
    assert_eq!(src.context.len(), n as usize - selected);
}

fn encoded(d: &PlumDocument, clip: &Clipboard) -> Vec<u8> {
    interchange::encode(Origin::new(d, 7), &Music::Notes(clip.clone())).unwrap()
}

fn decoded_notes(bytes: &[u8]) -> Clipboard {
    match interchange::decode(bytes).unwrap().1 {
        Music::Notes(c) => c,
        other => panic!("{}", other.label()),
    }
}

/// Copies up to v1.4.2's sizes keep its format; one note more uses the 64-bit form and keeps every note.
#[test]
fn the_clipboard_passes_the_old_note_ceiling() {
    let d = doc(1);
    let attrs = note(5).attrs;
    let many = |n: u64| {
        let mut c: Vec<NoteRecord> = (0..n).map(|i| NoteRecord::new(i / 4 * 3, 1 + i % 5, attrs)).collect();
        c.last_mut().unwrap().duration_ticks = 1 << 40;
        Clipboard::from_channel_records(c)
    };
    let old = encoded(&d, &many(4_000_000));
    assert_eq!(u16::from_le_bytes([old[8], old[9]]), 1);
    drop(old);
    let clip = many(4_000_001);
    let bytes = encoded(&d, &clip);
    assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 3);
    assert_eq!(interchange::declared_len(&bytes, u64::MAX), Some(bytes.len() as u64));
    assert_eq!(decoded_notes(&bytes), clip);
    for cut in [0, 8, 12, 27, 35, 36, 40, bytes.len() - 1] {
        assert!(interchange::decode(&bytes[..cut]).is_err(), "{cut}");
    }
}

/// The bytes v1.4.2 wrote for this selection (recorded from that version).
#[test]
fn small_payloads_are_byte_for_byte_what_older_versions_read() {
    let mut d = doc(5_000);
    d.track_mut(0).unwrap().infer_subchannels_from_channels();
    let clip = Clipboard::copy_selected(d.track(0).unwrap()).unwrap().unwrap();
    let bytes = encoded(&d, &clip);
    let sum = u32::from_le_bytes(bytes[bytes.len() - 4..].try_into().unwrap());
    assert_eq!((bytes.len(), sum), V142_PAYLOAD);
    assert_eq!(decoded_notes(&bytes), clip);
}

const V142_PAYLOAD: (usize, u32) = (44_095, 0xa60e_6bfd);

/// There is no longest copy: spans past Domino's 2^31 ticks and up to the last
/// tick survive, in both directions of a PPQN change.
#[test]
fn sparse_copies_have_no_longest_duration() {
    for span in [1u64 << 31, 1 << 40, u64::MAX - 100] {
        let mut d = PlumDocument::new_project("long".into(), Bpm::DEFAULT, 480);
        let attrs = note(1).attrs;
        let r = [NoteRecord::new(10, 5, attrs), NoteRecord::new(10 + span, 9, attrs)];
        d.track_mut(0).unwrap().notes.insert_sorted_batch(&r, true).unwrap();
        let clip = Clipboard::copy_selected(d.track(0).unwrap()).unwrap().unwrap();
        assert_eq!(clip.span(), span + 9);
        let back = decoded_notes(&encoded(&d, &clip));
        assert_eq!(back, clip);
        let edit = back.into_paste(&d, 0, 10).unwrap();
        let mut h = History::default();
        let op = Operation::Prepared { edit, label: "Paste" };
        h.apply(&mut d, op).unwrap();
        assert_eq!(records(&d), [r[0], r[0], r[1], r[1]]);
    }
}

/// More clips than the 16,384 v1.4.2 took, with their contents.
#[test]
fn the_clipboard_passes_the_old_clip_ceiling() {
    let mut d = doc(20);
    let id = ClipId::Primary(d.track(0).unwrap().id());
    let copies: Vec<(ClipId, usize, u64)> = (1..=17_000u64).map(|k| (id, 0, k * 10_000)).collect();
    let mut h = History::default();
    let op = clips::duplicate_clips(&d, &copies, true).unwrap();
    h.apply(&mut d, op).unwrap();
    let ids: Vec<ClipId> = d.placements_on(0).iter().map(|p| p.id).collect();
    assert_eq!(ids.len(), 17_001);
    let block = ClipBlock::capture(&d, &ids, clips::copy_clips(&d, &ids).unwrap()).unwrap();
    assert_eq!(block.note_count(), 17_001 * 20);
    let origin = Origin::new(&d, 0);
    let bytes = interchange::encode_controlled(origin, &Music::Clips(block), EditControl::default()).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 3);
    let Music::Clips(back) = interchange::decode(&bytes).unwrap().1 else { panic!() };
    assert_eq!((back.len(), back.note_count()), (17_001, 17_001 * 20));
}

/// A pasted subchannel the destination lacks is made; others are reused.
#[test]
fn a_moved_paste_resolves_subchannels_like_a_copied_one() {
    let mut a = doc(64);
    a.track_mut(0).unwrap().infer_subchannels_from_channels();
    let clip = Clipboard::copy_selected(a.track(0).unwrap()).unwrap().unwrap();
    let dest = PlumDocument::new_project("dest".into(), Bpm::DEFAULT, 960);
    let copied = clip.prepare_paste(&dest, 0, 77).unwrap();
    let moved = clip.clone().into_paste(&dest, 0, 77).unwrap();
    assert_eq!(copied, moved);
    let unknown = Clipboard::from_records(vec![NoteRecord { sub: SubchannelId(900), ..note(1) }]);
    let mut d = dest;
    let mut h = History::default();
    let edit = unknown.into_paste(&d, 0, 0).unwrap();
    h.apply(&mut d, Operation::Prepared { edit, label: "Paste" }).unwrap();
    assert_eq!(records(&d)[0].sub, d.track(0).unwrap().subchannels().first().id);
}

/// Acceleration bends the progression of a step, and Displacement Acceleration also the trails' spacing. Where it can
/// change nothing, the run says what it needs instead of looking broken.
#[test]
fn trails_acceleration_works_with_a_step_and_explains_itself_without_one() {
    let d = doc(14);
    let trails = |set: &[(&str, f64)], state: u32| {
        let mut all: Vec<(&str, ParamValue)> = set.iter().map(|&(k, v)| (k, ParamValue::Float(v))).collect();
        all.push(("state", ParamValue::Choice(state)));
        let run = run_with(&d, "trails", &all, Limits::default()).unwrap();
        let notes = run.notes.clone();
        (notes, run.message.clone().unwrap_or_default(), run.summary())
    };
    for (acc, step, value) in [
        ("acc.scale", "scale_x", 80.0),
        ("acc.disp", "pos_y", 1.0),
        ("acc.disp", "pos_x", 3.0),
        ("acc.z", "pos_z", 10.0),
        ("acc.rot", "rotate", 5.0),
    ] {
        let plain = trails(&[(step, value)], 0);
        let bent = trails(&[(step, value), (acc, 60.0)], 0);
        assert_ne!(plain.0, bent.0, "{acc} with {step}");
        assert_eq!((plain.1.as_str(), bent.1.as_str()), ("", ""));
        // Alone, and with one state for every trail.
        if acc == "acc.disp" {
            let alone = trails(&[(acc, 60.0)], 0);
            assert_ne!(alone.0, trails(&[], 0).0, "the spacing");
            assert_eq!(alone.1, "");
            continue;
        }
        let alone = trails(&[(acc, 60.0)], 0);
        assert_eq!(alone.0, trails(&[], 0).0);
        assert!(alone.1.contains("Acceleration has no effect: set "), "{}", alone.1);
        assert!(alone.2.contains(&alone.1), "shown with the result: {}", alone.2);
        let same = trails(&[(step, value), (acc, 60.0)], 1);
        assert!(same.1.contains("same state"), "{}", same.1);
    }
}

/// Displacement Acceleration a: the gaps between the trails are s, s, s(1 + a), s(1 + a)(1 + 2a) …, on both sides of
/// the source and for either generation state; without it the trails stay evenly spaced.
#[test]
fn trails_acceleration_changes_the_spacing_between_trails() {
    let mut d = PlumDocument::new_project("spacing".into(), Bpm::DEFAULT, 960);
    let store = &mut d.track_mut(0).unwrap().notes;
    let at = 100_000;
    let attrs = NoteAttrs::new(60, 100, 0, 0, NoteOffKind::NoteOff).unwrap();
    store.insert(NoteRecord::new(at, 120, attrs), true).unwrap();
    for (acc, gaps) in [
        (0.0, [200, 200, 200, 200]),
        (50.0, [200, 200, 300, 600]),
        (-25.0, [200, 200, 150, 75]),
        (-100.0, [200, 200, 0, 0]),
    ] {
        for state in [0, 1] {
            let set = [
                ("count", ParamValue::Int(4)),
                ("before", ParamValue::Int(4)),
                ("separation", ParamValue::Int(200)),
                ("fade", ParamValue::Choice(0)),
                ("state", ParamValue::Choice(state)),
                ("acc.disp", ParamValue::Float(acc)),
            ];
            let run = run_with(&d, "trails", &set, Limits::default()).unwrap();
            let starts: Vec<u64> = run.notes.iter().map(|n| n.start).collect();
            let mut want = vec![at];
            let mut far = 0;
            for gap in gaps {
                far += gap;
                want.extend([at - far, at + far]);
            }
            want.sort_unstable();
            assert_eq!(starts, want, "acceleration {acc}, state {state}");
            assert!(run.notes.iter().all(|n| n.dur == 120 && n.pitch == 60));
        }
    }
}
