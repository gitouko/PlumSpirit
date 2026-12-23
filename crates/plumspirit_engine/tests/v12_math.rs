//! v1.2 contract §015: Math Functions — Generator (`gen.math`). The base waveform, each of the 21 functions with an
//! exact or structural oracle, the shared four (explicit for this generator, D-016), determinism and sentences for bad
//! formulas. The shared generator invariants (box, grid, preflight, presets, each function alone changes the base) are
//! in `v09_generators.rs`, which covers every generator.

mod v12_support;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "gen.math";

/// The box: ticks 0 – 3,840 at 1/16 (240: 16 steps), keys 48 – 84 (37).
fn math(set: &[(&str, ParamValue)]) -> plumspirit_engine::transform::ParamSet {
    values(ID, set)
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    run(&doc(&[]), ID, &math(set)).unwrap()
}

fn inside(n: &Notes) -> bool {
    n.iter().all(|x| (48..=84).contains(&x.2) && x.0 + x.1 <= 3840 + 240 && x.1 > 0)
}

#[test]
fn the_base_waveform_and_the_shared_four() {
    let base = go(&[]);
    assert!(base.len() > 16, "{}", base.len());
    assert!(inside(&base));
    // The waveform reaches both ends of the box.
    let (lo, hi) = (base.iter().map(|n| n.2).min().unwrap(), base.iter().map(|n| n.2).max().unwrap());
    assert!(lo <= 52 && hi >= 80, "{lo} {hi}");
    // 21 own functions and the shared four (D-016).
    let def = definition::find(ID).unwrap();
    assert_eq!(def.functions.iter().filter(|f| !f.mandatory).count(), 21);
    assert_eq!(def.functions.iter().filter(|f| f.mandatory).count(), 4);
    assert!(definition::eligible(ID, def.family));
    // The Pitch Offset Driver works on the generated notes.
    let shifted = go(&[("m.pitch", on())]);
    assert_ne!(shifted, base);
    // Remove Overlaps keeps a valid result.
    let r = go(&[("m.ovl", on()), ("c02_waveform", on()), ("c01_cartesian", on())]);
    assert!(!r.is_empty());
}

#[test]
fn waveform_inverse_and_recurrence_have_exact_notes() {
    // c02: one note per step at the middle key (48 + round(0.5 × 36) = 66).
    let r = go(&[("c02_waveform", on()), ("c02_waveform.f", text("0.5"))]);
    assert_eq!(r.len(), 16);
    assert!(r.iter().all(|n| n.2 == 66 && n.1 == 240));
    assert_eq!(r.iter().map(|n| n.0).collect::<Vec<_>>(), (0..16).map(|k| k * 240).collect::<Vec<_>>());
    // A value outside 0 – 1 leaves its step empty.
    let r = go(&[("c02_waveform", on()), ("c02_waveform.f", text("if(t < 0.5, 0.5, 2)"))]);
    assert_eq!(r.len(), 8);
    // c03: one note per key at time 0, two steps long.
    let r = go(&[("c03_inverse", on()), ("c03_inverse.g", text("0")), ("c03_inverse.len", int(2))]);
    assert_eq!(r.len(), 37);
    assert!(r.iter().all(|n| n.0 == 0 && n.1 == 480));
    // c07: a constant sequence, 4 notes of a quarter of the box each.
    let r = go(&[
        ("c07_recurrence", on()),
        ("c07_recurrence.g", text("x")),
        ("c07_recurrence.x0", fl(0.5)),
        ("c07_recurrence.n", int(4)),
    ]);
    assert_eq!(
        r.iter().map(|n| (n.0, n.1, n.2)).collect::<Vec<_>>(),
        vec![(0, 960, 66), (960, 960, 66), (1920, 960, 66), (2880, 960, 66)]
    );
    // A diverging sequence ends without refusing the run.
    let r = go(&[("c07_recurrence", on()), ("c07_recurrence.g", text("x*x*1e100")), ("c07_recurrence.x0", fl(10.0))]);
    assert!(!r.is_empty() && r.len() < 64);
}

#[test]
fn fields_lattice_region_automaton_and_fractal() {
    // c08: every other column on every key.
    let r = go(&[
        ("c08_lattice", on()),
        ("c08_lattice.a", int(1)),
        ("c08_lattice.b", int(0)),
        ("c08_lattice.m", int(2)),
        ("c08_lattice.r", int(0)),
    ]);
    assert_eq!(r.len(), 8 * 37);
    assert!(r.iter().all(|n| (n.0 / 240) % 2 == 0));
    // c06: the right half of every key, one note per key.
    let r = go(&[("c06_region", on()), ("c06_region.f", text("t")), ("c06_region.thr", fl(0.5))]);
    assert_eq!(r.len(), 37);
    assert!(r.iter().all(|n| n.0 == 1920 && n.1 == 1920));
    // c13: rule 0 from one cell: only the first generation sounds.
    let r = go(&[("c13_automaton", on()), ("c13_automaton.rule", int(0))]);
    assert_eq!(r.iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), vec![(0, 240)]);
    // Rule 90 from one cell: a Sierpinski triangle, symmetric about the start key.
    let r = go(&[("c13_automaton", on())]);
    let mid = r.iter().find(|n| n.0 == 0).unwrap().2;
    for n in &r {
        let mirror = 2 * i32::from(mid) - i32::from(n.2);
        if (48..=84).contains(&mirror) {
            assert!(r.iter().any(|m| i32::from(m.2) == mirror && m.0 <= n.0 && m.0 + m.1 > n.0), "{n:?}");
        }
    }
    // c12: Mandelbrot cells; one iteration with a threshold of two: none.
    assert!(!go(&[("c12_fractal", on())]).is_empty());
    assert!(go(&[("c12_fractal", on()), ("c12_fractal.iter", int(1)), ("c12_fractal.thr", int(2))]).is_empty());
}

