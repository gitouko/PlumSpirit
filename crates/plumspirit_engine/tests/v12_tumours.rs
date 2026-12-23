//! v1.2 contract §020: Tumours V2 — Line / Curve Growth. The grown path is Spiderweb's (the port's `tumour_path`,
//! pinned); each function's own rule; determinism; the original line kept or replaced.

mod v12_support;
use plumspirit_engine::json::Value;
use plumspirit_engine::spiderweb::tumour::{clean_tumour, tumour_path};
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use std::collections::BTreeSet;
use v12_support::*;

const ID: &str = "tumours_v2";
const Q: u64 = 960;

/// One long note: 8 beats on key 60.
fn line() -> Vec<plumspirit_engine::model::NoteRecord> {
    vec![rec(0, 8 * Q, 60, 90)]
}

fn go_on(d: &plumspirit_engine::model::PlumDocument, set: &[(&str, ParamValue)]) -> Notes {
    run(d, ID, &values(ID, set)).unwrap()
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    go_on(&doc(&line()), set)
}

fn keys(n: &Notes) -> BTreeSet<u8> {
    n.iter().map(|x| x.2).collect()
}

fn valid(n: &Notes) -> bool {
    n.iter().all(|x| x.1 >= 1 && (1..=127).contains(&x.3))
}

#[test]
fn the_base_is_spiderwebs_growth() {
    let r = go(&[]);
    assert!(valid(&r) && !r.is_empty());
    // Triangles 4 keys high on alternating sides.
    let k = keys(&r);
    assert_eq!((*k.first().unwrap(), *k.last().unwrap()), (56, 64), "{k:?}");
    assert!(r.iter().all(|n| n.3 == 90));
    assert_eq!(r, go(&[]));
    // The same path as the port's.
    let mut tm = Value::obj();
    tm.set("on", Value::Bool(true));
    tm.set("shape", Value::Str("triangle".into()));
    tm.set("size", Value::Num(4.0));
    tm.set("length", Value::Num(0.5));
    tm.set("dist", Value::Num(0.5));
    tm.set("k", Value::Num(0.25));
    let tm = clean_tumour(Some(&tm)).unwrap();
    let path = tumour_path(&[[0.0, 60.0], [8.0, 60.0]], &tm);
    let apexes: BTreeSet<i64> = path.iter().map(|p| (p[1] + 0.5).floor() as i64).collect();
    let got: BTreeSet<i64> = k.iter().map(|&x| i64::from(x)).collect();
    // Every vertex is drawn, and the rows between them only.
    assert!(apexes.is_subset(&got));
    assert_eq!(apexes.first(), got.first());
    assert_eq!(apexes.last(), got.last());
    // Keep: the line is kept as it was.
    let kept = go(&[("keep", on())]);
    assert!(kept.contains(&(0, 8 * Q, 60, 90, 0, 0)));
    // 22 own functions (n22 since v1.4) and the shared four.
    let def = definition::find(ID).unwrap();
    assert_eq!(def.functions.iter().filter(|f| !f.mandatory).count(), 22);
    assert_eq!(def.functions.iter().filter(|f| f.mandatory).count(), 4);
}

