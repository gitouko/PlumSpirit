//! v1.4 parity S08 (contract §012): Custom Shape's Nested Fill (c26, Spiderweb's Nested fill, Scaling) — the inside cut
//! into steps, each a smaller copy inside the one before, each step on a Subchannel of its own; the steps cover exactly
//! the shape's inside; Skip leaves every other step empty; the outline stays.

mod v12_support;
use plumspirit_engine::transform::param::ParamValue;
use std::collections::{BTreeMap, BTreeSet};
use v12_support::*;

const ID: &str = "gen.custom";

fn go(set: &[(&str, ParamValue)]) -> Notes {
    let mut v = run(&doc_subs(&[], 8), ID, &values(ID, set)).unwrap();
    v.sort_unstable();
    v
}

fn on() -> ParamValue {
    ParamValue::Bool(true)
}

/// Every (tick, key) cell the notes cover.
fn cells(n: &Notes) -> BTreeSet<(u64, u8)> {
    n.iter().flat_map(|x| (x.0..x.0 + x.1).map(move |t| (t, x.2))).collect()
}

fn square() -> Vec<(&'static str, ParamValue)> {
    vec![
        ("c01_arbitrary_vertex_placement", on()),
        ("c01_arbitrary_vertex_placement.points", ParamValue::List(vec![0, 0, 1000, 0, 1000, 1000, 0, 1000])),
    ]
}

#[test]
fn the_steps_fill_the_inside_on_their_own_subchannels() {
    let mut filled = square();
    filled.push(("c08_filled_generation", on()));
    let whole = go(&filled);
    let mut nested = square();
    nested.extend([
        ("c26_nested_fill", on()),
        ("c26_nested_fill.steps", ParamValue::Int(3)),
        ("c26_nested_fill.colors", ParamValue::Int(3)),
        ("c26_nested_fill.last", ParamValue::Float(30.0)),
    ]);
    let steps = go(&nested);
    // The same cells as the filled square (outline + inside)…
    assert_eq!(cells(&steps), cells(&whole));
    // …the inside on three Subchannels, ring by ring.
    let subs: BTreeSet<u32> = steps.iter().map(|x| x.4).collect();
    assert_eq!(subs, BTreeSet::from([0, 1, 2]));
    // The middle of the box is in the last (smallest) step.
    let mid = steps.iter().filter(|x| x.4 == 2).map(|x| x.2).collect::<BTreeSet<_>>();
    let keys = steps.iter().map(|x| x.2).collect::<BTreeSet<_>>();
    let (lo, hi) = (*keys.first().unwrap(), *keys.last().unwrap());
    assert!(mid.iter().all(|k| *k > lo && *k < hi));
}

#[test]
fn skip_leaves_every_other_step_empty_and_turn_keeps_the_shape() {
    let mut a = square();
    a.extend([("c26_nested_fill", on()), ("c26_nested_fill.steps", ParamValue::Int(4))]);
    let all = go(&a);
    let mut b = a.clone();
    b.push(("c26_nested_fill.skip", on()));
    let skipped = go(&b);
    assert!(cells(&skipped).len() < cells(&all).len());
    assert!(cells(&skipped).is_subset(&cells(&all)));
    // Turned copies are cut where they reach past the shape.
    let mut c = a.clone();
    c.push(("c26_nested_fill.turn", ParamValue::Float(30.0)));
    let turned = go(&c);
    // The turned steps' slanted borders are rasterized per step: a few
    // border cells may round to the neighbour; the area stays the square.
    let (t, a) = (cells(&turned), cells(&all));
    let off = t.symmetric_difference(&a).count();
    assert!(off * 100 <= a.len(), "{off} of {} cells differ", a.len());
    let per_sub: BTreeMap<u32, usize> = turned.iter().fold(BTreeMap::new(), |mut m, x| {
        *m.entry(x.4).or_default() += 1;
        m
    });
    assert_eq!(per_sub.len(), 2, "two Subchannels in turn");
}

#[test]
fn each_mirrored_instance_nests_on_its_own() {
    let mut a = square();
    a.extend([
        ("c26_nested_fill", on()),
        ("c26_nested_fill.colors", ParamValue::Int(3)),
        ("c17_mirror_symmetry", on()),
    ]);
    let v = go(&a);
    let subs: BTreeSet<u32> = v.iter().map(|x| x.4).collect();
    assert_eq!(subs, BTreeSet::from([0, 1, 2]));
}

fn framed() -> Vec<(&'static str, ParamValue)> {
    vec![
        ("c25_save_load_custom_shape_presets", on()),
        (
            "c25_save_load_custom_shape_presets.library",
            ParamValue::Text("Framed: 0,0 1000,0 1000,1000 0,1000 | 400,400 600,400 600,600 400,600".into()),
        ),
        ("c25_save_load_custom_shape_presets.name", ParamValue::Text("Framed".into())),
    ]
}

