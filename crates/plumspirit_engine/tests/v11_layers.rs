//! v1.1 V11-MIC-01 — Microtracks (manual layers): persistence, MIDI export flattening and huge double-stacked projects.

mod common;

use plumspirit_engine::editor::NoteTarget;
use plumspirit_engine::editor::layers::{add_layer, layers_of, move_selected_to_layer, set_layer_flags};
use plumspirit_engine::history::{History, HistoryLimits, Operation};
use plumspirit_engine::midi::{export_to_bytes_with, plan_export_with};
use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};
use plumspirit_engine::native::{LupControl, load_project, save_project};

fn note(t: u64, d: u64, p: u8, v: u8, c: u8) -> NoteRecord {
    NoteRecord::new(t, d, NoteAttrs::new(p, v, c, 0, NoteOffKind::NoteOff).unwrap())
}

/// Two tracks; track 0 double-stacked (every note twice, same key and tick, different velocities and channels).
fn song(n: u64) -> PlumDocument {
    let mut d = PlumDocument::new_project("layers".into(), Bpm::DEFAULT, 960);
    d.add_track().unwrap();
    let mut v = Vec::new();
    for i in 0..n {
        let t = i * 120;
        v.push(note(t, 240 + (i % 5) * 60, 36 + (i % 60) as u8, 40 + (i % 80) as u8, (i % 4) as u8));
        v.push(note(t, 120, 36 + (i % 60) as u8, 127 - (i % 90) as u8, ((i + 1) % 4) as u8));
    }
    v.sort_by_key(|r| (r.start_tick, r.attrs.pitch()));
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, false).unwrap();
    let w: Vec<NoteRecord> = (0..n / 4).map(|i| note(i * 480, 400, 72, 90, 9)).collect();
    d.track_mut(1).unwrap().notes.insert_sorted_batch(&w, false).unwrap();
    d
}

fn apply(d: &mut PlumDocument, h: &mut History, op: Operation) {
    h.apply(d, op).unwrap();
}

/// Track 0's notes split over three layers: every third note in layer A,
/// every fourth (of the rest) in B, B hidden and A locked.
fn layered(n: u64) -> (PlumDocument, PlumDocument) {
    let flat = song(n);
    let mut d = flat.clone();
    let mut h = History::new(HistoryLimits::default());
    let op = add_layer(&d, 0, Some("A")).unwrap();
    apply(&mut d, &mut h, op);
    let op = add_layer(&d, 0, Some("B")).unwrap();
    apply(&mut d, &mut h, op);
    let l = layers_of(&d, 0);
    for (k, dest) in [(3u64, l[1].clip), (4, l[2].clip)] {
        let notes = &mut d.track_mut(0).unwrap().notes;
        notes.clear_selection();
        let mut i = 0u64;
        let mut picks = Vec::new();
        for v in notes.iter() {
            if i % k == 0 {
                picks.push(v.start_tick);
            }
            i += 1;
        }
        // Select by onset ranges of single ticks (stored order is stable).
        for t in picks {
            notes.select_range(t, t + 1, false);
        }
        let op = move_selected_to_layer(&d, 0, &[NoteTarget::Track(0)], dest).unwrap();
        apply(&mut d, &mut h, op);
    }
    let l = layers_of(&d, 0);
    let op = set_layer_flags(&d, l[2].clip, false, false).unwrap();
    apply(&mut d, &mut h, op);
    let op = set_layer_flags(&d, l[1].clip, true, true).unwrap();
    apply(&mut d, &mut h, op);
    (flat, d)
}

