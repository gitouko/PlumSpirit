//! v1.1.2 V112-FL-PAT-01 / V112-FL-PAT-02 / V112-MID-PAT-02 (storage): empty Patterns made without selecting clips,
//! Delete / Clone, and the paged library layout past v1.1's 256-pattern record.

use plumspirit_engine::editor::patterns::{
    self, Library, MAX_PATTERNS, Pattern, PatternMember, clone_pattern, create_empty, delete_with_instances, instances,
    library, library_is_paged, library_of, place, with_library,
};
use plumspirit_engine::history::History;
use plumspirit_engine::midi::{export_to_bytes, import_bytes};
use plumspirit_engine::model::metadata::Metadata;
use plumspirit_engine::model::{Bpm, ContentId, ContentRef, PlumDocument, TrackId};
use plumspirit_engine::native::{project_from_bytes, project_to_bytes};

const BAR: u64 = 3_840; // 4/4 at 960 PPQN

fn fresh() -> (PlumDocument, History) {
    (PlumDocument::new_project("fl".into(), Bpm::DEFAULT, 960), History::default())
}

/// Savrien's first step: a new project, one click → a real, placed Pattern.
#[test]
fn a_new_project_gets_an_empty_pattern_placed_in_one_undo_step() {
    let (mut d, mut h) = fresh();
    assert!(library(&d).patterns.is_empty());
    let (op, id) = create_empty(&d, 0, 0, BAR, None).unwrap();
    h.apply(&mut d, op).unwrap();
    d.validate_clips().unwrap();
    let lib = library(&d);
    assert_eq!(lib.patterns.len(), 1);
    let p = lib.get(id).unwrap();
    assert_eq!(p.name, "Pattern 1");
    assert_eq!(p.length(), BAR);
    assert_eq!(instances(&d, p), vec![0], "placed at once");
    // Real editable content: an owned, empty content of its own.
    let m = &p.members[0];
    let content = d.clips().content(m.content).expect("owned content");
    assert_eq!(content.notes.len(), 0);
    assert_eq!(content.name.as_deref(), Some("Pattern 1"));
    assert_eq!(d.note_count(), 0, "no phantom note");
    assert_eq!(d.track_count(), 1, "no extra track");
    // One undo step removes clip, content and library entry together.
    assert_eq!(h.undo_len(), 1);
    h.undo(&mut d).unwrap();
    assert!(library(&d).patterns.is_empty());
    assert!(d.clips().content(m.content).is_none());
    h.redo(&mut d).unwrap();
    assert_eq!(library(&d).patterns.len(), 1);
}

#[test]
fn a_second_new_pattern_is_independent_and_names_are_deterministic() {
    let (mut d, mut h) = fresh();
    let (op, a) = create_empty(&d, 0, 0, BAR, None).unwrap();
    h.apply(&mut d, op).unwrap();
    let (op, b) = create_empty(&d, 0, 2 * BAR, BAR, None).unwrap();
    h.apply(&mut d, op).unwrap();
    let lib = library(&d);
    assert_eq!(lib.get(a).unwrap().name, "Pattern 1");
    assert_eq!(lib.get(b).unwrap().name, "Pattern 2");
    assert_ne!(
        lib.get(a).unwrap().members[0].content,
        lib.get(b).unwrap().members[0].content,
        "each pattern has its own content"
    );
    // A freed default name is reused, lowest first.
    let op = patterns::rename(&d, a, "Drums").unwrap();
    h.apply(&mut d, op).unwrap();
    let (op, c) = create_empty(&d, 0, 4 * BAR, BAR, None).unwrap();
    h.apply(&mut d, op).unwrap();
    assert_eq!(library(&d).get(c).unwrap().name, "Pattern 1");
    // Placing pattern 2 again links the same content.
    let op = place(&d, b, &[6 * BAR]).unwrap();
    h.apply(&mut d, op).unwrap();
    let pb = library(&d).get(b).cloned().unwrap();
    assert_eq!(instances(&d, &pb), vec![2 * BAR, 6 * BAR]);
    let content = ContentRef::Owned(pb.members[0].content);
    assert_eq!(d.clips().placements_of(content).len(), 2);
}

#[test]
fn an_empty_pattern_saves_reopens_and_exports_no_event() {
    let (mut d, mut h) = fresh();
    let (op, id) = create_empty(&d, 0, BAR, BAR, Some("Intro")).unwrap();
    h.apply(&mut d, op).unwrap();
    let (back, _) = project_from_bytes(&project_to_bytes(&d).unwrap()).unwrap();
    back.validate_clips().unwrap();
    let p = library(&back).get(id).cloned().expect("pattern after reopen");
    assert_eq!(p.name, "Intro");
    assert_eq!(instances(&back, &p), vec![BAR]);
    let (midi, _) = import_bytes(&export_to_bytes(&back).unwrap()).unwrap();
    assert_eq!(midi.note_count(), 0, "an empty definition exports no note");
}