#[test]
fn functions_follow_their_rules() {
    // n05 Left: every bump on one side (up: the line goes right).
    let left = go(&[("n05", on())]);
    assert!(keys(&left).iter().all(|&k| k >= 60), "{:?}", keys(&left));
    // n06 mirror: the other side.
    let right = go(&[("n05", on()), ("n06", on())]);
    assert!(keys(&right).iter().all(|&k| k <= 60), "{:?}", keys(&right));
    // n02 amplitude 150 %: 6 keys.
    let amp = go(&[("n02", on())]);
    assert_eq!(*keys(&amp).last().unwrap(), 66);
    // n12 size curve rising from 30 %: small bumps first.
    let sz = go(&[("n12", on())]);
    let early = sz.iter().filter(|n| n.0 < 2 * Q).map(|n| n.2).max().unwrap();
    let late = sz.iter().filter(|n| n.0 > 6 * Q).map(|n| n.2).max().unwrap();
    assert!(early < late, "{early} {late}");
    // n03 range 10 – 90 %: nothing grows near the ends.
    let rng = go(&[("n03", on())]);
    assert!(rng.iter().filter(|n| n.0 < Q / 2).all(|n| n.2 == 60));
    // n21 stages: four groups one after another in time.
    let st = go(&[("n21", on())]);
    let end = st.iter().map(|n| n.0 + n.1).max().unwrap();
    assert!(end > 3 * 8 * Q, "{end}");
    let last_only = go(&[("n21", on()), ("n21.retain", ch(1))]);
    assert!(last_only.iter().all(|n| n.0 >= 3 * 8 * Q));
    // n17 copies on their own Subchannels.
    let d = doc_subs(&line(), 4);
    let cp = go_on(&d, &[("n17", on())]);
    let subs: BTreeSet<u32> = cp.iter().map(|n| n.4).collect();
    assert_eq!(subs.len(), 3, "{subs:?}");
    // n20 along the line: four Subchannels in time order.
    let pr = go_on(&d, &[("n20", on())]);
    let subs: BTreeSet<u32> = pr.iter().map(|n| n.4).collect();
    assert_eq!(subs.len(), 4);
    // Errors are sentences.
    let e = run(&doc(&line()), ID, &values(ID, &[("n10", on()), ("n10.h", text("u*"))])).unwrap_err();
    assert!(e.contains("h(u)") && e.ends_with('.'), "{e}");
}

#[test]
fn every_function_alone_runs_and_changes_the_base() {
    let base_set = [("length", fl(1.0)), ("dist", fl(0.5))];
    let base = go(&base_set);
    for i in 1..=21 {
        let f = format!("n{i:02}");
        let mut s = base_set.to_vec();
        s.push((f.as_str(), on()));
        let d = doc_subs(&line(), 4);
        let r = go_on(&d, &s);
        assert!(valid(&r) && !r.is_empty(), "{f}");
        assert_eq!(r, go_on(&d, &s), "{f}");
        let plain = go_on(&d, &base_set);
        assert_ne!(r, plain, "{f}");
        let _ = &base;
    }
    let all: Vec<(String, ParamValue)> = (1..=21).map(|i| (format!("n{i:02}"), on())).collect();
    let all: Vec<(&str, ParamValue)> = all.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let r = go(&all);
    assert!(valid(&r) && !r.is_empty());
}

/// v1.4 parity S14 (Spiderweb 1.8.3 `tumour.py` + `paths.path_notes`): with n22 Spiderweb note raster the grown line
/// makes exactly the notes the Spiderweb port makes for a line shape with that tumour (the port is pinned to upstream
/// by the v08 goldens); without it PlumSpirit's step raster draws the same path on the same keys.
#[test]
fn the_spiderweb_raster_makes_spiderwebs_notes() {
    use plumspirit_engine::spiderweb::{clean_shape, notes_tracks};
    let triple = |v: &Notes| -> Vec<(i64, i64, i64)> {
        let mut t: Vec<_> = v.iter().map(|n| (n.0 as i64, (n.0 + n.1) as i64, i64::from(n.2))).collect();
        t.sort_unstable();
        t
    };
    let native = go(&[("n22", on())]);
    let sh = plumspirit_engine::json::parse(
        r#"{"kind": "line", "pts": [[0, 60], [8, 60]], "vel0": 90, "vel1": 90,
        "tumour": {"on": true, "shape": "triangle", "size": 4, "length": 0.5, "dist": 0.5, "k": 0.25}}"#,
    )
    .unwrap();
    let (notes, _) = notes_tracks(&clean_shape(&sh).unwrap(), Q as u32, 128);
    let mut port: Vec<(i64, i64, i64)> = notes.iter().map(|n| (n[0], n[1], n[2])).collect();
    port.sort_unstable();
    assert_eq!(triple(&native), port);
    assert!(native.iter().all(|n| n.3 == 90));
    let plain = go(&[]);
    assert_ne!(triple(&plain), port);
    assert_eq!(keys(&plain), keys(&native));
}

