//! v1.4 P14-GRAPH-01/02 (contract §024 – §025): graphs that v1.3 accepted but did not apply, or refused as read once,
//! now change the result per unit. Each test compares a graph run with the constant runs: a real per-unit effect gives
//! notes no single constant gives.
use plumspirit_engine::model::project::KeyRange;
use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument, SubchannelId};
use plumspirit_engine::transform::definition::{self, Combine};
use plumspirit_engine::transform::drivers::Input;
use plumspirit_engine::transform::graph::{self, GraphBinding, Template};
use plumspirit_engine::transform::param::ParamValue;
use plumspirit_engine::transform::registry::BuildCtx;
use plumspirit_engine::transform::run::collect_in;
use plumspirit_engine::transform::{Ctx, Limits, ParamSet, TrackScope, run_kernel, tool};

/// (start, length, pitch, velocity, subchannel, group).
type Notes = Vec<(u64, u64, u8, u8, u32, u32)>;

fn doc(n: u64) -> PlumDocument {
    let mut d = PlumDocument::new_project("v14".into(), Bpm::DEFAULT, 960);
    let v: Vec<NoteRecord> = (0..n)
        .map(|i| NoteRecord {
            start_tick: i * 480,
            duration_ticks: 240 + (i % 3) * 60,
            attrs: NoteAttrs::new(48 + (i % 12) as u8, 30 + (i * 7 % 90) as u8, 0, 64, NoteOffKind::NoteOff).unwrap(),
            sub: SubchannelId(0),
            group: 0,
        })
        .collect();
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, true).unwrap();
    d
}

fn values(id: &str) -> ParamSet {
    ParamSet::defaults(&definition::find(id).unwrap().specs())
}

fn run(d: &PlumDocument, id: &str, ps: &ParamSet) -> Result<Notes, String> {
    let t = tool(id).ok_or("no such tool")?;
    let sc = [TrackScope { index: 0, all: false, content: None }];
    let ctx = Ctx::simple(960);
    let src = collect_in(t, d, &sc, ps, 1 << 22, Some(&ctx)).map_err(|e| e.user_message())?;
    let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
    let k = t.kernel(ps, &b).map_err(|e| e.user_message())?;
    let r = run_kernel(k.as_ref(), &src, t.boundary(ps), &Limits::preview(Some(1 << 30)), None)
        .map_err(|e| e.user_message())?;
    let mut v: Notes = r.notes.iter().map(|n| (n.start, n.dur, n.pitch, n.vel, n.sub, n.group)).collect();
    v.sort_unstable();
    Ok(v)
}

/// `ps` with a Rise graph on `key` over `domain` (menus and switches: from
/// the first entry / off to the last entry / on).
fn with_rise(id: &str, ps: &ParamSet, key: &str, domain: Input) -> ParamSet {
    with_template(id, ps, key, domain, Template::Rise)
}

/// [`with_rise`] with another template.
fn with_template(id: &str, ps: &ParamSet, key: &str, domain: Input, t: Template) -> ParamSet {
    let specs = definition::find(id).unwrap().specs();
    let spec = specs.iter().find(|s| s.key == key).unwrap();
    let base = ps.get_raw(key).cloned().unwrap_or(spec.default.clone());
    let mut gb = GraphBinding::default_for(spec, &base, KeyRange::Standard).unwrap();
    if graph::graphability(spec) != graph::Graphability::Numeric {
        let (lo, hi) = graph::param_range(spec, KeyRange::Standard).unwrap();
        gb.lo = lo;
        gb.hi = hi;
        gb.combine = Combine::Replace;
    }
    gb.enabled = true;
    gb.domain = domain;
    gb.curve = t.curve(&gb, 0.0);
    let mut p = ps.clone();
    gb.write(&mut p);
    p
}

fn set(ps: &ParamSet, kv: &[(&str, ParamValue)]) -> ParamSet {
    let mut p = ps.clone();
    for (k, v) in kv {
        p.set(k, v.clone());
    }
    p
}

