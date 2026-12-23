//! v1.4 parity S35 / S36: Hz Bass Generator (`gen.hz_bass`) on the ported Spiderweb Hz bass engine — the tone's
//! repeats, whole-tick gates, tones from selected notes with slides, and the synth's effects. The shared generator
//! invariants are in `v09_generators.rs`.

mod v12_support;
use plumspirit_engine::spiderweb::hzbass::{hz_gate, hz_of};
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use std::collections::{BTreeMap, BTreeSet};
use v12_support::*;

const ID: &str = "gen.hz_bass";

/// One beat (960 ticks at 120 BPM: half a second), keys 40 – 44.
fn set() -> Vec<(&'static str, ParamValue)> {
    vec![("gen.length", int(960)), ("gen.low", int(40)), ("gen.high", int(44))]
}

fn go_r(extra: &[(&str, ParamValue)]) -> Result<Notes, String> {
    let mut s = set();
    s.extend(extra.iter().cloned());
    run(&doc(&[]), ID, &values(ID, &s))
}

fn go(extra: &[(&str, ParamValue)]) -> Notes {
    go_r(extra).unwrap()
}

/// Each key's note starts.
fn starts(n: &Notes) -> BTreeMap<u8, Vec<u64>> {
    let mut m: BTreeMap<u8, Vec<u64>> = BTreeMap::new();
    for x in n {
        m.entry(x.2).or_default().push(x.0);
    }
    for v in m.values_mut() {
        v.sort_unstable();
    }
    m
}

#[test]
fn the_base_repeats_every_key_at_the_tone() {
    let b = go(&[]);
    let def = definition::find(ID).unwrap();
    assert_eq!(def.functions.iter().filter(|f| !f.mandatory).count(), 20);
    assert_eq!(def.functions.iter().filter(|f| f.mandatory).count(), 4);
    let s = starts(&b);
    assert_eq!(s.keys().copied().collect::<Vec<_>>(), vec![40, 41, 42, 43, 44]);
    // A1 (55 Hz) at 120 BPM: one wave = 120 / (60 × 55) beats; note n starts
    // at round(n × gate) on one grid from tick 0, every key in step.
    let gate = hz_gate(33.0, 0.0, 120.0) * 960.0;
    assert!((hz_of(33.0, 0.0) - 55.0).abs() < 1e-9);
    let first = &s[&40];
    assert!(s.values().all(|v| v == first));
    let waves = 960.0 / gate;
    assert!((first.len() as f64 - waves).abs() <= 1.0, "{} vs {waves}", first.len());
    for (n, &t) in first.iter().enumerate() {
        let want = (n as f64 * gate).round();
        assert!((t as f64 - want).abs() <= 1.0, "note {n}: {t} vs {want}");
    }
    assert_eq!(b, go(&[]));
    // A higher tone repeats faster; the shape outlines change which keys sound where.
    let hi = go(&[("hz.key", int(45))]);
    assert!(starts(&hi)[&40].len() > first.len() * 3 / 2);
    let el = go(&[("hz.shape", ch(1))]);
    assert!(el.len() < b.len());
    // Whole-tick gates: every repeat the same whole number of ticks apart.
    let w = go(&[("c01_whole_tick_gates", on())]);
    let ws = &starts(&w)[&40];
    let d: BTreeSet<u64> = ws.windows(2).map(|p| p[1] - p[0]).collect();
    assert_eq!(d.len(), 1, "{d:?}");
    // Tuned for 60 BPM in a 120 BPM song: waves half as many beats long.
    let t = go(&[("hz.bpm", fl(60.0))]);
    assert!(starts(&t)[&40].len() > first.len() * 3 / 2);
}

