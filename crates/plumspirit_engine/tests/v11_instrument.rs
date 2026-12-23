//! V11-INST-01 (TJMC Midis: "Program Change – change instruments other than Acoustic Grand Piano"): the instrument
//! selector's edit is ordinary channel events — Bank Select MSB / LSB and a Program Change — so it plays, exports and
//! imports back exactly (export parity).

use plumspirit_engine::editor::controllers::{GM_PROGRAMS, instrument_at, prepare_instrument};
use plumspirit_engine::editor::note_view;
use plumspirit_engine::history::{History, HistoryLimits, Operation};
use plumspirit_engine::midi::{ExportOptions, export_to_bytes_with, import_bytes, plan_export_with};
use plumspirit_engine::model::events::RawKind;
use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};

fn song() -> PlumDocument {
    let mut d = PlumDocument::new_project("inst".into(), Bpm::DEFAULT, 480);
    d.add_track().unwrap();
    for (i, ch) in [(0usize, 0u8), (1, 3)] {
        let a = NoteAttrs::new(60, 100, ch, 0, NoteOffKind::NoteOff).unwrap();
        d.track_mut(i)
            .unwrap()
            .notes
            .insert_sorted_batch(&[NoteRecord::new(0, 480, a), NoteRecord::new(960, 480, a)], false)
            .unwrap();
    }
    d
}

fn set(d: &mut PlumDocument, h: &mut History, track: usize, ch: u8, tick: u64, p: u8, bank: Option<(u8, Option<u8>)>) {
    let edit = prepare_instrument(note_view(d, track).unwrap(), ch, tick, p, bank).unwrap();
    h.apply(d, Operation::Events { edit, label: "Set Instrument" }).unwrap();
}

/// (tick, status, data) of a track's channel events.
fn channel_events(d: &PlumDocument, track: usize) -> Vec<(u64, u8, u8, u8)> {
    d.track(track)
        .unwrap()
        .events
        .events()
        .iter()
        .filter_map(|e| match e.kind {
            RawKind::Channel { status, data } => Some((e.tick, status, data[0], data[1])),
            _ => None,
        })
        .collect()
}

#[test]
fn the_gm_list_is_complete_and_program_one_is_the_grand_piano() {
    assert_eq!(GM_PROGRAMS.len(), 128);
    assert_eq!(GM_PROGRAMS[0], "Acoustic Grand Piano");
    assert_eq!(GM_PROGRAMS[40], "Violin");
    assert_eq!(GM_PROGRAMS[127], "Gunshot");
    let mut u = GM_PROGRAMS.to_vec();
    u.sort_unstable();
    u.dedup();
    assert_eq!(u.len(), 128, "every name once");
}

#[test]
fn setting_an_instrument_replaces_the_one_there_and_exports_and_imports_back() {
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    assert_eq!(instrument_at(&d.track(0).unwrap().events, 0, 0), None, "default piano");
    // Violin on track 1 (channel 1); Bank 8:1 Strings on track 2 (channel 4).
    set(&mut d, &mut h, 0, 0, 0, 40, None);
    set(&mut d, &mut h, 1, 3, 0, 48, Some((8, Some(1))));
    assert_eq!(instrument_at(&d.track(0).unwrap().events, 0, 0), Some((40, None, None)));
    assert_eq!(instrument_at(&d.track(1).unwrap().events, 3, 500), Some((48, Some(8), Some(1))));
    // Again at the same tick: replaced, never doubled.
    set(&mut d, &mut h, 0, 0, 0, 73, None);
    assert_eq!(channel_events(&d, 0), vec![(0, 0xC0, 73, 0)]);
    // A change later in the song (bar 2) keeps the first.
    set(&mut d, &mut h, 0, 0, 960, 56, None);
    assert_eq!(channel_events(&d, 0), vec![(0, 0xC0, 73, 0), (960, 0xC0, 56, 0)]);
    assert_eq!(instrument_at(&d.track(0).unwrap().events, 0, 959), Some((73, None, None)));
    // Bank Select comes before the Program Change (the order synthesizers need).
    assert_eq!(channel_events(&d, 1), vec![(0, 0xB3, 0, 8), (0, 0xB3, 32, 1), (0, 0xC3, 48, 0)]);
    // Export and import back: the same channel events.
    let plan = plan_export_with(&d, ExportOptions::default());
    assert!(plan.blockers.is_empty());
    let bytes = export_to_bytes_with(&d, &plan).unwrap();
    let (back, _) = import_bytes(&bytes).unwrap();
    let all = |doc: &PlumDocument| {
        let mut v: Vec<(u64, u8, u8, u8)> = (0..doc.tracks().len()).flat_map(|i| channel_events(doc, i)).collect();
        v.sort_unstable();
        v
    };
    assert_eq!(all(&back), all(&d));
    // Undo walks back to the default.
    for _ in 0..4 {
        h.undo(&mut d).unwrap();
    }
    assert!(channel_events(&d, 0).is_empty());
    assert!(channel_events(&d, 1).is_empty());
    // Invalid values are refused.
    assert!(prepare_instrument(note_view(&d, 0).unwrap(), 16, 0, 0, None).is_err());
    assert!(prepare_instrument(note_view(&d, 0).unwrap(), 0, 0, 128, None).is_err());
    assert!(prepare_instrument(note_view(&d, 0).unwrap(), 0, 0, 1, Some((128, None))).is_err());
}
