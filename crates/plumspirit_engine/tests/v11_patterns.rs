//! v1.1 V11-PAT-01 — Pattern library persistence and export flattening.

mod common;

use plumspirit_engine::editor::clips::add_clip;
use plumspirit_engine::editor::patterns::{create_from_clips, instances, library, place};
use plumspirit_engine::history::{History, HistoryLimits};
use plumspirit_engine::midi::{export_to_bytes_with, plan_export_with};
use plumspirit_engine::model::{Bpm, ClipId, ContentRef, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};
use plumspirit_engine::native::{LupControl, load_project, save_project};

const BAR: u64 = 3840;

fn song() -> PlumDocument {
    let mut d = PlumDocument::new_project("pat".into(), Bpm::DEFAULT, 960);
    d.add_track().unwrap();
    let mut h = History::new(HistoryLimits::default());
    let mut ids: Vec<ClipId> = Vec::new();
    for (t, key, ch) in [(0usize, 36u8, 9u8), (1, 45, 2)] {
        let op = add_clip(&d, t, 0, BAR).unwrap();
        h.apply(&mut d, op).unwrap();
        let p = d.clips().explicit_placements().iter().find(|p| d.index_of(p.track) == Some(t)).unwrap().clone();
        let ContentRef::Owned(c) = p.content else { panic!() };
        let v: Vec<NoteRecord> = (0..16u64)
            .map(|k| {
                NoteRecord::new(
                    k * 240,
                    200,
                    NoteAttrs::new(key + (k % 5) as u8, 60 + k as u8 * 3, ch, 0, NoteOffKind::NoteOff).unwrap(),
                )
            })
            .collect();
        d.notes_of_mut(ContentRef::Owned(c)).unwrap().insert_sorted_batch(&v, false).unwrap();
        ids.push(p.id);
    }
    let op = create_from_clips(&d, &ids, Some("Beat")).unwrap();
    h.apply(&mut d, op).unwrap();
    let id = library(&d).patterns[0].id;
    let starts: Vec<u64> = (1..8u64).map(|k| k * BAR).collect();
    let op = place(&d, id, &starts).unwrap();
    h.apply(&mut d, op).unwrap();
    d
}

#[test]
fn patterns_save_load_and_export_flat() {
    let d = song();
    let p = library(&d).patterns[0].clone();
    assert_eq!(instances(&d, &p).len(), 8);
    // Export = the materialized (flattened) project, under every option.
    let flat = d.materialize_placements();
    let mut compared = 0;
    for (name, o) in common::corpus::combos(&d) {
        let a = plan_export_with(&d, o);
        let b = plan_export_with(flat.as_ref(), o);
        assert_eq!(a.blockers, b.blockers, "{name}");
        if !a.blockers.is_empty() {
            continue;
        }
        assert_eq!(export_to_bytes_with(&d, &a).unwrap(), export_to_bytes_with(flat.as_ref(), &b).unwrap(), "{name}");
        compared += 1;
    }
    assert!(compared >= 4);
    // Save / load keeps the library and every instance.
    let dir = std::env::temp_dir().join(format!("ps_v11_pat_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("p.lup");
    save_project(&d, &f, LupControl::default()).unwrap();
    let (back, _) = load_project(&f, LupControl::default()).unwrap();
    assert_eq!(library(&back), library(&d));
    assert_eq!(instances(&back, &library(&back).patterns[0]).len(), 8);
    std::fs::remove_dir_all(&dir).ok();
}
