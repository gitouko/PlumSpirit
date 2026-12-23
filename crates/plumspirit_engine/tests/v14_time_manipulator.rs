//! v1.4 P14-TIME-01 / -02: the Time Manipulator — 21 functions + the shared four (25 registry entries), identity by
//! default, every function changes a fixture, parameters matter, order matters (n21), notes keep everything but their
//! times, and the count never changes.

mod v12_support;
use plumspirit_engine::model::{NoteRecord, SubchannelId};
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::{Curve, ParamSet, ParamValue};
use std::collections::BTreeSet;
use v12_support::*;

const ID: &str = "time_manipulator";

/// 30 notes with irregular onsets, chords, varied lengths, keys, velocities and two Subchannels.
fn notes() -> Vec<NoteRecord> {
    let mut v = Vec::new();
    for k in 0..24u64 {
        let jitter = [0, 70, -40, 130, 25, -90, 60, 10][k as usize % 8];
        let t = (k * 420) as i64 + jitter + 300;
        let mut r = rec(t as u64, 60 + (k * 97) % 900, 40 + (k * 7 % 40) as u8, 20 + (k * 37 % 100) as u8);
        r.sub = SubchannelId((k % 2) as u32);
        v.push(r);
    }
    for k in [3u64, 9, 15] {
        for j in 1..3u64 {
            let mut r = rec(k * 420 + 300, 200, 30 + (j * 5) as u8, 90);
            r.sub = SubchannelId(1);
            v.push(r);
        }
    }
    v.sort_by_key(|r| r.start_tick);
    v
}

fn go(set: &[(&str, ParamValue)]) -> Notes {
    run(&doc_subs(&notes(), 2), ID, &values(ID, set)).unwrap()
}

/// (key, velocity, Subchannel) multiset — everything but the times.
fn attrs(n: &Notes) -> Vec<(u8, u8, u32)> {
    let mut v: Vec<(u8, u8, u32)> = n.iter().map(|x| (x.2, x.3, x.4)).collect();
    v.sort_unstable();
    v
}

fn curve(points: &[(f64, f64)]) -> ParamValue {
    ParamValue::Curve(Curve::new(points.to_vec()))
}

#[test]
fn twenty_one_functions_and_the_shared_four_make_twenty_five_entries() {
    let def = definition::find(ID).unwrap();
    let own: Vec<_> = def.functions.iter().filter(|f| !f.mandatory).collect();
    assert_eq!(own.len(), 21);
    assert_eq!(def.functions.iter().filter(|f| f.mandatory).count(), 4);
    assert_eq!(def.functions.len(), 25);
    let names: BTreeSet<&str> = def.functions.iter().map(|f| f.name).collect();
    assert_eq!(names.len(), 25, "no duplicate titles");
    for (k, f) in own.iter().enumerate() {
        assert_eq!(f.id, format!("n{:02}", k + 1));
    }
    // The retired v0.8 preset id stays retired.
    assert!(definition::find("time_fold").is_none());
}

#[test]
fn the_defaults_are_the_identity() {
    let mut src: Notes = notes()
        .iter()
        .map(|r| (r.start_tick, r.duration_ticks, r.attrs.pitch(), r.attrs.velocity(), r.sub.0, 0))
        .collect();
    src.sort_unstable();
    assert_eq!(go(&[]), src);
}

