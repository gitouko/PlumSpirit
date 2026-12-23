//! v1.1.2 V112-BUG-SUB-01: a new subchannel takes the lowest free number.
//!
//! Owner report: with Subchannel #1 kept and #2–#16 deleted, "Add Subchannel" produced #17. Root cause:
//! `SubchannelTable::free_ids` handed out ids after `max_id()` first. The policy is now "lowest free id first";
//! surviving subchannels, their notes, channels and names are never renumbered.

use plumspirit_engine::history::{History, Operation};
use plumspirit_engine::midi::export_to_bytes;
use plumspirit_engine::model::{
    Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument, Subchannel, SubchannelId, SubchannelTable,
};
use plumspirit_engine::native::{project_from_bytes, project_to_bytes};

fn ids(v: &[u32]) -> Vec<SubchannelId> {
    v.iter().map(|&i| SubchannelId(i)).collect()
}

fn table(v: &[(u32, u8)]) -> SubchannelTable {
    SubchannelTable::from_entries(v.iter().map(|&(id, ch)| Subchannel::new(SubchannelId(id), ch)).collect()).unwrap()
}

/// #1..#16 (ids 0..15) on channels 1..16 (0..15), plus notes on #1 and #7.
fn sixteen() -> (PlumDocument, History) {
    let mut d = PlumDocument::new_project("subs".into(), Bpm::DEFAULT, 960);
    let mut h = History::default();
    let subs: Vec<Subchannel> = (1..16u32).map(|i| Subchannel::new(SubchannelId(i), i as u8)).collect();
    h.apply(&mut d, Operation::AddSubchannels { track: 0, subs }).unwrap();
    let rec = |t: u64, sub: u32, ch: u8| NoteRecord {
        start_tick: t,
        duration_ticks: 120,
        attrs: NoteAttrs::new(60, 100, ch, 64, NoteOffKind::NoteOff).unwrap(),
        sub: SubchannelId(sub),
        group: 0,
    };
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&[rec(0, 0, 0), rec(480, 6, 6)], false).unwrap();
    (d, h)
}

fn delete(d: &mut PlumDocument, h: &mut History, numbers: std::ops::RangeInclusive<u32>) {
    for n in numbers {
        h.apply(d, Operation::DeleteSubchannel { track: 0, id: SubchannelId(n - 1) }).unwrap();
    }
}

fn add(d: &mut PlumDocument, h: &mut History, count: usize) -> Vec<SubchannelId> {
    let t = d.track(0).unwrap().subchannels();
    let new = t.free_ids(count).unwrap();
    let ch = t.auto_channels_for(&new, false);
    let subs = new.iter().zip(ch).map(|(&id, c)| Subchannel::new(id, c)).collect();
    h.apply(d, Operation::AddSubchannels { track: 0, subs }).unwrap();
    new
}

fn numbers(d: &PlumDocument) -> Vec<u64> {
    d.track(0).unwrap().subchannels().entries().iter().map(|e| e.id.number()).collect()
}

#[test]
fn deleting_2_to_16_then_adding_gives_2_then_3_4_5() {
    let (mut d, mut h) = sixteen();
    // Delete #2–#16 like the owner did (#7's note goes with it).
    delete(&mut d, &mut h, 2..=16);
    assert_eq!(numbers(&d), vec![1]);
    let a = add(&mut d, &mut h, 1);
    assert_eq!(a, ids(&[1]), "the next one is #2, not #17");
    assert_eq!(
        d.track(0).unwrap().subchannels().get(SubchannelId(1)).unwrap().midi_channel,
        1,
        "#2 continues from #1's channel 1 → channel 2"
    );
    let b = add(&mut d, &mut h, 3);
    assert_eq!(b, ids(&[2, 3, 4]), "add 3 → #3, #4, #5");
    assert_eq!(numbers(&d), vec![1, 2, 3, 4, 5]);
    // Undo / redo of the additions and the deletions.
    h.undo(&mut d).unwrap();
    assert_eq!(numbers(&d), vec![1, 2]);
    h.undo(&mut d).unwrap();
    assert_eq!(numbers(&d), vec![1]);
    h.redo(&mut d).unwrap();
    h.redo(&mut d).unwrap();
    assert_eq!(numbers(&d), vec![1, 2, 3, 4, 5]);
    // Save / reopen keeps the numbers; the next add continues at #6.
    let (back, _) = project_from_bytes(&project_to_bytes(&d).unwrap()).unwrap();
    assert_eq!(numbers(&back), vec![1, 2, 3, 4, 5]);
    assert_eq!(back.track(0).unwrap().subchannels().free_ids(1).unwrap(), ids(&[5]));
}

/// The owner's "#17": with v1.1.1, any surviving higher subchannel (here #16)
/// made Add continue above it. Keep #1 and #16, delete #2–#15, add → #2.
#[test]
fn keeping_16_and_deleting_2_to_15_still_gives_2_not_17() {
    let (mut d, mut h) = sixteen();
    delete(&mut d, &mut h, 2..=15);
    assert_eq!(numbers(&d), vec![1, 16]);
    assert_eq!(add(&mut d, &mut h, 1), ids(&[1]), "#2, not #17");
    assert_eq!(add(&mut d, &mut h, 3), ids(&[2, 3, 4]));
    assert_eq!(numbers(&d), vec![1, 2, 3, 4, 5, 16]);
    assert_eq!(
        d.track(0).unwrap().subchannels().get(SubchannelId(15)).unwrap().midi_channel,
        15,
        "#16 keeps its channel"
    );
}

