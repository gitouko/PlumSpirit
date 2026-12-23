//! v1.2 contract §021: Text MIDI Art (`gen.text`). The base (stroked letters fitted into the box), each function's own
//! rule, determinism, the shared four and sentences for bad input. The shared generator invariants are in
//! `v09_generators.rs`.

mod v12_support;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use std::collections::BTreeSet;
use v12_support::*;

const ID: &str = "gen.text";
/// 1/64 grid: 60 ticks.
const S: u64 = 60;

fn base_set() -> Vec<(&'static str, ParamValue)> {
    vec![("gen.length", int(15_360)), ("gen.step", ch(6))]
}

fn go_r(set: &[(&str, ParamValue)]) -> Result<Notes, String> {
    let mut all = base_set();
    all.extend(set.iter().cloned());
    run(&doc(&[]), ID, &values(ID, &all))
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    go_r(set).unwrap()
}

/// The grid cells the notes cover (step, key).
fn cells(n: &Notes) -> BTreeSet<(u64, u8)> {
    n.iter().flat_map(|x| (x.0 / S..(x.0 + x.1).div_ceil(S)).map(move |c| (c, x.2))).collect()
}

fn no_overlaps(r: &Notes) -> bool {
    let mut v = r.clone();
    v.sort_by_key(|n| (n.2, n.4, n.0));
    v.windows(2).all(|w| (w[0].2, w[0].4) != (w[1].2, w[1].4) || w[1].0 >= w[0].0 + w[0].1)
}

#[test]
fn the_base_draws_the_letters_in_the_box() {
    let b = go(&[]);
    assert!(b.len() > 30, "{}", b.len());
    assert!(b.iter().all(|n| (48..=84).contains(&n.2) && n.0 + n.1 <= 15_360));
    assert_eq!(b, go(&[]));
    assert!(no_overlaps(&b));
    // Fitted: the letters use most of the box's height.
    let keys: BTreeSet<u8> = b.iter().map(|n| n.2).collect();
    assert!(keys.len() >= 30, "{keys:?}");
    // H: two posts and a bar (rows at the bar's height are one long run).
    let h = go(&[("text.text", text("H")), ("text.pen", fl(0.6))]);
    let mid = h.iter().map(|n| n.2).max().unwrap() / 2 + h.iter().map(|n| n.2).min().unwrap() / 2;
    let row: Vec<_> = h.iter().filter(|n| n.2 == mid).collect();
    assert_eq!(row.len(), 1, "{h:?}");
    let top: Vec<_> = h.iter().filter(|n| n.2 == h.iter().map(|n| n.2).max().unwrap()).collect();
    assert_eq!(top.len(), 2, "{h:?}");
    // Shared four.
    let def = definition::find(ID).unwrap();
    assert_eq!(def.functions.iter().filter(|f| !f.mandatory).count(), 21);
    assert_eq!(def.functions.iter().filter(|f| f.mandatory).count(), 4);
    assert_ne!(go(&[("m.pitch", on())]), b);
}

#[test]
fn raster_modes() {
    let b = cells(&go(&[]));
    let filled = cells(&go(&[("c02_filled", on())]));
    assert!(b.is_subset(&filled) && filled.len() > b.len());
    let edge = cells(&go(&[("c01_outline", on())]));
    assert!(edge.is_subset(&b) && edge.len() < b.len());
    let solid_edge = cells(&go(&[("c01_outline", on()), ("c02_filled", on())]));
    assert!(solid_edge.is_subset(&filled));
    let skel = cells(&go(&[("c03_skeleton", on())]));
    assert!(!skel.is_empty() && skel.len() < b.len());
    let both = cells(&go(&[("c03_skeleton", on()), ("c02_filled", on())]));
    assert!(filled.is_subset(&both));
    let bold = cells(&go(&[("c04_bold", on())]));
    assert!(b.is_subset(&bold) && bold.len() > b.len());
    // Mosaic: a subset, deterministic for the seed.
    let m = cells(&go(&[("c18_mosaic", on())]));
    assert!(m.is_subset(&b) && m.len() < b.len());
    assert_ne!(m, cells(&go(&[("c18_mosaic", on()), ("gen.seed", int(77))])));
}

#[test]
fn decorations_layout_and_shapes() {
    let fixed = [("text.fit", ch(2)), ("text.rows", int(12)), ("text.text", text("ABC"))];
    let b = go(&fixed);
    let mut set = fixed.to_vec();
    set.push(("c06_under_over", on()));
    let u = go(&set);
    // The underline: one long run on the lowest key.
    let low = u.iter().map(|n| n.2).min().unwrap();
    let longest = u.iter().filter(|n| n.2 == low).map(|n| n.1).max().unwrap();
    let span = b.iter().map(|n| n.0 + n.1).max().unwrap() - b.iter().map(|n| n.0).min().unwrap();
    assert!(longest * 10 >= span * 9, "{longest} {span}");
    // Two lines: the second below the first.
    let two = go(&[("text.text", text("AB\\nCD")), ("text.fit", ch(2)), ("text.rows", int(12))]);
    let one = go(&[("text.text", text("AB")), ("text.fit", ch(2)), ("text.rows", int(12))]);
    let rows = |n: &Notes| n.iter().map(|x| x.2).max().unwrap() - n.iter().map(|x| x.2).min().unwrap();
    assert!(rows(&two) > rows(&one) + 10);
    // Every function alone: valid, deterministic, different from the base.
    let base = go(&[]);
    for (id, _, _) in plumspirit_engine::transform::generator::text::FUNCTIONS {
        let mut s = vec![(*id, on())];
        if *id == "c09_words" || *id == "c10_lines" {
            s.push(("text.text", text("Plum Spirit\\nis here")));
        }
        let r = go(&s);
        assert!(!r.is_empty(), "{id}");
        assert_eq!(r, go(&s), "{id}");
        assert!(no_overlaps(&r), "{id}");
        // c20 needs Subchannels (copies_palette_and_gate).
        if s.len() == 1 && *id != "c20_palette" {
            assert_ne!(r, base, "{id}");
        }
    }
    // All together.
    let all: Vec<(&str, ParamValue)> = plumspirit_engine::transform::generator::text::FUNCTIONS
        .iter()
        .filter(|f| f.0 != "c12_arc")
        .map(|f| (f.0, on()))
        .collect();
    assert!(no_overlaps(&go(&all)));
}

