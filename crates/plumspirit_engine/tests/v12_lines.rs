//! v1.2 V12-LINES-MULTI (owner DOCX item 15; contract §029): the Line generator's Multi-Lines (c26: a list of
//! independent lines, each with a signed subchannel offset) and its four features — per-line time offset (c27),
//! per-line repetition (c28), per-line velocity and gate (c29), bridges / morphs between consecutive lines (c30). With
//! c26 off the generator draws exactly what it drew before.

mod v12_support;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

fn lines(set: &[(&str, ParamValue)]) -> plumspirit_engine::transform::ParamSet {
    let mut all = vec![("gen.low", int(60)), ("gen.high", int(72)), ("gen.length", int(1200))];
    all.extend(set.iter().cloned());
    values("gen.lines", &all)
}

fn d4() -> plumspirit_engine::model::PlumDocument {
    doc_subs(&[], 4)
}

fn x_lines() -> Vec<(&'static str, ParamValue)> {
    vec![
        ("c26_multi_lines", on()),
        ("c26_multi_lines.lines", list(&[0, 0, 1000, 1000, 0, 1000, 1000, 0])),
        ("c26_multi_lines.subs", list(&[0, 0])),
    ]
}

#[test]
fn each_feature_alone_applies_to_the_generators_own_line() {
    let d = d4();
    let plain = run(&d, "gen.lines", &lines(&[])).unwrap();
    assert!(!plain.is_empty());
    // c27: shifted by its first offset (240).
    let r = run(&d, "gen.lines", &lines(&[("c27_line_phase", on())])).unwrap();
    let shifted: Notes = plain.iter().map(|n| (n.0 + 240, n.1, n.2, n.3, n.4, n.5)).collect();
    assert_eq!(r, shifted);
    // c28: drawn twice, 480 apart.
    let r = run(&d, "gen.lines", &lines(&[("c28_line_repeat", on())])).unwrap();
    assert_eq!(r.len(), 2 * plain.len());
    // c29: 80 % velocity.
    let r = run(&d, "gen.lines", &lines(&[("c29_line_envelope", on())])).unwrap();
    assert!(r.iter().all(|n| n.3 == 80));
    // c30: a single line gets a bridge back to its own start.
    let r = run(&d, "gen.lines", &lines(&[("c30_line_bridges", on())])).unwrap();
    assert!(r.len() > plain.len());
}

#[test]
fn two_authored_lines_draw_a_cross() {
    let d = d4();
    let single = run(&d, "gen.lines", &lines(&[])).unwrap();
    let r = run(&d, "gen.lines", &lines(&x_lines())).unwrap();
    assert_eq!(r.len(), 2 * single.len(), "the rising line and the falling one");
    let first: Vec<u8> = r.iter().filter(|n| n.0 == 0).map(|n| n.2).collect();
    assert!(first.contains(&60) && first.contains(&72), "both lines start at tick 0: {first:?}");
}

#[test]
fn each_line_has_its_own_signed_subchannel_offset() {
    let d = d4();
    let mut s = x_lines();
    s[2] = ("c26_multi_lines.subs", list(&[0, 2]));
    let r = run(&d, "gen.lines", &lines(&s)).unwrap();
    let mut by_sub = std::collections::BTreeMap::new();
    for n in &r {
        *by_sub.entry(n.4).or_insert(0) += 1;
    }
    assert_eq!(by_sub.len(), 2, "{by_sub:?}");
    assert_eq!(by_sub.values().copied().collect::<Vec<_>>()[0], by_sub.values().copied().collect::<Vec<_>>()[1]);
}

#[test]
fn per_line_time_offset_shifts_one_line() {
    let d = d4();
    let mut s = x_lines();
    s.push(("c27_line_phase", on()));
    s.push(("c27_line_phase.ticks", list(&[0, 240])));
    let r = run(&d, "gen.lines", &lines(&s)).unwrap();
    let starts: Vec<u64> = r.iter().filter(|n| n.2 == 72).map(|n| n.0).collect();
    // The rising line reaches 72 at its end; the falling one starts there, 240 later.
    assert!(starts.contains(&240), "{starts:?}");
}

#[test]
fn per_line_repetition_draws_copies_later() {
    let d = d4();
    let mut s = x_lines();
    s.push(("c28_line_repeat", on()));
    s.push(("c28_line_repeat.count", list(&[2, 1])));
    s.push(("c28_line_repeat.every", list(&[2400])));
    let base = run(&d, "gen.lines", &lines(&x_lines())).unwrap();
    let r = run(&d, "gen.lines", &lines(&s)).unwrap();
    assert_eq!(r.len(), base.len() * 3 / 2, "the first line twice, the second once");
    assert!(r.iter().any(|n| n.0 >= 2400));
}

