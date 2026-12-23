//! v1.4 parity S24: Recolor (`recolor`) — Spiderweb's Recolour on the notes: Shuffle, Scatter and Clumps change only
//! the Subchannel colors; keys, starts and lengths stay; the same seed gives the same colors.

mod v12_support;
use plumspirit_engine::model::{PlumDocument, SubchannelId};
use plumspirit_engine::transform::param::ParamValue;
use std::collections::BTreeSet;
use v12_support::*;

const ID: &str = "recolor";

/// Keys 60 – 71, 32 notes of 60 ticks each from 0 to 1,920; the first half on Subchannel 0, the second on 1.
fn grid() -> PlumDocument {
    let mut v = Vec::new();
    for k in 60..72u8 {
        for i in 0..32u64 {
            let mut r = rec(i * 60, 60, k, 100);
            r.sub = SubchannelId(u32::from(i >= 16));
            v.push(r);
        }
    }
    doc_subs(&v, 4)
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    let mut v = run(&grid(), ID, &values(ID, set)).unwrap();
    v.sort_unstable();
    v
}

fn on() -> ParamValue {
    ParamValue::Bool(true)
}

/// (start, length, key) of every note: what Recolor must never change.
fn places(v: &Notes) -> Vec<(u64, u64, u8)> {
    let mut p: Vec<_> = v.iter().map(|n| (n.0, n.1, n.2)).collect();
    p.sort_unstable();
    p
}

#[test]
fn shuffle_mixes_the_colors_the_notes_already_have_and_keeps_their_places() {
    // Amount 0: the colors as they were.
    let base = go(&[("amount", ParamValue::Float(0.0))]);
    let v = go(&[("n01", on()), ("amount", ParamValue::Float(100.0))]);
    assert_eq!(places(&v), places(&base));
    let subs: BTreeSet<u32> = v.iter().map(|n| n.4).collect();
    assert_eq!(subs, BTreeSet::from([0, 1]));
    // Both halves got some of the other color.
    let first_half_on_1 = v.iter().filter(|n| n.0 < 960 && n.4 == 1).count();
    let second_half_on_0 = v.iter().filter(|n| n.0 >= 960 && n.4 == 0).count();
    assert!(first_half_on_1 > 40 && second_half_on_0 > 40, "{first_half_on_1} {second_half_on_0}");
    // Amount 0 changes nothing; the same seed gives the same colors; another seed others.
    assert_eq!(go(&[("n01", on()), ("amount", ParamValue::Float(0.0))]), base);
    assert_eq!(go(&[("n01", on()), ("amount", ParamValue::Float(100.0))]), v);
    assert_ne!(go(&[("n01", on()), ("amount", ParamValue::Float(100.0)), ("seed", ParamValue::Int(9))]), v);
    // Colors 4: two new Subchannels join; shares 0,0,1,1 keep the old ones out.
    let w = go(&[
        ("n01", on()),
        ("amount", ParamValue::Float(100.0)),
        ("colors", ParamValue::Int(4)),
        ("shares", ParamValue::List(vec![0, 0, 1, 1])),
    ]);
    let subs: BTreeSet<u32> = w.iter().map(|n| n.4).collect();
    assert_eq!(subs, BTreeSet::from([2, 3]));
}

#[test]
fn scatter_never_keeps_a_torn_note_on_its_own_color() {
    // Amount 0: the colors as they were.
    let base = go(&[("amount", ParamValue::Float(0.0))]);
    let v = go(&[("n02", on()), ("amount", ParamValue::Float(100.0))]);
    assert_eq!(places(&v), places(&base));
    // Amount 100 %: every note moved to the other color.
    for (a, b) in base.iter().zip(&v) {
        assert_ne!(a.4, b.4, "{a:?}");
    }
    let half = go(&[("n02", on()), ("amount", ParamValue::Float(50.0))]);
    let moved = base.iter().zip(&half).filter(|(a, b)| a.4 != b.4).count();
    assert!((120..=264).contains(&moved), "{moved} of 384");
}

