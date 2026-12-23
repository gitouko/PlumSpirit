//! V11-CLIP-02 (contract §010, DOCX p.2): live looping Clips. A looping clip repeats its loop region virtually — the
//! content is stored once — and every reader (playback lanes, note counts, song end, export, `.lup`, the undo journal,
//! the musical clipboard) sees each repeat exactly as if it were a plain linked clip.

mod common;

use plumspirit_engine::editor::clips::{auto_loop_len, copy_clips, paste_clips, resize_clip, set_looping, slice_clips};
use plumspirit_engine::editor::interchange::{ClipBlock, Music, Origin, decode, encode};
use plumspirit_engine::history::{History, HistoryLimits, Operation};
use plumspirit_engine::midi::{ExportOptions, export_to_bytes_with, plan_export_with};
use plumspirit_engine::model::clip::{MAX_LOOP_REPEATS, check_loop};
use plumspirit_engine::model::placed::{PlacedLane, PlacedNotes};
use plumspirit_engine::model::{
    Bpm, ClipId, ClipPlacement, ContentRef, LoopRegion, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument,
};
use plumspirit_engine::native::{LupControl, load_project, save_project};

const PPQ: u64 = 960;
const BAR: u64 = 4 * PPQ;

fn note(t: u64, d: u64, p: u8) -> NoteRecord {
    NoteRecord::new(t, d, NoteAttrs::new(p, 100, 0, 0, NoteOffKind::NoteOff).unwrap())
}

/// Track 1 holds a 1½-bar figure (its last note ends at 1,440 + 360 ticks into bar 2); track 2 a long line.
fn song() -> PlumDocument {
    let mut d = PlumDocument::new_project("loops".into(), Bpm::DEFAULT, PPQ as u32);
    d.add_track().unwrap();
    let a: Vec<NoteRecord> = (0..6u64).map(|k| note(k * 960, 360, 60 + k as u8)).collect();
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&a, false).unwrap();
    let b: Vec<NoteRecord> = (0..40u64).map(|k| note(k * 480, 240, 40)).collect();
    d.track_mut(1).unwrap().notes.insert_sorted_batch(&b, false).unwrap();
    d
}

fn apply(d: &mut PlumDocument, h: &mut History, plan: impl FnOnce(&PlumDocument) -> Operation) {
    let op = plan(d);
    h.apply(d, op).unwrap();
    d.validate_clips().unwrap();
}

type Key = (u64, u64, u8);

/// What track `i` plays, in song order (every placement and repeat).
fn plays(d: &PlumDocument, i: usize) -> Vec<Key> {
    let lanes: Vec<PlacedLane> =
        d.placed_contents(i).iter().filter(|pc| !pc.placement.muted).map(PlacedLane::of).collect();
    PlacedNotes::new(&lanes).map(|r| (r.start_tick, r.duration_ticks, r.attrs.pitch())).collect()
}

fn primary(d: &PlumDocument, i: usize) -> ClipId {
    ClipId::Primary(d.track(i).unwrap().id())
}

fn looped(d: &PlumDocument, i: usize) -> ClipPlacement {
    d.clips().placement(primary(d, i)).unwrap()
}

#[test]
fn repeats_and_seams_follow_the_loop_region_and_its_phase() {
    let mut p = ClipPlacement::primary(plumspirit_engine::model::TrackId(1));
    p.start = 1000;
    p.offset = 300;
    p.length = Some(1200);
    p.looping = Some(LoopRegion { start: 100, len: 400 });
    // First repeat: content 300..500 (200 ticks), then 100..500 twice, then a cut 200-tick repeat.
    let it: Vec<(u64, u64, Option<u64>)> = p.iterations().map(|q| (q.start, q.offset, q.length)).collect();
    assert_eq!(
        it,
        vec![(1000, 300, Some(200)), (1200, 100, Some(400)), (1600, 100, Some(400)), (2000, 100, Some(200))]
    );
    assert_eq!(p.repeat_count(), 4);
    assert_eq!(p.seams().collect::<Vec<_>>(), vec![1200, 1600, 2000]);
    assert_eq!(p.content_window(), (300, 500));
    assert!(p.iterations().all(|q| q.looping.is_none()));
    // The span is the clip's length, whatever the loop.
    assert_eq!(p.song_span(0), (1000, 2200));
    // Not looping: one repeat, the clip itself.
    p.looping = None;
    assert_eq!(p.iterations().collect::<Vec<_>>(), vec![p.clone()]);
    assert_eq!(p.seams().count(), 0);
    // Invalid regions are refused with a reason.
    let r = LoopRegion { start: 100, len: 400 };
    assert!(check_loop(300, None, r).is_err());
    assert!(check_loop(50, Some(10), r).is_err());
    assert!(check_loop(500, Some(10), r).is_err());
    assert!(check_loop(300, Some(10), LoopRegion { start: 100, len: 0 }).is_err());
    assert!(check_loop(100, Some(MAX_LOOP_REPEATS * 400), r).is_ok());
    assert!(check_loop(100, Some(MAX_LOOP_REPEATS * 400 + 1), r).is_err());
}