#[test]
fn an_interior_gap_is_filled_before_any_higher_number() {
    // #1–#4 and #6 exist; #5 is the gap.
    let t = table(&[(0, 0), (1, 1), (2, 2), (3, 3), (5, 5)]);
    assert_eq!(t.free_ids(1).unwrap(), ids(&[4]), "#5, not #7");
    assert_eq!(t.auto_channels_for(&ids(&[4]), false), vec![4], "after #4's channel 4");
    // Several gaps, then above the highest, in one deterministic batch.
    let t = table(&[(0, 0), (2, 2), (5, 5), (9, 9)]);
    assert_eq!(t.free_ids(5).unwrap(), ids(&[1, 3, 4, 6, 7]));
    assert_eq!(t.free_ids(5).unwrap(), t.free_ids(5).unwrap());
    // #2 after #1 (ch 1 → 2), #4 after #3 (ch 3 → 4), #5 after the new #4,
    // #7 after #6 (ch 6 → 7), #8 after the new #7.
    assert_eq!(t.auto_channels_for(&ids(&[1, 3, 4, 6, 7]), false), vec![1, 3, 4, 6, 7]);
}

#[test]
fn a_sole_remaining_subchannel_other_than_1_leaves_1_free() {
    // Only #9 is left (#1 was deleted earlier): #1 is the lowest free number.
    let t = table(&[(8, 4)]);
    assert_eq!(t.free_ids(2).unwrap(), ids(&[0, 1]));
    // No lower neighbour → channel 1, then the next.
    assert_eq!(t.auto_channels_for(&ids(&[0, 1]), false), vec![0, 1]);
}

#[test]
fn a_high_sparse_id_costs_nothing_and_exhaustion_is_an_error() {
    let t = table(&[(0, 0), (4_000_000_000, 3)]);
    assert_eq!(t.free_ids(2).unwrap(), ids(&[1, 2]));
    // Ids right below the top of the range are handed out without overflow.
    let top = table(&[(u32::MAX - 1, 0)]);
    let got = top.free_ids(3).unwrap();
    assert_eq!(got, ids(&[0, 1, 2]));
    // More than the 2^32 − n free ids: None, never a wrap-around.
    assert!(top.free_ids(usize::MAX).is_none());
    let all_but_one = (u64::from(u32::MAX) + 1 - 1) as usize;
    assert!(top.free_ids(all_but_one + 1).is_none());
}

#[test]
fn ids_above_every_existing_one_keep_the_old_channel_continuation() {
    // For ids after the highest, auto_channels_for == auto_channels (v0.7 §125).
    let t = table(&[(0, 0), (1, 6)]);
    let new = t.free_ids(4).unwrap();
    assert_eq!(new, ids(&[2, 3, 4, 5]));
    assert_eq!(t.auto_channels_for(&new, false), t.auto_channels(4, false));
    assert_eq!(t.auto_channels_for(&new, true), t.auto_channels(4, true));
}

#[test]
fn reusing_a_number_changes_no_note_channel_name_or_export_event() {
    let (mut d, mut h) = sixteen();
    // Name #1 so we can see names survive.
    let mut one = d.track(0).unwrap().subchannels().first().clone();
    one.name = Some("Lead".into());
    h.apply(&mut d, Operation::EditSubchannel { track: 0, sub: one, move_notes: false }).unwrap();
    delete(&mut d, &mut h, 3..=16);
    let notes_before: Vec<(u64, u8, u32)> =
        d.track(0).unwrap().notes.iter().map(|n| (n.start_tick, n.attrs.channel(), n.sub.0)).collect();
    let before_entries = d.track(0).unwrap().subchannels().entries().to_vec();
    let export_before = export_to_bytes(&d).unwrap();
    let new = add(&mut d, &mut h, 2);
    assert_eq!(new, ids(&[2, 3]));
    let t = d.track(0).unwrap();
    // Surviving entries are byte-for-byte what they were.
    for e in &before_entries {
        assert_eq!(t.subchannels().get(e.id), Some(e));
    }
    let notes_after: Vec<(u64, u8, u32)> = t.notes.iter().map(|n| (n.start_tick, n.attrs.channel(), n.sub.0)).collect();
    assert_eq!(notes_after, notes_before, "no note is renumbered");
    // The exported music (notes/events) is unchanged; only PlumSpirit's own
    // subchannel record may grow. Compare after re-import, ignoring the table.
    let (a, _) = plumspirit_engine::midi::import_bytes(&export_before).unwrap();
    let (b, _) = plumspirit_engine::midi::import_bytes(&export_to_bytes(&d).unwrap()).unwrap();
    let music = |x: &PlumDocument| -> Vec<(u64, u64, u8, u8)> {
        x.tracks()
            .iter()
            .flat_map(|t| {
                t.notes
                    .iter()
                    .map(|n| (n.start_tick, n.duration_ticks, n.attrs.pitch(), n.attrs.channel()))
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    assert_eq!(music(&a), music(&b));
}