/// MIDI export flattens the layers: every corpus export option gives the
/// same bytes as the project before layers, and as the materialized one.
#[test]
fn export_flattens_layers_without_loss() {
    let (flat, d) = layered(3_000);
    let l = layers_of(&d, 0);
    assert_eq!(l.len(), 3);
    assert!(l[1].notes > 0 && l[2].notes > 0 && l[0].notes > 0);
    assert_eq!(l.iter().map(|l| l.notes).sum::<usize>(), 6_000);
    let mut compared = 0;
    for (name, o) in common::corpus::combos(&flat) {
        let a = plan_export_with(&flat, o);
        let b = plan_export_with(&d, o);
        assert_eq!(a.blockers, b.blockers, "{name}");
        if !a.blockers.is_empty() {
            continue;
        }
        let x = export_to_bytes_with(&flat, &a).unwrap();
        let y = export_to_bytes_with(&d, &b).unwrap();
        assert_eq!(x, y, "{name}: layers must export exactly like the flat track");
        compared += 1;
    }
    assert!(compared >= 4, "{compared}");
}

/// Layers save and load (format 9) with names, order, visibility and locks; a project without layers keeps its older
/// version; a version 8 file that claims layer flags is refused, not misread.
#[test]
fn layers_survive_save_and_load() {
    let dir = std::env::temp_dir().join(format!("ps_v11_layers_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (flat, d) = layered(400);
    let plain = dir.join("plain.lup");
    save_project(&flat, &plain, LupControl::default()).unwrap();
    let (_, r) = load_project(&plain, LupControl::default()).unwrap();
    assert!(r.version <= 6, "no layers: no newer format ({})", r.version);
    let file = dir.join("layers.lup");
    save_project(&d, &file, LupControl::default()).unwrap();
    let (back, r) = load_project(&file, LupControl::default()).unwrap();
    assert_eq!(r.version, 9);
    let a = layers_of(&d, 0);
    let b = layers_of(&back, 0);
    assert_eq!(a, b);
    let notes = |d: &PlumDocument| -> Vec<Vec<(u64, u64, u8, u8, u8)>> {
        layers_of(d, 0)
            .iter()
            .map(|l| {
                d.notes_of(l.content)
                    .unwrap()
                    .iter()
                    .map(|n| (n.start_tick, n.duration_ticks, n.attrs.pitch(), n.attrs.velocity(), n.attrs.channel()))
                    .collect()
            })
            .collect()
    };
    assert_eq!(notes(&d), notes(&back));
    let bytes = std::fs::read(&file).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 9);
    let mut forged = bytes.clone();
    forged[8..10].copy_from_slice(&8u16.to_le_bytes());
    let f = dir.join("forged.lup");
    std::fs::write(&f, &forged).unwrap();
    assert!(load_project(&f, LupControl::default()).is_err());
    std::fs::remove_dir_all(&dir).ok();
}

/// A huge double-stacked track (400,000 notes) moves a third of its notes to a layer in one step; undo / redo restore
/// exactly; nothing is per note outside the stores (the clip table holds one record per layer).
#[test]
fn huge_double_stacked_track_moves_to_a_layer() {
    let mut d = song(200_000);
    let mut h = History::new(HistoryLimits::default());
    let op = add_layer(&d, 0, Some("Stack")).unwrap();
    apply(&mut d, &mut h, op);
    let dest = layers_of(&d, 0)[1].clip;
    d.track_mut(0).unwrap().notes.select_range(0, 8_000_000, false);
    let selected = d.track(0).unwrap().notes.selected_count();
    assert!(selected > 100_000);
    let t = std::time::Instant::now();
    let op = move_selected_to_layer(&d, 0, &[NoteTarget::Track(0)], dest).unwrap();
    apply(&mut d, &mut h, op);
    let took = t.elapsed();
    let l = layers_of(&d, 0);
    assert_eq!(l[1].notes, selected);
    assert_eq!(l[0].notes + l[1].notes, 400_000);
    assert_eq!(d.clips().explicit_placements().len(), 1);
    h.undo(&mut d).unwrap();
    assert_eq!(layers_of(&d, 0)[1].notes, 0);
    assert_eq!(d.track(0).unwrap().notes.len(), 400_000);
    h.redo(&mut d).unwrap();
    assert_eq!(layers_of(&d, 0)[1].notes, selected);
    assert!(took.as_secs() < 60, "{took:?}");
}