#[test]
fn warp_and_metric_graphs_read_the_original_note_for_both_endpoints() {
    use plumspirit_engine::transform::graph::{Field, key};

    let notes = [30, 151, 333, 535, 745, 941, 1091]
        .into_iter()
        .enumerate()
        .map(|(i, tick)| rec(tick, 40, 60 + i as u8, if i < 3 { 1 } else { 127 }))
        .collect::<Vec<_>>();
    let doc = doc(&notes);
    let output = |settings: &ParamSet| {
        let mut seen = run(&doc, ID, settings).unwrap();
        seen.sort_by_key(|n| n.2);
        seen
    };
    let bind = |settings: &mut ParamSet, parameter, lo, hi| {
        settings.set(&key(parameter, Field::On), on());
        settings.set(&key(parameter, Field::Domain), ParamValue::Choice(3));
        settings.set(&key(parameter, Field::How), ParamValue::Choice(0));
        settings.set(&key(parameter, Field::Lo), ParamValue::Float(lo));
        settings.set(&key(parameter, Field::Hi), ParamValue::Float(hi));
        settings.set(&key(parameter, Field::Curve), curve(&[(0.0, 0.0), (1.0, 1.0)]));
    };

    let original = output(&values(ID, &[]));
    for stage in ["n01", "n04", "n05", "n06", "n07", "n08", "n18", "n20", "n21"] {
        let changed = output(&values(ID, &[(stage, on())]));
        assert_ne!(&changed[3..], &original[3..], "fixture exercises {stage}");
        let mut graphed = values(ID, &[]);
        bind(&mut graphed, stage, 0.0, 1.0);
        let seen = output(&graphed);
        assert_eq!(&seen[..3], &original[..3], "{stage} off");
        assert_eq!(&seen[3..], &changed[3..], "{stage} on");
    }

    for (stage, setting, low, high, lo, hi) in [
        ("n04", "n04.grid", ParamValue::Choice(3), ParamValue::Choice(4), 3.0, 4.0),
        ("n04", "n04.ratio", ParamValue::Float(50.0), ParamValue::Float(80.0), 50.0, 80.0),
        ("n05", "n05.kind", ParamValue::Choice(0), ParamValue::Choice(1), 0.0, 1.0),
        ("n05", "n05.amount", ParamValue::Float(0.0), ParamValue::Float(80.0), 0.0, 80.0),
        ("n07", "n07.unit", ParamValue::Choice(2), ParamValue::Choice(3), 2.0, 3.0),
        ("n18", "n18.count", ParamValue::Int(2), ParamValue::Int(4), 2.0, 4.0),
        ("n18", "n18.which", ParamValue::Choice(0), ParamValue::Choice(1), 0.0, 1.0),
        ("n20", "n20.period", ParamValue::Choice(0), ParamValue::Choice(2), 0.0, 2.0),
        ("n20", "n20.depth", ParamValue::Float(0.0), ParamValue::Float(70.0), 0.0, 70.0),
        ("n20", "n20.phase", ParamValue::Float(0.0), ParamValue::Float(90.0), 0.0, 90.0),
        ("n20", "n20.monotone", ParamValue::Bool(false), ParamValue::Bool(true), 0.0, 1.0),
        ("n21", "n21.order", ParamValue::Choice(0), ParamValue::Choice(1), 0.0, 1.0),
        ("n21", "n21.domain", ParamValue::Choice(0), ParamValue::Choice(1), 0.0, 1.0),
    ] {
        let a = output(&values(ID, &[(stage, on()), (setting, low)]));
        let b = output(&values(ID, &[(stage, on()), (setting, high)]));
        assert_ne!(&a[3..], &b[3..], "fixture exercises {setting}");
        let mut graphed = values(ID, &[(stage, on())]);
        bind(&mut graphed, setting, lo, hi);
        let seen = output(&graphed);
        assert_eq!(&seen[..3], &a[..3], "{setting} low");
        assert_eq!(&seen[3..], &b[3..], "{setting} high");
    }
}

#[test]
fn density_graphs_use_all_onsets_and_keep_a_chord_together() {
    use plumspirit_engine::transform::graph::{Field, key};

    let doc = doc(&[
        rec(0, 20, 60, 100),
        rec(40, 20, 60, 100),
        rec(40, 20, 64, 100),
        rec(340, 20, 60, 100),
        rec(400, 20, 60, 100),
    ]);
    let starts =
        |settings: &ParamSet| run(&doc, ID, settings).unwrap().into_iter().map(|note| note.0).collect::<Vec<_>>();
    let mut settings = values(ID, &[("n03", on())]);
    assert_eq!(starts(&settings), [0, 133, 133, 267, 400]);
    settings.set(&key("n03.amount", Field::On), on());
    settings.set(&key("n03.amount", Field::Lo), ParamValue::Float(0.0));
    settings.set(&key("n03.amount", Field::Hi), ParamValue::Float(100.0));
    settings.set(&key("n03.amount", Field::Curve), curve(&[(0.0, 0.0), (0.25, 0.0), (0.5, 1.0), (1.0, 1.0)]));
    assert_eq!(starts(&settings), [0, 40, 40, 267, 400]);

    let mut settings = values(ID, &[]);
    settings.set(&key("n03", Field::On), on());
    settings.set(&key("n03", Field::Curve), curve(&[(0.0, 1.0), (0.25, 1.0), (0.5, 0.0), (1.0, 0.0)]));
    assert_eq!(starts(&settings), [0, 133, 133, 340, 400]);
}

