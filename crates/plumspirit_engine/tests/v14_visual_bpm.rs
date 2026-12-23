//! v1.4 P14-VBPM-03: Visual BPM Manipulation over a whole document.
//!
//! The oracle reads the song-level placed notes and events of the document before and after, and integrates each
//! document's own Conductor tempo points with a clock written here (closed-form logarithm for ramps, plain sums for
//! steps) — not with the planner's `TempoMap`.

mod common;

use common::*;
use plumspirit_engine::editor::NoteTarget;
use plumspirit_engine::editor::clips::{add_clip, duplicate_clips, set_looping, slice_clips};
use plumspirit_engine::editor::visual_bpm::plan_visual_bpm;
use plumspirit_engine::editor::visual_bpm::{VbpmRegion, plan_regional_visual_bpm, regional_tempo_curve};
use plumspirit_engine::history::{History, Operation};
use plumspirit_engine::model::conductor::{Interp, TempoPoint, tempo_bpm_f64};
use plumspirit_engine::model::retime::{self, ONE_MS_FX};
use plumspirit_engine::model::{Bpm, ContentRef, PlacedLane, PlacedNotes, PlumDocument, RawEvent, RawKind, TempoValue};

/// Seconds at `tick` for `points` at `ppqn` (independent of TempoMap).
fn seconds(points: &[TempoPoint], ppqn: u32, tick: u64) -> f64 {
    let p = f64::from(ppqn);
    let mut acc = 0.0;
    for (i, pt) in points.iter().enumerate() {
        if tick <= pt.tick {
            break;
        }
        let next = points.get(i + 1);
        let b = next.map_or(tick, |n| n.tick.min(tick));
        let x = (b - pt.tick) as f64;
        let b0 = tempo_bpm_f64(pt.value);
        acc += match (pt.interp, next) {
            (Interp::Linear, Some(n)) if tempo_bpm_f64(n.value) != b0 => {
                let slope = (tempo_bpm_f64(n.value) - b0) / (n.tick - pt.tick) as f64;
                60.0 / (p * slope) * ((b0 + slope * x) / b0).ln()
            }
            _ => x * 60.0 / (b0 * p),
        };
    }
    acc
}

fn ppqn_of(d: &PlumDocument) -> u32 {
    match d.division().kind() {
        plumspirit_engine::model::TimingKind::Ppqn(p) => p,
        _ => panic!("metrical"),
    }
}

/// Every placed note of every track as (start s, end s, pitch, channel), sorted.
fn heard(d: &PlumDocument) -> Vec<(f64, f64, u8, u8)> {
    let pts = d.conductor().tempo_points().to_vec();
    let p = ppqn_of(d);
    let mut out = Vec::new();
    for i in 0..d.track_count() {
        let lanes: Vec<PlacedLane> = d.placed_contents(i).iter().map(PlacedLane::of).collect();
        for r in PlacedNotes::new(&lanes) {
            out.push((
                seconds(&pts, p, r.start_tick),
                seconds(&pts, p, r.start_tick + r.duration_ticks),
                r.attrs.pitch(),
                r.attrs.channel(),
            ));
        }
    }
    // By pitch and channel first: two notes within 1 ms of each other may
    // swap places in time order without either moving more than 1 ms.
    out.sort_by(|a, b| (a.2, a.3, a.0).partial_cmp(&(b.2, b.3, b.0)).unwrap());
    out
}

fn event_seconds(d: &PlumDocument) -> Vec<f64> {
    let pts = d.conductor().tempo_points().to_vec();
    let p = ppqn_of(d);
    let mut v: Vec<f64> = d
        .tracks()
        .iter()
        .flat_map(|t| t.events.events().iter().map(|e| e.tick).collect::<Vec<_>>())
        .map(|t| seconds(&pts, p, t))
        .collect();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v
}

fn bpm(v: u64) -> TempoValue {
    TempoValue::Bpm(Bpm::from_integer(v).unwrap())
}

fn conductor(d: &mut PlumDocument, h: &mut History, tick: u64, v: TempoValue, i: Interp) {
    let e = d.conductor().prepare_set_tempo(None, tick, v, i).unwrap();
    h.apply(d, Operation::Conductor { edit: e, label: "t" }).unwrap();
}

fn song(ppqn: u32) -> (PlumDocument, History) {
    let q = u64::from(ppqn);
    let mut d = PlumDocument::new_project("vbpm".into(), Bpm::DEFAULT, ppqn);
    d.add_track().unwrap();
    let mut h = History::default();
    for i in 0..2usize {
        let recs: Vec<_> =
            (0..300u64).map(|k| rec(k * q / 4 + i as u64, q / 8 + k % 13, 40 + (k % 40) as u8)).collect();
        let t = d.track_mut(i).unwrap();
        t.notes.insert_sorted_batch(&recs, false).unwrap();
        for k in 0..60u64 {
            t.events
                .push(RawEvent {
                    tick: k * q / 2 + 3,
                    anchor: 0,
                    kind: RawKind::Channel { status: 0xB0, data: [7, (k % 128) as u8] },
                })
                .unwrap();
        }
    }
    d.track_mut(0).unwrap().end_of_track_tick = Some(80 * q);
    conductor(&mut d, &mut h, 8 * q, bpm(90), Interp::Linear);
    conductor(&mut d, &mut h, 24 * q, bpm(150), Interp::Step);
    let e = d.conductor().prepare_set_signature(None, 12 * q, 3, 2).unwrap();
    h.apply(&mut d, Operation::Conductor { edit: e, label: "m" }).unwrap();
    let e = d.conductor().prepare_set_marker(None, 2 * q + 3, Some(6 * q + 5), "Verse").unwrap();
    h.apply(&mut d, Operation::Conductor { edit: e, label: "k" }).unwrap();
    d.project_mut().looping.range = Some((q + 1, 9 * q + 3));
    (d, h)
}

fn apply(d: &mut PlumDocument, h: &mut History, target: &[TempoPoint], ppqn: u32) {
    let plan = plan_visual_bpm(d, target, ppqn).unwrap();
    plan.report.check(false).unwrap();
    h.apply(d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" }).unwrap();
    d.validate_clips().unwrap();
    for t in d.tracks() {
        t.notes.validate().unwrap();
    }
}

fn assert_heard_within(before: &[(f64, f64, u8, u8)], after: &[(f64, f64, u8, u8)], tol: f64) {
    assert_eq!(before.len(), after.len());
    for (a, b) in before.iter().zip(after) {
        assert_eq!((a.2, a.3), (b.2, b.3));
        assert!((a.0 - b.0).abs() <= tol, "onset {a:?} → {b:?}");
        assert!((a.1 - b.1).abs() <= tol, "release {a:?} → {b:?}");
        assert!(((a.1 - a.0) - (b.1 - b.0)).abs() <= tol, "length {a:?} → {b:?}");
    }
}

#[test]
fn constant_120_to_240_doubles_every_tick_and_keeps_every_time() {
    let mut d = PlumDocument::new_project("c".into(), Bpm::DEFAULT, 960);
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&[rec(960, 480, 60), rec(1440, 1, 61)], false).unwrap();
    let before = heard(&d);
    let mut h = History::default();
    let target = vec![retime::point(0, bpm(240), Interp::Step)];
    apply(&mut d, &mut h, &target, 960);
    let n: Vec<(u64, u64)> = d.tracks()[0].notes.iter().map(|v| (v.start_tick, v.duration_ticks)).collect();
    assert_eq!(n, vec![(1920, 960), (2880, 2)]);
    assert_eq!(heard(&d), before, "exact: 0.5 s onset and 0.25 s length kept");
    assert_eq!(d.conductor().tempo_points().len(), 1);
    assert_eq!(tempo_bpm_f64(d.conductor().tempo_points()[0].value), 240.0);
}