#[test]
fn loop_clip_rounds_to_whole_bars_and_repeats_every_note_when_stretched() {
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    let before = plays(&d, 0);
    let id = primary(&d, 0);
    // The figure ends at 5 × 960 + 360 = 5,160: two 4/4 bars.
    let p = d.clips().placement(id).unwrap_or_else(|| ClipPlacement::primary(d.track(0).unwrap().id()));
    assert_eq!(auto_loop_len(&d, &p), 2 * BAR);
    apply(&mut d, &mut h, |d| set_looping(d, &[id], true).unwrap());
    let p = looped(&d, 0);
    assert_eq!(p.looping, Some(LoopRegion { start: 0, len: 2 * BAR }));
    assert_eq!(p.length, Some(2 * BAR));
    // One repeat: exactly what it played before.
    assert_eq!(plays(&d, 0), before);
    // Stretch to five bars: 2½ repeats, every note of each.
    apply(&mut d, &mut h, |d| resize_clip(d, id, 0, 0, Some(5 * BAR)).unwrap());
    let got = plays(&d, 0);
    let mut want = Vec::new();
    for k in 0..3u64 {
        for &(t, len, key) in &before {
            let at = k * 2 * BAR + t;
            if at < 5 * BAR {
                want.push((at, len, key));
            }
        }
    }
    assert_eq!(got, want);
    assert_eq!(d.placed_note_count(0), want.len());
    assert!(d.placed_note_count(0) > before.len() * 2);
    // The song end follows the last repeat.
    assert!(d.duration_ticks() >= want.last().unwrap().0 + want.last().unwrap().1);
    // Undo restores the plain clip exactly; redo the loop.
    h.undo(&mut d).unwrap();
    h.undo(&mut d).unwrap();
    assert_eq!(plays(&d, 0), before);
    assert!(d.clips().is_identity());
    h.redo(&mut d).unwrap();
    h.redo(&mut d).unwrap();
    assert_eq!(plays(&d, 0), want);
    // Stop Looping keeps the first repeat only.
    apply(&mut d, &mut h, |d| set_looping(d, &[id], false).unwrap());
    assert_eq!(plays(&d, 0), before);
    assert!(looped(&d, 0).looping.is_none());
}

/// The looping clip and its hand-made equivalent: one plain linked clip per
/// repeat (`d` must have track 1 looping as the only clip).
fn hand_made(d: &PlumDocument) -> PlumDocument {
    let p = looped(d, 0);
    let mut copy = d.clone();
    let mut layout = copy.clips().layout();
    layout.placements.clear();
    let mut next = layout.next_clip;
    for (k, mut r) in p.iterations().enumerate() {
        if k == 0 {
            r.id = p.id;
        } else {
            r.id = ClipId::Placed(next);
            next += 1;
        }
        r.revision = 0;
        layout.placements.push(r);
    }
    layout.placements.sort_by_key(|q| q.id);
    layout.next_clip = next;
    let op = Operation::SetClips { layout: Box::new(layout), contents: Vec::new(), label: "hand-made repeats" };
    let mut h = History::new(HistoryLimits::default());
    h.apply(&mut copy, op).unwrap();
    copy.validate_clips().unwrap();
    copy
}

