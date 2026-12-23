//! v1.2 contract §021: Advanced Move — exact tick / semitone arithmetic for
//! the base move and each function's own rule, alone and combined.

mod v12_support;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "advanced_move";

/// Four notes a quarter apart (960 PPQ): keys 60, 62, 64, 65, velocities 40, 60, 80, 100.
fn four() -> plumspirit_engine::model::PlumDocument {
    doc(&[rec(0, 240, 60, 40), rec(960, 240, 62, 60), rec(1920, 240, 64, 80), rec(2880, 240, 65, 100)])
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    run(&four(), ID, &values(ID, set)).unwrap()
}

fn starts(r: &Notes) -> Vec<u64> {
    let mut v: Vec<(u64, u8)> = r.iter().map(|n| (n.0, n.2)).collect();
    v.sort_by_key(|x| x.1);
    v.into_iter().map(|x| x.0).collect()
}

fn keys(r: &Notes) -> Vec<u8> {
    let mut v: Vec<(u64, u8)> = r.iter().map(|n| (n.0, n.2)).collect();
    v.sort_unstable();
    v.into_iter().map(|x| x.1).collect()
}

#[test]
fn the_base_moves_by_exact_ticks_and_semitones() {
    let r = go(&[("dx", int(-10)), ("dy", int(12))]);
    let mut got: Vec<(u64, u8, u64, u8)> = r.iter().map(|n| (n.0, n.2, n.1, n.3)).collect();
    got.sort_unstable();
    // The first note stops at 0 (never before the song).
    assert_eq!(got, vec![(0, 72, 240, 40), (950, 74, 240, 60), (1910, 76, 240, 80), (2870, 77, 240, 100)]);
}

#[test]
fn displacement_functions() {
    let z = |set: &[(&str, ParamValue)]| {
        let mut s = vec![("dx", int(0))];
        s.extend_from_slice(set);
        go(&s)
    };
    // n01: two 1/16 steps (240 each).
    assert_eq!(starts(&z(&[("n01", on()), ("n01.steps", int(2)), ("n01.unit", ch(4))])), {
        let g = 240 * 2;
        vec![g, 960 + g, 1920 + g, 2880 + g]
    });
    // n02: after itself (span 0 – 3120).
    assert_eq!(starts(&z(&[("n02", on())])), vec![3120, 4080, 5040, 6000]);
    // n03 power 1, amount 960: offsets 0, 960·(960/3120), …
    let r = starts(&z(&[("n03", on()), ("n03.power", fl(1.0))]));
    assert_eq!(r, vec![0, 960 + 295, 1920 + 591, 2880 + 886]);
    // n04: 10 ticks per semitone above 60.
    assert_eq!(starts(&z(&[("n04", on())])), vec![0, 980, 1960, 2930]);
    // n05: 2 ticks per velocity step above 64 (the first note stops at 0).
    assert_eq!(starts(&z(&[("n05", on())])), vec![0, 952, 1952, 2952]);
    // n07: 10 ticks per note in time order.
    assert_eq!(starts(&z(&[("n07", on())])), vec![0, 970, 1940, 2910]);
    // n08: every other note +120.
    assert_eq!(starts(&z(&[("n08", on())])), vec![0, 1080, 1920, 3000]);
    // n12: the path's key shift, 12·sin(2π s) for s = 0, 0.31, 0.62, 0.92.
    let r = z(&[("n12", on())]);
    assert_eq!(keys(&r), vec![60, 62 + 11, 64 - 8, 65 - 6]);
    // n17: a wave in time (amplitude 120, two cycles).
    let r = starts(&z(&[("n17", on())]));
    assert_eq!(r[0], 0);
    assert!(r.iter().zip([0u64, 960, 1920, 2880]).all(|(a, b)| a.abs_diff(b) <= 120));
    // n19: i·10 (the default formula) equals n07.
    assert_eq!(starts(&z(&[("n19", on())])), vec![0, 970, 1940, 2910]);
    // n14: seeded jitter within ±30, repeatable.
    let a = z(&[("n14", on())]);
    assert_eq!(a, z(&[("n14", on())]));
    assert!(starts(&a).iter().zip([0u64, 960, 1920, 2880]).all(|(x, y)| x.abs_diff(y) <= 30));
    // n13: a quarter turn swaps the roles of time and key around the centre.
    let r = z(&[("n13", on()), ("n13.aspect", int(960))]);
    assert_eq!(r.len(), 4);
    // n06: Subchannel 0 everywhere: no change.
    assert_eq!(starts(&z(&[("n06", on())])), vec![0, 960, 1920, 2880]);
}

