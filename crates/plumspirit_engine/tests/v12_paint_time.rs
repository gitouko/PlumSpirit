//! v1.2 V12-PAINT-TIME-INDEX (owner DOCX item 14; contract §028): Paint Color's n12 steps a subchannel pattern along
//! the notes' time order — per note, per chord or per onset — instead of by pitch.

mod v12_support;
use v12_support::*;

fn paint(set: &[(&str, plumspirit_engine::transform::param::ParamValue)]) -> plumspirit_engine::transform::ParamSet {
    let mut all = vec![("n12", on())];
    all.extend(set.iter().cloned());
    values("paint_color", &all)
}

/// Subchannel of each note in (start, pitch) order.
fn subs(r: &Notes) -> Vec<u32> {
    let mut v: Vec<(u64, u8, u32)> = r.iter().map(|n| (n.0, n.2, n.4)).collect();
    v.sort_unstable();
    v.into_iter().map(|x| x.2).collect()
}

#[test]
fn every_note_steps_the_pattern_in_time_order_not_pitch_order() {
    // Inserted out of order, pitches falling while time rises.
    let d = doc_subs(&[rec(960, 10, 50, 100), rec(0, 10, 80, 100), rec(480, 10, 70, 100), rec(1440, 10, 40, 100)], 4);
    let r = run(&d, "paint_color", &paint(&[])).unwrap();
    assert_eq!(subs(&r), vec![0, 1, 2, 3]);
}

#[test]
fn notes_starting_together_are_ordered_by_pitch_or_share_a_chord_index() {
    let d = doc_subs(&[rec(0, 10, 64, 100), rec(0, 10, 60, 100), rec(480, 10, 62, 100)], 4);
    let r = run(&d, "paint_color", &paint(&[])).unwrap();
    assert_eq!(subs(&r), vec![0, 1, 2], "same start: lower pitch first");
    let r = run(&d, "paint_color", &paint(&[("n12.unit", ch(1))])).unwrap();
    assert_eq!(subs(&r), vec![0, 0, 1], "a chord shares one step");
    let r = run(&d, "paint_color", &paint(&[("n12.unit", ch(2))])).unwrap();
    assert_eq!(subs(&r), vec![0, 0, 1]);
}

#[test]
fn start_stride_offset_and_the_edge_policies() {
    let notes: Vec<_> = (0..6).map(|i| rec(i * 100, 10, 60, 100)).collect();
    let d = doc_subs(&notes, 3);
    let set = |extra: &[(&str, plumspirit_engine::transform::param::ParamValue)]| {
        let mut v = vec![("n12.pattern", list(&[0, 1, 2, 3, 4, 5]))];
        v.extend(extra.iter().cloned());
        paint(&v)
    };
    // Wrap (3 subchannels): 0 1 2 0 1 2.
    assert_eq!(subs(&run(&d, "paint_color", &set(&[])).unwrap()), vec![0, 1, 2, 0, 1, 2]);
    // Clamp.
    assert_eq!(subs(&run(&d, "paint_color", &set(&[("n12.edge", ch(1))])).unwrap()), vec![0, 1, 2, 2, 2, 2]);
    // Create: positions 3, 4, 5 become new subchannels 3, 4, 5.
    assert_eq!(subs(&run(&d, "paint_color", &set(&[("n12.edge", ch(2))])).unwrap()), vec![0, 1, 2, 3, 4, 5]);
    // Start 1, stride 2, offset −1 (wrap): pattern[1,3,5,7→1,9→3,11→5] − 1.
    assert_eq!(
        subs(
            &run(&d, "paint_color", &set(&[("n12.start", int(1)), ("n12.stride", int(2)), ("n12.offset", int(-1))]))
                .unwrap()
        ),
        vec![0, 2, 1, 0, 2, 1]
    );
}

#[test]
fn off_by_default_and_pitch_modes_stay_unchanged() {
    let d = doc_subs(&[rec(0, 10, 60, 100), rec(480, 10, 72, 100)], 4);
    let plain = run(&d, "paint_color", &values("paint_color", &[])).unwrap();
    let with = run(&d, "paint_color", &values("paint_color", &[("n12.pattern", list(&[3, 2]))])).unwrap();
    assert_eq!(plain, with, "n12 off: its settings change nothing");
}