#[test]
fn a_looping_clip_exports_exactly_like_its_repeats_as_linked_clips() {
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    let id = primary(&d, 0);
    apply(&mut d, &mut h, |d| set_looping(d, &[id], true).unwrap());
    // Start mid-bar, a phase into the loop, 4⅓ repeats.
    apply(&mut d, &mut h, |d| resize_clip(d, id, 1200, 0, Some(9 * BAR + 320)).unwrap());
    let p = looped(&d, 0);
    assert!(p.repeat_count() >= 5, "{:?}", p);
    let hand = hand_made(&d);
    assert_eq!(plays(&d, 0), plays(&hand, 0));
    let flat = d.materialize_placements();
    assert!(flat.clips_are_identity());
    let mut compared = 0;
    for (name, o) in common::corpus::combos(&d) {
        for (other, label) in [(&hand, "hand-made"), (flat.as_ref(), "materialized")] {
            let a = plan_export_with(&d, o);
            let b = plan_export_with(other, o);
            assert_eq!(a.blockers, b.blockers, "{name} vs {label}");
            if !a.blockers.is_empty() {
                continue;
            }
            let x = export_to_bytes_with(&d, &a).unwrap();
            let y = export_to_bytes_with(other, &b).unwrap();
            assert_eq!(x, y, "{name} vs {label}");
            compared += 1;
        }
    }
    assert!(compared >= 4, "{compared}");
    // The default export holds every repeated note.
    let o = ExportOptions::default();
    let plan = plan_export_with(&d, o);
    assert!(plan.blockers.is_empty());
}

#[test]
fn a_loop_slices_and_trims_anywhere_without_moving_a_note() {
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    let id = primary(&d, 0);
    apply(&mut d, &mut h, |d| set_looping(d, &[id], true).unwrap());
    apply(&mut d, &mut h, |d| resize_clip(d, id, 0, 0, Some(7 * BAR)).unwrap());
    let whole = plays(&d, 0);
    // Slice mid-repeat: the right part starts at the same phase.
    apply(&mut d, &mut h, |d| slice_clips(d, &[id], 3 * BAR + 500).unwrap());
    assert_eq!(d.clips().explicit_placements().len(), 2);
    assert!(d.clips().explicit_placements().iter().all(|p| p.loops()));
    assert_eq!(plays(&d, 0), whole);
    // Trim the right part's left edge later and back: the notes that remain stay where they were.
    let right = d.clips().explicit_placements().iter().find(|p| p.start == 3 * BAR + 500).unwrap().clone();
    let end = right.start + right.length.unwrap();
    let cut = 4 * BAR + 100;
    apply(&mut d, &mut h, |d| resize_clip(d, right.id, cut, 0, Some(end - cut)).unwrap());
    let trimmed: Vec<Key> = whole.iter().copied().filter(|&(t, _, _)| t < 3 * BAR + 500 || t >= cut).collect();
    assert_eq!(plays(&d, 0), trimmed);
    // Extend it left past its old start (the loop wraps backwards).
    let back = 3 * BAR;
    apply(&mut d, &mut h, |d| resize_clip(d, right.id, back, 0, Some(end - back)).unwrap());
    let mut left_and_right: Vec<Key> = whole.iter().copied().filter(|&(t, _, _)| t < 3 * BAR + 500).collect();
    left_and_right.extend(whole.iter().copied().filter(|&(t, _, _)| t >= back));
    left_and_right.sort_by_key(|k| k.0);
    let mut got = plays(&d, 0);
    got.sort_by_key(|k| k.0);
    assert_eq!(got, left_and_right);
}