#[test]
fn wild_curve_keeps_notes_events_and_conductor_in_time_and_undo_is_exact() {
    let (mut d, mut h) = song(960);
    let fp = d.state_fingerprint();
    let before = heard(&d);
    let ev_before = event_seconds(&d);
    let marker_s = seconds(d.conductor().tempo_points(), 960, d.conductor().markers()[0].start);
    // Slow-fast-slow with ramps and a stair, at a PPQN that guarantees 1 ms.
    let target = vec![
        retime::point(0, bpm(40), Interp::Linear),
        retime::point(30_000, bpm(400), Interp::Linear),
        retime::point(90_000, bpm(55), Interp::Step),
        retime::point(120_000, bpm(260), Interp::Step),
        retime::point(150_000, bpm(33), Interp::Step),
    ];
    let plan = plan_visual_bpm(&d, &target, 2000).unwrap();
    assert!(plan.report.retime.within(ONE_MS_FX), "{:?}", plan.report.lines());
    assert_eq!(plan.report.notes, 600);
    assert_eq!(plan.report.events, 120);
    assert!(!plan.report.lines().is_empty());
    apply(&mut d, &mut h, &target, 2000);
    assert_eq!(ppqn_of(&d), 2000);
    assert_heard_within(&before, &heard(&d), 1e-3);
    let ev_after = event_seconds(&d);
    assert_eq!(ev_before.len(), ev_after.len());
    for (a, b) in ev_before.iter().zip(&ev_after) {
        assert!((a - b).abs() <= 1e-3, "event {a} → {b}");
    }
    let m = seconds(d.conductor().tempo_points(), 2000, d.conductor().markers()[0].start);
    assert!((m - marker_s).abs() <= 1e-3);
    // The grid really changed: ticks are not a constant multiple.
    let t0: Vec<u64> = d.tracks()[0].notes.iter().map(|v| v.start_tick).collect();
    let ratio = |i: usize| t0[i] as f64 / (i as f64 * 240.0).max(1.0);
    assert!((ratio(50) - ratio(250)).abs() > 0.1);
    // One Undo restores the document exactly; Redo reapplies.
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), fp);
    h.redo(&mut d).unwrap();
    assert_heard_within(&before, &heard(&d), 1e-3);
}

#[test]
fn a_clip_placed_once_moves_with_its_window_and_keeps_its_notes_in_time() {
    let (mut d, mut h) = song(960);
    let q = 960u64;
    let op = add_clip(&d, 1, 40 * q, 8 * q).unwrap();
    h.apply(&mut d, op).unwrap();
    let content = d.clips().contents()[0].id;
    for k in 0..32u64 {
        h.apply(
            &mut d,
            Operation::InsertNote {
                track: NoteTarget::Content { host: 1, content },
                record: rec(k * q / 4 + 1, q / 8, 70 + (k % 12) as u8),
            },
        )
        .unwrap();
    }
    let before = heard(&d);
    let target = vec![retime::point(0, bpm(200), Interp::Linear), retime::point(50_000, bpm(70), Interp::Step)];
    apply(&mut d, &mut h, &target, 960);
    assert_heard_within(&before, &heard(&d), 1e-3);
    let p = &d.clips().placements_of(ContentRef::Owned(content))[0];
    assert!(p.start != 40 * q, "the clip moved on the new grid");
}

#[test]
fn a_rounded_clip_boundary_cannot_hide_a_playing_note() {
    let mut d = PlumDocument::new_project("trimmed clip".into(), Bpm::DEFAULT, 960);
    let mut h = History::default();
    let op = add_clip(&d, 0, 0, 3).unwrap();
    h.apply(&mut d, op).unwrap();
    let content = d.clips().contents()[0].id;
    h.apply(&mut d, Operation::InsertNote { track: NoteTarget::Content { host: 0, content }, record: rec(2, 4, 60) })
        .unwrap();
    let before = d.state_fingerprint();
    assert_eq!(heard(&d).len(), 1);

    // At one third of the PPQN, note start 2 and trim end 3 both map to tick 1.
    // The note is still representable but would leave the half-open window.
    let target = d.conductor().tempo_points().to_vec();
    let why = plan_visual_bpm(&d, &target, 320).err().expect("unsafe plan accepted");
    assert!(why.contains("clip window") && why.contains("note"), "{why}");
    assert_eq!(d.state_fingerprint(), before);
    apply(&mut d, &mut h, &target, 1_920);
    assert_eq!(heard(&d).len(), 1);
}

#[test]
fn a_rounded_clip_boundary_cannot_hide_a_controller_event() {
    let mut d = PlumDocument::new_project("trimmed controller".into(), Bpm::DEFAULT, 960);
    let mut h = History::default();
    let mut op = add_clip(&d, 0, 0, 3).unwrap();
    let Operation::SetClips { contents, .. } = &mut op else {
        panic!("clip insertion must supply its content");
    };
    contents[0]
        .events
        .push(RawEvent { tick: 2, anchor: 0, kind: RawKind::Channel { status: 0xB0, data: [7, 100] } })
        .unwrap();
    h.apply(&mut d, op).unwrap();
    let (_, before) = smf_heard(&export(&d));
    assert_eq!(before.len(), 1);

    let target = d.conductor().tempo_points().to_vec();
    let why = plan_visual_bpm(&d, &target, 320).err().expect("unsafe plan accepted");
    assert!(why.contains("MIDI channel event"), "{why}");
    apply(&mut d, &mut h, &target, 1_920);
    let (_, after) = smf_heard(&export(&d));
    assert_eq!(before, after);
}

#[test]
fn exact_step_scaling_preserves_linked_and_looping_placements() {
    let q = 960;
    let mut d = PlumDocument::new_project("linked loop".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    let mut op = add_clip(&d, 0, 2 * q, 13 * q).unwrap();
    let Operation::SetClips { contents, .. } = &mut op else {
        panic!("clip insertion must supply its content");
    };
    contents[0].notes.insert_sorted_batch(&[rec(q / 3, q / 4, 60)], false).unwrap();
    contents[0]
        .events
        .push(RawEvent { tick: q / 3, anchor: 0, kind: RawKind::Channel { status: 0xB0, data: [7, 100] } })
        .unwrap();
    h.apply(&mut d, op).unwrap();
    let content = ContentRef::Owned(d.clips().contents()[0].id);
    let id = d.clips().placements_of(content)[0].id;
    let op = set_looping(&d, &[id], true).unwrap();
    h.apply(&mut d, op).unwrap();
    let op = duplicate_clips(&d, &[(id, 0, 30 * q)], true).unwrap();
    h.apply(&mut d, op).unwrap();
    conductor(&mut d, &mut h, 8 * q, bpm(150), Interp::Step);
    let placements = d.clips().placements_of(content);
    let (src_notes, src_cc) = smf_heard(&export(&d));
    assert!(src_notes.len() > placements.len());
    let before = d.state_fingerprint();
    let target = [
        retime::point(0, TempoValue::Micros(250_000), Interp::Step),
        retime::point(16 * q, TempoValue::Micros(200_000), Interp::Step),
    ];

    let plan = plan_visual_bpm(&d, &target, q as u32).unwrap();
    plan.report.check(false).unwrap();
    assert_eq!(plan.report.shared_placements, 2);
    apply(&mut d, &mut h, &target, q as u32);
    assert_eq!(d.clips().contents().len(), 1);
    let moved = d.clips().placements_of(content);
    assert_eq!(moved.len(), placements.len());
    for (old, new) in placements.iter().zip(&moved) {
        assert_eq!((new.id, new.content), (old.id, old.content));
        assert_eq!(new.start, old.start * 2);
        assert_eq!(new.length, old.length.map(|l| l * 2));
        assert_eq!(new.looping.unwrap().len, old.looping.unwrap().len * 2);
    }
    let (dst_notes, dst_cc) = smf_heard(&export(&d));
    assert!(worst(&src_notes, &dst_notes) < 1e-9);
    assert_eq!(src_cc, dst_cc);
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), before);
}

