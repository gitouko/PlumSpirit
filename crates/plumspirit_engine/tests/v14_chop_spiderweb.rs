//! v1.4 parity S20 (contract §014): Chopper's n12 "Spiderweb chop rhythm" — Spiderweb 1.8.3's Chop page
//! (`notes/chop.py`) through the real tool pipeline, each case the upstream rule worked by hand at PPQ 960 (a step of
//! 0.25 beats = 240 ticks).

mod v12_support;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "chop";

fn go(notes: &[plumspirit_engine::model::NoteRecord], set: &[(&str, ParamValue)]) -> Vec<(u64, u64, u8, u8)> {
    let mut all = vec![("n12", ParamValue::Bool(true))];
    all.extend(set.iter().cloned());
    let mut v: Vec<_> =
        run(&doc(notes), ID, &values(ID, &all)).unwrap().into_iter().map(|x| (x.0, x.0 + x.1, x.2, x.3)).collect();
    v.sort_unstable();
    v
}

fn rhythm(i: i64) -> (&'static str, ParamValue) {
    ("n12.rhythm", ParamValue::Int(i))
}

fn on(k: &str) -> (&str, ParamValue) {
    (k, ParamValue::Bool(true))
}

fn spans(v: &[(u64, u64, u8, u8)]) -> Vec<(u64, u64)> {
    v.iter().map(|x| (x.0, x.1)).collect()
}

#[test]
fn the_function_is_listed() {
    let def = definition::find(ID).unwrap();
    assert!(def.functions.iter().any(|f| f.name == "Spiderweb chop rhythm"));
}

#[test]
fn rhythms_repeat_along_each_note_and_are_cut_at_its_end() {
    let n = [rec(0, 960, 60, 100)];
    assert_eq!(spans(&go(&n, &[rhythm(0)])), vec![(0, 240), (240, 480), (480, 720), (720, 960)]);
    assert_eq!(spans(&go(&[rec(0, 600, 60, 100)], &[rhythm(0)])), vec![(0, 240), (240, 480), (480, 600)]);
    // Offbeat: a rest, then a piece (two steps a repeat).
    assert_eq!(spans(&go(&n, &[rhythm(3)])), vec![(240, 480), (720, 960)]);
    // Drawn: 2 steps, 0 1 100 and 1.5 0.5 80.
    let d = go(
        &n,
        &[rhythm(8), ("n12.steps", ParamValue::Int(2)), ("n12.pieces", ParamValue::Text("0 1 100; 1.5 0.5 80".into()))],
    );
    assert_eq!(d, vec![(0, 240, 60, 100), (360, 480, 60, 80), (480, 720, 60, 100), (840, 960, 60, 80)]);
}

#[test]
fn velocities_by_percent_amount_and_fixed() {
    // Swing: 4/3 + 2/3 steps, the second at 75 %.
    let n = [rec(0, 480, 60, 100)];
    assert_eq!(go(&n, &[rhythm(2)]), vec![(0, 320, 60, 100), (320, 480, 60, 75)]);
    // Half the rhythm's velocities: 1 − 0.5 + 0.5 · 0.75 = 0.875 → 88.
    let h = go(&n, &[rhythm(2), ("n12.vel", ParamValue::Float(50.0))]);
    assert_eq!(h[1].3, 88);
    // Fixed: the piece's velocity itself (Accent 100, 65, 65, 65), the note's own not counted.
    let f = go(&[rec(0, 960, 60, 40)], &[rhythm(6), on("n12.fixed")]);
    assert_eq!(f.iter().map(|x| x.3).collect::<Vec<_>>(), vec![100, 65, 65, 65]);
}

#[test]
fn from_the_songs_start_touching_runs_and_one_tick_steps() {
    // From the song's start: the first piece is cut short.
    let a = go(&[rec(100, 600, 60, 100)], &[rhythm(0), on("n12.abs")]);
    assert_eq!(spans(&a), vec![(100, 240), (240, 480), (480, 700)]);
    // Touching notes on a key follow one rhythm.
    let two = [rec(0, 300, 60, 100), rec(300, 300, 60, 100)];
    assert_eq!(spans(&go(&two, &[rhythm(0), on("n12.runs")])), vec![(0, 240), (240, 300), (300, 480), (480, 600)]);
    assert_eq!(spans(&go(&two, &[rhythm(0)])), vec![(0, 240), (240, 300), (300, 540), (540, 600)]);
    // One-tick steps: Half's half-tick pieces stay one tick long.
    let t = go(&[rec(0, 4, 60, 100)], &[rhythm(1), on("n12.tick")]);
    assert_eq!(spans(&t), vec![(0, 1), (1, 2), (2, 3), (3, 4)]);
}
