//! v1.4 parity S21 (contract §014): Claw Machine's n12 "Spiderweb claw rules" — Spiderweb 1.8.3's `notes/claw.py`
//! through the real tool pipeline, each case the upstream rule worked by hand at PPQ 960.

mod v12_support;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "claw";

fn go(notes: &[plumspirit_engine::model::NoteRecord], set: &[(&str, ParamValue)]) -> Vec<(u64, u64, u8, u8)> {
    let mut all = vec![("n12", ParamValue::Bool(true))];
    all.extend(set.iter().cloned());
    let mut v: Vec<_> =
        run(&doc(notes), ID, &values(ID, &all)).unwrap().into_iter().map(|x| (x.0, x.0 + x.1, x.2, x.3)).collect();
    v.sort_unstable_by_key(|x| (x.0, x.2, x.1));
    v
}

fn int(v: i64) -> ParamValue {
    ParamValue::Int(v)
}

fn on() -> ParamValue {
    ParamValue::Bool(true)
}

fn spans(v: &[(u64, u64, u8, u8)]) -> Vec<(u64, u64, u8)> {
    v.iter().map(|x| (x.0, x.1, x.2)).collect()
}

#[test]
fn the_function_is_listed_last() {
    let def = definition::find(ID).unwrap();
    let own: Vec<_> = def.functions.iter().filter(|f| !f.mandatory).collect();
    assert!(own.iter().any(|f| f.name == "Spiderweb claw rules"));
}

#[test]
fn a_trashed_slice_goes_and_the_gap_closes() {
    let n = vec![
        rec(0, 240, 60, 100),
        rec(240, 240, 62, 100),
        rec(480, 240, 64, 100),
        rec(960, 240, 65, 100),
        rec(120, 480, 70, 100),
    ];
    // Period 1 beat (960 ticks), slice 2 of 4 (240 … 480) thrown away.
    let set = [("n12.trash.k", int(2)), ("n12.trash.n", int(4))];
    assert_eq!(spans(&go(&n, &set)), vec![(0, 240, 60), (120, 360, 70), (240, 480, 64), (720, 960, 65)]);
    // Stretched back to the first length (1200 / 960).
    let mut st = set.to_vec();
    st.push(("n12.stretch", on()));
    assert_eq!(spans(&go(&n, &st)), vec![(0, 300, 60), (150, 450, 70), (300, 600, 64), (900, 1200, 65)]);
    // A typed period (any length) and slice count: 1.5 beats in 3 slices.
    let typed = go(
        &[rec(0, 480, 60, 100), rec(480, 480, 62, 100), rec(960, 480, 64, 100)],
        &[("n12.period", ParamValue::Float(1.5)), ("n12.trash.k", int(2)), ("n12.trash.n", int(3))],
    );
    assert_eq!(spans(&typed), vec![(0, 480, 60), (480, 960, 64)]);
}

#[test]
fn the_time_bend_and_stacked_notes() {
    // dist 100: a = ln 50; halfway → (1 − 50^−½) / (1 − 1/50) of the period.
    let n = vec![rec(0, 480, 60, 100), rec(480, 480, 62, 100)];
    let b = go(&n, &[("n12.trash", ParamValue::Bool(false)), ("n12.dist", ParamValue::Float(100.0))]);
    let mid = ((1.0 - 50f64.powf(-0.5)) / (1.0 - 1.0 / 50.0) * 960.0).round() as u64;
    assert_eq!(mid, 841);
    assert_eq!(spans(&b), vec![(0, mid, 60), (mid, 960, 62)]);
    // Notes on one key and tick: only the longest stays.
    let s = go(
        &[rec(0, 100, 60, 90), rec(0, 200, 60, 80), rec(0, 50, 61, 70)],
        &[("n12.trash.k", int(4)), ("n12.trash.n", int(4))],
    );
    assert_eq!(s, vec![(0, 200, 60, 80), (0, 50, 61, 70)]);
}

#[test]
fn counting_modes_random_and_shorten() {
    let n = vec![rec(0, 240, 60, 100), rec(0, 240, 63, 100), rec(480, 240, 61, 100), rec(960, 240, 62, 100)];
    // Every few notes: time order, low to high in a chord; keep 1, skip 1.
    let notes = go(&n, &[("n12.mode", int(1))]);
    assert_eq!(spans(&notes), vec![(0, 240, 60), (480, 720, 61)]);
    // Every few keys: counted up from the lowest key (60, 62 kept).
    let keys = go(&n, &[("n12.mode", int(2))]);
    assert_eq!(spans(&keys), vec![(0, 240, 60), (960, 1200, 62)]);
    // Every few chords: chords at 0 and 960 kept.
    let chords = go(&n, &[("n12.mode", int(3))]);
    assert_eq!(spans(&chords), vec![(0, 240, 60), (0, 240, 63), (960, 1200, 62)]);
    // Shorten: the notes picked to go stay, 25 % long.
    let short = go(&n, &[("n12.mode", int(1)), ("n12.shorten", on())]);
    assert_eq!(spans(&short), vec![(0, 240, 60), (0, 60, 63), (480, 720, 61), (960, 1020, 62)]);
    // Random: none at 0 %, the same pick every time, all at 100 %.
    assert!(go(&n, &[("n12.mode", int(4)), ("n12.pct", ParamValue::Float(0.0))]).is_empty());
    let r = [("n12.mode", int(4)), ("n12.seed", int(7))];
    assert_eq!(go(&n, &r), go(&n, &r));
    assert_eq!(go(&n, &[("n12.mode", int(4)), ("n12.pct", ParamValue::Float(100.0))]).len(), 4);
}