#[test]
fn clumps_cut_the_box_into_bands_wedges_and_a_swirl() {
    // Amount 0: the colors as they were.
    let base = go(&[("amount", ParamValue::Float(0.0))]);
    // Bands upright (angle 0): in time order — the first half of the time on
    // the first color, the second on the other (smooth edges at Amount 0).
    let b = go(&[("n03", on()), ("amount", ParamValue::Float(0.0))]);
    assert_eq!(places(&b), places(&base));
    for n in &b {
        let want = u32::from(n.0 + 30 >= 960);
        assert_eq!(n.4, want, "{n:?}");
    }
    // Bands at 90°: by key — the low keys on one color, the high on the other.
    let k = go(&[("n03", on()), ("amount", ParamValue::Float(0.0)), ("n03.angle", ParamValue::Float(90.0))]);
    for n in &k {
        assert_eq!(n.4, u32::from(n.2 >= 66), "{n:?}");
    }
    // Wedges and a swirl use both colors; rough edges change the cut.
    for pat in [1u32, 2] {
        let w = go(&[("n03", on()), ("amount", ParamValue::Float(0.0)), ("n03.pattern", ParamValue::Choice(pat))]);
        assert_eq!(w.iter().map(|n| n.4).collect::<BTreeSet<_>>().len(), 2);
    }
    assert_ne!(go(&[("n03", on()), ("amount", ParamValue::Float(80.0))]), b);
}

#[test]
fn per_chord_dice_give_a_chord_one_color() {
    let v = go(&[("n01", on()), ("amount", ParamValue::Float(100.0)), ("by", ParamValue::Choice(1))]);
    // Every start's notes (one per key, all keys) share one color only when
    // they had one color before: here each start's notes had one color.
    let mut by_start: std::collections::BTreeMap<u64, BTreeSet<u32>> = Default::default();
    for n in &v {
        by_start.entry(n.0).or_default().insert(n.4);
    }
    assert!(by_start.values().all(|s| s.len() == 1), "{by_start:?}");
}

/// Stir (upstream `stir_from`): a half turn round the middle swaps the two halves' colors; a quarter turn makes the
/// colors run by key; Twist and Squeeze change the result; places never change.
#[test]
fn stir_turns_the_colors_round_the_center_point() {
    let base = go(&[("amount", ParamValue::Float(0.0))]);
    let half = go(&[("n04", on()), ("n04.turn", ParamValue::Float(180.0))]);
    assert_eq!(places(&half), places(&base));
    let swapped = base.iter().zip(&half).filter(|(a, b)| a.4 != b.4).count();
    assert!(swapped * 10 >= base.len() * 9, "{swapped} of {}", base.len());
    let quarter = go(&[("n04", on()), ("n04.turn", ParamValue::Float(90.0))]);
    // After a quarter turn the colors split by key, not by time.
    let low: BTreeSet<u32> = quarter.iter().filter(|n| n.2 <= 63).map(|n| n.4).collect();
    let high: BTreeSet<u32> = quarter.iter().filter(|n| n.2 >= 68).map(|n| n.4).collect();
    assert_eq!(low.len(), 1, "{low:?}");
    assert_eq!(high.len(), 1, "{high:?}");
    assert_ne!(low, high);
    assert_ne!(
        go(&[("n04", on()), ("n04.turn", ParamValue::Float(90.0)), ("n04.twist", ParamValue::Float(2.0))]),
        quarter
    );
    assert_ne!(
        go(&[
            ("n04", on()),
            ("n04.turn", ParamValue::Float(0.0)),
            ("n04.x", ParamValue::Int(20)),
            ("n04.squeeze", on())
        ]),
        base
    );
}

/// Stir's lens and bends (upstream `bulged`, `bent`): each changes the colors on its own; a two-slice kaleidoscope
/// across the middle mirrors the colors, so mirrored places (by key) match.
#[test]
fn stir_bulge_kaleidoscope_ripple_wring_and_polar_bend_the_colors() {
    let plain = go(&[("n04", on()), ("n04.turn", ParamValue::Float(0.0)), ("n04.x", ParamValue::Int(25))]);
    for (k, v) in [
        ("n04.bulge", ParamValue::Float(150.0)),
        ("n04.ripple", ParamValue::Float(20.0)),
        ("n04.wring", ParamValue::Float(1.0)),
        ("n04.polar", ParamValue::Float(100.0)),
    ] {
        // (Off center: a lens round the middle keeps the halves' line.)
        let got =
            go(&[("n04", on()), ("n04.turn", ParamValue::Float(0.0)), ("n04.x", ParamValue::Int(25)), (k, v.clone())]);
        assert_eq!(places(&got), places(&plain));
        assert_ne!(got, plain, "{k}");
    }
    // Kaleidoscope of 2 slices with its line upright (90°): the right half
    // (the second color) mirrored onto the left: every note on one color.
    let k = go(&[
        ("n04", on()),
        ("n04.turn", ParamValue::Float(0.0)),
        ("n04.kaleido", ParamValue::Int(2)),
        ("n04.kaleido_turn", ParamValue::Float(90.0)),
    ]);
    assert_eq!(k.iter().map(|n| n.4).collect::<BTreeSet<u32>>().len(), 1);
}

