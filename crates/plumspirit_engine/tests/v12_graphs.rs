//! v1.2 Graph Controls (V12-GRAPH-01 … 04): one graph per parameter, stored sparsely under `g.<param>`, evaluated by
//! the shared Control Sweep engine; legacy `m.sweep.<id>` values keep working and migrate into per-parameter graphs
//! that give the same notes (contract §007–§011).

use plumspirit_engine::model::project::KeyRange;
use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument, SubchannelId};
use plumspirit_engine::transform::definition::{self, Combine};
use plumspirit_engine::transform::drivers::Input;
use plumspirit_engine::transform::graph::{self, GraphBinding, Template};
use plumspirit_engine::transform::param::{Curve, ParamValue};
use plumspirit_engine::transform::preset;
use plumspirit_engine::transform::registry::BuildCtx;
use plumspirit_engine::transform::run::collect_in;
use plumspirit_engine::transform::{Ctx, Limits, ParamSet, TrackScope, run_kernel, tool};

fn rec(start: u64, dur: u64, pitch: u8, vel: u8) -> NoteRecord {
    NoteRecord {
        start_tick: start,
        duration_ticks: dur,
        attrs: NoteAttrs::new(pitch, vel, 0, 64, NoteOffKind::NoteOff).unwrap(),
        sub: SubchannelId(0),
        group: 0,
    }
}

fn doc(notes: &[NoteRecord]) -> PlumDocument {
    let mut d = PlumDocument::new_project("v12".into(), Bpm::DEFAULT, 960);
    let mut v = notes.to_vec();
    v.sort_by_key(|r| r.start_tick);
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, true).unwrap();
    d
}

/// A small varied selection: rising pitches and velocities over four bars.
fn varied() -> PlumDocument {
    let notes: Vec<NoteRecord> =
        (0..48u64).map(|i| rec(i * 320, 240 + (i % 3) * 40, 48 + (i % 24) as u8, 40 + (i % 80) as u8)).collect();
    doc(&notes)
}

fn values(id: &str) -> ParamSet {
    let def = definition::find(id).unwrap();
    ParamSet::defaults(&def.specs())
}

type Notes = Vec<(u64, u64, u8, u8, u32)>;

/// Runs `id` over the whole selection: (start, len, pitch, velocity, sub), sorted — or the refusal's sentence.
fn run(d: &PlumDocument, id: &str, ps: &ParamSet) -> Result<Notes, String> {
    let t = tool(id).ok_or("no such tool")?;
    let sc = [TrackScope { index: 0, all: false, content: None }];
    let ctx = Ctx::simple(960);
    let src = collect_in(t, d, &sc, ps, 1 << 24, Some(&ctx)).map_err(|e| e.user_message())?;
    let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
    let k = t.kernel(ps, &b).map_err(|e| e.user_message())?;
    let r = run_kernel(k.as_ref(), &src, t.boundary(ps), &Limits::preview(Some(1 << 30)), None)
        .map_err(|e| e.user_message())?;
    let mut v: Notes = r.notes.iter().map(|n| (n.start, n.dur, n.pitch, n.vel, n.sub)).collect();
    v.sort_unstable();
    Ok(v)
}

fn rise_with_bump() -> Curve {
    let mut c = Curve::new(vec![(0.0, 0.1), (0.4, 0.8), (1.0, 0.3)]);
    c.smoothness = 0.0;
    c
}