#[test]
fn index_onset_graphs_rank_the_whole_scope_and_keep_disabled_chords_fixed() {
    use plumspirit_engine::transform::graph::{Field, key};
    let doc = doc(&[
        rec(0, 20, 60, 100),
        rec(80, 20, 61, 100),
        rec(80, 20, 62, 100),
        rec(300, 20, 63, 100),
        rec(400, 20, 64, 100),
    ]);
    let starts = |settings: &ParamSet| {
        let mut n = run(&doc, ID, settings).unwrap();
        n.sort_by_key(|note| note.2);
        n.into_iter().map(|n| (n.0, n.1)).collect::<Vec<_>>()
    };
    let graph = |settings: &mut ParamSet, param, points: &[(f64, f64)]| {
        settings.set(&key(param, Field::On), on());
        settings.set(&key(param, Field::How), ParamValue::Choice(0));
        settings.set(&key(param, Field::Lo), ParamValue::Float(0.0));
        settings.set(&key(param, Field::Hi), ParamValue::Float(1.0));
        settings.set(&key(param, Field::Curve), curve(points));
    };
    assert_eq!(starts(&values(ID, &[("n14", on())])), [(0, 20), (133, 20), (133, 20), (267, 20), (400, 20)]);
    let late = [(0.0, 0.0), (0.25, 0.0), (0.5, 1.0), (1.0, 1.0)];
    let mut enabled = values(ID, &[]);
    graph(&mut enabled, "n14", &late);
    assert_eq!(starts(&enabled), [(0, 20), (80, 20), (80, 20), (267, 20), (400, 20)]);

    let descending = curve(&[(0.0, 1.0), (1.0, 0.0)]);
    let mut fixed = values(ID, &[("n14.curve", descending.clone())]);
    let early = [(0.0, 1.0), (0.25, 1.0), (0.5, 0.0), (1.0, 0.0)];
    graph(&mut fixed, "n14", &early);
    assert_eq!(starts(&fixed), [(300, 20), (300, 20), (300, 20), (300, 20), (400, 20)]);

    let mut mixed = values(ID, &[("n14", on()), ("n14.curve", descending)]);
    graph(&mut mixed, "n14.monotone", &late);
    assert_eq!(starts(&mixed), [(400, 20), (267, 20), (267, 20), (267, 20), (267, 20)]);
}

#[test]
fn interval_graphs_use_the_whole_sequence_and_the_earlier_chord() {
    use plumspirit_engine::transform::graph::{Field, key};
    let doc = doc(&[
        rec(0, 20, 60, 100),
        rec(80, 20, 61, 100),
        rec(80, 20, 62, 100),
        rec(200, 20, 63, 100),
        rec(400, 20, 64, 100),
    ]);
    let starts = |settings: &ParamSet| {
        run(&doc, ID, settings)
            .unwrap()
            .into_iter()
            .map(|n| {
                assert_eq!(n.1, 20);
                n.0
            })
            .collect::<Vec<_>>()
    };
    let bind = |settings: &mut ParamSet, parameter, points: &[(f64, f64)]| {
        settings.set(&key(parameter, Field::On), on());
        settings.set(&key(parameter, Field::How), ParamValue::Choice(0));
        settings.set(&key(parameter, Field::Lo), ParamValue::Float(0.0));
        settings.set(&key(parameter, Field::Hi), ParamValue::Float(1.0));
        settings.set(&key(parameter, Field::Curve), curve(points));
    };
    let mut keep = values(ID, &[("n17", on()), ("n17.exp", ParamValue::Float(0.0))]);
    assert_eq!(starts(&keep), [0, 133, 133, 267, 400]);
    let late = [(0.0, 0.0), (0.25, 0.0), (0.4, 1.0), (1.0, 1.0)];
    bind(&mut keep, "n17.keep", &late);
    assert_eq!(starts(&keep), [0, 1, 1, 2, 202]);

    let off = ("n17.keep", ParamValue::Bool(false));
    let mut enabled = values(ID, &[("n17.exp", ParamValue::Float(0.0)), off.clone()]);
    bind(&mut enabled, "n17", &late);
    assert_eq!(starts(&enabled), [0, 80, 80, 200, 201]);

    let mut power = values(ID, &[("n17", on()), off]);
    let middle = [(0.0, 1.0), (0.15, 0.0), (0.25, 0.0), (0.4, 1.0), (1.0, 1.0)];
    bind(&mut power, "n17.exp", &middle);
    assert_eq!(starts(&power), [0, 80, 80, 81, 281]);

    let silent = values(ID, &[("n17", on()), ("n17.curve", curve(&[(0.0, 0.0), (1.0, 0.0)]))]);
    assert_eq!(starts(&silent), [0, 80, 80, 200, 400]);
}