/// Colors past a track's own: applying creates the new Subchannels in the same Undo step (as the platform does for
/// every tool that routes to new Subchannels); Undo removes them again.
#[test]
fn new_colors_become_new_subchannels_in_one_undo_step() {
    use plumspirit_engine::history::History;
    use plumspirit_engine::transform::registry::BuildCtx;
    use plumspirit_engine::transform::run::{build_operation, collect_in};
    use plumspirit_engine::transform::{Ctx, Limits, TrackScope, run_kernel, tool};
    let mut v = Vec::new();
    for i in 0..32u64 {
        let mut r = rec(i * 60, 60, 60, 100);
        r.sub = SubchannelId(u32::from(i >= 16));
        v.push(r);
    }
    let mut d = doc_subs(&v, 2);
    let before = d.track(0).unwrap().subchannels().len();
    let ps = values(
        ID,
        &[
            ("n01", on()),
            ("amount", ParamValue::Float(100.0)),
            ("colors", ParamValue::Int(4)),
            ("shares", ParamValue::List(vec![0, 0, 1, 1])),
        ],
    );
    let t = tool(ID).unwrap();
    let sc = [TrackScope { index: 0, all: false, content: None }];
    let ctx = Ctx::simple(960);
    let src = collect_in(t, &d, &sc, &ps, 1 << 24, Some(&ctx)).unwrap();
    let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
    let k = t.kernel(&ps, &b).unwrap();
    let r = run_kernel(k.as_ref(), &src, t.boundary(&ps), &Limits::preview(Some(1 << 30)), None).unwrap();
    let op = build_operation(&mut d, &r, "Recolor").unwrap();
    let mut h = History::default();
    h.apply(&mut d, op).unwrap();
    let subs = d.track(0).unwrap().subchannels();
    assert!(subs.contains(SubchannelId(2)) && subs.contains(SubchannelId(3)));
    assert!(d.track(0).unwrap().notes.iter().all(|n| n.sub.0 >= 2));
    h.undo(&mut d).unwrap();
    assert_eq!(d.track(0).unwrap().subchannels().len(), before);
}

/// v1.4 P48 (upstream `stir_from` with a `reach`): a half turn only inside a circle half the box across (Hard edge) —
/// notes well outside it keep their colors, notes inside (off the middle line) take the mirrored note's.
#[test]
fn stir_only_inside_an_area_leaves_the_rest_alone() {
    let base = go(&[("amount", ParamValue::Float(0.0))]);
    let v = go(&[
        ("n04", on()),
        ("n04.turn", ParamValue::Float(180.0)),
        ("n04.reach", ParamValue::Float(50.0)),
        ("n04.hard", on()),
    ]);
    assert_eq!(places(&v), places(&base));
    let (mut kept, mut changed) = (0, 0);
    for (a, b) in base.iter().zip(&v) {
        let x = (a.0 as f64 + 30.0) / 1920.0;
        let y = (f64::from(a.2) - 60.0 + 0.5) / 12.0;
        let d = (x - 0.5).hypot(y - 0.5);
        if d > 0.27 {
            assert_eq!(a.4, b.4, "outside: {a:?}");
            kept += 1;
        }
        if d < 0.2 && (x - 0.5).abs() > 0.02 {
            assert_ne!(a.4, b.4, "inside: {a:?}");
            changed += 1;
        }
    }
    assert!(kept > 100 && changed > 10, "{kept} {changed}");
    // (a soft edge changes the result; so does a square area)
    assert_ne!(go(&[("n04", on()), ("n04.turn", ParamValue::Float(180.0)), ("n04.reach", ParamValue::Float(50.0))]), v);
}