#[test]
fn a_flam_tick_policy_graph_keeps_the_chord_and_changes_its_grace_notes() {
    let d = doc(&[rec(10, 90, 60, 100), rec(10, 90, 72, 100)]);
    let mut values = values("flam");
    values.set("absolute", ParamValue::Bool(false));
    values.set("time", ParamValue::Float(30.0));
    let starts = |values: &ParamSet| {
        let mut notes = run(&d, "flam", values)
            .unwrap()
            .into_iter()
            .map(|(start, _, pitch, _, _)| (start, pitch))
            .collect::<Vec<_>>();
        notes.sort_unstable();
        notes
    };
    assert_eq!(starts(&values), [(0, 60), (0, 72), (10, 60), (10, 72)]);

    let specs = definition::find("flam").unwrap().specs();
    let spec = specs.iter().find(|s| s.key == "b.tick").unwrap();
    let mut graph = GraphBinding::default_for(spec, &ParamValue::Choice(0), KeyRange::Standard).unwrap();
    graph.enabled = true;
    graph.domain = Input::Pitch;
    graph.combine = Combine::Replace;
    graph.lo = 0.0;
    graph.hi = 1.0;
    graph.curve = Curve::line(0.0, 1.0);
    graph.write(&mut values);
    assert_eq!(starts(&values), [(0, 60), (10, 60), (10, 72)]);

    // Top-note chord mode only asks the highest note for its grace stroke.
    // The low note has Clamp, but its graph must never split off a chord.
    values.set("a9", ParamValue::Bool(true));
    assert_eq!(starts(&values), [(10, 60), (10, 72)]);

    graph.hi = 2.0;
    graph.write(&mut values);
    assert_eq!(starts(&values), [(0, 72), (30, 60), (30, 72)]);
}

/// V12-GRAPH-03 (contract §011): for every tool that declares legacy Control Sweep targets, each target switched on
/// with a drawn graph gives exactly the same notes before and after it is migrated into the parameter's own graph.
#[test]
fn every_legacy_sweep_migrates_into_a_graph_that_gives_identical_notes() {
    let d = varied();
    let mut compared = 0usize;
    let mut tools = 0usize;
    for def in definition::definitions() {
        if def.sweeps.is_empty() || tool(def.id).is_none() {
            continue;
        }
        tools += 1;
        let specs = def.specs();
        for t in def.sweeps {
            let mut legacy = ParamSet::defaults(&specs);
            legacy.set("m.sweep", ParamValue::Bool(true));
            legacy.set(t.on, ParamValue::Bool(true));
            legacy.set(t.graph, ParamValue::Curve(rise_with_bump()));
            let m = graph::migrate_legacy(&legacy, def.sweeps, &specs, KeyRange::Standard);
            assert_eq!(m.migrated, vec![(t.id, t.param)], "{} {} {:?}", def.id, t.id, m.notices);
            assert!(m.notices.is_empty(), "{} {}: {:?}", def.id, t.id, m.notices);
            // The legacy switches are off and the graph carries the target.
            assert_eq!(m.values.get_raw("m.sweep"), Some(&ParamValue::Bool(false)));
            let spec = specs.iter().find(|s| s.key == t.param).unwrap();
            let gb = GraphBinding::read(&m.values, spec, KeyRange::Standard).unwrap();
            assert!(gb.enabled);
            assert_eq!((gb.domain, gb.lo, gb.hi, gb.combine), (t.domain, t.range.0, t.range.1, t.combine));
            let a = run(&d, def.id, &legacy);
            let b = run(&d, def.id, &m.values);
            assert_eq!(a, b, "{} sweep {} changed after migration", def.id, t.id);
            compared += 1;
        }
    }
    println!("V12-GRAPH-03: {compared} legacy sweep targets on {tools} tools gave identical notes after migration");
    assert!(tools >= 40, "only {tools} tools declare sweeps");
    assert!(compared >= 300, "only {compared} targets compared");
}

/// V12-GRAPH-03: switched-off legacy targets keep their drawings as
/// switched-off graphs; nothing is discarded and nothing runs.
#[test]
fn switched_off_legacy_sweeps_migrate_as_switched_off_graphs() {
    let def = definition::find("transpose").unwrap();
    let specs = def.specs();
    let t = def.sweeps.iter().find(|t| t.id == "semis").unwrap();
    let mut legacy = ParamSet::defaults(&specs);
    legacy.set(t.graph, ParamValue::Curve(rise_with_bump()));
    let m = graph::migrate_legacy(&legacy, def.sweeps, &specs, KeyRange::Standard);
    let spec = specs.iter().find(|s| s.key == "semis").unwrap();
    let gb = GraphBinding::read(&m.values, spec, KeyRange::Standard).unwrap();
    assert!(!gb.enabled);
    assert_eq!(gb.curve, rise_with_bump());
    assert_eq!(m.values.get_raw(t.graph), Some(&ParamValue::Curve(rise_with_bump())));
    let d = varied();
    assert_eq!(run(&d, "transpose", &legacy), run(&d, "transpose", &m.values));
}