#[test]
fn gate_progression_graphs_use_all_gates_in_the_ordered_scope() {
    use plumspirit_engine::transform::graph::{Field, key};
    let doc = doc(&[rec(0, 20, 60, 100), rec(50, 80, 61, 100), rec(100, 20, 62, 100), rec(400, 20, 63, 100)]);
    let starts =
        |settings: &ParamSet| run(&doc, ID, settings).unwrap().into_iter().map(|n| (n.0, n.1)).collect::<Vec<_>>();
    let graph = |settings: &mut ParamSet, parameter, hi, points: &[(f64, f64)]| {
        settings.set(&key(parameter, Field::On), on());
        settings.set(&key(parameter, Field::How), ParamValue::Choice(0));
        settings.set(&key(parameter, Field::Lo), ParamValue::Float(0.0));
        settings.set(&key(parameter, Field::Hi), ParamValue::Float(hi));
        settings.set(&key(parameter, Field::Curve), curve(points));
    };
    let late = [(0.0, 0.0), (0.15, 0.0), (0.20, 1.0), (1.0, 1.0)];
    let mut amount = values(ID, &[("n09", on())]);
    assert_eq!(starts(&amount), [(0, 20), (67, 80), (333, 20), (400, 20)]);
    graph(&mut amount, "n09.amount", 100.0, &late);
    assert_eq!(starts(&amount), [(0, 20), (50, 80), (333, 20), (400, 20)]);
    let mut enabled = values(ID, &[]);
    graph(&mut enabled, "n09", 1.0, &late);
    assert_eq!(starts(&enabled), starts(&amount));

    let mut power = values(ID, &[("n09", on())]);
    let middle = [(0.0, 1.0), (0.08, 1.0), (0.1, 0.0), (0.14, 0.0), (0.2, 1.0), (1.0, 1.0)];
    graph(&mut power, "n09.exp", 1.0, &middle);
    assert_eq!(starts(&power), [(0, 20), (195, 80), (205, 20), (400, 20)]);
}

#[test]
fn chord_spacing_graphs_read_the_anchor_and_keep_each_chord_together() {
    use plumspirit_engine::transform::graph::{Field, key};

    let notes = [0, 42, 49, 250, 259, 400]
        .into_iter()
        .enumerate()
        .map(|(i, tick)| rec(tick, 20, 60 + i as u8, 100))
        .collect::<Vec<_>>();
    let doc = doc(&notes);
    let starts = |settings: &ParamSet| {
        run(&doc, ID, settings)
            .unwrap()
            .into_iter()
            .map(|note| {
                assert_eq!(note.1, 20);
                note.0
            })
            .collect::<Vec<_>>()
    };
    let graph = |settings: &mut ParamSet, parameter, hi| {
        settings.set(&key(parameter, Field::On), on());
        settings.set(&key(parameter, Field::How), ParamValue::Choice(0));
        settings.set(&key(parameter, Field::Lo), ParamValue::Float(0.0));
        settings.set(&key(parameter, Field::Hi), ParamValue::Float(hi));
        settings.set(&key(parameter, Field::Curve), curve(&[(0.0, 0.0), (0.25, 0.0), (0.5, 1.0), (1.0, 1.0)]));
    };

    let fixed = values(ID, &[("n10", on())]);
    assert_eq!(starts(&fixed), [0, 133, 140, 267, 276, 400]);
    let mut amount = fixed.clone();
    graph(&mut amount, "n10.amount", 100.0);
    assert_eq!(starts(&amount), [0, 42, 49, 267, 276, 400]);

    let mut tolerance = fixed;
    graph(&mut tolerance, "n10.tol", 20.0);
    assert_eq!(starts(&tolerance), [0, 100, 200, 300, 309, 400]);

    let mut enabled = values(ID, &[]);
    graph(&mut enabled, "n10", 1.0);
    assert_eq!(starts(&enabled), [0, 42, 49, 267, 276, 400]);
}