#[test]
fn nonlinear_loop_repeats_keep_window_events_and_reuse_equal_content() {
    use plumspirit_engine::model::LoopRegion;

    let q = 960;
    for (change, distinct) in [(32 * q, true), (128 * q, false)] {
        let mut d = PlumDocument::new_project("trimmed loop".into(), Bpm::DEFAULT, q as u32);
        let mut h = History::default();
        let mut op = add_clip(&d, 0, 2 * q, 13 * q).unwrap();
        let Operation::SetClips { contents, layout, .. } = &mut op else {
            panic!("clip insertion must supply its layout and content");
        };
        let p = &mut layout.placements[0];
        p.offset = q / 2;
        p.looping = Some(LoopRegion { start: q / 4, len: 4 * q });
        let id = p.id;
        contents[0]
            .notes
            .insert_sorted_batch(
                &[
                    rec(q / 3, q / 4, 60), // Outside the first repeat's trimmed start.
                    rec(4 * q, q / 2, 61), // Gate crosses a repeat seam.
                ],
                false,
            )
            .unwrap();
        for (tick, amount) in [(q / 3, 80), (4 * q, 100), (4 * q + q / 4, 110)] {
            contents[0]
                .events
                .push(RawEvent { tick, anchor: 0, kind: RawKind::Channel { status: 0xB0, data: [7, amount] } })
                .unwrap();
        }
        h.apply(&mut d, op).unwrap();
        let before = d.state_fingerprint();
        let (notes, controls) = smf_heard(&export(&d));
        assert_eq!(notes.len(), 6);
        assert_eq!(controls.len(), notes.len());
        let target = [
            retime::point(0, TempoValue::Micros(250_000), Interp::Step),
            retime::point(change, TempoValue::Micros(750_000), Interp::Step),
        ];
        let plan = plan_visual_bpm(&d, &target, (2 * q) as u32).unwrap();
        plan.report.check(false).unwrap();
        assert_eq!((plan.report.expanded_loops, plan.report.extra_loop_placements), (1, 3));
        assert_eq!(plan.report.separated_contents > 0, distinct);

        h.apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" }).unwrap();
        d.validate_clips().unwrap();
        assert_eq!(d.clips().explicit_placements().len(), 4);
        assert_eq!(d.clips().explicit_placements()[0].id, id);
        assert!(d.clips().explicit_placements().iter().all(|p| !p.loops()));
        assert_eq!(d.clips().contents().len() > 1, distinct);
        let bytes = export(&d);
        let (retimed_notes, retimed_controls) = smf_heard(&bytes);
        assert!(worst(&notes, &retimed_notes) <= 1e-3);
        assert_eq!(controls.len(), retimed_controls.len());
        for (a, b) in controls.iter().zip(retimed_controls) {
            assert!((a - b).abs() <= 1e-3);
        }
        h.undo(&mut d).unwrap();
        assert_eq!(d.state_fingerprint(), before);
        assert!(d.clips().explicit_placements()[0].loops());
        h.redo(&mut d).unwrap();
        assert_eq!(export(&d), bytes);
    }
}

#[test]
fn retime_preserves_hidden_content_before_song_zero_and_only_plays_the_clip_window() {
    let q = 960;
    let mut d = PlumDocument::new_project("left trimmed content".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    let mut op = add_clip(&d, 0, q / 2, 3 * q).unwrap();
    let Operation::SetClips { contents, layout, .. } = &mut op else { panic!("clip insertion") };
    layout.placements[0].offset = q;
    contents[0]
        .notes
        .insert_sorted_batch(
            &[
                rec(q / 4, q, 59), // Its release crosses song zero, while the start is hidden.
                rec(q + 1, q / 4, 60),
                rec(2 * q, q, 61),
            ],
            false,
        )
        .unwrap();
    for (tick, value) in [(q / 4, 95), (q, 100), (2 * q, 110)] {
        contents[0]
            .events
            .push(RawEvent { tick, anchor: 0, kind: RawKind::Channel { status: 0xB0, data: [7, value] } })
            .unwrap();
    }
    h.apply(&mut d, op).unwrap();
    let (original_notes, original_controls) = read_smf(&export(&d));
    assert_eq!((original_notes.len(), original_controls.len()), (2, 2));
    let before = d.state_fingerprint();
    let targets = [
        vec![retime::point(0, TempoValue::Micros(500_000), Interp::Step)],
        vec![
            retime::point(0, TempoValue::Micros(250_000), Interp::Step),
            retime::point(5 * q, TempoValue::Micros(750_000), Interp::Step),
        ],
    ];
    for (target, start, offset) in [(&targets[0], q, 2 * q), (&targets[1], 2 * q, 3 * q)] {
        let plan = plan_visual_bpm(&d, target, (2 * q) as u32).unwrap();
        plan.report.check(false).unwrap();
        h.apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" }).unwrap();
        d.validate_clips().unwrap();
        let placement = &d.clips().explicit_placements()[0];
        assert_eq!((placement.start, placement.offset), (start, offset));
        let content = &d.clips().contents()[0];
        assert_eq!(content.notes.len(), 3);
        assert_eq!(content.notes.iter().next().unwrap().start_tick, q / 2);
        assert_eq!(content.events.len(), 3);
        let (notes, controls) = read_smf(&export(&d));
        assert!(worst(&original_notes, &notes) <= 1e-3);
        assert_same_controls(&original_controls, &controls);
        h.undo(&mut d).unwrap();
        assert_eq!(d.state_fingerprint(), before);
    }
}

#[test]
fn a_hidden_note_must_not_round_onto_a_clip_start_at_song_zero() {
    let mut d = PlumDocument::new_project("no note before zero".into(), Bpm::DEFAULT, 960);
    let mut h = History::default();
    let mut op = add_clip(&d, 0, 0, 960).unwrap();
    let Operation::SetClips { contents, layout, .. } = &mut op else { panic!("clip insertion") };
    layout.placements[0].offset = 2;
    contents[0].notes.insert_sorted_batch(&[rec(1, 100, 60)], false).unwrap();
    h.apply(&mut d, op).unwrap();
    let before = d.state_fingerprint();
    let target = [retime::point(0, TempoValue::Micros(500_000), Interp::Step)];
    let error = plan_visual_bpm(&d, &target, 240).err().unwrap();
    assert!(error.contains("Rounding the clip window"), "{error}");
    assert_eq!(d.state_fingerprint(), before);
}

#[test]
fn nonlinear_loop_expansion_builds_every_repeat() {
    use plumspirit_engine::model::{LoopRegion, clip::MAX_LOOP_REPEATS};

    let q = 960;
    let mut d = PlumDocument::new_project("many repeats".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    let mut op = add_clip(&d, 0, 0, q * MAX_LOOP_REPEATS).unwrap();
    let Operation::SetClips { contents, layout, .. } = &mut op else {
        panic!("clip insertion must supply its layout and content");
    };
    layout.placements[0].looping = Some(LoopRegion { start: 0, len: q });
    let notes: Vec<_> = (0..20).map(|t| rec(t, 20, 60)).collect();
    contents[0].notes.insert_sorted_batch(&notes, false).unwrap();
    h.apply(&mut d, op).unwrap();
    let before = d.state_fingerprint();
    let target = [
        retime::point(0, TempoValue::Micros(250_000), Interp::Step),
        retime::point(2 * q, TempoValue::Micros(500_000), Interp::Step),
    ];
    plan_visual_bpm(&d, &target, q as u32).expect("65,536 repeats are built");
    assert_eq!(d.state_fingerprint(), before);
}

fn volume_steps(q: u64) -> plumspirit_engine::editor::autoclips::AutoClip {
    use plumspirit_engine::editor::{autoclips, automation};
    use plumspirit_engine::model::ContentId;
    autoclips::AutoClip {
        id: 0,
        name: "Volume accents".into(),
        color: None,
        content: ContentId(0),
        param: automation::Param::Cc(7),
        channels: 1,
        length: 2 * q,
        points: vec![
            automation::AutoPoint { at: 0, value: 0.25, tension: 0.0 },
            automation::AutoPoint { at: q, value: 0.5, tension: 0.0 },
            automation::AutoPoint { at: 2 * q, value: 0.75, tension: 0.0 },
        ],
        interp: automation::Interp::Step,
        range: (0, 127),
    }
}

#[test]
fn nonlinear_linked_automation_keeps_editable_recipes_and_exported_controls() {
    use plumspirit_engine::editor::autoclips;
    use plumspirit_engine::model::placed::is_automation;
    let q = 960;
    let mut d = PlumDocument::new_project("linked automation".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    let (op, id) = autoclips::create(&d, 0, q, volume_steps(q)).unwrap();
    h.apply(&mut d, op).unwrap();
    let mut layout = d.clips().layout();
    let trimmed = &mut layout.placements[0];
    trimmed.start += q / 2;
    trimmed.offset = q / 2;
    trimmed.length = Some(3 * q / 2);
    h.apply(&mut d, Operation::SetClips { layout: Box::new(layout), contents: Vec::new(), label: "Trim automation" })
        .unwrap();
    let op = autoclips::place(&d, id, 0, &[10 * q, 14 * q]).unwrap();
    h.apply(&mut d, op).unwrap();

    let (_, original_messages) = read_smf(&export(&d));
    assert_eq!(original_messages.len(), 9); // Includes chased start and inclusive end.
    let before = d.state_fingerprint();
    let target = [
        retime::point(0, TempoValue::Micros(250_000), Interp::Step),
        retime::point(12 * q, TempoValue::Micros(750_000), Interp::Step),
    ];
    let plan = plan_visual_bpm(&d, &target, (2 * q) as u32).unwrap();
    plan.report.check(false).unwrap();
    assert_eq!(plan.report.separated_contents, 1);
    assert_eq!(plan.report.shared_placements, 2);
    h.apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" }).unwrap();
    d.validate_clips().unwrap();
    let library = autoclips::library(&d);
    assert_eq!(library.clips.len(), 2);
    let first = library.get(id).unwrap();
    let second = library.get(id + 1).unwrap();
    assert_eq!(first.length, 8 * q);
    assert_eq!(first.points[1].at, 4 * q);
    assert_eq!(second.length, 8 * q / 3);
    assert_eq!(second.points[1].at, 4 * q / 3);
    assert_eq!(autoclips::placements(&d, first).len(), 1);
    assert_eq!(autoclips::placements(&d, second).len(), 2);
    assert!(d.clips().contents().iter().all(|content| is_automation(&content.events)));

    let bytes = export(&d);
    assert_same_controls(&original_messages, &read_smf(&bytes).1);
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), before);
    h.redo(&mut d).unwrap();
    assert_eq!(autoclips::library(&d), library);
    assert_eq!(export(&d), bytes);
}

#[test]
fn nonlinear_automation_loops_keep_end_values_before_the_next_repeat() {
    use plumspirit_engine::editor::autoclips;
    use plumspirit_engine::model::LoopRegion;

    let q = 960;
    let mut d = PlumDocument::new_project("looped automation".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    let (op, id) = autoclips::create(&d, 0, q, volume_steps(q)).unwrap();
    h.apply(&mut d, op).unwrap();
    let mut layout = d.clips().layout();
    let p = &mut layout.placements[0];
    p.start += q / 2;
    p.offset = q / 2;
    p.length = Some(5 * q);
    p.looping = Some(LoopRegion { start: 0, len: 2 * q });
    let first = p.id;
    h.apply(&mut d, Operation::SetClips { layout: Box::new(layout), contents: Vec::new(), label: "Loop automation" })
        .unwrap();
    let (_, controls) = read_smf(&export(&d));
    assert_eq!(controls.len(), 8);
    assert_eq!(controls[2].0, controls[3].0);
    assert_eq!((controls[2].3, controls[3].3), (95, 32));
    let before = d.state_fingerprint();
    let target = [
        retime::point(0, TempoValue::Micros(250_000), Interp::Step),
        retime::point(14 * q, TempoValue::Micros(750_000), Interp::Step),
    ];
    let plan = plan_visual_bpm(&d, &target, (2 * q) as u32).unwrap();
    plan.report.check(false).unwrap();
    assert_eq!(plan.report.extra_loop_placements, 2);
    assert_eq!(plan.report.separated_contents, 2);
    h.apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" }).unwrap();
    d.validate_clips().unwrap();
    assert_eq!(d.clips().explicit_placements()[0].id, first);
    assert_eq!(autoclips::library(&d).clips.len(), 3);
    assert_same_controls(&controls, &read_smf(&export(&d)).1);
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), before);

    // A new ID for the second repeat would sort after this linked placement,
    // which originally followed the older loop at their shared start.
    let op = autoclips::place(&d, id, 0, &[3 * q]).unwrap();
    h.apply(&mut d, op).unwrap();
    let before = d.state_fingerprint();
    let error = plan_visual_bpm(&d, &target, (2 * q) as u32).err().unwrap();
    assert!(error.contains("reorder playback"), "{error}");
    assert_eq!(d.state_fingerprint(), before);
}

