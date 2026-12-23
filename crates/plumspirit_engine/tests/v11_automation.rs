//! v1.1 V11-AUT-01 / V11-AUT-02 — Automation Clips: export, save / load,
//! PPQN change and automation inside a pattern clip.

use plumspirit_engine::editor::automation::{AutomationClip, EndMode, Interp, Lfo, Param, Wave, clips, plan_apply};
use plumspirit_engine::editor::controllers::ControllerKind;
use plumspirit_engine::editor::ppqn::{PpqnMode, prepare_change_ppqn};
use plumspirit_engine::history::{History, HistoryLimits, Operation};
use plumspirit_engine::midi::{export_to_bytes, import_bytes};
use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};
use plumspirit_engine::native::{LupControl, load_project, save_project};

fn song() -> (PlumDocument, History) {
    let mut d = PlumDocument::new_project("auto".into(), Bpm::DEFAULT, 960);
    let v: Vec<NoteRecord> = (0..16u64)
        .map(|k| NoteRecord::new(k * 480, 400, NoteAttrs::new(60, 100, 2, 0, NoteOffKind::NoteOff).unwrap()))
        .collect();
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, false).unwrap();
    (d, History::new(HistoryLimits::default()))
}

fn filter_clip(d: &PlumDocument) -> AutomationClip {
    let t = d.track(0).unwrap().id();
    let mut c = AutomationClip::new(t, 2, Param::Cc(74), 960, 4 * 3840, 960);
    c.interp = Interp::Curve;
    c.points[0].tension = 0.4;
    c.lfo = Some(Lfo { period: 960, wave: Wave::Triangle, depth: 0.2, ..Lfo::default() });
    c.end = EndMode::Reset(64);
    c
}

fn cc(d: &PlumDocument, track: usize, ch: u8, n: u8) -> Vec<(u64, u16)> {
    let k = ControllerKind::Cc(n);
    d.track(track).unwrap().events.events().iter().filter_map(|e| k.value_of(e, ch).map(|v| (e.tick, v))).collect()
}

/// The written CC events reach the exported Standard MIDI File exactly (same
/// ticks and values on the note's channel) and come back on import.
#[test]
fn automation_exports_as_its_cc_events() {
    let (mut d, mut h) = song();
    let c = filter_clip(&d);
    let (op, rep) = plan_apply(&d, &c).unwrap();
    h.apply(&mut d, op).unwrap();
    let written = cc(&d, 0, 2, 74);
    assert_eq!(written.len(), rep.events);
    assert!(written.len() > 50, "{}", written.len());
    assert_eq!(written.last(), Some(&(960 + 4 * 3840 + 1, 64)), "reset after the span");
    let bytes = export_to_bytes(&d).unwrap();
    let (back, _) = import_bytes(&bytes).unwrap();
    let mut got = Vec::new();
    for t in 0..back.tracks().len() {
        got.extend(cc(&back, t, 2, 74));
    }
    got.sort();
    assert_eq!(got, written);
}

/// Definitions save and load; a PPQN change rescales events and definition
/// together, so re-applying after it writes the same curve shape.
#[test]
fn automation_survives_save_load_and_ppqn_change() {
    let (mut d, mut h) = song();
    let c = filter_clip(&d);
    let (op, _) = plan_apply(&d, &c).unwrap();
    h.apply(&mut d, op).unwrap();
    let dir = std::env::temp_dir().join(format!("ps_v11_auto_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("a.lup");
    save_project(&d, &f, LupControl::default()).unwrap();
    let (back, _) = load_project(&f, LupControl::default()).unwrap();
    assert_eq!(clips(&back), clips(&d));
    assert_eq!(cc(&back, 0, 2, 74), cc(&d, 0, 2, 74));
    std::fs::remove_dir_all(&dir).ok();
    let (tb, _) = prepare_change_ppqn(&d, 480, PpqnMode::Beats).unwrap();
    h.apply(&mut d, Operation::SetTimebase { timebase: Box::new(tb), label: "Change PPQN" }).unwrap();
    let a = clips(&d)[0].clone();
    assert_eq!((a.start, a.length), (480, 4 * 1920));
    assert_eq!(a.lfo.unwrap().period, 480);
    // Re-applying the rescaled definition writes inside the rescaled span.
    let (op, _) = plan_apply(&d, &a).unwrap();
    h.apply(&mut d, op).unwrap();
    let ev = cc(&d, 0, 2, 74);
    assert!(ev.iter().all(|&(t, _)| (480..=480 + 4 * 1920 + 1).contains(&t)));
    assert_eq!(clips(&d).len(), 1);
    // Undo the re-apply and the PPQN change: the original resolution.
    h.undo(&mut d).unwrap();
    h.undo(&mut d).unwrap();
    assert_eq!(clips(&d)[0].start, 960);
}