/// v1.4 parity S10: Ripples (c27) — rings out from the inner square to the
/// frame, each on its own Subchannel; the inner square itself plain.
#[test]
fn ripples_grow_from_the_inner_shape_to_the_frame() {
    let mut a = framed();
    a.extend([
        ("c27_ripples", on()),
        ("c27_ripples.rings", ParamValue::Int(3)),
        ("c27_ripples.colors", ParamValue::Int(3)),
    ]);
    let v = go(&a);
    let subs: BTreeSet<u32> = v.iter().map(|x| x.4).collect();
    assert_eq!(subs, BTreeSet::from([0, 1, 2]));
    // With the inside Empty the rings fill the frame exactly as the filled
    // frame does (even–odd: the inner square is a hole there too).
    let mut e = a.clone();
    e.push(("c27_ripples.inside", ParamValue::Int(1)));
    let empty = cells(&go(&e));
    let mut filled = framed();
    filled.push(("c08_filled_generation", on()));
    let w = cells(&go(&filled));
    let off = empty.symmetric_difference(&w).count();
    assert!(off * 100 <= w.len(), "{off} of {} cells differ", w.len());
    // Plain: the inner square filled too.
    assert!(cells(&v).len() > empty.len());
    // Without an inner shape the rings grow from the outline's center and fill it.
    let mut plain = square();
    plain.extend([("c27_ripples", on()), ("c27_ripples.rings", ParamValue::Int(4))]);
    let rings = go(&plain);
    assert_eq!(rings.iter().map(|x| x.4).collect::<BTreeSet<u32>>(), BTreeSet::from([0, 1]));
    let mut full = square();
    full.push(("c08_filled_generation", on()));
    let (rc, fc) = (cells(&rings), cells(&go(&full)));
    let off = rc.symmetric_difference(&fc).count();
    assert!(off * 50 <= fc.len(), "{off} of {} cells differ", fc.len());
}

/// v1.4 parity S22 (Spiderweb's Add Between): the morph's in-between shapes
/// each on a Subchannel in turn, spaced by the spacing curve.
#[test]
fn morph_shapes_take_subchannels_in_turn_and_follow_the_spacing() {
    let mut a = square();
    a.extend([
        ("c24_shape_a_b_morph", on()),
        ("c24_shape_a_b_morph.amount", ParamValue::Float(100.0)),
        ("c24_shape_a_b_morph.steps", ParamValue::Int(5)),
    ]);
    let plain = go(&a);
    assert_eq!(plain.iter().map(|x| x.4).collect::<BTreeSet<u32>>(), BTreeSet::from([0]));
    let mut c = a.clone();
    c.push(("c24_shape_a_b_morph.colors", ParamValue::Int(3)));
    let colored = go(&c);
    assert_eq!(colored.iter().map(|x| x.4).collect::<BTreeSet<u32>>(), BTreeSet::from([0, 1, 2]));
    // Within the same cells (each outline drawn on its own Subchannel; where
    // two cross on one key the shared overlap handling trims the earlier).
    let (x, y) = (cells(&colored), cells(&plain));
    assert!(x.is_subset(&y));
    assert!(x.len() * 10 >= y.len() * 8, "{} of {}", x.len(), y.len());
    let mut near = a.clone();
    near.push(("c24_shape_a_b_morph.spacing", ParamValue::Float(100.0)));
    let mut far = a.clone();
    far.push(("c24_shape_a_b_morph.spacing", ParamValue::Float(-100.0)));
    assert_ne!(cells(&go(&near)), cells(&go(&far)));
}

/// v1.4 parity S08: Nested Fill's Even band — the inside shrunk inward step by step, every step equally thick all
/// round: the steps cover the filled shape, no cell lies on two steps, the deepest step sits in the middle and each
/// step's cells lie nearer the middle than the one before's.
#[test]
fn even_band_steps_shrink_the_inside_equally_all_round() {
    let mut filled = square();
    filled.push(("c08_filled_generation", on()));
    let whole = cells(&go(&filled));
    let mut a = square();
    a.extend([
        ("c26_nested_fill", on()),
        ("c26_nested_fill.way", ParamValue::Int(1)),
        ("c26_nested_fill.steps", ParamValue::Int(4)),
        ("c26_nested_fill.colors", ParamValue::Int(4)),
        ("c26_nested_fill.last", ParamValue::Float(25.0)),
    ]);
    let v = go(&a);
    let subs: BTreeSet<u32> = v.iter().map(|x| x.4).collect();
    assert_eq!(subs, BTreeSet::from([0, 1, 2, 3]));
    let got = cells(&v);
    let off = got.symmetric_difference(&whole).count();
    assert!(off * 50 <= whole.len(), "{off} of {} cells differ", whole.len());
    // Per step: its cells and their bounding box.
    let mut by: BTreeMap<u32, BTreeSet<(u64, u8)>> = BTreeMap::new();
    for x in &v {
        by.entry(x.4).or_default().extend(cells(&vec![*x]));
    }
    // The inside steps (1–3) do not overlap.
    for i in 1..4u32 {
        for j in i + 1..4u32 {
            let both = by[&i].intersection(&by[&j]).count();
            assert!(both * 100 <= by[&j].len(), "steps {i} and {j} share {both} cells");
        }
    }
    let bbox = |s: &BTreeSet<(u64, u8)>| {
        s.iter().fold((u64::MAX, 0, u8::MAX, 0), |b, c| (b.0.min(c.0), b.1.max(c.0), b.2.min(c.1), b.3.max(c.1)))
    };
    let (t0, t1, k0, k1) = bbox(&whole);
    let mut prev = (t0, t1, k0, k1);
    for i in 1..4u32 {
        let b = bbox(&by[&i]);
        assert!(b.0 >= prev.0 && b.1 <= prev.1 && b.2 >= prev.2 && b.3 <= prev.3, "{b:?} in {prev:?}");
        prev = b;
    }
    // The deepest step is in the middle, shrunk by the same number of cells
    // from the left and the right, from the top and the bottom (±1).
    let d = bbox(&by[&3]);
    let (l, r) = (d.0 - t0, t1 - d.1);
    let (lo, hi) = (d.2 - k0, k1 - d.3);
    assert!(l.abs_diff(r) <= 2 && lo.abs_diff(hi) <= 1, "{l} {r} {lo} {hi}");
}