#[test]
fn chords_mirrors_phase_and_landing() {
    // n09: a chord moves by its first note's displacement.
    let d = doc(&[rec(0, 240, 60, 100), rec(0, 240, 72, 100), rec(960, 240, 61, 100)]);
    let r = run(&d, ID, &values(ID, &[("dx", int(0)), ("n04", on()), ("n09", on())])).unwrap();
    let chord: Vec<u64> = r.iter().filter(|n| n.2 == 60 || n.2 == 72).map(|n| n.0).collect();
    assert_eq!(chord, vec![0, 0]);
    // n15: the last note becomes the first.
    let r = go(&[("dx", int(0)), ("n15", on()), ("n15.keys", on())]);
    let mut got: Vec<(u64, u8)> = r.iter().map(|n| (n.0, n.2)).collect();
    got.sort_unstable();
    assert_eq!(got, vec![(0, 60), (960, 61), (1920, 63), (2880, 65)]);
    // n18: a quarter of the 4/4 bar (960), wrapping inside it.
    assert_eq!(starts(&go(&[("dx", int(0)), ("n18", on())])), vec![960, 1920, 2880, 0]);
    // n01 landing: +100 then to the nearest 1/16.
    let r =
        starts(&go(&[("dx", int(100)), ("n01", on()), ("n01.steps", int(0)), ("n01.unit", ch(4)), ("n01.land", on())]));
    assert_eq!(r, vec![0, 960, 1920, 2880]);
}

#[test]
fn constraints_keep_moved_notes_in_place() {
    // n10 clamp: a big move stops at the span's end (3120 − 240).
    assert_eq!(starts(&go(&[("dx", int(10_000)), ("n10", on())])), vec![2880; 4]);
    // n10 wrap: +960 wraps the last start around the span (3,840 − 3,120).
    assert_eq!(starts(&go(&[("dx", int(960)), ("n10", on()), ("n10.mode", ch(1))])), vec![960, 1920, 2880, 720]);
    // n16: notes on one key keep a gap of 100 after the previous one ends.
    let d = doc(&[rec(0, 240, 60, 100), rec(100, 240, 60, 100)]);
    let r = run(&d, ID, &values(ID, &[("dx", int(0)), ("n16", on()), ("n16.gap", int(100))])).unwrap();
    let mut s: Vec<u64> = r.iter().map(|n| n.0).collect();
    s.sort_unstable();
    assert_eq!(s, vec![0, 340]);
    // n21: four beats later: velocity +8 per beat.
    let r = go(&[("dx", int(960)), ("n21", on())]);
    assert!(r.iter().all(|n| [48, 68, 88, 108].contains(&n.3)), "{r:?}");
}

#[test]
fn collisions_and_the_magnet_read_other_notes() {
    // n20: an unselected note on key 60 at 960–1200 pushes the moved note.
    let mut d = doc(&[rec(0, 240, 60, 100)]);
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&[rec(960, 240, 60, 100)], false).unwrap();
    let r = run(&d, ID, &values(ID, &[("dx", int(1000)), ("n20", on())])).unwrap();
    let moved: Vec<u64> = r.iter().filter(|n| n.0 != 960).map(|n| n.0).collect();
    assert!(moved.contains(&1200), "{r:?}");
}

#[test]
fn every_function_together_runs() {
    let mut set: Vec<(&str, ParamValue)> = Vec::new();
    let ids: Vec<String> = (1..=21).map(|k| format!("n{k:02}")).collect();
    for id in &ids {
        if id != "n11" {
            set.push((id.as_str(), on()));
        }
    }
    let r = run(&four(), ID, &values(ID, &set));
    assert!(r.is_ok(), "{r:?}");
}
