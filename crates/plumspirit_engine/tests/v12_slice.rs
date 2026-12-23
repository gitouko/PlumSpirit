//! v1.2 V12-SLICE-A11-A25 (owner DOCX item 13; contract §027): Slice is a Piano Roll tool again with its ten v0.8
//! functions, fifteen new ones (n11 – n25) and the four shared functions; each new function is checked against cut
//! positions worked out by hand.

mod v12_support;
use plumspirit_engine::transform::definition::{self, FunctionStatus};
use v12_support::*;

/// Slice with no grid cuts (a 2^40-tick grid) plus `set`.
fn slice(set: &[(&str, plumspirit_engine::transform::param::ParamValue)]) -> plumspirit_engine::transform::ParamSet {
    let mut all = vec![("grid", ch(11)), ("grid.ticks", int(1 << 40))];
    all.extend(set.iter().cloned());
    values("slice", &all)
}

/// The starts of the pieces of the note at `pitch`.
fn starts(r: &Notes, pitch: u8) -> Vec<u64> {
    r.iter().filter(|n| n.2 == pitch).map(|n| n.0).collect()
}

fn long() -> plumspirit_engine::model::PlumDocument {
    doc(&[rec(0, 1920, 60, 100)])
}

#[test]
fn slice_has_25_active_functions_and_the_four_shared_ones() {
    let d = definition::find("slice").unwrap();
    let own: Vec<_> = d.functions.iter().filter(|f| !f.mandatory).collect();
    assert_eq!(own.len(), 25);
    assert!(own.iter().all(|f| f.status == FunctionStatus::Active));
    assert_eq!(d.functions.iter().filter(|f| f.mandatory).count(), 4);
    assert!(definition::eligible(d.id, d.family), "the shared four (and graphs) wrap Slice");
}

#[test]
fn n11_cuts_where_enough_notes_start_together() {
    let d = doc(&[rec(0, 1920, 60, 100), rec(480, 120, 64, 100), rec(480, 120, 67, 100), rec(960, 40, 70, 100)]);
    let r = run(&d, "slice", &slice(&[("n11", on()), ("n11.min", int(2))])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 480]);
    assert_eq!(starts(&r, 70), vec![960]);
}

#[test]
fn n12_cuts_at_the_reference_tracks_onsets_and_ends() {
    let refs = [rec(300, 100, 40, 90), rec(900, 100, 41, 90)];
    let d = doc2(&[rec(0, 1920, 60, 100)], Some(&refs));
    let r = run(&d, "slice", &slice(&[("n12", on())])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 300, 900]);
    let r = run(&d, "slice", &slice(&[("n12", on()), ("n12.ends", on())])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 300, 400, 900, 1000]);
}

#[test]
fn n13_groove_offsets_push_alternate_grid_lines() {
    let r = run(&long(), "slice", &slice(&[("n13", on()), ("n13.every", int(480)), ("n13.offsets", list(&[0, 60]))]))
        .unwrap();
    assert_eq!(starts(&r, 60), vec![0, 540, 960, 1500]);
}

#[test]
fn n14_cuts_every_250_ms_at_120_bpm_every_480_ticks() {
    let r = run(&long(), "slice", &slice(&[("n14", on()), ("n14.ms", int(250))])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 480, 960, 1440]);
}

#[test]
fn n15_cycles_a_rhythm_pattern_from_each_note_start() {
    let d = doc(&[rec(0, 1920, 60, 100), rec(100, 600, 72, 100)]);
    let r = run(&d, "slice", &slice(&[("n15", on()), ("n15.pattern", list(&[120, 240]))])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 120, 360, 480, 720, 840, 1080, 1200, 1440, 1560, 1800]);
    assert_eq!(starts(&r, 72), vec![100, 220, 460, 580]);
}

#[test]
fn n16_cuts_busier_notes_finer() {
    let d = doc(&[rec(0, 1920, 60, 100), rec(100, 10, 70, 100), rec(200, 10, 71, 100), rec(300, 10, 72, 100)]);
    let r = run(&d, "slice", &slice(&[("n16", on()), ("n16.per", int(1))])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 480, 960, 1440]);
    assert_eq!(starts(&r, 70), vec![100], "nothing starts inside the short notes");
}

#[test]
fn n17_cuts_at_shares_of_each_gate() {
    let r = run(&long(), "slice", &slice(&[("n17", on())])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 480, 960, 1440]);
}

