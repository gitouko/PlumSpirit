//! v1.2 contract §025: Capture Slices — a fixture with known reference cuts
//! and independently written expected output; Base = above and below.

mod v12_support;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "capture_slices";

/// Base: one long note 0 – 1,920 (key 60) and 2,000 – 2,400 (key 62).
fn base() -> Vec<plumspirit_engine::model::NoteRecord> {
    vec![rec(0, 1920, 60, 100), rec(2000, 400, 62, 80)]
}

/// Reference: 0 – 480, 480 – 960 (two notes), an overlapping 600 – 1,000, and 2,100 – 2,200.
fn reference() -> Vec<plumspirit_engine::model::NoteRecord> {
    vec![rec(0, 480, 40, 90), rec(480, 480, 41, 90), rec(600, 400, 43, 90), rec(2100, 100, 44, 90)]
}

fn go(set: &[(&str, ParamValue)]) -> Result<Notes, String> {
    run(&doc2(&base(), Some(&reference())), ID, &values(ID, set))
}

#[test]
fn the_base_is_cut_at_the_reference_boundaries() {
    let r = go(&[]).unwrap();
    // Boundaries 0, 480, 600, 960, 1000, 2100, 2200; inside the notes:
    // 480, 600, 960, 1000 (first note) and 2100, 2200 (second).
    let want: Notes = vec![
        (0, 480, 60, 100, 0, 0),
        (480, 120, 60, 100, 0, 0),
        (600, 360, 60, 100, 0, 0),
        (960, 40, 60, 100, 0, 0),
        (1000, 920, 60, 100, 0, 0),
        (2000, 100, 62, 80, 0, 0),
        (2100, 100, 62, 80, 0, 0),
        (2200, 200, 62, 80, 0, 0),
    ];
    assert_eq!(r, want);
    // Starts only: 480, 600 and 2100.
    let r = go(&[("edges", ch(1))]).unwrap();
    assert_eq!(r.iter().map(|n| n.0).collect::<Vec<_>>(), vec![0, 480, 600, 2000, 2100]);
    // Shortest piece 100: 1000 (40 after 960) is skipped.
    let r = go(&[("min", int(100))]).unwrap();
    assert_eq!(r.iter().map(|n| n.0).collect::<Vec<_>>(), vec![0, 480, 600, 960, 2000, 2100, 2200]);
    // Only the four shared functions.
    let def = definition::find(ID).unwrap();
    assert_eq!(def.functions.iter().filter(|f| !f.mandatory).count(), 0);
    assert_eq!(def.functions.iter().filter(|f| f.mandatory).count(), 4);
}

#[test]
fn edges_of_the_fixture() {
    // No track above the first track.
    let e = go(&[("ref", ch(1))]).unwrap_err();
    assert!(e.contains("no track above") && e.ends_with('.'), "{e}");
    // An empty reference changes nothing.
    let r = run(&doc2(&base(), Some(&[])), ID, &values(ID, &[])).unwrap();
    assert_eq!(r, vec![(0, 1920, 60, 100, 0, 0), (2000, 400, 62, 80, 0, 0)]);
    // Leave crossing notes whole: the second note ends after the reference's last end (2,200) → whole.
    let r = go(&[("cross", ch(1))]).unwrap();
    assert!(r.contains(&(2000, 400, 62, 80, 0, 0)));
    // Base below the reference (track 2 edited, the reference above it).
    let mut d = doc2(&reference(), Some(&base()));
    d.track_mut(0).unwrap().notes.clear_selection();
    d.track_mut(1).unwrap().notes.select_all();
    let r = run_on(&d, ID, &values(ID, &[("ref", ch(1))]), 1).unwrap();
    assert_eq!(r.len(), 8, "{r:?}");
    // The same by its number.
    let r2 = run_on(&d, ID, &values(ID, &[("ref", ch(2)), ("ref.track", int(1))]), 1).unwrap();
    assert_eq!(r, r2);
}
