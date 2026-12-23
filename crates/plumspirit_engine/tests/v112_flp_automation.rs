//! V112-FLP-AUT-01: the owner's FL Studio 12.3 project with automation clips (private; never committed — only its size,
//! SHA-256 and CRC-32 are recorded, in docs/v1_1_2/FLP_IMPORT.md). Run with:
//!
//! ```text
//! PLUMSPIRIT_V112_AUTOMATION_FLP=project.flp \
//!   cargo test --release -p plumspirit_engine --test v112_flp_automation -- --ignored --nocapture
//! ```

use plumspirit_engine::codec::Crc32;
use plumspirit_engine::editor::controllers::ControllerKind;
use plumspirit_engine::interop::DecodeLimits;
use plumspirit_engine::interop::import::{self, ForeignControl};
use std::path::Path;

/// SHA-256 ddc1b95d8ebbec15304d56937abc2ba82db0924e13de1e0943733e321cd95728.
const LEN: u64 = 93_643_803;
const CRC32: u32 = 0x4246_0288;

#[test]
#[ignore = "needs the owner's private FLP with automation clips"]
fn the_owner_automation_project_imports_its_automation_clips() {
    let path = std::env::var("PLUMSPIRIT_V112_AUTOMATION_FLP").expect("PLUMSPIRIT_V112_AUTOMATION_FLP");
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes.len() as u64, LEN);
    assert_eq!(Crc32::of(&bytes), CRC32, "not the recorded sample");
    drop(bytes);
    let (doc, r) = import::import_path(Path::new(&path), &DecodeLimits::default(), ForeignControl::default())
        .unwrap()
        .expect("an FL Studio project");
    let text = r.to_text();
    println!("{text}");
    // The tempo clips hold the project's 310 BPM (the scale is confirmed by
    // the clip at the song start), so the Conductor keeps one tempo.
    assert!(text.contains("14 tempo automation clips hold 310.000 BPM"), "{text}");
    assert_eq!(doc.conductor().tempo_points().len(), 1);
    // The automation clips are Automation Clips placed on the Track List; what the tracks play (and MIDI export writes)
    // holds their controller events: CC 7, Pitch Bend and the MIDI Out controls' CCs.
    use plumspirit_engine::editor::autoclips;
    use plumspirit_engine::model::placed::{PlacedEvents, PlacedLane};
    let lib = autoclips::library(&doc);
    let placements: usize = lib.clips.iter().map(|c| autoclips::placements(&doc, c).len()).sum();
    println!("automation clips: {} definitions, {placements} placements", lib.clips.len());
    assert!(text.contains("1,623 FL automation clips became"), "{text}");
    // They sit on automation tracks of their own (one per FL playlist track
    // holding them), never over the instrument tracks' pattern clips.
    let notes = doc.placed_note_counts();
    let auto_tracks: std::collections::BTreeSet<_> =
        lib.clips.iter().flat_map(|c| autoclips::placements(&doc, c)).map(|p| p.track).collect();
    println!("automation tracks: {}", auto_tracks.len());
    assert!(auto_tracks.len() > 1);
    for t in &auto_tracks {
        let i = doc.index_of(*t).unwrap();
        assert_eq!(notes[i], 0, "automation track {i} also holds notes");
    }
    let mut per_kind = std::collections::BTreeMap::<String, u64>::new();
    for i in 0..doc.track_count() {
        let lanes: Vec<PlacedLane> = doc.placed_contents(i).iter().map(PlacedLane::of).collect();
        for (_, e) in PlacedEvents::new(doc.track(i).unwrap().events.events(), &lanes) {
            for ch in 0..16 {
                for k in [
                    ControllerKind::Cc(7),
                    ControllerKind::PitchBend,
                    ControllerKind::Cc(74),
                    ControllerKind::Cc(64),
                    ControllerKind::Cc(120),
                ] {
                    if k.value_of(e, ch).is_some() {
                        *per_kind.entry(format!("{k:?}")).or_default() += 1;
                    }
                }
            }
        }
    }
    println!("played controller events by kind: {per_kind:?}");
    for k in ["Cc(7)", "PitchBend", "Cc(74)", "Cc(64)"] {
        assert!(per_kind.get(k).copied().unwrap_or(0) > 0, "{k}: {per_kind:?}");
    }
    assert!(text.contains("drive Master pitch"), "{text}");
    assert!(text.contains("drive channel parameter 17"), "{text}");
    println!("notes: {}", r.imported_notes);
}