/// The shared Pitch Offset Driver's switch with a graph: off for the first notes, on for the last ones (v1.3 ignored
/// graphs on the shared functions — 68 tools measured).
#[test]
fn a_graph_on_the_pitch_offset_drivers_switch_gives_on_and_off_spans() {
    let d = doc(8);
    let id = "quantize";
    let base = values(id);
    let off = run(&d, id, &base).unwrap();
    let on = run(&d, id, &set(&base, &[("m.pitch", ParamValue::Bool(true))])).unwrap();
    assert_ne!(off, on, "the driver changes these notes");
    let g = run(&d, id, &with_rise(id, &base, "m.pitch", Input::NoteIndex)).unwrap();
    assert_ne!(g, off);
    assert_ne!(g, on);
    // Same start order in all three runs (quantize keeps one note per note).
    let by_start = |v: &Notes| {
        let mut v = v.clone();
        v.sort_by_key(|n| n.0);
        v
    };
    let (off, on, g) = (by_start(&off), by_start(&on), by_start(&g));
    assert_eq!(g[0], off[0], "first note: switch off");
    assert_eq!(g[7], on[7], "last note: switch on");
}

/// A graph on a driver setting: the step varies per note.
#[test]
fn a_graph_on_a_pitch_offset_driver_setting_varies_per_note() {
    let d = doc(8);
    let id = "quantize";
    let base = set(&values(id), &[("m.pitch", ParamValue::Bool(true))]);
    let g = run(&d, id, &with_rise(id, &base, "m.pitch.step", Input::NoteIndex)).unwrap();
    for step in [-127i64, -12, 0, 12, 127] {
        if let Ok(c) = run(&d, id, &set(&base, &[("m.pitch.step", ParamValue::Int(step))])) {
            assert_ne!(g, c, "no single step {step} gives the graph's notes");
        }
    }
}

/// The constant values worth comparing a graph run with.
fn constants(id: &str, key: &str) -> Vec<ParamValue> {
    use plumspirit_engine::transform::param::ParamKind;
    let specs = definition::find(id).unwrap().specs();
    let spec = specs.iter().find(|s| s.key == key).unwrap();
    match &spec.kind {
        ParamKind::Bool => vec![ParamValue::Bool(false), ParamValue::Bool(true)],
        ParamKind::Choice(o) => (0..o.len() as u32).map(ParamValue::Choice).collect(),
        ParamKind::Float { .. } => {
            let (lo, hi) = graph::param_range(spec, KeyRange::Standard).unwrap();
            vec![ParamValue::Float(lo), ParamValue::Float((lo + hi) / 2.0), ParamValue::Float(hi)]
        }
        _ => {
            let (lo, hi) = graph::param_range(spec, KeyRange::Standard).unwrap();
            let (lo, hi) = (lo.max(-100_000.0), hi.min(100_000.0));
            vec![ParamValue::Int(lo as i64), ParamValue::Int(((lo + hi) / 2.0) as i64), ParamValue::Int(hi as i64)]
        }
    }
}

/// A Rise graph on `key` gives notes that no constant value gives.
fn assert_varies(d: &PlumDocument, id: &str, base: &ParamSet, key: &str, domain: Input) {
    let mut seen = vec![run(d, id, base).unwrap()];
    for v in constants(id, key) {
        if let Ok(o) = run(d, id, &set(base, &[(key, v)])) {
            seen.push(o);
        }
    }
    // A Rise, else a Fall, a Hill or a Valley (a setting that acts only late
    // or early in its units reads the same as a constant under some).
    let mut g = run(d, id, &with_rise(id, base, key, domain))
        .unwrap_or_else(|e| panic!("{id} {key}: the graph run refused: {e}"));
    for t in [Template::Fall, Template::Hill, Template::Valley] {
        if !seen.contains(&g) {
            break;
        }
        g = run(d, id, &with_template(id, base, key, domain, t))
            .unwrap_or_else(|e| panic!("{id} {key}: the graph run refused: {e}"));
    }
    let at = seen.iter().position(|o| *o == g);
    assert!(
        at.is_none(),
        "{id} {key}: the graph's notes equal constant #{at:?} of {} (read once; base: {:?})",
        seen.len(),
        base.get_raw(key)
    );
}