#[test]
fn a_nonlinear_map_keeps_a_split_clips_shared_content_and_midi_times() {
    let q = 960;
    let mut d = PlumDocument::new_project("linked split".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    let mut op = add_clip(&d, 0, 2 * q, 8 * q).unwrap();
    let Operation::SetClips { contents, .. } = &mut op else {
        panic!("clip insertion must supply its content");
    };
    contents[0].notes.insert_sorted_batch(&[rec(q, q / 4, 60), rec(7 * q, q / 2, 64)], false).unwrap();
    for tick in [q, 7 * q] {
        contents[0]
            .events
            .push(RawEvent { tick, anchor: 0, kind: RawKind::Channel { status: 0xB0, data: [7, 100] } })
            .unwrap();
    }
    h.apply(&mut d, op).unwrap();
    let content = ContentRef::Owned(d.clips().contents()[0].id);
    let id = d.clips().placements_of(content)[0].id;
    let op = slice_clips(&d, &[id], 6 * q).unwrap();
    h.apply(&mut d, op).unwrap();
    let placements = d.clips().placements_of(content);
    assert_eq!(placements.len(), 2);
    let fingerprint = d.state_fingerprint();
    let (source_notes, source_cc) = smf_heard(&export(&d));
    assert_eq!((source_notes.len(), source_cc.len()), (2, 2));

    let target = [
        retime::point(0, TempoValue::Micros(600_000), Interp::Step),
        retime::point(5 * q, TempoValue::Micros(375_000), Interp::Step),
    ];
    let plan = plan_visual_bpm(&d, &target, 2 * q as u32).unwrap();
    assert_eq!(plan.report.shared_placements, 2);
    apply(&mut d, &mut h, &target, 2 * q as u32);
    assert_eq!(d.clips().contents().len(), 1);
    let moved = d.clips().placements_of(content);
    assert_eq!(moved.iter().map(|p| p.id).collect::<Vec<_>>(), placements.iter().map(|p| p.id).collect::<Vec<_>>());
    assert_eq!(moved[0].start, moved[1].start - moved[1].offset);
    assert_eq!(moved[0].start + moved[0].length.unwrap(), moved[1].start);
    let (notes, cc) = smf_heard(&export(&d));
    assert!(worst(&source_notes, &notes) <= 1e-3);
    assert_eq!(cc.len(), source_cc.len());
    assert!(cc.iter().zip(source_cc).all(|(a, b)| (a - b).abs() <= 1e-3));
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), fingerprint);
}