#[test]
fn n18_takes_the_cut_count_from_a_formula_per_note() {
    let d = doc(&[rec(0, 1920, 60, 100), rec(0, 1920, 62, 100)]);
    let r = run(&d, "slice", &slice(&[("n18", on()), ("n18.expr", text("pitch - 59"))])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 960]);
    assert_eq!(starts(&r, 62), vec![0, 480, 960, 1440]);
    let e = run(&d, "slice", &slice(&[("n18", on()), ("n18.expr", text("os.exit()"))])).unwrap_err();
    assert!(e.starts_with("Per-note expression cuts"), "{e}");
}

#[test]
fn n19_lines_up_a_chords_pieces() {
    let d = doc(&[rec(0, 1920, 60, 100), rec(0, 480, 64, 100), rec(0, 960, 67, 100)]);
    let r = run(&d, "slice", &slice(&[("n19", on())])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 480, 960]);
    assert_eq!(starts(&r, 67), vec![0, 480]);
    assert_eq!(starts(&r, 64), vec![0]);
}

#[test]
fn n20_mirrors_the_cuts_around_each_notes_middle() {
    let r = run(&long(), "slice", &slice(&[("n17", on()), ("n17.permille", list(&[100])), ("n20", on())])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 192, 1728]);
}

#[test]
fn n21_gives_the_pieces_a_velocity_envelope() {
    let r = run(
        &long(),
        "slice",
        &slice(&[
            ("n17", on()),
            ("n17.permille", list(&[500])),
            ("n21", on()),
            ("n21.from", fl(50.0)),
            ("n21.to", fl(100.0)),
        ]),
    )
    .unwrap();
    let v: Vec<u8> = r.iter().map(|n| n.3).collect();
    assert_eq!(v, vec![50, 100]);
}

#[test]
fn n22_reshapes_the_pieces_keeping_their_count() {
    let base = [("n17", on()), ("n17.permille", list(&[100])), ("n22", on())];
    let mut a = base.to_vec();
    a.push(("n22.mode", ch(1)));
    let r = run(&long(), "slice", &slice(&a)).unwrap();
    assert_eq!(r.iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), vec![(0, 960), (960, 960)]);
    let mut g = base.to_vec();
    g.push(("n22.gate", fl(50.0)));
    let r = run(&long(), "slice", &slice(&g)).unwrap();
    assert_eq!(r.iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), vec![(0, 96), (192, 864)]);
    let mut acc = base.to_vec();
    acc.push(("n22.mode", ch(2)));
    let r = run(&long(), "slice", &slice(&acc)).unwrap();
    assert!(r[0].1 > r[1].1, "accelerando: the first piece is the longer one");
}

#[test]
fn n23_cycles_boundary_lengths_from_the_selection_start() {
    let r = run(&long(), "slice", &slice(&[("n23", on()), ("n23.lengths", list(&[480, 240]))])).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 480, 720, 1200, 1440]);
}

#[test]
fn n24_keeps_only_the_cuts_inside_the_region() {
    let r =
        run(&long(), "slice", &slice(&[("n17", on()), ("n24", on()), ("n24.from", fl(40.0)), ("n24.to", fl(60.0))]))
            .unwrap();
    assert_eq!(starts(&r, 60), vec![0, 960]);
}

#[test]
fn n25_merges_close_cuts_by_precedence() {
    let base = [
        ("a1", on()),
        ("a1.ticks", list(&[960])),
        ("n17", on()),
        ("n17.permille", list(&[510])),
        ("n25", on()),
        ("n25.gap", int(30)),
    ];
    // 979 lies after the 50 % switch: the new functions win there.
    let r = run(&long(), "slice", &slice(&base)).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 979]);
    let mut b = base.to_vec();
    b.push(("n25.first", ch(1)));
    let r = run(&long(), "slice", &slice(&b)).unwrap();
    assert_eq!(starts(&r, 60), vec![0, 960]);
}

#[test]
fn the_v0_8_functions_are_unchanged_when_the_new_ones_are_off() {
    // a6 pitch-dependent cuts: pitch 127 gets eight equal cuts.
    let d = doc(&[rec(0, 900, 127, 100)]);
    let r = run(&d, "slice", &slice(&[("a6", on())])).unwrap();
    assert_eq!(starts(&r, 127), vec![0, 100, 200, 300, 400, 500, 600, 700, 800]);
    // The same with a new function that adds nothing (no chord partners).
    let r2 = run(&d, "slice", &slice(&[("a6", on()), ("n19", on())])).unwrap();
    assert_eq!(r, r2, "the whole-selection kernel reproduces the per-note one");
}