/// v1.4 parity S14, control by control: each Spiderweb tumour setting set through Tumours V2 (with n22) makes exactly
/// the port's notes for a line shape with that setting.
#[test]
fn each_spiderweb_tumour_control_matches_the_port() {
    use plumspirit_engine::spiderweb::{clean_shape, notes_tracks};
    let port = |extra: &str| -> Vec<(i64, i64, i64)> {
        let text = format!(
            r#"{{"kind": "line", "pts": [[0, 60], [8, 60]], "vel0": 90, "vel1": 90,
            "tumour": {{"on": true, "shape": "triangle", "size": 4, "length": 0.5, "dist": 0.5, "k": 0.25{extra}}}}}"#
        );
        let sh = clean_shape(&plumspirit_engine::json::parse(&text).unwrap()).unwrap();
        let (notes, _) = notes_tracks(&sh, Q as u32, 128);
        let mut v: Vec<(i64, i64, i64)> = notes.iter().map(|n| (n[0], n[1], n[2])).collect();
        v.sort_unstable();
        v
    };
    let native = |set: &[(&str, ParamValue)]| -> Vec<(i64, i64, i64)> {
        let mut all = vec![("n22", on())];
        all.extend(set.iter().cloned());
        let mut v: Vec<(i64, i64, i64)> =
            go(&all).iter().map(|n| (n.0 as i64, (n.0 + n.1) as i64, i64::from(n.2))).collect();
        v.sort_unstable();
        v
    };
    let cases: Vec<(&str, Vec<(&str, ParamValue)>, &str)> = vec![
        ("square", vec![("n01", on()), ("n01.shape", ParamValue::Choice(1))], r#", "shape": "square""#),
        ("parabola", vec![("n01", on()), ("n01.shape", ParamValue::Choice(3))], r#", "shape": "parabola""#),
        ("size", vec![("size", ParamValue::Float(6.0))], r#", "size": 6"#),
        ("length", vec![("length", ParamValue::Float(0.25))], r#", "length": 0.25"#),
        ("dist", vec![("dist", ParamValue::Float(1.0))], r#", "dist": 1"#),
        (
            "slant",
            vec![
                ("n01", on()),
                ("n01.shape", ParamValue::Choice(1)),
                ("n02", on()),
                ("n02.scale", ParamValue::Float(100.0)),
                ("n02.slant", ParamValue::Float(0.5)),
            ],
            r#", "shape": "square", "slant": 0.5"#,
        ),
        ("side", vec![("n05", on()), ("n05.side", ParamValue::Choice(1))], r#", "side": "left""#),
        (
            "rot",
            vec![("n07", on()), ("n07.from", ParamValue::Float(30.0)), ("n07.to", ParamValue::Float(30.0))],
            r#", "rot": 30"#,
        ),
        ("ease", vec![("n08", on()), ("n08.ease", ParamValue::Float(0.5))], r#", "ease": 0.5"#),
    ];
    let mut bad = Vec::new();
    for (name, set, extra) in &cases {
        let (a, b) = (native(set), port(extra));
        if a != b {
            bad.push(format!("{name}: native {} notes, port {}", a.len(), b.len()));
        }
        assert_ne!(b, port(""), "{name} changes the port's notes");
    }
    assert!(bad.is_empty(), "{bad:?}");
    let circle = native(&[("n01", on()), ("n01.shape", ParamValue::Choice(2))]);
    assert_eq!(circle, port(r#", "shape": "circle""#), "circle");
}