#[test]
fn different_local_maps_copy_only_the_contents_that_need_it() {
    let q = 960;
    let mut d = PlumDocument::new_project("different linked clip timings".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    let mut op = add_clip(&d, 0, q / 2, q).unwrap();
    let Operation::SetClips { contents, .. } = &mut op else {
        panic!("clip insertion must supply its content");
    };
    contents[0].name = Some("Shared phrase".into());
    contents[0].notes.insert_sorted_batch(&[rec(q / 8, q / 4, 60)], false).unwrap();
    contents[0]
        .events
        .push(RawEvent { tick: q / 2, anchor: 0, kind: RawKind::Channel { status: 0xB0, data: [7, 100] } })
        .unwrap();
    h.apply(&mut d, op).unwrap();
    let source_content = d.clips().contents()[0].id;
    let source = ContentRef::Owned(source_content);
    let id = d.clips().placements_of(source)[0].id;
    let op = duplicate_clips(&d, &[(id, 0, q), (id, 0, 4 * q)], true).unwrap();
    h.apply(&mut d, op).unwrap();
    let original_placements = d.clips().placements_of(source);
    let before = d.state_fingerprint();
    let (notes_before, cc_before) = smf_heard(&export(&d));
    assert_eq!((notes_before.len(), cc_before.len()), (3, 3));

    let target = [retime::point(0, bpm(120), Interp::Step), retime::point(2 * q, bpm(240), Interp::Step)];
    let stale = plan_visual_bpm(&d, &target, q as u32).unwrap();
    let plan = plan_visual_bpm(&d, &target, q as u32).unwrap();
    assert_eq!(d.state_fingerprint(), before);
    assert_eq!(plan.report.separated_contents, 1);
    assert_eq!(plan.report.shared_placements, 2);
    assert!(plan.report.separated_content_bytes > 0);
    assert_eq!(plan.report.source_seconds, 2.5);
    assert_eq!(plan.report.target_seconds, 2.5);
    plan.report.check(false).unwrap();
    h.apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM Manipulation" })
        .unwrap();
    d.validate_clips().unwrap();
    let after = d.state_fingerprint();
    assert_eq!(d.clips().contents().len(), 2);
    for p in original_placements.iter().filter(|p| p.start < 2 * q) {
        assert_eq!(d.clips().placement(p.id).unwrap().content, source);
    }
    let later = original_placements.iter().find(|p| p.start == 4 * q).unwrap().id;
    let late_placement = d.clips().placement(later).unwrap();
    let ContentRef::Owned(late_content) = late_placement.content else {
        panic!("independent content");
    };
    assert_ne!(late_content, source_content);
    let content = d.clips().content(late_content).unwrap();
    assert_eq!(content.name.as_deref(), Some("Shared phrase"));
    assert_eq!(late_placement.start, 6 * q);
    let note = content.notes.iter().next().unwrap();
    assert_eq!((note.start_tick, note.duration_ticks), (q / 4, q / 2));
    let (notes_after, cc_after) = smf_heard(&export(&d));
    assert!(worst(&notes_before, &notes_after) <= 1e-3);
    assert_eq!(cc_after.len(), cc_before.len());
    assert!(cc_after.iter().zip(cc_before).all(|(a, b)| (a - b).abs() <= 1e-3));
    let bytes = plumspirit_engine::native::project_to_bytes(&d).unwrap();
    let (reopened, _) = plumspirit_engine::native::project_from_bytes(&bytes).unwrap();
    assert_eq!(reopened.clips().placement(later).unwrap().content, late_placement.content);
    assert_eq!(export(&reopened), export(&d));
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), before);
    assert_eq!(d.clips().placements_of(source).len(), 3);
    h.redo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), after);
    d.validate_clips().unwrap();
    assert!(
        h.apply(
            &mut d,
            Operation::SetTimebase { timebase: Box::new(stale.timebase), label: "Visual BPM Manipulation" }
        )
        .is_err()
    );
    assert_eq!(d.state_fingerprint(), after);
}

#[test]
fn a_moved_primary_retimes_track_sysex_at_its_song_tick() {
    use plumspirit_engine::editor::clips::move_clips;
    use plumspirit_engine::midi::import_bytes;
    use plumspirit_engine::model::ClipId;

    let q = 960;
    let mut d = PlumDocument::new_project("global and clip events".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    let track = d.track_mut(0).unwrap();
    let id = track.id();
    track.notes.insert_sorted_batch(&[rec(q, q / 2, 60)], false).unwrap();
    track
        .events
        .push(RawEvent { tick: q, anchor: 0, kind: RawKind::Channel { status: 0xB0, data: [7, 100] } })
        .unwrap();
    let payload = track.events.store_payload(&[0x7d, 0x21, 0xf7]).unwrap();
    track.events.push(RawEvent { tick: 3 * q / 2, anchor: 0, kind: RawKind::SysEx { payload } }).unwrap();
    track.end_of_track_tick = Some(2 * q);
    let op = move_clips(&d, &[(ClipId::Primary(id), 0, 4 * q)]).unwrap();
    h.apply(&mut d, op).unwrap();
    let op = duplicate_clips(&d, &[(ClipId::Primary(id), 0, 0)], true).unwrap();
    h.apply(&mut d, op).unwrap();
    let state = d.state_fingerprint();

    let sysex = |doc: &PlumDocument| {
        let (readback, _) = import_bytes(&export(doc)).unwrap();
        let events: Vec<_> = readback
            .tracks()
            .iter()
            .flat_map(|track| {
                track.events.events().iter().filter_map(|e| match e.kind {
                    RawKind::SysEx { payload } => Some((
                        seconds(readback.conductor().tempo_points(), q as u32, e.tick),
                        track.events.payload(payload).to_vec(),
                    )),
                    _ => None,
                })
            })
            .collect();
        assert_eq!(events.len(), 1);
        events.into_iter().next().unwrap()
    };
    let before = sysex(&d);
    assert_eq!(before, (0.75, vec![0x7d, 0x21, 0xf7]));
    let (notes_before, cc_before) = smf_heard(&export(&d));
    let target = [retime::point(0, bpm(120), Interp::Step), retime::point(2 * q, bpm(240), Interp::Step)];
    apply(&mut d, &mut h, &target, q as u32);
    assert_eq!(sysex(&d), before);
    let (notes_after, cc_after) = smf_heard(&export(&d));
    assert_eq!(notes_after, notes_before);
    assert_eq!(cc_after, cc_before);
    assert_eq!(d.clips().contents().len(), 1);
    assert_eq!(d.clips().contents()[0].events.len(), 1);
    assert_eq!(d.tracks()[0].end_of_track_tick, Some(2 * q));
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), state);
}

#[test]
fn regional_visual_bpm_keeps_the_surrounding_tempo_and_midi_times() {
    let q = 960;
    let mut d = PlumDocument::new_project("selected time".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    conductor(&mut d, &mut h, q, bpm(96), Interp::Step);
    conductor(&mut d, &mut h, 4 * q, bpm(144), Interp::Step);
    d.track_mut(0)
        .unwrap()
        .notes
        .insert_sorted_batch(&[rec(q / 2, q, 60), rec(2 * q, 2 * q, 62), rec(5 * q, q, 64)], false)
        .unwrap();
    let original = d.state_fingerprint();
    let (before, _) = smf_heard(&export(&d));
    let replacement = [retime::point(0, bpm(192), Interp::Step)];
    let plan = plan_regional_visual_bpm(&d, (q, 3 * q), &replacement).unwrap();
    plan.report.check(false).unwrap();
    assert_eq!(plan.report.region, Some(VbpmRegion { start: q, source_end: 3 * q, target_end: 5 * q }));
    h.apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" }).unwrap();
    let curve: Vec<_> = d.conductor().tempo_points().iter().map(|p| (p.tick, p.value)).collect();
    assert_eq!(curve, vec![(0, bpm(120)), (q, bpm(192)), (5 * q, bpm(96)), (6 * q, bpm(144))]);
    let (after, _) = smf_heard(&export(&d));
    assert!(worst(&before, &after) <= 1e-3);
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), original);
}

#[test]
fn regional_visual_bpm_checks_each_ramp_join() {
    let q = 960;
    let mut d = PlumDocument::new_project("ramp joins".into(), Bpm::DEFAULT, q as u32);
    let mut h = History::default();
    conductor(&mut d, &mut h, 0, bpm(120), Interp::Linear);
    conductor(&mut d, &mut h, 6 * q, bpm(180), Interp::Step);
    let replacement = [retime::point(0, bpm(130), Interp::Step)];
    let (curve, region) = regional_tempo_curve(&d, (q, 4 * q), &replacement).unwrap();
    assert_eq!(curve[0].interp, Interp::Linear);
    assert_eq!(curve[1].value, bpm(130));
    assert_eq!((curve[2].tick, curve[2].value, curve[2].interp), (region.target_end, bpm(160), Interp::Linear));
    assert_eq!(curve[3].tick - curve[2].tick, 2 * q);
    let wrong_entry = [retime::point(0, bpm(140), Interp::Step)];
    assert!(regional_tempo_curve(&d, (q, 4 * q), &wrong_entry).unwrap_err().contains("enters"));
    let wrong_exit = [retime::point(0, bpm(130), Interp::Linear), retime::point(5 * q, bpm(145), Interp::Step)];
    assert!(regional_tempo_curve(&d, (q, 4 * q), &wrong_exit).unwrap_err().contains("reaches the end"));
}

