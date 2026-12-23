//! v1.4 parity S39: Change Visual Time Signature (Spiderweb's rebar) — whole bars get a new signature, each old bar one
//! new bar; the notes keep their time (an oracle clock written here, not the planner's TempoMap).

mod common;

use common::*;
use plumspirit_engine::editor::rebar::plan_rebar;
use plumspirit_engine::history::{History, Operation};
use plumspirit_engine::model::conductor::{Interp, TempoPoint, tempo_bpm_f64};
use plumspirit_engine::model::{Bpm, PlumDocument, TempoValue};

fn seconds(points: &[TempoPoint], ppqn: u32, tick: u64) -> f64 {
    let p = f64::from(ppqn);
    let mut acc = 0.0;
    for (i, pt) in points.iter().enumerate() {
        if tick <= pt.tick {
            break;
        }
        let next = points.get(i + 1);
        let b = next.map_or(tick, |n| n.tick.min(tick));
        let x = (b - pt.tick) as f64;
        let b0 = tempo_bpm_f64(pt.value);
        acc += match (pt.interp, next) {
            (Interp::Linear, Some(n)) if tempo_bpm_f64(n.value) != b0 => {
                let slope = (tempo_bpm_f64(n.value) - b0) / (n.tick - pt.tick) as f64;
                60.0 / (p * slope) * ((b0 + slope * x) / b0).ln()
            }
            _ => x * 60.0 / (b0 * p),
        };
    }
    acc
}

fn heard(d: &PlumDocument) -> Vec<f64> {
    let pts = d.conductor().tempo_points().to_vec();
    let mut v: Vec<f64> =
        d.tracks()[0].notes.iter().flat_map(|n| [n.start_tick, n.end_tick()]).map(|t| seconds(&pts, 960, t)).collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v
}

fn song(h: &mut History) -> PlumDocument {
    let mut d = PlumDocument::new_project("rebar".into(), Bpm::from_integer(100).unwrap(), 960);
    d.add_track().unwrap();
    // A note on every beat of 6 bars of 4/4.
    let recs: Vec<_> = (0..24u64).map(|k| rec(k * 960, 480, 60 + (k % 12) as u8)).collect();
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&recs, false).unwrap();
    let _ = h;
    d
}

fn apply(d: &mut PlumDocument, h: &mut History, first: u64, last: u64, num: u8, pow: u8) {
    let p = plan_rebar(d, first, last, num, pow).unwrap();
    h.apply(d, Operation::SetTimebase { timebase: Box::new(p.plan.timebase), label: "Change Visual Time Signature" })
        .unwrap();
}

#[test]
fn bars_two_and_three_become_six_four_and_sound_the_same() {
    let mut h = History::default();
    let mut d = song(&mut h);
    let before = heard(&d);
    let p = plan_rebar(&d, 2, 3, 6, 2).unwrap();
    assert_eq!((p.from_tick, p.old_end, p.new_end), (3840, 11520, 3840 + 2 * 5760));
    assert_eq!(p.factors, (1.5, 1.5));
    apply(&mut d, &mut h, 2, 3, 6, 2);
    let after = heard(&d);
    for (a, b) in before.iter().zip(&after) {
        assert!((a - b).abs() < 1e-6, "{a} → {b}");
    }
    // 150 BPM over the stretch, 100 again after it.
    let t: Vec<(u64, f64)> = d.conductor().tempo_points().iter().map(|p| (p.tick, tempo_bpm_f64(p.value))).collect();
    assert_eq!(t, vec![(0, 100.0), (3840, 150.0), (15360, 100.0)]);
    // 4/4, 6/4 on bar 2, 4/4 again on bar 4.
    let m: Vec<(u64, String)> = d.conductor().time_signatures().iter().map(|s| (s.tick, s.label())).collect();
    assert_eq!(
        m.iter().map(|x| (x.0, x.1.as_str())).collect::<Vec<_>>(),
        vec![(0, "4/4"), (3840, "6/4"), (15360, "4/4")]
    );
    // Bar 2's second beat is now a beat and a half in.
    let starts: Vec<u64> = d.tracks()[0].notes.iter().map(|n| n.start_tick).collect();
    assert_eq!(starts[5], 3840 + 1440);
    assert_eq!(starts[12], 15360);
    // One Undo restores everything.
    h.undo(&mut d).unwrap();
    assert_eq!(d.conductor().tempo_points().len(), 1);
    assert_eq!(heard(&d), before);
}

#[test]
fn mixed_bars_take_their_own_factors_and_ramps_across_an_edge_are_refused() {
    let mut h = History::default();
    let mut d = song(&mut h);
    // Bar 3 becomes 3/4 first; then bars 2–3 (4/4 and 3/4) become 6/8: one old bar each, factors 0.75 and 1.
    apply(&mut d, &mut h, 3, 3, 3, 2);
    let before = heard(&d);
    let p = plan_rebar(&d, 2, 3, 6, 3).unwrap();
    assert_eq!(p.factors, (0.75, 1.0));
    apply(&mut d, &mut h, 2, 3, 6, 3);
    for (a, b) in before.iter().zip(&heard(&d)) {
        assert!((a - b).abs() < 1e-6, "{a} → {b}");
    }
    // A ramp from bar 1 into bar 2 cannot keep its sound.
    let mut h = History::default();
    let mut d = song(&mut h);
    let e = d
        .conductor()
        .prepare_set_tempo(None, 1920, TempoValue::Bpm(Bpm::from_integer(100).unwrap()), Interp::Linear)
        .unwrap();
    h.apply(&mut d, Operation::Conductor { edit: e, label: "r" }).unwrap();
    let e = d
        .conductor()
        .prepare_set_tempo(None, 5760, TempoValue::Bpm(Bpm::from_integer(140).unwrap()), Interp::Step)
        .unwrap();
    h.apply(&mut d, Operation::Conductor { edit: e, label: "r" }).unwrap();
    let why = plan_rebar(&d, 2, 2, 5, 2).unwrap_err();
    assert!(why.contains("bar 2"), "{why}");
    // A ramp inside a stretch of one factor is scaled with it and keeps its sound.
    let before = heard(&d);
    apply(&mut d, &mut h, 1, 2, 5, 2);
    for (a, b) in before.iter().zip(&heard(&d)) {
        assert!((a - b).abs() < 1e-6, "{a} → {b}");
    }
}
