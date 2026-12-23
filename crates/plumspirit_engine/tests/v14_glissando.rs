//! v1.4 parity S05 (contract §012): Lines' Glissando Run (c31, Spiderweb's Glissando tool) — the line becomes short
//! notes on the picked keys only, in the order the line crosses them, one key per step; fixed steps, notes where the
//! line crosses, copies above / below.

mod v12_support;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "gen.lines";

fn go(set: &[(&str, ParamValue)]) -> Notes {
    let mut base = vec![
        ("gen.low", ParamValue::Int(60)),
        ("gen.high", ParamValue::Int(72)),
        ("c31_glissando_run", ParamValue::Bool(true)),
        // A one-tick resolution: the run's own timing shows unsnapped.
        ("gen.step", ParamValue::Int(11)),
        ("gen.step_ticks", ParamValue::Int(1)),
    ];
    base.extend(set.iter().cloned());
    let mut v = run(&doc_subs(&[], 8), ID, &values(ID, &base)).unwrap();
    v.sort_unstable();
    v
}

#[test]
fn a_rising_line_plays_the_white_keys_one_per_step() {
    let v = go(&[]);
    let keys: Vec<u8> = v.iter().map(|x| x.2).collect();
    // C4 … C5 on the white keys, rising, each key once.
    assert_eq!(keys, [60, 62, 64, 65, 67, 69, 71, 72]);
    // One per step: equal steps from the start, each note one step long.
    let steps: Vec<u64> = v.windows(2).map(|w| w[1].0 - w[0].0).collect();
    assert!(steps.windows(2).all(|w| w[0] == w[1]), "{steps:?}");
    assert!(v.iter().all(|x| x.1 == steps[0]));
    // The step is a power-of-two division of a whole note.
    let whole = 4 * 960u64;
    assert!((0..12).any(|n| whole >> n == steps[0]), "{}", steps[0]);
}

#[test]
fn picked_keys_fixed_steps_and_copies() {
    let v = go(&[
        ("c31_glissando_run.keys", ParamValue::Int(7)), // major triad
        ("c31_glissando_run.step", ParamValue::Int(3)), // 1/16
        ("c31_glissando_run.len", ParamValue::Float(50.0)),
    ]);
    let keys: Vec<u8> = v.iter().map(|x| x.2).collect();
    assert_eq!(keys, [60, 64, 67, 72]);
    assert!(v.windows(2).all(|w| w[1].0 - w[0].0 == 240));
    assert!(v.iter().all(|x| x.1 == 120));
    // One copy above: each note's next picked key, at the same time.
    let c = go(&[("c31_glissando_run.keys", ParamValue::Int(7)), ("c31_glissando_run.above", ParamValue::Int(1))]);
    assert_eq!(c.len(), 8, "each note and its copy one picked key above");
    let at0: Vec<u8> = c.iter().filter(|x| x.0 == c[0].0).map(|x| x.2).collect();
    assert_eq!(at0, [60, 64]);
}

#[test]
fn notes_where_the_line_crosses_follow_the_drawn_line() {
    let v = go(&[("c31_glissando_run.timing", ParamValue::Int(1))]);
    let keys: Vec<u8> = v.iter().map(|x| x.2).collect();
    assert_eq!(keys, [60, 62, 64, 65, 67, 69, 71, 72]);
    // Where the line crosses: uneven gaps (E–F and B–C are a semitone).
    let gaps: Vec<u64> = v.windows(2).map(|w| w[1].0 - w[0].0).collect();
    assert!(gaps[2] < gaps[1], "{gaps:?}");
}
