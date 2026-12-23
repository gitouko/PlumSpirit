//! v1.2 contract §022: Note Outline's 21 functions. All off keeps the v0.9 outline; each function's own rule; no two
//! notes ever overlap on a key and Subchannel.

mod v12_support;
use plumspirit_engine::model::NoteRecord;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "note_outline";
const C: u64 = 120;

/// A square ring on keys 60 – 66 over seven cells (a 5 × 5 hole) and a lone note on key 80 far later.
fn ring() -> Vec<NoteRecord> {
    let mut v = vec![rec(0, 7 * C, 60, 100), rec(0, 7 * C, 66, 100)];
    for p in 61..=65 {
        v.push(rec(0, C, p, 90));
        v.push(rec(6 * C, C, p, 80));
    }
    v.push(rec(20 * C, C, 80, 70));
    v
}

fn go_on(notes: &[NoteRecord], set: &[(&str, ParamValue)]) -> Notes {
    let mut all = vec![("res", ch(11)), ("res.ticks", int(C as i64))];
    all.extend(set.iter().cloned());
    run(&doc(notes), ID, &values(ID, &all)).unwrap()
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    go_on(&ring(), set)
}

fn off() -> ParamValue {
    ParamValue::Bool(false)
}

fn no_overlaps(r: &Notes) -> bool {
    let mut v = r.clone();
    v.sort_by_key(|n| (n.2, n.4, n.0));
    v.windows(2).all(|w| (w[0].2, w[0].4) != (w[1].2, w[1].4) || w[1].0 >= w[0].0 + w[0].1)
}

fn in_hole(n: &(u64, u64, u8, u8, u32, u32)) -> bool {
    (61..=65).contains(&n.2) && n.0 >= C && n.0 + n.1 <= 6 * C
}

#[test]
fn band_functions_match_the_outline_choice() {
    assert_eq!(go(&[]), go(&[("n02", on())]));
    assert_eq!(go(&[("mode", ch(1))]), go(&[("n01", on())]));
    assert_eq!(go(&[("mode", ch(2))]), go(&[("n03", on())]));
    assert_eq!(go(&[("mode", ch(2))]), go(&[("n01", on()), ("n02", on())]));
}

#[test]
fn holes_and_silhouette() {
    let base = go(&[("keep", off())]);
    assert!(base.iter().any(in_hole) && base.iter().any(|n| !in_hole(n)));
    let holes = go(&[("keep", off()), ("n17", on())]);
    assert!(!holes.is_empty() && holes.iter().all(in_hole), "{holes:?}");
    let sil = go(&[("keep", off()), ("n18", on())]);
    assert!(!sil.is_empty() && !sil.iter().any(in_hole));
    // Both on: hole boundaries win.
    assert_eq!(go(&[("keep", off()), ("n17", on()), ("n18", on())]), holes);
    // Inner silhouette never lies in the hole.
    let inner = go(&[("keep", off()), ("n18", on()), ("n01", on())]);
    assert!(!inner.is_empty() && !inner.iter().any(in_hole));
}

#[test]
fn one_sided_rings_gradient_and_components() {
    let lone = [rec(0, 4 * C, 60, 100)];
    let above = go_on(&lone, &[("keep", off()), ("n19", on()), ("n19.side", ch(0))]);
    assert!(!above.is_empty() && above.iter().all(|n| n.2 > 60));
    let after = go_on(&lone, &[("keep", off()), ("n19", on()), ("n19.side", ch(3))]);
    assert!(!after.is_empty() && after.iter().all(|n| n.0 >= 4 * C && n.2 == 60));
    // Three rings, one cell thick, one apart: keys 61, 63, 65 above.
    let rings = go_on(&lone, &[("keep", off()), ("n09", on())]);
    let keys: std::collections::BTreeSet<u8> = rings.iter().filter(|n| n.0 < 4 * C).map(|n| n.2).collect();
    assert_eq!(keys, [55, 57, 59, 61, 63, 65].into_iter().collect(), "{rings:?}");
    // Gradient: three unit layers, velocity falling outward.
    let g = go_on(&lone, &[("keep", off()), ("thick_x", int(3)), ("thick_y", int(3)), ("n10", on())]);
    let vel_at = |k: u8| g.iter().find(|n| n.2 == k).map(|n| n.3).unwrap();
    assert!(vel_at(61) > vel_at(62) && vel_at(62) > vel_at(63), "{g:?}\n{rings:?}");
    assert_eq!(vel_at(61), 100);
    assert_eq!(vel_at(63), 40);
    // Components: the largest is the ring; the lone note gets no outline.
    let comp = go(&[("keep", off()), ("n16", on())]);
    assert!(!comp.is_empty() && comp.iter().all(|n| n.0 < 10 * C));
    let small = go(&[("keep", off()), ("n16", on()), ("n16.which", ch(1))]);
    assert!(!small.is_empty() && small.iter().all(|n| n.0 >= 18 * C));
}