#[test]
fn selected_notes_are_tones_and_slide_into_each_other() {
    // Two tones a quarter beat apart, the second a fourth higher.
    let d = doc(&[rec(0, 480, 33, 100), rec(600, 480, 38, 100)]);
    let s = |extra: &[(&str, ParamValue)]| {
        let mut v = vec![("gen.place", ch(2)), ("c03_tones_from_notes", on())];
        v.extend(extra.iter().cloned());
        run(&d, ID, &values(ID, &v)).unwrap()
    };
    let plain = s(&[]);
    assert!(!plain.is_empty());
    // Nothing sounds in the gap between the tones.
    assert!(plain.iter().all(|n| n.0 < 480 || n.0 >= 600), "a note in the gap");
    // The second tone repeats faster.
    let k = *plain.iter().map(|n| n.2).collect::<BTreeSet<u8>>().first().unwrap();
    let row: Vec<u64> = starts(&plain)[&k].clone();
    let early = row.iter().filter(|&&t| t < 480).count();
    let late = row.iter().filter(|&&t| t >= 600).count();
    assert!(late > early, "{early} {late}");
    // A slide glides out of the first tone and into the second (the gap
    // stays silent, as in Spiderweb): other repeats around the gap.
    let slid = s(&[("c04_slides", on())]);
    assert_ne!(slid, plain);
    assert!(slid.iter().all(|n| n.0 < 480 || n.0 >= 600));
    let near = |v: &Notes| -> Vec<u64> {
        let mut x: Vec<u64> = v.iter().filter(|n| n.2 == k && n.0 >= 360 && n.0 < 720).map(|n| n.0).collect();
        x.sort_unstable();
        x
    };
    assert_ne!(near(&slid), near(&plain));
    // Without selected notes nothing is made.
    let none = run(&doc(&[]), ID, &values(ID, &[("c03_tones_from_notes", on())])).unwrap();
    assert!(none.is_empty());
}

#[test]
fn the_synth_effects_change_timbre_loudness_and_hits() {
    let b = go(&[]);
    let first = starts(&b)[&40].clone();
    // Slant: the keys start their repeats one after another.
    let sl = go(&[("c05_slant", on()), ("c05_slant.from", fl(60.0)), ("c05_slant.to", fl(60.0))]);
    let s = starts(&sl);
    assert_ne!(s[&40], s[&44]);
    // Volume fading to 30 %: later repeats softer.
    let v = go(&[("c11_volume", on())]);
    let at = |t: u64| v.iter().filter(|n| n.0 / 240 == t / 240).map(|n| n.3).max().unwrap();
    assert!(at(0) > at(900), "{} {}", at(0), at(900));
    // A waveform: several hits a wave (more notes).
    let w = go(&[("c16_sine", on())]);
    assert!(w.len() > b.len() * 2, "{} {}", w.len(), b.len());
    // A repeating vibrato (an LFO) differs from a held one.
    let vib = [("c09_vibrato", on()), ("c09_vibrato.from", fl(0.0)), ("c09_vibrato.to", fl(100.0))];
    let held = go(&vib);
    let mut l = vib.to_vec();
    l.push(("c09_vibrato.repeat", fl(0.25)));
    let lfo = go(&l);
    assert_ne!(held, lfo);
    // The repeating effects' strength 0 → 100 % over the box: a weaker start than the plain LFO.
    l.push(("hz.lfo_from", fl(0.0)));
    let st = go(&l);
    assert_ne!(st, lfo);
    assert_eq!(starts(&st)[&40][..3], first[..3]);
}

#[test]
fn a_tone_with_too_many_repeats_is_refused_with_a_sentence() {
    let e = go_r(&[
        ("gen.length", int(960 * 4 * 2_000)),
        ("gen.low", int(0)),
        ("gen.high", int(127)),
        ("hz.key", int(120)),
    ])
    .unwrap_err();
    assert!(e.contains("notes") && e.ends_with('.'), "{e}");
}

/// c04 alone slides the box's tone to another key half-way; c20 adds a
/// parallel tone (a chord: more repeats on the same keys).
#[test]
fn a_lone_slide_and_a_parallel_tone() {
    let b = go(&[]);
    let first = starts(&b)[&40].clone();
    let sl = go(&[("c04_slides", on())]);
    let row = &starts(&sl)[&40];
    // The first half as before, faster repeats (key 45) after the middle.
    assert_eq!(row[..5], first[..5]);
    let late = |r: &[u64]| r.iter().filter(|&&t| t >= 600).count();
    assert!(late(row) > late(&first) * 3 / 2, "{} {}", late(row), late(&first));
    let p = go(&[("c20_parallel", on())]);
    assert!(p.len() > b.len() * 3 / 2, "{} {}", p.len(), b.len());
    assert_eq!(p.iter().map(|n| n.2).collect::<BTreeSet<u8>>(), b.iter().map(|n| n.2).collect::<BTreeSet<u8>>());
}