#[test]
fn a_canceled_visual_bpm_preview_leaves_the_document_unchanged() {
    use plumspirit_engine::editor::visual_bpm::preview_visual_bpm;
    use std::sync::atomic::AtomicBool;

    let (d, _) = song(960);
    let original = d.state_fingerprint();
    let target = [retime::point(0, bpm(240), Interp::Step)];
    let canceled = AtomicBool::new(true);
    let result = preview_visual_bpm(&d, &target, 960, None, &canceled);
    assert!(result.unwrap_err().contains("canceled"));
    assert_eq!(d.state_fingerprint(), original);
}

#[test]
fn equivalent_linked_copies_stay_shared_and_invalid_changes_leave_the_document_unchanged() {
    let (mut d, mut h) = song(960);
    let q = 960u64;
    let op = add_clip(&d, 1, 40 * q, 8 * q).unwrap();
    h.apply(&mut d, op).unwrap();
    let content = d.clips().contents()[0].id;
    let id = d.clips().placements_of(ContentRef::Owned(content))[0].id;
    let op = duplicate_clips(&d, &[(id, 0, 60 * q)], true).unwrap();
    h.apply(&mut d, op).unwrap();
    let fp = d.state_fingerprint();
    let target = vec![retime::point(0, bpm(100), Interp::Step)];
    let plan = plan_visual_bpm(&d, &target, 960).unwrap();
    assert_eq!(plan.report.separated_contents, 0);
    assert_eq!(plan.report.shared_placements, 2);
    assert_eq!(d.state_fingerprint(), fp);

    // A coarse target is planned but not accepted for a strict Apply.
    let (d2, _) = song(960);
    let slow = vec![retime::point(0, TempoValue::Bpm(Bpm::new(4, 0).unwrap()), Interp::Step)];
    let plan = plan_visual_bpm(&d2, &slow, 96).unwrap();
    let why = plan.report.check(false).unwrap_err();
    assert!(why.contains("cannot hold the song within 1 ms"), "{why}");
    assert!(why.contains("PPQN of"), "{why}");
    assert!(plan.report.check(true).is_ok(), "approximate on explicit request");

    let (mut d3, mut h3) = song(960);
    let mut props = d3.tracks()[1].props().clone();
    props.tick_correction = 5;
    let (track, end) = (d3.tracks()[1].id(), d3.tracks()[1].end_of_track_tick);
    h3.apply(&mut d3, Operation::TrackProps { track, props, end, label: "c" }).unwrap();
    let e = plan_visual_bpm(&d3, &target, 960).unwrap_err();
    assert!(e.contains("tick correction"), "{e}");
}

#[test]
fn identity_target_is_an_exact_no_op_on_the_timeline() {
    let (mut d, mut h) = song(960);
    let before = heard(&d);
    let ticks: Vec<u64> = d.tracks()[0].notes.iter().map(|v| v.start_tick).collect();
    let target = d.conductor().tempo_points().to_vec();
    apply(&mut d, &mut h, &target, 960);
    let after: Vec<u64> = d.tracks()[0].notes.iter().map(|v| v.start_tick).collect();
    assert_eq!(ticks, after);
    assert_eq!(heard(&d), before);
}

// ------------------------------------------------------------ SMF oracle

/// A minimal Standard MIDI File reader written for this test (not the engine's importer): header division, every
/// track's delta times, running status, tempo meta events. Returns note (on s, off s, key, channel) and controller
/// times, timed by integrating the file's own tempo events.
type SmfNote = (f64, f64, u8, u8);
type SmfControl = (f64, u8, u8, u8);

fn assert_same_controls(before: &[SmfControl], after: &[SmfControl]) {
    assert_eq!(before.len(), after.len());
    for (&(a, cc_a, ch_a, value_a), &(b, cc_b, ch_b, value_b)) in before.iter().zip(after) {
        assert_eq!((cc_a, ch_a, value_a), (cc_b, ch_b, value_b));
        assert!((a - b).abs() <= 1e-3, "controller {a} → {b}");
    }
}

fn smf_heard(bytes: &[u8]) -> (Vec<SmfNote>, Vec<f64>) {
    let (notes, ccs) = read_smf(bytes);
    (notes, ccs.into_iter().map(|(time, _, _, _)| time).collect())
}

fn read_smf(bytes: &[u8]) -> (Vec<SmfNote>, Vec<SmfControl>) {
    fn vlq(b: &[u8], i: &mut usize) -> u64 {
        let mut v = 0u64;
        loop {
            let c = b[*i];
            *i += 1;
            v = (v << 7) | u64::from(c & 0x7F);
            if c & 0x80 == 0 {
                return v;
            }
        }
    }
    assert_eq!(&bytes[0..4], b"MThd");
    let ntrk = u16::from_be_bytes([bytes[10], bytes[11]]) as usize;
    let div = u16::from_be_bytes([bytes[12], bytes[13]]);
    assert!(div & 0x8000 == 0, "metrical");
    let ppq = f64::from(div);
    let mut pos = 14;
    let mut tempos: Vec<(u64, u32)> = vec![];
    // (tick, kind 0 = off 1 = on 2 = cc, key or controller, channel, value)
    let mut evs: Vec<(u64, u8, u8, u8, u8)> = vec![];
    for _ in 0..ntrk {
        assert_eq!(&bytes[pos..pos + 4], b"MTrk");
        let len = u32::from_be_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let mut i = pos + 8;
        let end = i + len;
        let (mut t, mut run) = (0u64, 0u8);
        while i < end {
            t += vlq(bytes, &mut i);
            let mut st = bytes[i];
            if st & 0x80 != 0 {
                i += 1;
            } else {
                st = run;
            }
            match st {
                0xFF => {
                    let ty = bytes[i];
                    i += 1;
                    let l = vlq(bytes, &mut i) as usize;
                    if ty == 0x51 {
                        let us = u32::from_be_bytes([0, bytes[i], bytes[i + 1], bytes[i + 2]]);
                        tempos.push((t, us));
                    }
                    i += l;
                }
                0xF0 | 0xF7 => {
                    let l = vlq(bytes, &mut i) as usize;
                    i += l;
                }
                _ => {
                    run = st;
                    let (hi, ch) = (st & 0xF0, st & 0x0F);
                    let n = if hi == 0xC0 || hi == 0xD0 { 1 } else { 2 };
                    let (a, b) = (bytes[i], if n == 2 { bytes[i + 1] } else { 0 });
                    i += n;
                    match hi {
                        0x90 if b > 0 => evs.push((t, 1, a, ch, b)),
                        0x80 | 0x90 => evs.push((t, 0, a, ch, b)),
                        0xB0 => evs.push((t, 2, a, ch, b)),
                        _ => {}
                    }
                }
            }
        }
        pos = end;
    }
    tempos.sort_by_key(|x| x.0);
    let secs = |tick: u64| -> f64 {
        let (mut acc, mut last, mut us) = (0.0, 0u64, 500_000u32);
        for &(tt, u) in &tempos {
            if tt >= tick {
                break;
            }
            acc += (tt - last) as f64 * f64::from(us) / 1e6 / ppq;
            last = tt;
            us = u;
        }
        acc + (tick - last) as f64 * f64::from(us) / 1e6 / ppq
    };
    // Keep the file's ordering at the same tick, including a zero-length
    // note written as Note On then Note Off at one timestamp.
    evs.sort_by_key(|e| e.0);
    let mut open: std::collections::HashMap<(u8, u8), Vec<u64>> = Default::default();
    let (mut notes, mut ccs) = (vec![], vec![]);
    for (t, k, key, ch, value) in evs {
        match k {
            1 => open.entry((key, ch)).or_default().push(t),
            0 => {
                let s = open.get_mut(&(key, ch)).and_then(|v| if v.is_empty() { None } else { Some(v.remove(0)) });
                if let Some(s) = s {
                    notes.push((secs(s), secs(t), key, ch));
                }
            }
            _ => ccs.push((secs(t), key, ch, value)),
        }
    }
    notes.sort_by(|a, b| (a.2, a.3, a.0).partial_cmp(&(b.2, b.3, b.0)).unwrap());
    (notes, ccs)
}