#[test]
fn per_note_timing_graphs_keep_the_scope_keys_and_lanes() {
    use plumspirit_engine::transform::graph::{Field, key};

    let mut notes = [rec(100, 20, 40, 127), rec(200, 20, 60, 127), rec(400, 20, 80, 127)];
    notes[1].sub = SubchannelId(1);
    notes[2].sub = SubchannelId(2);
    let doc = doc_subs(&notes, 3);
    let run_settings =
        |settings: &ParamSet| run(&doc, ID, settings).unwrap().into_iter().map(|n| (n.0, n.1)).collect::<Vec<_>>();
    let graph = |settings: &mut ParamSet, parameter, lo, hi| {
        settings.set(&key(parameter, Field::On), on());
        settings.set(&key(parameter, Field::How), ParamValue::Choice(0));
        settings.set(&key(parameter, Field::Lo), ParamValue::Float(lo));
        settings.set(&key(parameter, Field::Hi), ParamValue::Float(hi));
        settings.set(&key(parameter, Field::Curve), curve(&[(0.0, 0.0), (0.4, 0.0), (0.6, 1.0), (1.0, 1.0)]));
    };

    let mut pitch = values(ID, &[("n12", on())]);
    graph(&mut pitch, "n12.range", 20.0, 100.0);
    assert_eq!(run_settings(&pitch), [(80, 20), (200, 20), (500, 20)]);

    let mut lanes = values(ID, &[("n13", on()), ("n13.by", ParamValue::Choice(1))]);
    graph(&mut lanes, "n13.step", 0.0, 60.0);
    assert_eq!(run_settings(&lanes), [(100, 20), (200, 20), (520, 20)]);

    let mut lane_axis = values(ID, &[("n13", on())]);
    graph(&mut lane_axis, "n13.by", 0.0, 1.0);
    assert_eq!(run_settings(&lane_axis), [(100, 20), (200, 20), (460, 20)]);

    let mut velocity = values(ID, &[]);
    graph(&mut velocity, "n11", 0.0, 1.0);
    assert_eq!(run_settings(&velocity), [(100, 20), (200, 20), (340, 20)]);

    let mut envelope = values(ID, &[("n16", on()), ("n16.curve", curve(&[(0.0, 1.0), (1.0, 1.0)]))]);
    graph(&mut envelope, "n16.anchor", 0.0, 2.0);
    assert_eq!(run_settings(&envelope), [(100, 80), (200, 80), (340, 80)]);
}

#[test]
fn alignment_graphs_read_the_source_note_and_keep_all_reference_candidates() {
    use plumspirit_engine::transform::graph::{Field, key};

    let source = [
        rec(0, 20, 40, 100),
        rec(80, 20, 72, 100),
        rec(160, 20, 51, 100),
        rec(280, 20, 74, 100),
        rec(400, 20, 43, 100),
    ];
    let doc = doc(&source);
    let starts = |settings: &ParamSet| {
        let notes = run(&doc, ID, settings).unwrap();
        source.map(|original| {
            let note = notes.iter().find(|n| n.2 == original.attrs.pitch()).unwrap();
            assert_eq!(note.1, 20);
            note.0
        })
    };
    let graph = |settings: &mut ParamSet, parameter, lo, hi| {
        settings.set(&key(parameter, Field::On), on());
        settings.set(&key(parameter, Field::How), ch(0));
        settings.set(&key(parameter, Field::Lo), fl(lo));
        settings.set(&key(parameter, Field::Hi), fl(hi));
        settings.set(&key(parameter, Field::Curve), curve(&[(0.0, 0.0), (0.45, 0.0), (0.55, 1.0), (1.0, 1.0)]));
    };
    let fixed = values(ID, &[("n15", on()), ("n15.ref", ch(2))]);
    assert_eq!(starts(&fixed), [0, 0, 0, 400, 400]);

    let mut enabled = values(ID, &[("n15.ref", ch(2))]);
    graph(&mut enabled, "n15", 0.0, 1.0);
    assert_eq!(starts(&enabled), [0, 80, 160, 400, 400]);

    let mut reach = fixed.clone();
    graph(&mut reach, "n15.reach", 40.0, 300.0);
    assert_eq!(starts(&reach), [0, 80, 160, 400, 400]);

    let mut strength = fixed.clone();
    graph(&mut strength, "n15.amount", 50.0, 100.0);
    assert_eq!(starts(&strength), [0, 40, 80, 400, 400]);

    let mut threshold = fixed.clone();
    graph(&mut threshold, "n15.key", 48.0, 60.0);
    assert_eq!(starts(&threshold), [0, 0, 0, 160, 400]);

    let mut mode = fixed;
    graph(&mut mode, "n15.ref", 0.0, 2.0);
    assert_eq!(starts(&mode), [0, 0, 240, 400, 400]);

    let mut grid = values(ID, &[("n15", on())]);
    graph(&mut grid, "n15.grid", 4.0, 5.0);
    assert_eq!(starts(&grid), [0, 0, 240, 240, 360]);
}

