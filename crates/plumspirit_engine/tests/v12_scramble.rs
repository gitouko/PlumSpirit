//! v1.2 contract §019: Scramble. Every order is a permutation of slices (each note keeps its offset in its slice, key,
//! length, velocity and Subchannel), deterministic for a seed; each function's own rule.

mod v12_support;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "scramble";
const Q: u64 = 960;

/// Eight quarter-note slices (two 4/4 bars), slice k: a note at k·Q + 10
/// on key 60 + k with velocity 10 + 10·k (slice 5 holds two more notes).
fn song() -> plumspirit_engine::model::PlumDocument {
    let mut v: Vec<_> = (0..8u64).map(|k| rec(k * Q + 10, 100, 60 + k as u8, 10 + 10 * k as u8)).collect();
    v.push(rec(5 * Q + 300, 50, 70, 60));
    v.push(rec(5 * Q + 600, 50, 71, 60));
    doc(&v)
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    run(&song(), ID, &values(ID, set)).unwrap()
}

/// New slot of the note on key `60 + k` (the slice-k note).
fn slot_of(r: &Notes, k: u64) -> u64 {
    r.iter().find(|n| u64::from(n.2) == 60 + k).map(|n| n.0 / Q).unwrap()
}

fn perm(r: &Notes) -> Vec<u64> {
    (0..8).map(|k| slot_of(r, k)).collect()
}

fn is_perm(r: &Notes) -> bool {
    let mut p = perm(r);
    p.sort_unstable();
    p == (0..8).collect::<Vec<_>>()
}

fn keeps_offsets(r: &Notes) -> bool {
    r.iter().all(|n| matches!(n.0 % Q, 10 | 300 | 600)) && r.len() == 10
}

#[test]
fn the_base_is_a_seeded_permutation_of_slices() {
    let a = go(&[]);
    assert!(is_perm(&a) && keeps_offsets(&a));
    assert_eq!(a, go(&[]));
    assert_ne!(perm(&a), perm(&go(&[("seed", int(99))])));
    // Slice 5's three notes travel together.
    let s5 = slot_of(&a, 5);
    assert_eq!(a.iter().filter(|n| n.0 / Q == s5).count(), 3);
}

#[test]
fn order_functions_follow_their_rules() {
    // n01: nothing stays.
    for seed in 0..20 {
        let r = go(&[("n01", on()), ("seed", int(seed))]);
        assert!(perm(&r).iter().enumerate().all(|(k, &s)| s != k as u64), "{seed}");
    }
    // n03: the first bar backwards, the second as it was.
    assert_eq!(perm(&go(&[("n03", on())])), vec![3, 2, 1, 0, 4, 5, 6, 7]);
    // n04: one place later, the last wrapping.
    assert_eq!(perm(&go(&[("n04", on())])), vec![1, 2, 3, 4, 5, 6, 7, 0]);
    // n10: softest first (slice k has velocity 10 + 10k; slice 5's mean is 60).
    let p = perm(&go(&[("n10", on())]));
    let mut want: Vec<(f64, u64)> =
        (0..8u64).map(|k| (if k == 5 { (60.0 + 60.0 + 60.0) / 3.0 } else { 10.0 + 10.0 * k as f64 }, k)).collect();
    want.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for (new, (_, k)) in want.iter().enumerate() {
        assert_eq!(p[*k as usize], new as u64);
    }
    // n11: blocks of two keep their inner order.
    let p = perm(&go(&[("n11", on())]));
    for b in 0..4 {
        assert_eq!(p[2 * b] + 1, p[2 * b + 1], "{p:?}");
    }
    // n14: the fullest slice (5) first, then the emptiest (ties: the last), then the next fullest …
    let p = perm(&go(&[("n14", on())]));
    assert_eq!((p[5], p[7], p[0], p[6]), (0, 1, 2, 3), "{p:?}");
    // n17: blocks of two reversed, contents mirrored in the slice.
    let r = go(&[("n17", on())]);
    assert_eq!(perm(&r), vec![1, 0, 3, 2, 5, 4, 7, 6]);
    assert!(r.iter().any(|n| n.2 == 60 && n.0 % Q == Q - 110), "{r:?}");
    // n18: pairs swap; with the offset the first slice stays.
    assert_eq!(perm(&go(&[("n18", on())])), vec![1, 0, 3, 2, 5, 4, 7, 6]);
    assert_eq!(perm(&go(&[("n18", on()), ("n18.offset", on())])), vec![0, 2, 1, 4, 3, 6, 5, 7]);
    // n12 / n13: permutations.
    assert!(is_perm(&go(&[("n12", on())])));
    let markov = go(&[("n13", on()), ("n13.temp", fl(0.1))]);
    assert!(is_perm(&markov));
    // With a cold chain the next slice starts nearest the last key so far:
    // in order up to slice 5 (whose last key is 71), then 7 (67) before 6 (66).
    assert_eq!(perm(&markov), vec![0, 1, 2, 3, 4, 5, 7, 6]);
}

#[test]
fn constraints_and_groups() {
    // n21: the first and last slices stay.
    for seed in 0..10 {
        let p = perm(&go(&[("n21", on()), ("seed", int(seed))]));
        assert_eq!((p[0], p[7]), (0, 7));
    }
    // n16 at 0 %: nothing moves; at 100 %: the base.
    let p = perm(&go(&[("n16", on()), ("n16.to", fl(0.0))]));
    assert_eq!(p, (0..8).collect::<Vec<_>>());
    // n02: every slice stays in its bar.
    for seed in 0..10 {
        let p = perm(&go(&[("n02", on()), ("seed", int(seed))]));
        assert!(p.iter().enumerate().all(|(k, &s)| (k < 4) == (s < 4)), "{p:?}");
    }
    // n05 / n06 / n07: other sharing, still slices moving whole, offsets kept.
    for f in ["n05", "n06", "n07"] {
        let r = go(&[(f, on())]);
        assert!(keeps_offsets(&r), "{f}");
    }
}

#[test]
fn note_level_modes_and_repairs() {
    // n09: every onset reused once; each note keeps its length and key.
    let base: Notes = go(&[("n16", on()), ("n16.to", fl(0.0))]);
    let r = go(&[("n09", on())]);
    let mut a: Vec<u64> = base.iter().map(|n| n.0).collect();
    let mut b: Vec<u64> = r.iter().map(|n| n.0).collect();
    a.sort_unstable();
    b.sort_unstable();
    assert_eq!(a, b);
    assert!(r.iter().all(|n| base.iter().any(|m| m.2 == n.2 && m.1 == n.1)));
    // n08: onsets exchanged as wholes (every onset still an original one).
    let r = go(&[("n08", on())]);
    assert!(r.iter().all(|n| a.contains(&n.0)));
    // n15: later slices take the first slice's rhythm (offset 10).
    let r = go(&[("n15", on()), ("n15.pool", int(1)), ("n16", on()), ("n16.to", fl(0.0))]);
    assert!(r.iter().all(|n| n.0 % Q == 10), "{r:?}");
    // n19: a note reaching past its slice is cut at the slice's end.
    let d = doc(&[rec(10, 5000, 60, 100), rec(Q + 10, 100, 61, 100)]);
    let r = run(&d, ID, &values(ID, &[("n19", on()), ("n04", on())])).unwrap();
    assert!(r.iter().all(|n| (n.0 % Q) + n.1 <= Q), "{r:?}");
    // n20: notes as without it (the lane is written beside them).
    assert_eq!(go(&[("n20", on())]), go(&[]));
}