#[test]
fn delete_pattern_removes_every_instance_in_one_step_and_clone_copies() {
    let (mut d, mut h) = fresh();
    let (op, id) = create_empty(&d, 0, 0, BAR, None).unwrap();
    h.apply(&mut d, op).unwrap();
    let op = place(&d, id, &[BAR, 2 * BAR]).unwrap();
    h.apply(&mut d, op).unwrap();
    // Clone: a new pattern with its own content, placed once.
    let (op, cid) = clone_pattern(&d, id, 4 * BAR).unwrap();
    h.apply(&mut d, op).unwrap();
    let lib = library(&d);
    let (orig, copy) = (lib.get(id).cloned().unwrap(), lib.get(cid).cloned().unwrap());
    assert_eq!(copy.name, "Pattern 1 2");
    assert_ne!(orig.members[0].content, copy.members[0].content);
    assert_eq!(instances(&d, &copy), vec![4 * BAR]);
    let clips_before = d.clips().explicit_placements().len();
    let op = delete_with_instances(&d, id).unwrap();
    h.apply(&mut d, op).unwrap();
    assert!(library(&d).get(id).is_none());
    assert_eq!(d.clips().explicit_placements().len(), clips_before - 3);
    assert!(library(&d).get(cid).is_some(), "the clone stays");
    h.undo(&mut d).unwrap();
    assert_eq!(instances(&d, &orig), vec![0, BAR, 2 * BAR]);
}

fn big_library(n: usize, members: usize, name_len: usize) -> Library {
    Library {
        next: n as u32 + 1,
        patterns: (0..n)
            .map(|k| Pattern {
                id: k as u32 + 1,
                name: format!("{k:0>width$}", width = name_len),
                color: (k % 3 == 0).then_some(0x00FF_8800 + k as u32),
                members: (0..members)
                    .map(|m| PatternMember {
                        track: TrackId(m as u32),
                        content: ContentId((k * members + m) as u32),
                        at: (m as u64) * 960,
                        offset: 0,
                        length: 3_840 * (1 + (k as u64 % 7)),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// v1.1's 256-pattern / one-record bound is no longer hit by normal work: a small library stays in the v1 record
/// (v1.1.1 still reads it); a larger one is paged; the maximum fits; one more is refused with a sentence.
#[test]
fn a_full_library_of_4096_four_track_patterns_round_trips() {
    let small = big_library(40, 2, 12);
    let m = with_library(&Metadata::default(), &small).unwrap();
    assert!(!library_is_paged(&m), "small libraries keep the v1 layout");
    assert_eq!(library_of(&m), small);

    let mid = big_library(300, 1, 10);
    let m = with_library(&Metadata::default(), &mid).unwrap();
    assert!(library_is_paged(&m));
    assert_eq!(library_of(&m), mid);

    let full = big_library(MAX_PATTERNS, 4, 40);
    let started = std::time::Instant::now();
    let m = with_library(&Metadata::default(), &full).unwrap();
    let bytes = m.encode().unwrap().len();
    assert_eq!(library_of(&m), full);
    eprintln!("4096 patterns x 4 members: {bytes} bytes of metadata, write+read {:?}", started.elapsed());
    assert!(bytes < 720 * 1024, "{bytes}");
    // Beyond the pages the project may spend on patterns: a sentence, no panic.
    let too_big = big_library(MAX_PATTERNS, 8, 40);
    let e = with_library(&Metadata::default(), &too_big).unwrap_err();
    assert!(e.0.contains("library is full"), "{}", e.0);

    // Shrinking back below the v1 bound rewrites v1 and drops the pages.
    let m2 = with_library(&m, &small).unwrap();
    assert!(!library_is_paged(&m2));
    assert_eq!(m2.len(), 1, "stale pages removed");
    assert_eq!(library_of(&m2), small);
}

/// Names with the separators survive the compact layout exactly.
#[test]
fn paged_names_keep_every_character() {
    let mut lib = big_library(300, 1, 4);
    lib.patterns[7].name = "a|b,c;d\\e — ✓ 漢字".into();
    let m = with_library(&Metadata::default(), &lib).unwrap();
    assert!(library_is_paged(&m));
    assert_eq!(library_of(&m).patterns[7].name, "a|b,c;d\\e — ✓ 漢字");
}