#[test]
fn per_line_velocity_and_gate() {
    let d = d4();
    let mut s = x_lines();
    s.push(("c29_line_envelope", on()));
    s.push(("c29_line_envelope.vel", list(&[100, 50])));
    s.push(("c29_line_envelope.gate", list(&[100, 50])));
    let r = run(&d, "gen.lines", &lines(&s)).unwrap();
    let vels: std::collections::BTreeSet<u8> = r.iter().map(|n| n.3).collect();
    assert_eq!(vels.into_iter().collect::<Vec<_>>(), vec![50, 100]);
    let base = run(&d, "gen.lines", &lines(&x_lines())).unwrap();
    let total = |v: &Notes| v.iter().map(|n| n.1).sum::<u64>();
    assert!(total(&r) < total(&base), "the second line's gates are halved");
}

#[test]
fn bridges_and_morphs_connect_consecutive_lines() {
    let d = d4();
    let base = run(&d, "gen.lines", &lines(&x_lines())).unwrap();
    let mut s = x_lines();
    s.push(("c30_line_bridges", on()));
    let r = run(&d, "gen.lines", &lines(&s)).unwrap();
    // The bridge runs from the rising line's end (1200, 72) back to the
    // falling line's start (0, 72): one more note row at 72.
    assert!(r.len() > base.len());
    assert!(r.iter().filter(|n| n.2 == 72).count() > base.iter().filter(|n| n.2 == 72).count());
    s.push(("c30_line_bridges.mode", ch(1)));
    s.push(("c30_line_bridges.steps", int(1)));
    let m = run(&d, "gen.lines", &lines(&s)).unwrap();
    // The in-between line of a rising and a falling line is flat at the middle.
    assert!(m.iter().filter(|n| n.2 == 66).count() > base.iter().filter(|n| n.2 == 66).count());
}

#[test]
fn too_many_drawn_lines_are_refused_with_a_sentence() {
    let d = d4();
    let mut s = x_lines();
    s.push(("c28_line_repeat", on()));
    s.push(("c28_line_repeat.count", list(&[256])));
    s.push(("c30_line_bridges", on()));
    s.push(("c30_line_bridges.mode", ch(1)));
    s.push(("c30_line_bridges.steps", int(64)));
    let many: Vec<i64> = (0..256).flat_map(|i| [0, i * 3, 1000, 1000 - i * 3]).collect();
    s[1] = ("c26_multi_lines.lines", list(&many));
    let e = run(&d, "gen.lines", &lines(&s)).unwrap_err();
    assert!(e.contains("Multi-Lines would draw more than"), "{e}");
}

/// v1.4 parity S22 (Spiderweb's Add Between for open lines): the in-between
/// lines' spacing, Subchannels in turn and end-to-start pairing.
#[test]
fn in_between_lines_take_spacing_subchannels_and_reversed_pairing() {
    let d = d4();
    let mut s = x_lines();
    s.push(("c30_line_bridges", on()));
    s.push(("c30_line_bridges.mode", ch(1)));
    s.push(("c30_line_bridges.steps", int(3)));
    let plain = run(&d, "gen.lines", &lines(&s)).unwrap();
    let mut c = s.clone();
    c.push(("c30_line_bridges.colors", int(3)));
    let colored = run(&d, "gen.lines", &lines(&c)).unwrap();
    let subs = |v: &Notes| v.iter().map(|n| n.4).collect::<std::collections::BTreeSet<u32>>();
    assert_eq!(subs(&plain).len(), 1);
    assert_eq!(subs(&colored).len(), 3);
    let mut sp = s.clone();
    sp.push(("c30_line_bridges.spacing", ParamValue::Float(80.0)));
    assert_ne!(run(&d, "gen.lines", &lines(&sp)).unwrap(), plain);
    // A rising and a falling line paired end to start: the in-between lines
    // stay rising-falling copies (no flat middle line at 66 from the morph).
    let mut r = s.clone();
    r.push(("c30_line_bridges.reverse", on()));
    let rev = run(&d, "gen.lines", &lines(&r)).unwrap();
    assert_ne!(rev, plain);
}