fn export(d: &PlumDocument) -> Vec<u8> {
    use plumspirit_engine::midi::{export_to_bytes_with, plan_export, validate_exported_bytes};
    let plan = plan_export(d);
    let bytes = export_to_bytes_with(d, &plan).unwrap();
    validate_exported_bytes(d, &plan, &bytes).unwrap();
    bytes
}

fn worst(a: &[(f64, f64, u8, u8)], b: &[(f64, f64, u8, u8)]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(x, y)| {
            assert_eq!((x.2, x.3), (y.2, y.3));
            (x.0 - y.0).abs().max((x.1 - y.1).abs()).max(((x.1 - x.0) - (y.1 - y.0)).abs())
        })
        .fold(0.0, f64::max)
}

#[test]
fn exported_file_reread_independently_keeps_every_note_and_controller_within_1_ms() {
    // The source as heard from its own exported file.
    let (mut d, mut h) = song(960);
    let (src_notes, src_cc) = smf_heard(&export(&d));
    // A wild stepped target whose tempos are whole microseconds (exact in SMF).
    let target = vec![
        retime::point(0, TempoValue::Micros(1_500_000), Interp::Step), // 40 BPM
        retime::point(20_000, TempoValue::Micros(150_000), Interp::Step), // 400 BPM
        retime::point(60_000, TempoValue::Micros(1_090_909), Interp::Step),
        retime::point(90_000, TempoValue::Micros(230_769), Interp::Step),
        retime::point(130_000, TempoValue::Micros(1_818_182), Interp::Step), // 33 BPM
    ];
    apply(&mut d, &mut h, &target, 2000);
    let (dst_notes, dst_cc) = smf_heard(&export(&d));
    let w = worst(&src_notes, &dst_notes);
    assert!(w <= 1e-3, "worst exported note error {w} s");
    assert_eq!(src_cc.len(), dst_cc.len());
    for (a, b) in src_cc.iter().zip(&dst_cc) {
        assert!((a - b).abs() <= 1e-3, "controller {a} → {b}");
    }
}

#[test]
fn ramped_and_decimal_targets_export_within_1_ms_reread_independently() {
    let (mut d, mut h) = song(960);
    let (src_notes, _) = smf_heard(&export(&d));
    let dec = |m: u64, e: i32| TempoValue::Bpm(Bpm::new(m, e).unwrap());
    let target = vec![
        retime::point(0, dec(4537, -2), Interp::Linear),         // 45.37 BPM
        retime::point(40_000, dec(31_7777, -3), Interp::Linear), // 317.777
        retime::point(100_000, bpm(52), Interp::Step),
        retime::point(140_000, dec(1213, -1), Interp::Step),
    ];
    let plan = plan_visual_bpm(&d, &target, 3000).unwrap();
    apply(&mut d, &mut h, &target, 3000);
    let (dst_notes, _) = smf_heard(&export(&d));
    let w = worst(&src_notes, &dst_notes);
    // The planner measured the same export (whole-µs tempos, ramp steps) against the native source clock; the re-read
    // here also carries the source file's own ramp steps (≤ 0.5 ms), so it may differ by that much.
    let e = plan.report.export.as_ref().unwrap_or_else(|| panic!("{:?}", plan.report.export_note));
    assert!(e.within(ONE_MS_FX), "{}", e.max_err_ms());
    assert!(w * 1e3 <= e.max_err_ms().max(e.max_gate_err_ms()) + 0.5 + 1e-6, "{w}");
    assert!(w <= 1e-3, "worst exported note error {w} s");
}

#[test]
fn strict_apply_refuses_accumulated_midi_tempo_rounding() {
    let ppqn = 960;
    let q = u64::from(ppqn);
    let mut d = PlumDocument::new_project("long tempo".into(), Bpm::DEFAULT, ppqn);
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&[rec(10_000 * q, q, 60)], false).unwrap();
    let before = heard(&d);
    let target = [retime::point(0, bpm(137), Interp::Step)];
    let plan = plan_visual_bpm(&d, &target, ppqn).unwrap();
    assert!(plan.report.retime.within(ONE_MS_FX));
    assert!(plan.report.export.as_ref().unwrap().max_err_ms() > 1.0);
    let why = plan.report.check(false).unwrap_err();
    assert!(why.contains("MIDI export"), "{why}");

    // Explicit approximate mode can still apply the native timeline. An
    // independent read of the actual exported notes confirms the discrepancy.
    plan.report.check(true).unwrap();
    History::default()
        .apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" })
        .unwrap();
    assert_heard_within(&before, &heard(&d), 1e-3);
    let (exported, _) = smf_heard(&export(&d));
    assert!(worst(&before, &exported) > 1e-3);
}

#[test]
fn strict_apply_refuses_unmeasured_export_ppqn() {
    let (d, _) = song(960);
    let plan = plan_visual_bpm(&d, d.conductor().tempo_points(), 65_536).unwrap();
    assert!(plan.report.retime.within(ONE_MS_FX));
    assert!(plan.report.export.is_none());
    let why = plan.report.check(false).unwrap_err();
    assert!(why.contains("32,767"), "{why}");
    plan.report.check(true).unwrap();
}

#[test]
fn strict_apply_checks_the_resulting_tracks_midi_export_limits() {
    let mut d = PlumDocument::new_project("long silence".into(), Bpm::DEFAULT, 960);
    let max_delta = plumspirit_engine::model::timing::MAX_DELTA_TICKS;
    let start = max_delta * 30_000_000;
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&[rec(start, 480, 60)], false).unwrap();
    let before = d.state_fingerprint();
    let target = [retime::point(0, TempoValue::Micros(250_000), Interp::Step)];
    let plan = plan_visual_bpm(&d, &target, 960).unwrap();
    assert!(plan.report.retime.within(ONE_MS_FX));
    let why = plan.report.check(false).unwrap_err();
    assert!(why.contains("filler events"), "{why}");
    assert_eq!(d.state_fingerprint(), before);
    plan.report.check(true).unwrap();
}

#[test]
fn strict_apply_rejects_a_chunk_larger_than_its_32_bit_length() {
    let mut d = PlumDocument::new_project("large track payload".into(), Bpm::DEFAULT, 960);
    let events = &mut d.track_mut(0).unwrap().events;
    let mut message = vec![0; 4 * 1024 * 1024];
    *message.last_mut().unwrap() = 0xf7;
    let payload = events.store_payload(&message).unwrap();
    // Each event writes the payload, even though the editor stores it once.
    for tick in 0..1024 {
        events.push(RawEvent { tick, anchor: 0, kind: RawKind::SysEx { payload } }).unwrap();
    }
    let target = [retime::point(0, bpm(240), Interp::Step)];
    let plan = plan_visual_bpm(&d, &target, 960).unwrap();
    assert!(plan.report.retime.within(ONE_MS_FX));
    let why = plan.report.check(false).unwrap_err();
    assert!(why.contains("larger than the 4 GB"), "{why}");
    assert_eq!(d.track(0).unwrap().events.len(), 1024);
    assert_eq!(d.track(0).unwrap().events.last_tick(), Some(1023));
}