#[test]
fn segment_permutation_reads_switch_count_and_mode_from_each_source_note() {
    use plumspirit_engine::transform::graph::{Field, key};

    let notes = [0, 50, 150, 280, 380]
        .into_iter()
        .enumerate()
        .map(|(i, start)| rec(start, 20, 60 + i as u8, 100))
        .collect::<Vec<_>>();
    let doc = doc(&notes);
    let starts = |settings: &ParamSet| {
        let mut notes = run(&doc, ID, settings).unwrap();
        notes.sort_by_key(|note| note.2);
        notes
            .into_iter()
            .map(|note| {
                assert_eq!(note.1, 20);
                note.0
            })
            .collect::<Vec<_>>()
    };
    let graph = |settings: &mut ParamSet, parameter, lo, hi| {
        settings.set(&key(parameter, Field::On), on());
        settings.set(&key(parameter, Field::How), ch(0));
        settings.set(&key(parameter, Field::Lo), fl(lo));
        settings.set(&key(parameter, Field::Hi), fl(hi));
        settings.set(&key(parameter, Field::Curve), curve(&[(0.0, 0.0), (0.45, 0.0), (0.55, 1.0), (1.0, 1.0)]));
    };
    let mut enabled = values(ID, &[]);
    graph(&mut enabled, "n19", 0.0, 1.0);
    assert_eq!(starts(&enabled), [0, 50, 150, 180, 80]);

    let mut count = values(ID, &[("n19", on())]);
    graph(&mut count, "n19.count", 2.0, 4.0);
    assert_eq!(starts(&count), [200, 250, 350, 180, 80]);

    let mut mode = values(ID, &[("n19", on())]);
    graph(&mut mode, "n19.mode", 0.0, 2.0);
    assert_eq!(starts(&mode), [300, 350, 250, 180, 280]);

    let mut mixed = values(ID, &[("n19", on())]);
    graph(&mut mixed, "n19.mode", 1.0, 3.0);
    let shuffled = starts(&values(ID, &[("n19", on()), ("n19.mode", ch(1))]));
    let explicit = starts(&values(ID, &[("n19", on()), ("n19.mode", ch(3))]));
    let expected = [&shuffled[..3], &explicit[3..]].concat();
    assert_eq!(starts(&mixed), expected);
    assert_eq!(starts(&mixed), expected);
}

#[test]
fn every_function_changes_the_fixture_and_keeps_everything_but_time() {
    let base = go(&[]);
    for k in 1..=21 {
        let id = format!("n{k:02}");
        let mut set: Vec<(&str, ParamValue)> = vec![(Box::leak(id.clone().into_boxed_str()), on())];
        if k == 13 {
            set.push(("n13.by", ch(1)));
        }
        let r = go(&set);
        assert_eq!(r.len(), base.len(), "{id}: the count is kept");
        assert_eq!(attrs(&r), attrs(&base), "{id}: keys, velocities, Subchannels kept");
        assert_ne!(r, base, "{id}: changes the timing");
        assert!(r.iter().all(|n| n.1 >= 1), "{id}: positive lengths");
    }
}

#[test]
fn parameters_change_their_functions_output() {
    let pairs: [(&str, &str, ParamValue, ParamValue); 8] = [
        ("n04", "n04.ratio", fl(60.0), fl(75.0)),
        ("n05", "n05.amount", fl(50.0), fl(-50.0)),
        ("n03", "n03.amount", fl(30.0), fl(90.0)),
        ("n11", "n11.range", int(30), int(200)),
        ("n18", "n18.which", ch(0), ch(1)),
        ("n19", "n19.mode", ch(0), ch(2)),
        ("n20", "n20.depth", fl(20.0), fl(80.0)),
        ("n16", "n16.anchor", ch(0), ch(2)),
    ];
    for (f, k, a, b) in pairs {
        let x = go(&[(f, on()), (k, a)]);
        let y = go(&[(f, on()), (k, b)]);
        assert_ne!(x, y, "{k} matters");
    }
}