/// v1.4 parity S22 (Spiderweb 1.8.3 `between.py` keys and velocity steps): a key line between the first and the last is
/// a Multi-Lines line of its own — the in-between lines change from the first toward the key, then from the key toward
/// the last; their velocities blend from line to line (c29). A rising line (velocity 100 %), a flat key line at the
/// middle (50 %) and a falling line (100 %), one in-between line each way: the in-betweens sit halfway (keys between
/// the middle and the ends) at 75 %.
#[test]
fn key_lines_and_velocities_step_between_lines() {
    let d = d4();
    let mut s = vec![
        ("c26_multi_lines", on()),
        ("c26_multi_lines.lines", list(&[0, 0, 1000, 1000, 0, 500, 1000, 500, 0, 1000, 1000, 0])),
        ("c26_multi_lines.subs", list(&[0, 0, 0])),
        ("c29_line_envelope", on()),
        ("c29_line_envelope.vel", list(&[100, 50, 100])),
        ("c29_line_envelope.gate", list(&[100, 100, 100])),
    ];
    let base = run(&d, "gen.lines", &lines(&s)).unwrap();
    s.push(("c30_line_bridges", on()));
    s.push(("c30_line_bridges.mode", ch(1)));
    s.push(("c30_line_bridges.steps", int(1)));
    let m = run(&d, "gen.lines", &lines(&s)).unwrap();
    let vels = |v: &Notes| v.iter().map(|n| n.3).collect::<std::collections::BTreeSet<u8>>();
    // (the authored lines at 100 % and 50 % of the default velocity; the two in-between lines at the halfway 75 %)
    let (b, got) = (vels(&base), vels(&m));
    assert_eq!(b.len(), 2, "{b:?}");
    assert_eq!(got.len(), 3, "{got:?}");
    let mid = *got.iter().find(|v| !b.contains(v)).unwrap();
    let (lo, hi) = (*b.iter().next().unwrap(), *b.iter().last().unwrap());
    assert!(mid > lo && mid < hi, "{lo} {mid} {hi}");
    assert!((i32::from(mid) - (i32::from(lo) + i32::from(hi)) / 2).abs() <= 1, "{lo} {mid} {hi}");
}

/// v1.4 P51 parity S22 (Spiderweb 1.8.3 `between.Steps` push): a push on the first line moves the in-between line as a
/// whole by h10(t) × the push × the reach (the lines' extent × 4): the flat middle line between a rising and a falling
/// line (t = 0.5, h10 = 0.125) pushed 100 % up moves half the box up, from key 66 to the top key 72.
#[test]
fn a_push_bends_the_in_between_lines() {
    let d = d4();
    let mut s = x_lines();
    s.push(("c30_line_bridges", on()));
    s.push(("c30_line_bridges.mode", ch(1)));
    s.push(("c30_line_bridges.steps", int(1)));
    let plain = run(&d, "gen.lines", &lines(&s)).unwrap();
    let mut p = s.clone();
    p.push(("c30_line_bridges.push", list(&[0, 100, 0, 0])));
    let pushed = run(&d, "gen.lines", &lines(&p)).unwrap();
    let on_key = |v: &Notes, k: u8| v.iter().filter(|n| n.2 == k).count();
    assert!(on_key(&plain, 66) > on_key(&pushed, 66), "the middle line left key 66");
    assert!(on_key(&pushed, 72) > on_key(&plain, 72), "it went to the top key");
    // (no push: exactly as before)
    let mut z = s.clone();
    z.push(("c30_line_bridges.push", list(&[0, 0, 0, 0])));
    assert_eq!(run(&d, "gen.lines", &lines(&z)).unwrap(), plain);
}

/// v1.4 P52 (Spiderweb `between.Steps._bends`, Smooth through keys): with a middle line that turns the morph's way (low
/// → high → low), Smooth bends the in-between lines through it without a corner — they change — while with only two
/// lines there is no key and Smooth changes nothing.
#[test]
fn smooth_through_the_middle_lines() {
    let d = d4();
    let three = [
        ("c26_multi_lines", on()),
        ("c26_multi_lines.lines", list(&[0, 0, 1000, 0, 0, 1000, 1000, 1000, 0, 0, 1000, 500])),
        ("c26_multi_lines.subs", list(&[0, 0, 0])),
        ("c30_line_bridges", on()),
        ("c30_line_bridges.mode", ch(1)),
        ("c30_line_bridges.steps", int(3)),
    ];
    let plain = run(&d, "gen.lines", &lines(&three)).unwrap();
    let mut s = three.to_vec();
    s.push(("c30_line_bridges.smooth", on()));
    assert_ne!(run(&d, "gen.lines", &lines(&s)).unwrap(), plain);
    let mut two = x_lines();
    two.push(("c30_line_bridges", on()));
    two.push(("c30_line_bridges.mode", ch(1)));
    let base = run(&d, "gen.lines", &lines(&two)).unwrap();
    two.push(("c30_line_bridges.smooth", on()));
    assert_eq!(run(&d, "gen.lines", &lines(&two)).unwrap(), base);
}
