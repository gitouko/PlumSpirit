//! v1.2 contract §022: Funnel Generator (`gen.funnel`) on the Spiderweb funnel geometry. The base equals the port's
//! `funnel_notes` for the same shape (pinned); each function's own rule. The shared generator invariants are in
//! `v09_generators.rs`.

mod v12_support;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use std::collections::BTreeSet;
use v12_support::*;

const ID: &str = "gen.funnel";

/// The box: 4 bars (15,360 ticks) at 1/16 (240), keys 48 – 84.
fn set() -> Vec<(&'static str, ParamValue)> {
    vec![("gen.length", int(15_360)), ("gen.step", ch(4))]
}

fn go_r(extra: &[(&str, ParamValue)]) -> Result<Notes, String> {
    let mut s = set();
    s.extend(extra.iter().cloned());
    run(&doc(&[]), ID, &values(ID, &s))
}

fn go(extra: &[(&str, ParamValue)]) -> Notes {
    go_r(extra).unwrap()
}

fn keys(n: &Notes) -> BTreeSet<u8> {
    n.iter().map(|x| x.2).collect()
}

#[test]
fn the_base_is_a_funnel_in_the_box() {
    let b = go(&[]);
    assert!(b.len() > 50, "{}", b.len());
    assert!(b.iter().all(|n| (48..=84).contains(&n.2) && n.0 + n.1 <= 15_360));
    // The line: the middle key alone before 35 % of the box.
    assert!(b.iter().filter(|n| n.0 + n.1 <= 5_000).all(|n| n.2 == 66), "{:?}", &b[..10]);
    // The wall: every key of the box is reached near the end.
    let late: BTreeSet<u8> = b.iter().filter(|n| n.0 >= 13_000).map(|n| n.2).collect();
    assert!(late.contains(&48) && late.contains(&84), "{late:?}");
    // Spam: notes one grid step long.
    assert!(b.iter().all(|n| n.1 == 240));
    assert_eq!(b, go(&[]));
    let def = definition::find(ID).unwrap();
    assert_eq!(def.functions.iter().filter(|f| !f.mandatory).count(), 21);
    assert_eq!(def.functions.iter().filter(|f| f.mandatory).count(), 4);
}

#[test]
fn functions_follow_their_rules() {
    let b = go(&[]);
    // c06 long notes: fewer, longer notes.
    let long = go(&[("c06_long_fill", on())]);
    assert!(long.len() < b.len() && long.iter().any(|n| n.1 > 240 * 4));
    // c05: the wall's ends at 40 % – 90 % of the keys.
    let t = go(&[("c05_custom_target", on())]);
    let k = keys(&t);
    assert!(*k.first().unwrap() >= 61 && *k.last().unwrap() <= 81, "{k:?}");
    // c20 reversed: the line ends the box.
    let r = go(&[("c20_reverse", on())]);
    assert!(r.iter().filter(|n| n.0 >= 11_000).all(|n| n.2 == 66));
    // c12 cutoff: nothing in the first and last 10 %.
    let c = go(&[("c12_cutoff", on())]);
    assert!(c.iter().all(|n| n.0 >= 1_680 && n.0 + n.1 <= 13_680));
    // c21: three funnels, three lines.
    let m = go(&[("c21_multi", on())]);
    let early: Vec<_> = m.iter().filter(|n| n.0 < 1_000).collect();
    assert!(early.iter().all(|n| n.2 == 66) && !early.is_empty());
    // c16: the notes get shorter toward the end.
    let d = go(&[("c16_density", on())]);
    let first = d.iter().filter(|n| n.0 < 2_000).map(|n| n.1).max().unwrap();
    let last = d.iter().filter(|n| n.0 > 13_000).map(|n| n.1).max().unwrap();
    assert!(first > last, "{first} {last}");
    // Formula errors are sentences.
    let e = go_r(&[("c15_formula", on()), ("c15_formula.f", text("u^"))]).unwrap_err();
    assert!(e.contains("f(u)") && e.ends_with('.'), "{e}");
    // c03: every selected note is a line.
    let d3 = doc(&[rec(0, 960, 60, 100), rec(0, 960, 72, 100)]);
    let mut s = set();
    s.push(("c03_multi_line", on()));
    s.push(("gen.place", ch(1)));
    let r = run(&d3, ID, &values(ID, &s));
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn every_function_alone_runs_and_differs() {
    let b = go(&[]);
    for (id, _, _) in plumspirit_engine::transform::generator::funnel::FUNCTIONS {
        if *id == "c03_multi_line" || *id == "c17_subchannels" {
            continue;
        }
        let r = go(&[(*id, on())]);
        assert!(!r.is_empty(), "{id}");
        assert_eq!(r, go(&[(*id, on())]), "{id}");
        assert_ne!(r, b, "{id}");
    }
}
