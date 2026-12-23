//! v1.4 parity S40 (contract §014): key signatures as Spiderweb's Conductor has them (`notes/meter.py` `keysigs`:
//! sharps −7 … 7, minor) — set, replaced and removed as meta events with one undo step each, kept through the .lup
//! project and a MIDI export / import.

use plumspirit_engine::editor::controllers::{key_name, key_signature_track, key_signatures, prepare_key_signature};
use plumspirit_engine::history::{History, Operation};
use plumspirit_engine::midi::{export_to_bytes_with, import_bytes, plan_export};
use plumspirit_engine::model::{Bpm, PlumDocument};
use plumspirit_engine::native::{project_from_bytes, project_to_bytes};

fn set(h: &mut History, d: &mut PlumDocument, tick: u64, key: Option<(i8, bool)>) {
    let t = key_signature_track(d);
    let edit = prepare_key_signature(d.track(t).unwrap(), tick, key).unwrap();
    h.apply(d, Operation::Events { edit, label: "Key Signature" }).unwrap();
}

fn keys(d: &PlumDocument) -> Vec<(u64, String)> {
    key_signatures(d).iter().map(|k| (k.tick, key_name(k.sharps, k.minor))).collect()
}

#[test]
fn key_signatures_are_set_replaced_removed_and_kept() {
    let mut d = PlumDocument::new_project("keys".into(), Bpm::DEFAULT, 960);
    let mut h = History::default();
    set(&mut h, &mut d, 0, Some((-4, false)));
    set(&mut h, &mut d, 3840, Some((3, true)));
    assert_eq!(keys(&d), vec![(0, "Ab major".to_string()), (3840, "F# minor".to_string())]);
    // One at the same tick replaces it.
    set(&mut h, &mut d, 3840, Some((1, false)));
    assert_eq!(keys(&d)[1], (3840, "G major".to_string()));
    assert_eq!(key_signatures(&d).len(), 2);
    // Undo brings the F# minor back; redo the G major.
    h.undo(&mut d).unwrap().expect("undo");
    assert_eq!(keys(&d)[1].1, "F# minor");
    h.redo(&mut d).unwrap().expect("redo");
    // Kept by the project file and by a MIDI export and import.
    let (back, _) = project_from_bytes(&project_to_bytes(&d).unwrap()).unwrap();
    assert_eq!(keys(&back), keys(&d));
    let plan = plan_export(&d);
    let bytes = export_to_bytes_with(&d, &plan).unwrap();
    let (midi, _) = import_bytes(&bytes).unwrap();
    assert_eq!(keys(&midi), keys(&d));
    // Removed.
    set(&mut h, &mut d, 0, None);
    assert_eq!(keys(&d), vec![(3840, "G major".to_string())]);
}