#[test]
fn piece_functions() {
    let base = go(&[("keep", off())]);
    assert!(go(&[("keep", off()), ("n13", on()), ("n13.keep", fl(0.0))]).is_empty());
    assert_eq!(go(&[("keep", off()), ("n13", on()), ("n13.keep", fl(100.0))]), base);
    let half = go(&[("keep", off()), ("n13", on())]);
    assert!(!half.is_empty() && half.len() < base.len());
    let cells = go(&[("keep", off()), ("n14", on())]);
    assert!(cells.len() > base.len() && cells.iter().all(|n| n.1 <= C));
    let dashes = go(&[("keep", off()), ("n06", on()), ("n06.cells", list(&[1, 1]))]);
    assert!(dashes.iter().all(|n| n.1 <= C && (n.0 / C) % 2 == 0));
    // n11: lengths of the nearest note (the 4-cell lone note → whole).
    let lone = [rec(0, 2 * C, 60, 100)];
    let len = go_on(&lone, &[("keep", off()), ("n11", on()), ("n11.len", on()), ("vel.scale", fl(50.0))]);
    assert!(len.iter().all(|n| n.1 <= 2 * C && n.3 == 100), "{len:?}");
    // n21: a rising velocity envelope.
    let env = go_on(
        &[rec(0, 16 * C, 60, 100)],
        &[("keep", off()), ("n14", on()), ("n21", on()), ("n21.shape", ch(0)), ("n21.min", fl(0.0))],
    );
    let row: Vec<u8> = env.iter().filter(|n| n.2 == 61).map(|n| n.3).collect();
    assert!(row.windows(2).all(|w| w[0] <= w[1]) && row[0] < *row.last().unwrap());
    // n20: tapering to nothing removes the band at the ends.
    let taper =
        go_on(&[rec(0, 16 * C, 60, 100)], &[("keep", off()), ("thick_y", int(2)), ("n20", on()), ("n20.len", int(8))]);
    assert!(taper.iter().all(|n| n.2 != 62 || (n.0 > 0)));
    // n15: noise moves ends but never into the art and never overlapping.
    let noisy = go(&[("n15", on()), ("n15.cells", int(2))]);
    assert!(no_overlaps(&noisy));
    assert_ne!(noisy, go(&[]));
}

#[test]
fn subchannels_spread() {
    let d = doc_subs(&ring(), 4);
    let mut set = values(
        ID,
        &[("res", ch(11)), ("res.ticks", int(C as i64)), ("n12", on()), ("n12.by", ch(3)), ("n12.count", int(4))],
    );
    set.set("keep", off());
    let r = run(&d, ID, &set).unwrap();
    let subs: std::collections::BTreeSet<u32> = r.iter().map(|n| n.4).collect();
    assert!(subs.len() >= 3, "{subs:?}");
}

#[test]
fn every_function_alone_and_together_keeps_notes_apart() {
    let fns: Vec<String> = (1..=21).map(|i| format!("n{i:02}")).collect();
    for f in &fns {
        let r = go(&[(f.as_str(), on()), ("thick_x", int(2)), ("thick_y", int(2))]);
        assert!(no_overlaps(&r), "{f}");
        assert_eq!(r, go(&[(f.as_str(), on()), ("thick_x", int(2)), ("thick_y", int(2))]), "{f}");
    }
    let mut all: Vec<(&str, ParamValue)> = fns.iter().map(|f| (f.as_str(), on())).collect();
    all.push(("n17", off()));
    all.push(("n13.keep", fl(80.0)));
    let r = go(&all);
    assert!(!r.is_empty() && no_overlaps(&r));
}