#[test]
fn loops_survive_save_load_the_journal_and_the_musical_clipboard() {
    let dir = std::env::temp_dir().join(format!("ps_v11_loops_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    // A project with clips but no loop stays format version 7 (v1.0.x opens it).
    let id1 = primary(&d, 1);
    apply(&mut d, &mut h, |d| resize_clip(d, id1, 480, 0, Some(BAR)).unwrap());
    let plain = dir.join("plain.lup");
    save_project(&d, &plain, LupControl::default()).unwrap();
    let (_, r) = load_project(&plain, LupControl::default()).unwrap();
    assert_eq!(r.version, 7);
    // With a loop: version 8, and the loop comes back exactly.
    let id = primary(&d, 0);
    apply(&mut d, &mut h, |d| set_looping(d, &[id], true).unwrap());
    apply(&mut d, &mut h, |d| resize_clip(d, id, 960, 0, Some(5 * BAR + 77)).unwrap());
    let file = dir.join("loops.lup");
    save_project(&d, &file, LupControl::default()).unwrap();
    let (back, r) = load_project(&file, LupControl::default()).unwrap();
    assert_eq!(r.version, 8);
    assert_eq!(back.clips().placement(id).unwrap().looping, looped(&d, 0).looping);
    assert_eq!(plays(&back, 0), plays(&d, 0));
    // A v1.0.x reader (format 7) refuses the file instead of dropping loops: the header says 8.
    let bytes = std::fs::read(&file).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 8);
    // A version 7 file that claims a loop flag is refused, not misread.
    let mut forged = bytes.clone();
    forged[8..10].copy_from_slice(&7u16.to_le_bytes());
    assert!(load_project_bytes(&dir, &forged).is_err());
    // Musical clipboard: version 1 without loops, version 2 with; round trip.
    let plainc = copy_clips(&d, &[id1]).unwrap();
    let block = ClipBlock::capture(&d, &[id1], plainc).unwrap();
    let bytes1 = encode(Origin::new(&d, 0), &Music::Clips(block)).unwrap();
    assert_eq!(u16::from_le_bytes([bytes1[8], bytes1[9]]), 1);
    let loopc = copy_clips(&d, &[id]).unwrap();
    assert_eq!(loopc.entries[0].looping, looped(&d, 0).looping);
    let block = ClipBlock::capture(&d, &[id], loopc).unwrap();
    let bytes2 = encode(Origin::new(&d, 0), &Music::Clips(block)).unwrap();
    assert_eq!(u16::from_le_bytes([bytes2[8], bytes2[9]]), 2);
    let (_, music) = decode(&bytes2).unwrap();
    let Music::Clips(b) = music else { panic!("clips") };
    assert_eq!(b.clips().entries[0].looping, looped(&d, 0).looping);
    // Paste the loop on track 2: it plays the same notes shifted.
    let mut e = d.clone();
    let mut h2 = History::new(HistoryLimits::default());
    apply(&mut e, &mut h2, |d| paste_clips(d, b.clips(), 1, 960).unwrap());
    let pasted = e
        .clips()
        .explicit_placements()
        .iter()
        .find(|p| p.track == e.track(1).unwrap().id() && p.loops())
        .unwrap()
        .clone();
    assert!(matches!(pasted.content, ContentRef::Owned(_)));
    assert_eq!(pasted.repeat_count(), looped(&d, 0).repeat_count());
    std::fs::remove_dir_all(&dir).ok();
}

fn load_project_bytes(dir: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let f = dir.join("forged.lup");
    std::fs::write(&f, bytes).unwrap();
    load_project(&f, LupControl::default()).map(|_| ()).map_err(|e| e.to_string())
}

#[test]
fn a_loop_keeps_its_bars_through_a_ppqn_change() {
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    let id = primary(&d, 0);
    apply(&mut d, &mut h, |d| set_looping(d, &[id], true).unwrap());
    apply(&mut d, &mut h, |d| resize_clip(d, id, 0, 0, Some(5 * BAR)).unwrap());
    let before = plays(&d, 0);
    use plumspirit_engine::editor::ppqn::{PpqnMode, prepare_change_ppqn};
    let (tb, _) = prepare_change_ppqn(&d, 480, PpqnMode::Beats).unwrap();
    let op = Operation::SetTimebase { timebase: Box::new(tb), label: "Change PPQN" };
    apply(&mut d, &mut h, |_| op);
    let p = looped(&d, 0);
    assert_eq!(p.looping, Some(LoopRegion { start: 0, len: 2 * 4 * 480 }));
    assert_eq!(p.length, Some(5 * 4 * 480));
    let halved: Vec<Key> = before.iter().map(|&(t, l, k)| (t / 2, l / 2, k)).collect();
    assert_eq!(plays(&d, 0), halved);
}

#[test]
fn merging_a_loop_keeps_every_repeat() {
    use plumspirit_engine::editor::clip_merge::{MergeKind, merge_clips, plan_merge};
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    let id = primary(&d, 0);
    apply(&mut d, &mut h, |d| set_looping(d, &[id], true).unwrap());
    apply(&mut d, &mut h, |d| resize_clip(d, id, 0, 0, Some(5 * BAR + 300)).unwrap());
    let before = plays(&d, 0);
    // One looping clip alone merges its repeats into one plain clip.
    let plan = plan_merge(&d, &[id], MergeKind::Sequence, None).unwrap();
    apply(&mut d, &mut h, |d| merge_clips(d, &plan).unwrap());
    assert!(d.clips().explicit_placements().iter().all(|p| !p.loops()));
    assert_eq!(plays(&d, 0), before);
    h.undo(&mut d).unwrap();
    assert!(looped(&d, 0).loops());
    assert_eq!(plays(&d, 0), before);
}
