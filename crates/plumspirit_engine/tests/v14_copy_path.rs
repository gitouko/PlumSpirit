//! v1.4 parity S23 (contract §014): Duplicate's n13 "Spiderweb copy along a path" — Spiderweb 1.8.3's
//! `notes/copypath.py` through the real tool pipeline. Each case is the upstream rule worked by hand at PPQ 960.

mod v12_support;
use plumspirit_engine::model::NoteRecord;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "duplicate";

/// (start, end, key, Subchannel), sorted.
fn go(notes: &[NoteRecord], set: &[(&str, ParamValue)]) -> Vec<(u64, u64, u8, u32)> {
    let mut all = vec![("n13", ParamValue::Bool(true))];
    all.extend(set.iter().cloned());
    let mut v: Vec<_> =
        run(&doc(notes), ID, &values(ID, &all)).unwrap().into_iter().map(|x| (x.0, x.0 + x.1, x.2, x.4)).collect();
    v.sort_unstable();
    v
}

fn f(v: f64) -> ParamValue {
    ParamValue::Float(v)
}

fn i(v: i64) -> ParamValue {
    ParamValue::Int(v)
}

#[test]
fn the_function_is_listed_with_the_others() {
    let def = definition::find(ID).unwrap();
    assert!(def.functions.iter().any(|f| f.name == "Spiderweb copy along a path"));
}

/// A one-beat note, B = (4 beats, 4 keys), one copy every beat: the corner slides from A to B (the copies move 3 beats
/// in time — the box is a beat wide — and 4 keys), so copies at beats 0 … 3, keys + 0, 1⅓, 2⅔, 4 rounded.
#[test]
fn one_copy_every_beat_slides_the_corner_up_to_b() {
    let n = vec![rec(0, 960, 60, 100)];
    let got = go(
        &n,
        &[("n13.b.beats", f(4.0)), ("n13.b.keys", i(4)), ("n13.every", f(1.0)), ("n13.half", ParamValue::Bool(false))],
    );
    let at: Vec<(u64, u8)> = got.iter().map(|x| (x.0, x.2)).collect();
    assert_eq!(at, vec![(0, 60), (960, 61), (1920, 63), (2880, 64)]);
}

/// Number of copies 5 with Subchannels One each (step 2): copy k on Subchannel 2k; Keep inside up to key 62.
#[test]
fn number_of_copies_with_a_subchannel_each_kept_inside() {
    let n = vec![rec(0, 960, 60, 100)];
    let got = go(
        &n,
        &[
            ("n13.b.beats", f(4.0)),
            ("n13.b.keys", i(4)),
            ("n13.mode", ParamValue::Choice(1)),
            ("n13.count", i(5)),
            ("n13.half", ParamValue::Bool(false)),
            ("n13.colors", ParamValue::Choice(3)),
            ("n13.step", i(2)),
            ("n13.inside", ParamValue::Bool(true)),
            ("n13.high", i(62)),
        ],
    );
    assert_eq!(got, vec![(0, 960, 60, 0), (720, 1680, 61, 2), (1440, 2400, 62, 4)]);
}

/// Up to B, down to C with Flip each: the copies going down are upside down within the notes' box.
#[test]
fn copies_going_down_are_flipped() {
    let n = vec![rec(0, 960, 60, 100), rec(0, 480, 61, 100)];
    let got = go(
        &n,
        &[
            ("n13.points", i(2)),
            ("n13.b.beats", f(2.0)),
            ("n13.b.keys", i(4)),
            ("n13.c.beats", f(4.0)),
            ("n13.c.keys", i(0)),
            ("n13.every", f(1.0)),
            ("n13.half", ParamValue::Bool(false)),
            ("n13.flip", ParamValue::Choice(1)),
        ],
    );
    let v: Vec<(u64, u64, u8)> = got.iter().map(|x| (x.0, x.1, x.2)).collect();
    assert_eq!(
        v,
        vec![
            (0, 480, 61),
            (0, 960, 60),
            (960, 1440, 64),
            (960, 1920, 63),
            (1920, 2400, 63),
            (1920, 2880, 64),
            (2880, 3360, 60),
            (2880, 3840, 61),
        ]
    );
}

/// v1.4 P44 (Spiderweb 1.8.3 `apply_path`, the notes turned / stretched as for a shape that can't be drawn again): a
/// 2-beat note on key 60, two copies to B = (4 beats, 0 keys). Turn 0 → 90 degrees at 1 beat per key: the last copy
/// (moved 2 beats) turns round its own middle (tick 2,880) into one-beat notes on keys 59 and 60 (2,400 … 3,360). Size
/// 100 → 200 %: the last copy grows round its corner (its right edge) and covers the note.
#[test]
fn copies_turn_and_grow_along_the_path() {
    let base = [
        ("n13.b.beats", f(4.0)),
        ("n13.b.keys", i(0)),
        ("n13.mode", ParamValue::Choice(1)),
        ("n13.count", i(2)),
        ("n13.k", f(1.0)),
    ];
    let n = [rec(0, 1920, 60, 100)];
    let mut turn = base.to_vec();
    turn.push(("n13.turn.last", f(90.0)));
    let v: Vec<(u64, u64, u8)> = go(&n, &turn).iter().map(|x| (x.0, x.1, x.2)).collect();
    assert_eq!(v, vec![(0, 1920, 60), (2400, 3360, 59), (2400, 3360, 60)]);
    let mut grow = base.to_vec();
    grow.push(("n13.size.last", f(200.0)));
    let v: Vec<(u64, u64, u8)> = go(&n, &grow).iter().map(|x| (x.0, x.1, x.2)).collect();
    assert_eq!(v, vec![(0, 3840, 59), (0, 3840, 60)]);
}

/// v1.4 P44: a bent stretch (a curve through its middle point moved 4 keys up) lifts the copies between A and B; Speed
/// Custom with a straight curve places them as Even.
#[test]
fn bent_stretches_and_a_custom_speed() {
    let base =
        [("n13.b.beats", f(4.0)), ("n13.b.keys", i(0)), ("n13.every", f(1.0)), ("n13.half", ParamValue::Bool(false))];
    let n = [rec(0, 960, 60, 100)];
    let flat = go(&n, &base);
    assert!(flat.iter().all(|x| x.2 == 60), "{flat:?}");
    let mut bent = base.to_vec();
    bent.push(("n13.b.bend.keys", f(4.0)));
    let up = go(&n, &bent);
    assert_eq!(up.len(), flat.len());
    assert!(up.iter().any(|x| x.2 > 61), "{up:?}");
    assert_eq!(up.first().map(|x| x.2), Some(60));
    let mut custom = base.to_vec();
    custom.push(("n13.speed", ParamValue::Choice(3)));
    assert_eq!(go(&n, &custom), flat);
}