#[test]
fn multi_output_sets_start_key_gate_velocity_and_subchannel() {
    let d = doc_subs(&[], 3);
    let r = run(
        &d,
        ID,
        &math(&[
            ("c21_multi_output", on()),
            ("c21_multi_output.n", int(4)),
            ("c21_multi_output.start", text("i/4")),
            ("c21_multi_output.key", text("0")),
            ("c21_multi_output.gate", text("2")),
            ("c21_multi_output.vel", text("10*(i+1)")),
            ("c21_multi_output.sub", text("i % 2")),
        ]),
    )
    .unwrap();
    assert_eq!(
        r.iter().map(|n| (n.0, n.1, n.2, n.3, n.4)).collect::<Vec<_>>(),
        vec![(0, 480, 48, 10, 0), (960, 480, 48, 20, 1), (1920, 480, 48, 30, 0), (2880, 480, 48, 40, 1)]
    );
}

#[test]
fn density_sampler_is_seeded_and_follows_its_weight() {
    let set = |seed: i64| {
        go(&[
            ("c15_density", on()),
            ("c15_density.w", text("if(t < 0.5, 1, 0)")),
            ("c15_density.n", int(50)),
            ("gen.seed", int(seed)),
        ])
    };
    let a = set(1);
    assert_eq!(a, set(1));
    assert_ne!(a, set(2));
    assert!(!a.is_empty() && a.iter().all(|n| n.0 < 1920), "{a:?}");
}

#[test]
fn cross_track_maps_the_selected_notes() {
    // Selected notes at the box's bottom and top; Y' = 1 − y swaps them.
    let d = doc(&[rec(0, 240, 48, 100), rec(1920, 240, 84, 100)]);
    let r = run(&d, ID, &math(&[("c20_cross_track", on()), ("gen.keep", ParamValue::Bool(false))])).unwrap();
    let got: Vec<(u64, u8)> = r.iter().map(|n| (n.0, n.2)).collect();
    assert_eq!(got, vec![(0, 84), (1920, 48)]);
    // No selection: the base waveform's points, mirrored.
    let r = go(&[("c20_cross_track", on())]);
    assert!(!r.is_empty() && inside(&r));
}

#[test]
fn curves_contours_and_calculus() {
    let base = go(&[]);
    for f in [
        "c01_cartesian", "c04_polar", "c05_contour", "c09_piecewise", "c10_superposition", "c11_modulation",
        "c14_attractor", "c16_calculus", "c17_streamlines", "c18_ribbon", "c19_tiling",
    ] {
        let r = go(&[(f, on())]);
        assert!(!r.is_empty(), "{f}");
        assert_ne!(r, base, "{f}");
        assert!(inside(&r), "{f}");
    }
    // c16: the integral of 1 rises across the box; the derivative of t is flat.
    let up = go(&[("c16_calculus", on()), ("c16_calculus.mode", ch(1)), ("c16_calculus.f", text("1"))]);
    assert_eq!(up.first().unwrap().2, 50, "{:?}", up.first());
    assert_eq!(up.last().unwrap().2, 82);
    let flat = go(&[("c16_calculus", on()), ("c16_calculus.f", text("t"))]);
    assert!(flat.iter().all(|n| n.2 == flat[0].2), "{flat:?}");
    // c05: the circle's contour is symmetric in time about the centre.
    let c = go(&[("c05_contour", on())]);
    let keys_at = |t: u64| -> Vec<u8> {
        let mut k: Vec<u8> = c.iter().filter(|n| n.0 <= t && t < n.0 + n.1).map(|n| n.2).collect();
        k.sort_unstable();
        k
    };
    assert_eq!(keys_at(960), keys_at(3840 - 960 - 240));
    // c18: a filled band, several keys at once.
    let band = go(&[("c18_ribbon", on())]);
    assert!(band.iter().filter(|n| n.0 <= 1920 && 1920 < n.0 + n.1).count() >= 3);
}

#[test]
fn a_bad_formula_is_refused_with_its_name() {
    let e = run(&doc(&[]), ID, &math(&[("math.f", text("sin(t"))])).unwrap_err();
    assert!(e.contains("Formula F(t)"), "{e}");
    let e = run(&doc(&[]), ID, &math(&[("c01_cartesian", on()), ("c01_cartesian.y", text("1/(t - t)"))])).unwrap_err();
    assert!(e.contains("Y(t)") && e.contains("Division by zero"), "{e}");
}