#[test]
fn a_zero_gate_stays_zero_and_an_extended_gate_reports_its_real_error() {
    let target = [retime::point(0, bpm(30), Interp::Step)];
    for gate in [0, 1] {
        let mut d = PlumDocument::new_project("short gate".into(), Bpm::DEFAULT, 960);
        d.track_mut(0).unwrap().notes.insert_sorted_batch(&[rec(0, gate, 60)], false).unwrap();
        let before = smf_heard(&export(&d)).0;
        let mut history = History::default();
        let plan = plan_visual_bpm(&d, &target, 1).unwrap();
        let approximate = gate > 0;
        assert_eq!(plan.report.check(false).is_err(), approximate);
        plan.report.check(approximate).unwrap();
        assert_eq!(plan.report.lengthened, gate);
        assert_eq!(plan.report.retime.collapsed_notes, gate);
        let reported = plan.report.export.as_ref().unwrap().max_gate_err_ms();
        history
            .apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" })
            .unwrap();
        let after = smf_heard(&export(&d)).0;
        let audible = worst(&before, &after) * 1e3;
        assert!((reported - audible).abs() < 1e-6, "{reported} ms vs {audible} ms");
        if approximate {
            assert!(audible > 1_900.0);
        } else {
            assert_eq!(before, after);
            assert_eq!(d.track(0).unwrap().notes.iter().next().unwrap().duration_ticks, 0);
        }
    }
}

#[test]
fn strict_apply_measures_the_gate_that_track_properties_actually_export() {
    use plumspirit_engine::model::track::GatePercent;

    let mut d = PlumDocument::new_project("gate correction".into(), Bpm::DEFAULT, 960);
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&[rec(0, 3840, 60)], false).unwrap();
    let mut h = History::default();
    let track = d.track(0).unwrap();
    let (id, end, mut props) = (track.id(), track.end_of_track_tick, track.props().clone());
    props.gate = GatePercent::from_hundredths(5000).unwrap();
    h.apply(&mut d, Operation::TrackProps { track: id, props, end, label: "50% gate" }).unwrap();
    let original = d.state_fingerprint();
    let (before, _) = smf_heard(&export(&d));
    let target = [retime::point(0, bpm(240), Interp::Step), retime::point(1920, bpm(60), Interp::Step)];
    let plan = plan_visual_bpm(&d, &target, 960).unwrap();
    assert!(plan.report.check(false).is_err());
    assert_eq!(d.state_fingerprint(), original);
    plan.report.check(true).unwrap();
    let ms = plan.report.export.as_ref().unwrap().max_gate_err_ms();
    h.apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" }).unwrap();
    let (after, _) = smf_heard(&export(&d));
    assert!((worst(&before, &after) * 1000.0 - 562.5).abs() < 1e-6);
    assert!((ms - 562.5).abs() < 1e-6);
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), original);
}

#[test]
fn an_exact_tick_scale_preserves_notes_and_cc_under_a_track_correction() {
    let mut d = PlumDocument::new_project("track correction".into(), Bpm::DEFAULT, 960);
    let t = d.track_mut(0).unwrap();
    t.notes.insert_sorted_batch(&[rec(960, 480, 60)], false).unwrap();
    t.events.push(RawEvent { tick: 960, anchor: 0, kind: RawKind::Channel { status: 0xb0, data: [7, 100] } }).unwrap();
    let (track, end, mut props) = (t.id(), t.end_of_track_tick, t.props().clone());
    props.tick_correction = -120;
    let mut h = History::default();
    h.apply(&mut d, Operation::TrackProps { track, props, end, label: "Tick offset" }).unwrap();
    let original = d.state_fingerprint();
    let before = smf_heard(&export(&d));
    apply(&mut d, &mut h, &[retime::point(0, bpm(240), Interp::Step)], 960);
    assert_eq!(d.track(0).unwrap().props().tick_correction, -240);
    assert_eq!(smf_heard(&export(&d)), before);
    h.undo(&mut d).unwrap();
    assert_eq!(d.state_fingerprint(), original);
}

#[test]
fn visual_bpm_refuses_to_change_the_notes_affected_by_a_measure_correction() {
    let mut d = PlumDocument::new_project("measure correction".into(), Bpm::DEFAULT, 960);
    let t = d.track_mut(0).unwrap();
    t.notes.insert_sorted_batch(&[rec(1920, 480, 60), rec(5000, 480, 64)], false).unwrap();
    let (track, end, mut props) = (t.id(), t.end_of_track_tick, t.props().clone());
    props.correction_from_measure = 2;
    props.key_correction = 12;
    let mut h = History::default();
    h.apply(&mut d, Operation::TrackProps { track, props, end, label: "Transpose from bar 2" }).unwrap();
    let original = d.state_fingerprint();
    let target = [retime::point(0, bpm(240), Interp::Step)];
    let why = plan_visual_bpm(&d, &target, 960).unwrap_err();
    assert!(why.contains("Track Properties would change"), "{why}");
    assert_eq!(d.state_fingerprint(), original);
}

/// v1.4 (D14-008 lifted for song-time lanes): an Automation lane's definition moves with the events it wrote — every
/// point keeps its heard time within 1 ms — instead of the plan being refused; a tick-rate LFO is still refused.
#[test]
fn automation_lane_definitions_keep_their_heard_times() {
    use plumspirit_engine::editor::automation::{self, AutoPoint, AutomationClip, Param};
    let (mut d, mut h) = song(960);
    let t0 = d.track(0).unwrap().id();
    let mut c = AutomationClip::new(t0, 2, Param::Cc(74), 1_000, 20_000, 960);
    c.points.insert(1, AutoPoint { at: 7_333, value: 0.3, tension: 0.0 });
    let (op, _) = automation::plan_apply(&d, &c).unwrap();
    h.apply(&mut d, op).unwrap();
    let before_pts = d.conductor().tempo_points().to_vec();
    let old = automation::clips(&d)[0].clone();
    let heard_at = |pts: &[TempoPoint], q: u32, c: &AutomationClip| -> Vec<f64> {
        c.points
            .iter()
            .map(|p| seconds(pts, q, c.start + p.at))
            .chain([seconds(pts, q, c.start), seconds(pts, q, c.start + c.length)])
            .collect()
    };
    let before = heard_at(&before_pts, 960, &old);
    let target = vec![
        retime::point(0, bpm(40), Interp::Linear),
        retime::point(30_000, bpm(400), Interp::Linear),
        retime::point(90_000, bpm(55), Interp::Step),
    ];
    apply(&mut d, &mut h, &target, 2000);
    let new = automation::clips(&d)[0].clone();
    let after = heard_at(d.conductor().tempo_points(), 2000, &new);
    assert_eq!(before.len(), after.len());
    for (a, b) in before.iter().zip(&after) {
        assert!((a - b).abs() <= 0.001, "{a} s → {b} s");
    }
    assert_ne!(new.start, old.start);
    // A tick-rate LFO is refused, with the reason.
    let (mut d2, mut h2) = song(960);
    let mut c2 = AutomationClip::new(t0, 2, Param::Cc(1), 0, 9_600, 960);
    c2.lfo = Some(automation::Lfo::default());
    assert!(!c2.lfo.unwrap().seconds, "the default LFO is timed in ticks");
    let (op, _) = automation::plan_apply(&d2, &c2).unwrap();
    h2.apply(&mut d2, op).unwrap();
    let e = plan_visual_bpm(&d2, &target, 2000).err().expect("refused");
    assert!(e.contains("LFO timed in ticks"), "{e}");
}

/// v1.4: a Pattern library no longer blocks Visual BPM with a PPQN change — its templates (musical ticks) are rescaled
/// as Change PPQN does it; one Undo restores them.
#[test]
fn a_pattern_library_is_rescaled_with_a_ppqn_change() {
    use plumspirit_engine::editor::patterns::{create_empty, library};
    let mut d = PlumDocument::new_project("p".into(), Bpm::DEFAULT, 960);
    let mut h = History::default();
    let (op, id) = create_empty(&d, 0, 3_840, 3_840, None).unwrap();
    h.apply(&mut d, op).unwrap();
    let before = library(&d);
    let len0 = before.get(id).unwrap().length();
    let target = d.conductor().tempo_points().to_vec();
    let plan = plan_visual_bpm(&d, &target, 1_920).unwrap();
    plan.report.check(false).unwrap();
    h.apply(&mut d, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" }).unwrap();
    d.validate_clips().unwrap();
    assert_eq!(library(&d).get(id).unwrap().length(), len0 * 2);
    h.undo(&mut d).unwrap();
    assert_eq!(library(&d).get(id).unwrap().length(), len0);
}