/// V12-GRAPH-02: a graph with its own domain, range and combine mode drives the parameter as drawn: Replace 0 … 12
/// semitones rising over the selection's time puts the first note at +0, the middle one at +6 and the last at +12.
#[test]
fn a_rising_graph_on_semitones_transposes_along_time_as_drawn() {
    let d = doc(&[rec(0, 100, 60, 100), rec(960, 100, 60, 100), rec(1920, 100, 60, 100)]);
    let def = definition::find("transpose").unwrap();
    let specs = def.specs();
    let spec = specs.iter().find(|s| s.key == "semis").unwrap();
    let mut ps = values("transpose");
    let mut gb = GraphBinding::default_for(spec, &ParamValue::Int(0), KeyRange::Standard).unwrap();
    gb.enabled = true;
    gb.lo = 0.0;
    gb.hi = 12.0;
    gb.combine = Combine::Replace;
    gb.curve = Template::Rise.curve(&gb, 0.0);
    gb.write(&mut ps);
    let r = run(&d, "transpose", &ps).unwrap();
    let pitches: Vec<u8> = r.iter().map(|n| n.2).collect();
    assert_eq!(pitches, vec![60, 66, 72]);
}

/// V12-GRAPH-02 / D-004: a graph on a parameter replaces a legacy sweep of
/// the same parameter; a flat graph changes nothing.
#[test]
fn a_graph_replaces_a_legacy_sweep_of_the_same_parameter_and_flat_is_off() {
    let d = varied();
    let def = definition::find("transpose").unwrap();
    let specs = def.specs();
    let spec = specs.iter().find(|s| s.key == "semis").unwrap();
    let plain = run(&d, "transpose", &values("transpose")).unwrap();
    let mut ps = values("transpose");
    ps.set("m.sweep", ParamValue::Bool(true));
    ps.set("m.sweep.semis", ParamValue::Bool(true));
    ps.set("m.sweep.semis.graph", ParamValue::Curve(Curve::identity()));
    let legacy = run(&d, "transpose", &ps).unwrap();
    assert_ne!(legacy, plain, "the legacy sweep moves notes");
    let base = ps.get_raw("semis").cloned().unwrap();
    let mut gb = GraphBinding::default_for(spec, &base, KeyRange::Standard).unwrap();
    gb.enabled = true;
    gb.write(&mut ps);
    assert_eq!(run(&d, "transpose", &ps).unwrap(), plain);
}

/// Contract §010: more than ten simultaneous graphs run (fewer levels per graph), flat graphs leave the notes alone,
/// and more than sixteen are refused with a sentence instead of an unbounded number of kernel builds.
#[test]
fn eleven_and_seventeen_flat_graphs_change_nothing() {
    let d = varied();
    let def = definition::find("transpose").unwrap();
    let specs = def.specs();
    let numeric: Vec<_> = specs
        .iter()
        .filter(|s| !s.key.starts_with("m."))
        .filter(|s| graph::graphability(s) == graph::Graphability::Numeric)
        .collect();
    assert!(numeric.len() >= 17, "transpose has {} numeric settings", numeric.len());
    let plain = run(&d, "transpose", &values("transpose")).unwrap();
    let mut ps = values("transpose");
    for s in numeric.iter().take(11) {
        let base = ps.get_raw(s.key).cloned().unwrap();
        let mut gb = GraphBinding::default_for(s, &base, KeyRange::Standard).unwrap();
        gb.enabled = true;
        gb.domain = Input::NoteIndex;
        gb.write(&mut ps);
    }
    assert_eq!(plain, run(&d, "transpose", &ps).unwrap());
    for s in numeric.iter().take(17) {
        let base = ps.get_raw(s.key).cloned().unwrap();
        let mut gb = GraphBinding::default_for(s, &base, KeyRange::Standard).unwrap();
        gb.enabled = true;
        gb.write(&mut ps);
    }
    // v1.4 P14-GRAPH-04: seventeen graphs run (v1.2/v1.3 refused more than
    // 16; the limit is 64 now, refused with a sentence in graph.rs's tests).
    assert_eq!(plain, run(&d, "transpose", &ps).unwrap());
}