/// v1.4 (P14-GRAPH-01): Group Notes' formerly read-once switches and menus
/// act per group (six groups: auto-group by bars).
#[test]
fn group_notes_switches_and_menus_act_per_group() {
    let d = doc(48);
    let id = "group";
    let ctx = set(&values(id), &[("n01", ParamValue::Bool(true)), ("n01.by", ParamValue::Choice(2))]);
    for key in [
        "a6", "a6.pivot", "a7", "a7.axis", "a8", "n02", "n03", "n04", "n04.fill", "n05", "n05.anchor", "n05.fit",
        "n06", "n06.at", "n06.largest", "n07", "n08", "n08.key", "n08.scale", "n09", "n09.keep", "n10", "n10.lo",
        "n10.hi", "n10.target", "n11", "n11.pivot", "a9", "a9.count", "a9.gap",
    ] {
        let mut base = ctx.clone();
        // The function a setting belongs to (`n05` for `n05.fit`, `a6` for `a6.pivot`) is on.
        if let Some((f, _)) = key.split_once('.') {
            base.set(f, ParamValue::Bool(true));
        }
        // Settings that need their function's other settings to act.
        match key {
            "n06" | "n06.at" | "n06.largest" => base.set("n06.largest", ParamValue::Int(3)),
            "n09" | "n09.keep" => base.set("n09.count", ParamValue::Int(3)),
            "a6" | "a6.pivot" => base.set("a6.factor", ParamValue::Float(50.0)),
            "n04" | "n04.fill" => {
                base.set("n04.fill", ParamValue::Choice(1));
                base.set("n04.gap", ParamValue::Int(200));
            }
            _ => {}
        }
        assert_varies(&d, id, &base, key, Input::NoteIndex);
    }
}

/// v1.4 (P14-GRAPH-01): Group Notes' action, split rest and auto-group criterion per note.
#[test]
fn group_notes_action_rest_and_criterion_act_per_note() {
    let d = doc(48);
    let id = "group";
    assert_varies(&d, id, &values(id), "action", Input::Time);
    let auto = set(&values(id), &[("n01", ParamValue::Bool(true))]);
    assert_varies(&d, id, &auto, "n01.rest", Input::Time);
    assert_varies(&d, id, &auto, "n01.by", Input::NoteIndex);
}

/// v1.4 (P14-GRAPH-01): the Randomizer's formerly read-once slot settings
/// act per generated slot (Time) and its velocity settings per note.
#[test]
fn randomizer_slot_settings_act_per_slot() {
    let d = doc(32);
    let id = "randomize";
    for key in [
        "population", "stack", "length", "variation", "a10", "key", "scale", "octave", "range", "a1", "a1.step", "a2",
        "a5", "a9", "a9.dist", "bipolar", "vel", "merge", "n02", "n02.grid", "n03", "n03.len", "n03.type", "n10",
        "n10.grid", "n04", "n04.pitch", "n04.time", "n05", "n05.soft", "n08", "n08.most", "n11", "n06", "n06.beats",
        "n06.mutate", "a7", "a7.axis", "mode", "n01", "n01.step", "n09", "n09.cell",
    ] {
        let mut base = values(id);
        if let Some((f, _)) = key.split_once('.') {
            base.set(f, ParamValue::Bool(true));
        }
        match key {
            "a1" | "a1.step" => base.set("a1.step", ParamValue::Int(3)),
            "variation" => base.set("variation", ParamValue::Float(0.5)),
            "merge" => base.set("population", ParamValue::Float(100.0)),
            "a2" => base.set("a2.weights", ParamValue::List(vec![5, 0, 1, 0, 3, 0, 0])),
            // The motif's length is per region: regions of one bar (n01).
            "n06.beats" => base.set("n01", ParamValue::Bool(true)),
            "n06.mutate" => base.set("n06.mutation", ParamValue::Float(100.0)),
            "n01.step" | "n09.cell" => base.set("n01", ParamValue::Bool(true)),
            // The pitch mirror acts on every other note (the palindrome
            // only in the second half, where a Rise is on anyway).
            "a7" => base.set("a7.axis", ParamValue::Choice(1)),
            _ => {}
        }
        assert_varies(&d, id, &base, key, Input::Time);
    }
}

