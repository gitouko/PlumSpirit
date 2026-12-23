//! v1.2 contract §026: 3D Box / Shape — independent mathematical tests: identity rotation, projection, camera clipping,
//! shape geometry, mirrored dimensions, zero size, occlusion.

mod v12_support;
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use std::collections::BTreeMap;
use v12_support::*;

const ID: &str = "gen.box3d";

/// The box: 64 steps of 1/16 (240 ticks), keys 48 – 84.
fn go_r(set: &[(&str, ParamValue)]) -> Result<Notes, String> {
    let mut all = vec![("gen.length", int(15_360)), ("gen.step", ch(4))];
    all.extend(set.iter().cloned());
    run(&doc(&[]), ID, &values(ID, &all))
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    go_r(set).unwrap()
}

/// Notes per key.
fn per_key(r: &Notes) -> BTreeMap<u8, usize> {
    let mut m = BTreeMap::new();
    for n in r {
        *m.entry(n.2).or_insert(0) += 1;
    }
    m
}

fn flat() -> Vec<(&'static str, ParamValue)> {
    vec![("yaw", fl(0.0)), ("pitch", fl(0.0)), ("roll", fl(0.0)), ("camera", ch(0)), ("occlusion", ch(0))]
}

#[test]
fn identity_rotation_shows_the_front_square() {
    let r = go(&flat());
    let k = per_key(&r);
    // Stretched to the box: the top and bottom keys are one long note, the keys between hold the two side edges.
    assert_eq!(*k.keys().next().unwrap(), 48);
    assert_eq!(*k.keys().last().unwrap(), 84);
    assert_eq!(k[&48], 1);
    assert_eq!(k[&84], 1);
    assert!(k.range(49..84).all(|(_, &c)| c == 2), "{k:?}");
    assert_eq!(r.iter().find(|n| n.2 == 48).unwrap().1, 15_360);
    // Mirrored width: the same picture.
    let mut m = flat();
    m.push(("w", fl(-100.0)));
    assert_eq!(go(&m), r);
    // Only the four shared functions.
    let def = definition::find(ID).unwrap();
    assert_eq!(def.functions.iter().filter(|f| !f.mandatory).count(), 0);
    assert_eq!(def.functions.iter().filter(|f| f.mandatory).count(), 4);
}

#[test]
fn perspective_projection_and_clipping() {
    // Perspective: the back square is smaller, so middle keys hold four
    // edges (outer and inner) and the corners' diagonals.
    let mut s = flat();
    s.retain(|(k, _)| *k != "camera");
    s.push(("camera", ch(1)));
    let r = go(&s);
    let k = per_key(&r);
    assert!(k.values().any(|&c| c >= 4), "{k:?}");
    // A camera inside a deep box: the part behind it is cut, nothing fails.
    s.push(("dist", fl(0.6)));
    s.push(("d", fl(400.0)));
    let r = go(&s);
    assert!(!r.is_empty());
}

#[test]
fn shapes_sampling_and_occlusion() {
    // Surfaces of the front square: every cell filled.
    let mut s = flat();
    s.push(("sampling", ch(1)));
    let r = go(&s);
    assert!(per_key(&r).values().all(|&c| c == 1));
    assert_eq!(r.len(), 37);
    // Zero depth: still the same square.
    s.push(("d", fl(0.0)));
    assert_eq!(go(&s).len(), 37);
    // Hidden edges: the depth buffer hides some edges of a turned box.
    let all = go(&[("occlusion", ch(0))]);
    let hidden = go(&[("occlusion", ch(2))]);
    let cells = |r: &Notes| r.iter().map(|n| n.1 / 240).sum::<u64>();
    assert!(cells(&hidden) < cells(&all), "{} {}", cells(&hidden), cells(&all));
    // Every shape and sampling runs.
    for shape in 0..6 {
        for sampling in 0..5 {
            let r = go(&[("shape", ch(shape)), ("sampling", ch(sampling))]);
            assert!(!r.is_empty(), "{shape} {sampling}");
        }
    }
    // A custom outline needs three points.
    let e = go_r(&[("shape", ch(5)), ("outline", list(&[0, 0, 100, 100]))]).unwrap_err();
    assert!(e.contains("three points") && e.ends_with('.'), "{e}");
    // Depth bands spread Subchannels.
    let d = doc_subs(&[], 4);
    let mut ps = values(ID, &[("subs", ch(1)), ("sampling", ch(1))]);
    ps.set("gen.length", int(15_360));
    let r = run(&d, ID, &ps).unwrap();
    assert!(r.iter().map(|n| n.4).collect::<std::collections::BTreeSet<_>>().len() >= 2);
}