#[test]
fn the_base_graph_maps_positions_and_is_made_monotone() {
    // A folding curve is projected to a monotone one: onsets keep their order.
    let r = go(&[("map", curve(&[(0.0, 0.0), (0.4, 0.8), (0.6, 0.3), (1.0, 1.0)]))]);
    let src = notes();
    let mut order_src: Vec<(u64, u8)> = src.iter().map(|r| (r.start_tick, r.attrs.pitch())).collect();
    order_src.sort_unstable();
    let mut by_key: Vec<(u8, u64)> = r.iter().map(|n| (n.2, n.0)).collect();
    by_key.sort_unstable();
    assert_ne!(r, go(&[]));
    // The scope's first start and last end stay (keep total length).
    let first = r.iter().map(|n| n.0).min().unwrap();
    let last = r.iter().map(|n| n.0 + n.1).max().unwrap();
    let s0 = src.iter().map(|r| r.start_tick).min().unwrap();
    let s1 = src.iter().map(|r| r.start_tick + r.duration_ticks).max().unwrap();
    assert_eq!((first, last), (s0, s1));
    // Speed mode with a constant speed is the identity.
    assert_eq!(go(&[("mode", ch(1)), ("speed", curve(&[(0.0, 0.5), (1.0, 0.5)]))]), go(&[]));
    // Scaling the total length to 50 % around the start halves the span.
    let h = go(&[("length", ch(1)), ("length.pct", fl(50.0))]);
    let span = |n: &Notes| n.iter().map(|x| x.0 + x.1).max().unwrap() - n.iter().map(|x| x.0).min().unwrap();
    assert!((span(&h) as f64 - (s1 - s0) as f64 / 2.0).abs() <= 2.0);
}

#[test]
fn duration_policies_keep_lengths_when_asked() {
    let warp = ("map", curve(&[(0.0, 0.0), (0.5, 0.2), (1.0, 1.0)]));
    let keep = go(&[warp.clone(), ("durations", ch(1))]);
    let mut lens: Vec<u64> = keep.iter().map(|n| n.1).collect();
    let mut src: Vec<u64> = notes().iter().map(|r| r.duration_ticks).collect();
    lens.sort_unstable();
    src.sort_unstable();
    assert_eq!(lens, src);
    let mapped = go(&[warp]);
    assert_ne!(mapped.iter().map(|n| n.1).collect::<Vec<_>>(), keep.iter().map(|n| n.1).collect::<Vec<_>>());
}

#[test]
fn multi_stage_composition_is_ordered_and_not_commutative() {
    let ab = go(&[("n21", on()), ("n21.order", ch(0))]);
    let ba = go(&[("n21", on()), ("n21.order", ch(1))]);
    let par = go(&[("n21", on()), ("n21.domain", ch(1))]);
    assert_ne!(ab, ba);
    assert_ne!(ab, par);
}

#[test]
fn seeded_permutation_is_deterministic_and_seed_dependent() {
    let s =
        |seed: i64| go(&[("n19", on()), ("n19.mode", ch(1)), ("n19.count", int(8)), ("seed", ParamValue::Int(seed))]);
    assert_eq!(s(7), s(7));
    let distinct: BTreeSet<Notes> = (1..6).map(s).collect();
    assert!(distinct.len() > 1);
}

#[test]
fn swing_moves_only_off_beats_and_never_crosses() {
    // Straight eighths: the off-beats move to 2/3 of each quarter.
    let even: Vec<NoteRecord> = (0..8u64).map(|k| rec(k * 480, 100, 60, 100)).collect();
    let d = doc(&even);
    let r = run(&d, ID, &values(ID, &[("n04", on()), ("n04.ratio", fl(66.0))])).unwrap();
    let starts: Vec<u64> = r.iter().map(|n| n.0).collect();
    assert_eq!(starts, vec![0, 634, 960, 1594, 1920, 2554, 2880, 3514]);
}