/// v1.4 (P14-GRAPH-01): the Riff Machine's body settings act per run of
/// bars (the riff rebuilt where the graphed values change).
#[test]
fn riff_machine_body_settings_act_per_bar() {
    let d = doc(64);
    let id = "riff";
    for key in [
        "a2", "a2.merge", "a3.step", "a4.gens", "a4.rate", "a5.bars", "a6", "a6.per_bar", "a9", "a9.rate", "key",
        "scale", "source", "upto", "s2.chord", "s2.on", "s3.on", "s3.pattern", "s3.range", "s3.step", "s4.mirror",
        "s5.vel", "s6.style", "s8.on", "n05.at", "n05.octave", "n05.pattern", "n05.rhythm",
    ] {
        let mut base = values(id);
        if let Some((f, _)) = key.split_once('.') {
            base.set(f, ParamValue::Bool(true));
        }
        assert_varies(&d, id, &base, key, Input::Time);
    }
}

/// v1.4 (P14-GRAPH-01): the Riff Machine's functions around the body act
/// per run of bars (the whole riff rebuilt where the graphed values change).
#[test]
fn riff_machine_functions_act_per_bar() {
    let d = doc(64);
    let id = "riff";
    for key in [
        "n01.answer", "n01.bars", "n03", "n03.bars", "n04", "n04.drop", "n04.every", "n06", "n06.motion", "n07.bars",
        "n07.fill", "n07.target", "n09", "n10.wrap",
    ] {
        let mut base = values(id);
        if let Some((f, _)) = key.split_once('.') {
            base.set(f, ParamValue::Bool(true));
        }
        if key == "n07.target" {
            // A bar count other than the selection's span.
            base.set("n07.bars", ParamValue::Int(12));
            // Stretched to the target: every bar depends on it.
            base.set("n07.fill", ParamValue::Choice(1));
        }
        if key == "n04.every" {
            // A build long enough for its halving steps.
            base.set("bars", ParamValue::Int(8));
            base.set("n04.bars", ParamValue::Int(6));
        }
        assert_varies(&d, id, &base, key, Input::Time);
    }
}

/// v1.4 (P14-GRAPH-01): Chord Progression's settings act per run of chord
/// slots (the progression rebuilt where the graphed values change).
#[test]
fn chord_progression_settings_act_per_chord() {
    // A progression over the whole selection (eight chords, 4 bars of 2 beats).
    let d = doc(32);
    let id = "chord_progression";
    let mut failed = Vec::new();
    for key in [
        "a1.amount", "a10", "a2", "a2.goal", "a3", "a3.interval", "a3.octave", "a5", "a7", "a7.motion", "a9",
        "a9.hits", "adventure", "bass", "existing", "ext", "inversion", "key", "mode", "n01.snap", "n02", "n02.from",
        "n02.where", "n03", "n03.before", "n03.kind", "n04.cadence", "n05", "n05.density", "n06", "n06.kind",
        "n06.where", "n07", "n08", "n08.per", "n09", "n09.qualities", "n10", "n11", "octave", "scale", "transpose",
        "voicing", "a1", "a4", "a4.key", "a4.scale", "a6", "n01", "n04", "n08.fit",
    ] {
        let mut base = values(id);
        base.set("count", ParamValue::Int(8));
        if key == "n08.fit" {
            // Segments per beat: the melody has passing notes there.
            base.set("n08.per", ParamValue::Choice(1));
        }
        if key.starts_with("a4.") {
            // Four chords of two bars: the second half inside the selection.
            base.set("count", ParamValue::Int(4));
        }
        if let Some((f, _)) = key.split_once('.') {
            base.set(f, ParamValue::Bool(true));
        }
        let r = std::panic::catch_unwind(|| assert_varies(&d, id, &base, key, Input::Time));
        if let Err(e) = r {
            let m = e.downcast_ref::<String>().cloned().unwrap_or_default();
            failed.push(m);
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}
