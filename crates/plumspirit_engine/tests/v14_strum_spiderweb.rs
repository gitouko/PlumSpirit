//! v1.4 parity S19 (contract §014): Strum's n12 "Spiderweb strum rules" — Spiderweb 1.8.3's `notes/strum.py` through
//! the real tool pipeline. Each case is the upstream docstring's rule worked by hand at PPQ 960 (a strength of 0.25
//! beats = 240 ticks a step).

mod v12_support;
use plumspirit_engine::model::NoteRecord;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "strum";

fn chord(at: u64, keys: &[u8]) -> Vec<NoteRecord> {
    keys.iter().map(|&k| rec(at, 960, k, 100)).collect()
}

/// (start, end, key, velocity), sorted by start then key.
fn go(notes: &[NoteRecord], set: &[(&str, ParamValue)]) -> Vec<(u64, u64, u8, u8)> {
    let mut all = vec![("n12", ParamValue::Bool(true))];
    all.extend(set.iter().cloned());
    let mut v: Vec<_> =
        run(&doc(notes), ID, &values(ID, &all)).unwrap().into_iter().map(|x| (x.0, x.0 + x.1, x.2, x.3)).collect();
    v.sort_unstable_by_key(|x| (x.0, x.2, x.1));
    v
}

fn f(v: f64) -> ParamValue {
    ParamValue::Float(v)
}

fn on() -> ParamValue {
    ParamValue::Bool(true)
}

#[test]
fn the_function_is_listed_after_the_eleven() {
    let def = definition::find(ID).unwrap();
    let own: Vec<_> = def.functions.iter().filter(|f| !f.mandatory).collect();
    assert_eq!(own.last().unwrap().name, "Spiderweb strum rules");
    assert_eq!(def.functions.len(), 10 + 12 + 4);
}

#[test]
fn steps_grow_by_the_tension_and_the_sign_picks_the_first_note() {
    let c = chord(0, &[60, 64, 67]);
    // g = 240: 0, 240, 480; whole notes move.
    assert_eq!(go(&c, &[("n12.time", f(0.25))]), vec![(0, 960, 60, 100), (240, 1200, 64, 100), (480, 1440, 67, 100)]);
    // Tension 100: each step twice the last (240, then 480 more).
    let t = go(&c, &[("n12.time", f(0.25)), ("n12.tension", f(100.0))]);
    assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), vec![0, 240, 720]);
    // Tension −100: half (240, then 120 more).
    let t = go(&c, &[("n12.time", f(0.25)), ("n12.tension", f(-100.0))]);
    assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), vec![0, 240, 360]);
    // − : the highest note first.
    let d = go(&c, &[("n12.time", f(-0.25))]);
    assert_eq!(d, vec![(0, 960, 67, 100), (240, 1200, 64, 100), (480, 1440, 60, 100)]);
    // Keep the ends.
    let p = go(&c, &[("n12.time", f(0.25)), ("n12.preserve", on())]);
    assert_eq!(p, vec![(0, 960, 60, 100), (240, 960, 64, 100), (480, 960, 67, 100)]);
}

#[test]
fn ahead_ends_and_velocity_follow_the_upstream_rules() {
    // Ahead: the last note struck sits on the chord's start.
    let c = chord(960, &[60, 64, 67]);
    let a = go(&c, &[("n12.time", f(0.25)), ("n12.ahead", on())]);
    assert_eq!(a.iter().map(|x| x.0).collect::<Vec<_>>(), vec![480, 720, 960]);
    // Pushed before tick 0, a note starts at 0 with its length kept.
    let z = go(&chord(0, &[60, 64]), &[("n12.time", f(0.25)), ("n12.ahead", on())]);
    assert_eq!(z, vec![(0, 960, 60, 100), (0, 960, 64, 100)]);
    // End only: + the last note struck keeps its end.
    let e = go(&chord(0, &[60, 64, 67]), &[("n12.time", f(0.0)), ("n12.end_time", f(0.25))]);
    assert_eq!(e, vec![(0, 480, 60, 100), (0, 720, 64, 100), (0, 960, 67, 100)]);
    // Velocity: + quieter after the first note struck, never under 1.
    let v = go(&chord(0, &[60, 64, 67]), &[("n12.time", f(0.0)), ("n12.vel", f(60.0))]);
    assert_eq!(v.iter().map(|x| x.3).collect::<Vec<_>>(), vec![100, 40, 1]);
}

#[test]
fn notes_per_step_and_a_keys_range_group_the_chord() {
    let c = chord(0, &[60, 62, 64]);
    let g = go(&c, &[("n12.time", f(0.25)), ("n12.keys", ParamValue::Int(2))]);
    assert_eq!(g.iter().map(|x| x.0).collect::<Vec<_>>(), vec![0, 0, 240]);
    // 1 → 3 over six notes: steps begin at places 0, 1, 3 (round(1 + 2/3) = 2).
    let six = chord(0, &[60, 61, 62, 63, 64, 65]);
    let r = go(&six, &[("n12.time", f(0.25)), ("n12.keys", ParamValue::Int(1)), ("n12.keys_to", ParamValue::Int(3))]);
    assert_eq!(r.iter().map(|x| x.0).collect::<Vec<_>>(), vec![0, 240, 240, 480, 480, 480]);
}

#[test]
fn alternate_chop_and_the_edges() {
    // Alternate: the second real chord strums high → low.
    let mut n = chord(0, &[60, 64]);
    n.extend(chord(1920, &[60, 64]));
    let a = go(&n, &[("n12.time", f(0.25)), ("n12.alternate", on())]);
    let second: Vec<(u64, u8)> = a.iter().filter(|x| x.0 >= 1920).map(|x| (x.0, x.2)).collect();
    assert_eq!(second, vec![(1920, 64), (2160, 60)]);
    // Chop: the held note is cut where the other starts, and the pieces strum.
    let c = vec![rec(0, 1920, 60, 100), rec(960, 960, 64, 100)];
    let p = go(&c, &[("n12.time", f(0.25)), ("n12.chop", on())]);
    assert_eq!(p, vec![(0, 960, 60, 100), (960, 1920, 60, 100), (1200, 2160, 64, 100)]);
    // Cut: the shape's own time (0 … 480) is a block; what the strum moves
    // past its end is dropped (a note across the edge keeps its part inside).
    let b = vec![rec(0, 480, 60, 100), rec(0, 240, 64, 100), rec(0, 240, 67, 100)];
    let cut = go(&b, &[("n12.time", f(0.375)), ("n12.edges", ParamValue::Int(1))]);
    assert_eq!(cut, vec![(0, 480, 60, 100), (360, 480, 64, 100)]);
    // Wrap: it comes back in at the other end (across the edge: in two).
    let w = go(&b, &[("n12.time", f(0.375)), ("n12.edges", ParamValue::Int(2))]);
    assert_eq!(w, vec![(0, 480, 60, 100), (0, 120, 64, 100), (240, 480, 67, 100), (360, 480, 64, 100)]);
}
