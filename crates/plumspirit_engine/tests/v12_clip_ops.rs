//! v1.2 contract §024: Clip Properties — Advanced Operations on a real document: linked clips change their shared notes
//! once, the chain is one undo step, clip operations per clip in start order.

use plumspirit_engine::editor::clip_ops::{self, ClipOp, MuteOp, Resize};
use plumspirit_engine::editor::clips::duplicate_clips;
use plumspirit_engine::history::{History, HistoryLimits};
use plumspirit_engine::model::{Bpm, ClipId, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};

fn song() -> (PlumDocument, History, Vec<ClipId>) {
    let mut d = PlumDocument::new_project("clip ops".into(), Bpm::DEFAULT, 960);
    d.add_track().unwrap();
    let recs: Vec<NoteRecord> = (0..4u64)
        .map(|k| NoteRecord::new(k * 240, 240, NoteAttrs::new(60 + k as u8, 100, 0, 64, NoteOffKind::NoteOff).unwrap()))
        .collect();
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&recs, false).unwrap();
    let mut h = History::new(HistoryLimits::default());
    h.reset(true);
    let t0 = d.track(0).unwrap().id();
    // A linked copy on track 2 at 3,840.
    let op = duplicate_clips(&d, &[(ClipId::Primary(t0), 1, 3_840)], true).unwrap();
    h.apply(&mut d, op).unwrap();
    let t1 = d.track(1).unwrap().id();
    let mut ids = vec![ClipId::Primary(t0)];
    ids.extend(
        d.clips()
            .placements_on(t1)
            .iter()
            .filter(|p| p.content == plumspirit_engine::model::ContentRef::Track(t0))
            .map(|p| p.id),
    );
    assert_eq!(ids.len(), 2);
    (d, h, ids)
}

fn keys(d: &PlumDocument) -> Vec<u8> {
    let mut v = Vec::new();
    for n in d.track(0).unwrap().notes.iter() {
        v.push(n.record().attrs.pitch());
    }
    v
}

#[test]
fn linked_notes_change_once_and_undo_restores() {
    let (mut d, mut h, ids) = song();
    let ops =
        vec![ClipOp::Transpose(12), ClipOp::Shift(960), ClipOp::Mute(MuteOp::Toggle), ClipOp::Name("Part {n}".into())];
    let (op, summary) = clip_ops::build(&mut d, &ids, &ops).unwrap();
    assert_eq!(summary.contents, 1);
    assert_eq!(summary.notes, 4);
    h.apply(&mut d, op.unwrap()).unwrap();
    assert_eq!(keys(&d), vec![72, 73, 74, 75]);
    let p0 = d.clips().placement(ids[0]).unwrap();
    let p1 = d.clips().placement(ids[1]).unwrap();
    assert_eq!((p0.start, p1.start), (960, 4_800));
    assert!(p0.muted && p1.muted);
    assert_eq!(p0.name.as_deref(), Some("Part 1"));
    assert_eq!(p1.name.as_deref(), Some("Part 2"));
    // One undo step restores everything.
    h.undo(&mut d).unwrap();
    assert_eq!(keys(&d), vec![60, 61, 62, 63]);
    assert_eq!(d.clips().placement(ids[0]).unwrap().start, 0);
    assert!(!d.clips().placement(ids[1]).unwrap().muted);
}

#[test]
fn stretch_loop_resize_and_filter() {
    let (mut d, mut h, ids) = song();
    let ops = clip_ops::ordered(
        vec![
            ClipOp::Stretch(2.0),
            ClipOp::Filter(clip_ops::filter("p >= 62").unwrap()),
            ClipOp::Resize(Resize::Set(1_920)),
        ],
        "3, 12",
    )
    .unwrap();
    let (op, summary) = clip_ops::build(&mut d, &ids[..1], &ops).unwrap();
    assert_eq!(summary.filtered_out, 2);
    h.apply(&mut d, op.unwrap()).unwrap();
    // The filter keeps 60 / 61 as they were; 62 / 63 are stretched.
    let mut v = Vec::new();
    for n in d.track(0).unwrap().notes.iter() {
        let r = n.record();
        v.push((r.start_tick, r.duration_ticks, r.attrs.pitch()));
    }
    assert_eq!(v, vec![(0, 240, 60), (240, 240, 61), (960, 480, 62), (1_440, 480, 63)]);
    // Resize to 1,920 then stretch ×2: 3,840.
    assert_eq!(d.clips().placement(ids[0]).unwrap().length, Some(3_840));
    // Loop: period 960 × 3.
    let (op, _) = clip_ops::build(&mut d, &ids[1..], &[ClipOp::Loop { period: 960, count: 3 }]).unwrap();
    h.apply(&mut d, op.unwrap()).unwrap();
    let p = d.clips().placement(ids[1]).unwrap();
    assert_eq!(p.length, Some(2_880));
    assert_eq!(p.loop_region().map(|r| r.len), Some(960));
}
