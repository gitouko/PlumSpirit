//! v1.3 (owner DOCX O-4, contract §039, D13-008; V13-GRAPH-SEMANTICS): the two end points of a Graph Control are
//! ordinary points. Moving them needs no engine change — every `Curve` point is free since v0.9 — so these tests pin
//! the semantics the Graph window now exposes with a plain drag:
//! * before the first and after the last point the graph keeps the end point's value (`Outside::Clamp`, the default);
//! * graphs saved by v1.2 (end points at x = 0 and 1) evaluate exactly as before;
//! * a graph with moved end points survives being written to a tool's values
//!   and read back (what OK, reopening the window and presets do).

use plumspirit_engine::model::project::KeyRange;
use plumspirit_engine::transform::graph::GraphBinding;
use plumspirit_engine::transform::param::{Curve, Outside, ParamSet, float};

#[test]
fn outside_the_end_points_the_graph_keeps_their_values() {
    let c = Curve::new(vec![(0.2, 0.3), (0.8, 0.9)]);
    assert_eq!(c.outside, Outside::Clamp);
    for x in [0.0, 0.05, 0.1999] {
        assert!((c.eval(x) - 0.3).abs() < 1e-12, "x = {x}: {}", c.eval(x));
    }
    for x in [0.8001, 0.95, 1.0] {
        assert!((c.eval(x) - 0.9).abs() < 1e-12, "x = {x}: {}", c.eval(x));
    }
    assert!((c.eval(0.5) - 0.6).abs() < 1e-12);
}

#[test]
fn graphs_with_end_points_at_0_and_1_evaluate_as_in_v12() {
    let c = Curve::new(vec![(0.0, 0.25), (1.0, 0.75)]);
    for k in 0..=100 {
        let x = f64::from(k) / 100.0;
        let want = 0.25 + 0.5 * x;
        assert!((c.eval(x) - want).abs() < 1e-12, "x = {x}");
    }
}

#[test]
fn moved_end_points_survive_write_and_read() {
    let spec = float("size", "Size", 0.0, 1000.0, 10.0, "keys");
    let mut values = ParamSet::defaults(std::slice::from_ref(&spec));
    let base = values.get_raw(spec.key).cloned().unwrap();
    let mut gb = GraphBinding::default_for(&spec, &base, KeyRange::Standard).unwrap();
    gb.curve = Curve::new(vec![(0.15, 0.2), (0.5, 0.9), (0.85, 0.4)]);
    gb.enabled = true;
    gb.write(&mut values);
    let back = GraphBinding::read(&values, &spec, KeyRange::Standard).expect("graph stored");
    assert_eq!(back.curve.points, gb.curve.points);
    assert!(back.enabled);
    assert!((back.curve.eval(0.0) - 0.2).abs() < 1e-12);
    assert!((back.curve.eval(1.0) - 0.4).abs() < 1e-12);
}

/// v1.3 (V13-GRAPH-COVERAGE, D13-011): every entry of the read-once table is a real graphable setting of its tool, and
/// those settings show no Graph button reason other than the stated one.
#[test]
fn the_read_once_table_names_real_settings() {
    use plumspirit_engine::transform::definition;
    use plumspirit_engine::transform::graph::{self, Graphability, ONE_ORDER, READ_ONCE};
    // v1.4 (P14-GRAPH-01): no setting is read once any more; the settings
    // that make the units' structure (ONE_ORDER) say why they take no graph.
    assert!(READ_ONCE.is_empty(), "{READ_ONCE:?}");
    assert!(!ONE_ORDER.is_empty());
    for &(tool, key) in READ_ONCE.iter().chain(ONE_ORDER) {
        let def = definition::find(tool).unwrap_or_else(|| panic!("{tool}"));
        let spec = def.specs().into_iter().find(|s| s.key == key).unwrap_or_else(|| panic!("{tool}: {key}"));
        assert!(!matches!(graph::graphability(&spec), Graphability::Not(_)), "{tool}: {key}");
        assert!(graph::unsupported(tool, key).is_some_and(|w| w.ends_with('.')));
    }
    assert!(graph::unsupported("transpose", "semis").is_none());
}
