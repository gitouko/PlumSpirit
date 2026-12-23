//! v1.4 parity S01 (contract §012): Lines' Wide Pen (c32, Spiderweb 1.8.3's `pen.py`) — the line becomes a ribbon:
//! every key the band around it covers gets one note for as long as the band covers it.

mod v12_support;
use plumspirit_engine::transform::param::ParamValue;
use std::collections::BTreeMap;
use v12_support::*;

const ID: &str = "gen.lines";

/// Per key: (first start, last end, notes).
fn go(set: &[(&str, ParamValue)]) -> BTreeMap<u8, (u64, u64, usize)> {
    let mut base = vec![
        ("gen.low", ParamValue::Int(50)),
        ("gen.high", ParamValue::Int(70)),
        ("c02_exact_start_end_anchors", ParamValue::Bool(true)),
        ("c02_exact_start_end_anchors.start_pitch", ParamValue::Int(60)),
        ("c02_exact_start_end_anchors.end_pitch", ParamValue::Int(60)),
        ("c32_wide_pen", ParamValue::Bool(true)),
        ("gen.step", ParamValue::Int(11)),
        ("gen.step_ticks", ParamValue::Int(1)),
    ];
    base.extend(set.iter().cloned());
    let v = run(&doc_subs(&[], 8), ID, &values(ID, &base)).unwrap();
    let mut out: BTreeMap<u8, (u64, u64, usize)> = BTreeMap::new();
    for n in v {
        let e = out.entry(n.2).or_insert((u64::MAX, 0, 0));
        e.0 = e.0.min(n.0);
        e.1 = e.1.max(n.0 + n.1);
        e.2 += 1;
    }
    out
}

/// A level line on key 60 with Thickness 3: keys 59, 60 and 61, one note each (a ribbon, not stacked copies); flat
/// ends: all three the line's length; round ends: the outer keys shorter than the middle one.
#[test]
fn a_level_line_three_keys_wide() {
    let flat = go(&[("c32_wide_pen.ends", ParamValue::Int(1))]);
    assert_eq!(flat.keys().copied().collect::<Vec<_>>(), [59, 60, 61]);
    assert!(flat.values().all(|v| v.2 == 1), "{flat:?}");
    let spans: Vec<(u64, u64)> = flat.values().map(|v| (v.0, v.1)).collect();
    assert!(spans.windows(2).all(|w| w[0] == w[1]), "{spans:?}");
    let round = go(&[]);
    assert_eq!(round.keys().copied().collect::<Vec<_>>(), [59, 60, 61]);
    let len = |k: u8| round[&k].1 - round[&k].0;
    assert!(len(59) < len(60) && len(61) < len(60), "{round:?}");
    // Thicker: 5 keys.
    let wide = go(&[("c32_wide_pen.thick", ParamValue::Float(5.0))]);
    assert_eq!(wide.keys().copied().collect::<Vec<_>>(), [58, 59, 60, 61, 62]);
}

/// A taper thins the ribbon at both ends: the outer keys start later and end sooner than with no taper.
#[test]
fn a_taper_thins_the_ends() {
    let set = [("c32_wide_pen.thick", ParamValue::Float(5.0)), ("c32_wide_pen.ends", ParamValue::Int(1))];
    let plain = go(&set);
    let mut t = set.to_vec();
    t.push(("c32_wide_pen.taper", ParamValue::Float(50.0)));
    let tapered = go(&t);
    assert!(tapered[&62].0 > plain[&62].0 && tapered[&62].1 < plain[&62].1);
}