#[test]
fn copies_palette_and_gate() {
    let d = doc_subs(&[], 4);
    let mut ps = values(ID, &base_set());
    ps.set("c17_layers", on());
    let r = run(&d, ID, &ps).unwrap();
    let subs: BTreeSet<u32> = r.iter().map(|n| n.4).collect();
    let vels: BTreeSet<u8> = r.iter().map(|n| n.3).collect();
    assert!(subs.len() == 3 && vels.len() == 3, "{subs:?} {vels:?}");
    let mut ps = values(ID, &base_set());
    ps.set("c20_palette", on());
    let r = run(&d, ID, &ps).unwrap();
    let subs: BTreeSet<u32> = r.iter().map(|n| n.4).collect();
    assert_eq!(subs.len(), 3);
    // c19: thin strokes get shorter notes.
    let g = go(&[("c19_gate_width", on()), ("text.pen", fl(2.0))]);
    let b = go(&[("text.pen", fl(2.0))]);
    assert_eq!(g.len(), b.len());
    assert!(g.iter().zip(&b).any(|(x, y)| x.1 < y.1));
}

#[test]
fn sentences_for_bad_input() {
    let e = go_r(&[("c11_path", on()), ("c11_path.shape", ch(2)), ("c11_path.formula", text("3*"))]).unwrap_err();
    assert!(e.contains("y(x)"), "{e}");
    let e = go_r(&[("c11_path", on()), ("c11_path.shape", ch(2)), ("c11_path.formula", text("1/(x-x)"))]).unwrap_err();
    assert!(e.contains("y(x)"), "{e}");
    let r = go(&[("c11_path", on()), ("c11_path.shape", ch(2))]);
    assert!(!r.is_empty());
    // Unknown characters draw a box; empty text draws nothing.
    assert!(!go(&[("text.text", text("☃"))]).is_empty());
    assert!(go(&[("text.text", text(""))]).is_empty());
}

/// The letters' columns: (first step, last step, lowest key, highest key) of each run of occupied steps, in time order.
fn letters(n: &Notes) -> Vec<(u64, u64, u8, u8)> {
    let c = cells(n);
    let steps: BTreeSet<u64> = c.iter().map(|x| x.0).collect();
    let mut out: Vec<(u64, u64, u8, u8)> = Vec::new();
    for s in steps {
        let keys: Vec<u8> = c.iter().filter(|x| x.0 == s).map(|x| x.1).collect();
        let (lo, hi) = (*keys.iter().min().unwrap(), *keys.iter().max().unwrap());
        match out.last_mut() {
            Some(l) if l.1 + 1 == s => {
                l.1 = s;
                l.2 = l.2.min(lo);
                l.3 = l.3.max(hi);
            }
            _ => out.push((s, s, lo, hi)),
        }
    }
    out
}

/// V12-GRAPH-07: the per-letter curves run over the letters from the first (u = 0) to the last (u = 1): growing spacing
/// widens the later gaps, rising scaling makes the later letters taller.
#[test]
fn per_letter_curves_run_from_the_first_letter_to_the_last() {
    let word = [("text.text", text("IIIII")), ("text.pen", fl(0.6))];
    let plain = letters(&go(&word));
    assert_eq!(plain.len(), 5, "{plain:?}");
    let mut set = word.to_vec();
    set.extend([("c08_tracking", on()), ("c08_tracking.from", fl(0.0)), ("c08_tracking.to", fl(20.0))]);
    let spaced = letters(&go(&set));
    assert_eq!(spaced.len(), 5, "{spaced:?}");
    let gaps: Vec<u64> = spaced.windows(2).map(|w| w[1].0 - w[0].1).collect();
    assert!(gaps[0] < gaps[3], "{gaps:?}");
    let mut set = word.to_vec();
    set.extend([
        ("c14_scale", on()),
        ("c14_scale.from", fl(40.0)),
        ("c14_scale.to", fl(160.0)),
        ("c14_scale.shape", ch(0)),
    ]);
    let scaled = letters(&go(&set));
    assert_eq!(scaled.len(), 5, "{scaled:?}");
    let h = |l: &(u64, u64, u8, u8)| l.3 - l.2;
    assert!(h(&scaled[0]) < h(&scaled[4]), "{scaled:?}");
}
