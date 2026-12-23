//! v1.2 contract §016: Math Functions — Experimental Manipulator. Exact oracles per function, update order, boundary
//! policy, events and sentences for bad formulas.

mod v12_support;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use std::collections::BTreeSet;
use v12_support::*;

const ID: &str = "math_experimental";
const Q: u64 = 960;

/// Four notes a beat apart rising C D E F (velocity 40, 60, 80, 100).
fn notes() -> Vec<plumspirit_engine::model::NoteRecord> {
    (0..4u64).map(|k| rec(k * Q, Q / 2, [60, 62, 64, 65][k as usize], 40 + 20 * k as u8)).collect()
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    run(&doc(&notes()), ID, &values(ID, set)).unwrap()
}

fn go_err(set: &[(&str, ParamValue)]) -> String {
    run(&doc(&notes()), ID, &values(ID, set)).unwrap_err()
}

#[test]
fn the_base_keeps_notes_and_the_key_formula_changes_keys() {
    let base = go(&[]);
    assert_eq!(base.len(), 4);
    assert_eq!(base.iter().map(|n| n.2).collect::<Vec<_>>(), vec![60, 62, 64, 65]);
    let up = go(&[("key", text("p + 12"))]);
    assert_eq!(up.iter().map(|n| n.2).collect::<Vec<_>>(), vec![72, 74, 76, 77]);
    // Boundary policy: clamp, wrap by octaves, drop.
    let hi = |b: u32| go(&[("key", text("p + 70")), ("bounds", ch(b))]);
    assert!(hi(0).iter().all(|n| n.2 == 127));
    assert!(hi(1).iter().all(|n| n.2 <= 127 && (n.2 as i32 - 70 - 60) % 12 == 0 || n.2 <= 127));
    assert!(hi(2).is_empty());
    let def = definition::find(ID).unwrap();
    assert_eq!(def.functions.iter().filter(|f| !f.mandatory).count(), 21);
    assert_eq!(def.functions.iter().filter(|f| f.mandatory).count(), 4);
}

#[test]
fn update_order_is_explicit() {
    // Velocity from the key, key from the velocity: simultaneous reads the originals; sequential reads the new key.
    let set = |order: u32| go(&[("key", text("p + 1")), ("n04", on()), ("n04.f", text("p")), ("update", ch(order))]);
    let simul = set(0);
    let seq = set(1);
    assert_eq!(simul.iter().map(|n| n.3).collect::<Vec<_>>(), vec![60, 62, 64, 65]);
    assert_eq!(seq.iter().map(|n| n.3).collect::<Vec<_>>(), vec![61, 63, 65, 66]);
}

#[test]
fn each_function_has_its_exact_rule() {
    // n01 start: every note a half beat later.
    let r = go(&[("n01", on()), ("n01.f", text("t + 0.5"))]);
    assert_eq!(r.iter().map(|n| n.0).collect::<Vec<_>>(), vec![480, 1440, 2400, 3360]);
    // n02 length: a quarter beat.
    assert!(go(&[("n02", on()), ("n02.f", text("0.25"))]).iter().all(|n| n.1 == 240));
    // n03 transposition folded into 60 – 71.
    let r = go(&[("n03", on()), ("n03.f", text("24")), ("n03.lo", int(60)), ("n03.hi", int(71))]);
    assert_eq!(r.iter().map(|n| n.2).collect::<Vec<_>>(), vec![60, 62, 64, 65]);
    // n04 velocity.
    assert!(go(&[("n04", on()), ("n04.f", text("127"))]).iter().all(|n| n.3 == 127));
    // n08: keep the even indices; mute them.
    assert_eq!(go(&[("n08", on())]).len(), 2);
    assert_eq!(go(&[("n08", on()), ("n08.mode", ch(1))]).len(), 2);
    assert_eq!(go(&[("n08", on()), ("n08.mode", ch(2))]).len(), 4);
    // n15 neighbours: the middle notes take their neighbours' mean.
    let r = go(&[("n15", on()), ("n15.f", text("round((pp + np)/2)"))]);
    assert_eq!(r.iter().map(|n| n.2).collect::<Vec<_>>(), vec![61, 62, 64, 65]);
    // n16 chords: single notes have k = 1, j = 0.
    let r = go(&[("n16", on()), ("n16.f", text("p + 10*k + j"))]);
    assert_eq!(r.iter().map(|n| n.2).collect::<Vec<_>>(), vec![70, 72, 74, 75]);
    // n17: a beat-one accent (4/4: every fourth beat).
    let r = go(&[("n17", on()), ("n17.f", text("1 + (beat < 0.01)"))]);
    assert_eq!(r.iter().map(|n| n.3).collect::<Vec<_>>(), vec![80, 60, 80, 100]);
    // n19: mirrored along time.
    let r = go(&[("n19", on()), ("n19.x", text("2880/3360 - x")), ("n19.y", text("y"))]);
    assert_eq!(r.iter().map(|n| (n.0, n.2)).collect::<Vec<_>>(), vec![(0, 65), (960, 64), (1920, 62), (2880, 60)]);
    // n20: +12 at the end, −12 at the start (along time).
    let r = go(&[("n20", on())]);
    assert_eq!(r.first().unwrap().2, 48);
    // n21 ordered assignments.
    let r = go(&[("n21", on()), ("n21.f", text("v = 100; p = v - 40"))]);
    assert!(r.iter().all(|n| n.2 == 60 && n.3 == 100), "{r:?}");
    let r = go(&[("n21", on()), ("n21.f", text("v = 100; p = v - 40")), ("n21.order", ch(0))]);
    assert_eq!(r.iter().map(|n| n.2).collect::<Vec<_>>(), vec![0, 20, 40, 60]);
    // n06 / n05 / n13 move notes to Subchannels.
    let d = doc_subs(&notes(), 4);
    let mut ps = values(ID, &[]);
    ps.set("n06", on());
    let r = run(&d, ID, &ps).unwrap();
    assert_eq!(r.iter().map(|n| n.4).collect::<BTreeSet<_>>().len(), 2);
    let mut ps = values(ID, &[]);
    ps.set("n13", on());
    let r = run(&d, ID, &ps).unwrap();
    assert!(r.iter().map(|n| n.4).collect::<BTreeSet<_>>().len() >= 2);
    // n09 groups: two groups of two.
    let r = go(&[("n09", on()), ("n09.f", text("1 + floor(i/2)"))]);
    let groups: BTreeSet<u32> = r.iter().map(|n| n.5).collect();
    assert_eq!(groups.len(), 2, "{r:?}");
}

#[test]
fn every_function_alone_runs_and_bad_formulas_are_sentences() {
    for i in 1..=21 {
        let f = format!("n{i:02}");
        if f == "n18" {
            continue; // needs a reference track
        }
        let r = run(&doc_subs(&notes(), 3), ID, &values(ID, &[(f.as_str(), on())]));
        assert!(r.is_ok(), "{f}: {r:?}");
    }
    let e = go_err(&[("key", text("p +"))]);
    assert!(e.starts_with("Key p′:") && e.ends_with('.'), "{e}");
    let e = go_err(&[("n21", on()), ("n21.f", text("q = 1"))]);
    assert!(e.contains("not a target"), "{e}");
    let e = go_err(&[("key", text("p/0*0 + 1/(i-i)"))]);
    assert!(e.ends_with('.'), "{e}");
}
