//! v1.4 P14-MATH-01 / -02: Math Functions — Generator's one-line multi-attribute formulas (`math.attrs`): geometry and
//! per-note velocity, gate and Subchannel from one line, on strokes, notes and filled regions; empty = the v1.3 result
//! byte for byte; c21 keeps its separate fields.

mod v12_support;
use plumspirit_engine::transform::param::ParamValue;
use std::collections::BTreeSet;
use v12_support::*;

const ID: &str = "gen.math";

fn go(set: &[(&str, ParamValue)]) -> Notes {
    run(&doc_subs(&[], 8), ID, &values(ID, set)).unwrap()
}

fn err(set: &[(&str, ParamValue)]) -> String {
    run(&doc_subs(&[], 8), ID, &values(ID, set)).unwrap_err()
}

#[test]
fn an_empty_line_is_the_v13_result_exactly() {
    assert_eq!(go(&[]), go(&[("math.attrs", text("  ;  "))]));
    let c21 = [("c21_multi_output", on()), ("c21_multi_output.n", int(6))];
    assert_eq!(go(&c21), go(&[c21[0].clone(), c21[1].clone(), ("math.attrs", text(""))]));
}

#[test]
fn one_line_varies_velocity_gate_and_subchannel_along_the_same_wave() {
    let plain = go(&[]);
    let r = go(&[("math.attrs", text("vel = 20 + 100*t; gate = 0.5; sub = floor(4*t)"))]);
    // The same wave (keys and onsets), now with varying attributes.
    let keys = |n: &Notes| n.iter().map(|x| x.2).collect::<BTreeSet<_>>();
    assert_eq!(keys(&r), keys(&plain));
    let vels: BTreeSet<u8> = r.iter().map(|x| x.3).collect();
    assert!(vels.len() > 10, "velocity follows t: {vels:?}");
    let first = r.iter().min_by_key(|x| x.0).unwrap();
    let last = r.iter().max_by_key(|x| x.0).unwrap();
    assert!(first.3 < 40 && last.3 > 100, "{} {}", first.3, last.3);
    let subs: BTreeSet<u32> = r.iter().map(|x| x.4).collect();
    assert_eq!(subs, (0..4).collect::<BTreeSet<u32>>());
    // Different velocities never merge into one note: at least as many notes.
    assert!(r.len() >= plain.len());
    // gate 0.5: each note keeps about half its span.
    let total = |n: &Notes| n.iter().map(|x| x.1).sum::<u64>();
    assert!(total(&r) < total(&plain));
}

#[test]
fn x_and_y_draw_a_parametric_loop_from_the_same_line() {
    let r = go(&[("math.attrs", text("x = 0.5 + 0.4*sin(2*pi*t); y = 0.5 + 0.4*cos(2*pi*t); vel = 30 + 90*t"))]);
    assert!(!r.is_empty());
    // A loop: time goes back and forth (several notes per key at distinct times).
    let starts: BTreeSet<u64> = r.iter().map(|x| x.0).collect();
    assert!(starts.iter().min().unwrap() > &0 && starts.len() > 8);
    assert!(r.iter().map(|x| x.3).collect::<BTreeSet<_>>().len() > 5);
}

#[test]
fn filled_regions_take_a_velocity_per_row() {
    let set = [("c06_region", on()), ("math.attrs", text("vel = 10 + 100*y"))];
    let r = go(&set);
    assert!(!r.is_empty());
    // Velocity rises with the key.
    let lo = r.iter().min_by_key(|x| x.2).unwrap();
    let hi = r.iter().max_by_key(|x| x.2).unwrap();
    assert!(lo.3 < hi.3, "{} {}", lo.3, hi.3);
    let per_key: std::collections::BTreeMap<u8, BTreeSet<u8>> = r.iter().fold(Default::default(), |mut m, x| {
        m.entry(x.2).or_default().insert(x.3);
        m
    });
    assert!(per_key.values().all(|v| v.len() == 1), "one velocity per row");
}

#[test]
fn the_unified_line_matches_c21s_separate_fields_on_notes() {
    // c21's own fields set start/key/gate; the line adds velocity and
    // Subchannel exactly like c21's vel/sub fields would.
    let base = [
        ("c21_multi_output", on()),
        ("c21_multi_output.n", int(4)),
        ("c21_multi_output.start", text("i/4")),
        ("c21_multi_output.key", text("0")),
        ("c21_multi_output.gate", text("2")),
    ];
    let mut old = base.to_vec();
    old.push(("c21_multi_output.vel", text("10*(i+1)")));
    old.push(("c21_multi_output.sub", text("i % 2")));
    let mut new = base.to_vec();
    new.push(("c21_multi_output.vel", text("64")));
    new.push(("c21_multi_output.sub", text("0")));
    new.push(("math.attrs", text("vel = 10*(i+1); sub = i % 2")));
    assert_eq!(go(&old), go(&new));
}

#[test]
fn bad_lines_are_refused_with_sentences() {
    assert!(err(&[("math.attrs", text("speed = 3"))]).contains("not an attribute"));
    assert!(err(&[("math.attrs", text("vel = 1; vel = 2"))]).contains("twice"));
    assert!(err(&[("math.attrs", text("vel 64"))]).contains("name = formula"));
    assert!(err(&[("math.attrs", text("vel = 64 +"))]).contains("Attribute vel"));
    // Out-of-range values are clamped, never invalid notes.
    let r = go(&[("math.attrs", text("vel = 1000; sub = -5"))]);
    assert!(r.iter().all(|x| x.3 == 127 && x.4 == 0));
}