/// V12-GRAPH-04: graphs travel in tool presets (validated against the
/// tool's parameters) and survive a save → open byte-identically.
#[test]
fn graphs_round_trip_through_a_tool_preset() {
    let def = definition::find("transpose").unwrap();
    let specs = def.specs();
    let spec = specs.iter().find(|s| s.key == "semis").unwrap();
    let mut ps = values("transpose");
    let mut gb = GraphBinding::default_for(spec, &ParamValue::Int(3), KeyRange::Standard).unwrap();
    gb.enabled = true;
    gb.curve = graph::curve_from_formula("12*x", &gb).unwrap().0;
    gb.domain = Input::Pitch;
    gb.write(&mut ps);
    let p = preset::Preset { tool: "transpose".into(), name: "graph".into(), values: ps.clone() };
    let text = preset::to_text(&p);
    assert!(text.contains("p.graph.semis.curve="), "{text}");
    let (back, skipped) = preset::parse(&text, "transpose", &specs).unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(back.values, ps);
    assert_eq!(preset::to_text(&back), text);
    // A graph on a setting the tool does not have is skipped, not applied.
    let odd = text.replace("p.graph.semis=", "p.graph.no_such_setting=");
    let (_, skipped) = preset::parse(&odd, "transpose", &specs).unwrap();
    assert_eq!(skipped, vec!["graph.no_such_setting".to_string()]);
}

/// V12-GRAPH-12 (contract §010, §035): run time of Transpose with no graph and with 1, 10 and 16 rising graphs on a
/// simple (1,000 notes) and a dense (100,000 notes) selection. A measurement, not a pass / fail gate: run with
/// `--ignored --nocapture` and record the numbers.
#[test]
#[ignore]
fn graph_performance_measurement() {
    let def = definition::find("transpose").unwrap();
    let specs = def.specs();
    let numeric: Vec<_> = specs
        .iter()
        .filter(|s| !s.key.starts_with("m."))
        .filter(|s| graph::graphability(s) == graph::Graphability::Numeric)
        .collect();
    for n in [1_000u64, 100_000] {
        let notes: Vec<NoteRecord> = (0..n).map(|k| rec(k * 30, 30, 30 + (k % 60) as u8, 100)).collect();
        let d = doc(&notes);
        for graphs in [0usize, 1, 10, 16] {
            let mut ps = values("transpose");
            for s in numeric.iter().take(graphs) {
                let base = ps.get_raw(s.key).cloned().unwrap();
                let mut gb = GraphBinding::default_for(s, &base, KeyRange::Standard).unwrap();
                gb.enabled = true;
                gb.curve = Curve::new(vec![(0.0, gb.identity_y(0.0)), (1.0, gb.identity_y(0.0))]);
                gb.write(&mut ps);
            }
            let mut times = Vec::new();
            for _ in 0..3 {
                let t = std::time::Instant::now();
                let r = run(&d, "transpose", &ps).unwrap();
                times.push(t.elapsed().as_secs_f64() * 1000.0);
                assert_eq!(r.len() as u64, n);
            }
            times.sort_by(f64::total_cmp);
            println!("GRAPH-PERF notes={n} graphs={graphs} median_ms={:.1}", times[1]);
        }
    }
}
