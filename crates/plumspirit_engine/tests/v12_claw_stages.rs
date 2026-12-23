//! v1.2 V12-CLAW-01 (contract §030): Claw Machine's Multi-Stage Distortion Curve takes any number of stages (0, 1, 2,
//! 4, 5, 256 … 16,384) instead of at most four. One to four stages give exactly the v1.1.2 notes; stage boundaries stay
//! fixed whatever the count; zero strengths change nothing; every note stays inside its period and in order.

use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument, SubchannelId};
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use plumspirit_engine::transform::preset;
use plumspirit_engine::transform::registry::BuildCtx;
use plumspirit_engine::transform::run::collect_in;
use plumspirit_engine::transform::tools::claw::MAX_STAGES;
use plumspirit_engine::transform::{Ctx, Limits, ParamSet, TrackScope, run_kernel, tool};

/// Custom period divisible by 1, 2, 4, 5, 7 and 256 stages.
const P: u64 = 26_880;

fn rec(start: u64, dur: u64, pitch: u8) -> NoteRecord {
    NoteRecord {
        start_tick: start,
        duration_ticks: dur,
        attrs: NoteAttrs::new(pitch, 100, 0, 64, NoteOffKind::NoteOff).unwrap(),
        sub: SubchannelId(0),
        group: 0,
    }
}

fn doc(notes: &[NoteRecord]) -> PlumDocument {
    let mut d = PlumDocument::new_project("claw".into(), Bpm::DEFAULT, 960);
    let mut v = notes.to_vec();
    v.sort_by_key(|r| r.start_tick);
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, true).unwrap();
    d
}

fn values(stages: Option<&[i64]>, custom: bool) -> ParamSet {
    let def = definition::find("claw").unwrap();
    let mut ps = ParamSet::defaults(&def.specs());
    if custom {
        ps.set("period", ParamValue::Choice(5));
        ps.set("period.ticks", ParamValue::Int(P as i64));
    }
    if let Some(s) = stages {
        ps.set("a1", ParamValue::Bool(true));
        ps.set("a1.stages", ParamValue::List(s.to_vec()));
    }
    ps
}

type Notes = Vec<(u64, u64, u8)>;

fn run(d: &PlumDocument, ps: &ParamSet) -> Result<Notes, String> {
    let t = tool("claw").unwrap();
    let sc = [TrackScope { index: 0, all: false, content: None }];
    let ctx = Ctx::simple(960);
    let src = collect_in(t, d, &sc, ps, 1 << 24, Some(&ctx)).map_err(|e| e.user_message())?;
    let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
    let k = t.kernel(ps, &b).map_err(|e| e.user_message())?;
    let r = run_kernel(k.as_ref(), &src, t.boundary(ps), &Limits::preview(Some(1 << 30)), None)
        .map_err(|e| e.user_message())?;
    let mut v: Notes = r.notes.iter().map(|n| (n.start, n.dur, n.pitch)).collect();
    v.sort_unstable();
    Ok(v)
}

fn fnv(notes: &Notes) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (s, d, p) in notes {
        for b in s.to_le_bytes().iter().chain(&d.to_le_bytes()).chain(&[*p]) {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100_0000_01b3);
        }
    }
    h
}

/// Notes every 120 ticks over two four-beat periods, pitches cycling.
fn dense() -> PlumDocument {
    let notes: Vec<NoteRecord> = (0..64u64).map(|i| rec(i * 120, 90, 50 + (i % 17) as u8)).collect();
    doc(&notes)
}

/// The v1.1.2 oracle: these hashes were produced by the same scenarios on v1.1.2's Claw (`a1.stages` capped at four,
/// the kernel unchanged), so any one-to-four-stage preset keeps its exact notes.
#[test]
fn one_to_four_stage_presets_give_the_v1_1_2_notes() {
    let d = dense();
    let cases: [(&[i64], u64); 4] = [
        (&[100, -100], 0x83d2_6d77_381e_ccd3),
        (&[80, -40, 100], 0xf2d8_eda3_835a_170b),
        (&[25, -50, 75, -100], 0x2b77_09da_44dc_5cbd),
        (&[-70], 0xcc9a_cbe9_d960_c2db),
    ];
    let mut got = Vec::new();
    for (s, _) in &cases {
        got.push(fnv(&run(&d, &values(Some(s), false)).unwrap()));
    }
    let printed: Vec<String> = got.iter().map(|h| format!("{h:#018x}")).collect();
    println!("V12-CLAW-01 oracle hashes: {printed:?}");
    for ((s, want), h) in cases.iter().zip(&got) {
        assert_eq!(*h, *want, "stages {s:?}");
    }
}

/// Zero strengths are the identity for 0, 1, 5 and 16,384 stages; an empty
/// stage list falls back to the plain distortion (0 % here).
#[test]
fn zero_strength_stages_leave_every_note_in_place_for_any_count() {
    let d = dense();
    let plain = run(&d, &values(None, true)).unwrap();
    for n in [0usize, 1, 5, MAX_STAGES] {
        let s = vec![0i64; n];
        assert_eq!(run(&d, &values(Some(&s), true)).unwrap(), plain, "{n} stages");
    }
}

/// Stage boundaries are fixed points: a note exactly on the boundary between two stages stays there for 1, 2, 4, 5, 7
/// and 256 stages, while notes inside the stages move.
#[test]
fn stage_boundaries_stay_fixed_and_notes_inside_move_for_any_count() {
    for s in [1u64, 2, 4, 5, 7, 256] {
        let step = P / s;
        let mut notes: Vec<NoteRecord> = (0..s).map(|k| rec(k * step, 10, 60)).collect();
        // One note a third of the way into each of the first stages.
        for k in 0..s.min(8) {
            notes.push(rec(k * step + step / 3, 10, 72));
        }
        let d = doc(&notes);
        let strengths: Vec<i64> = (0..s).map(|k| if k % 2 == 0 { 60 } else { -45 }).collect();
        let r = run(&d, &values(Some(&strengths), true)).unwrap();
        let on_boundaries: Vec<u64> = r.iter().filter(|n| n.2 == 60).map(|n| n.0).collect();
        let want: Vec<u64> = (0..s).map(|k| k * step).collect();
        assert_eq!(on_boundaries, want, "{s} stages");
        let inside: Vec<u64> = r.iter().filter(|n| n.2 == 72).map(|n| n.0).collect();
        let before: Vec<u64> = (0..s.min(8)).map(|k| k * step + step / 3).collect();
        assert_ne!(inside, before, "{s} stages: the notes inside the stages move");
        for (k, t) in inside.iter().enumerate() {
            let k = k as u64;
            assert!(*t >= k * step && *t <= (k + 1) * step, "{s} stages: a note left its stage ({t})");
        }
    }
}

/// Mixed and extreme strengths over 37 and 16,384 stages: every note stays inside its period, no start is negative, and
/// the order of the starts inside a period is kept (the map is monotone).
#[test]
fn mixed_extreme_strengths_keep_notes_inside_their_period_and_in_order() {
    let notes: Vec<NoteRecord> = (0..400u64).map(|i| rec(i * 67, 30, 60)).collect();
    let d = doc(&notes);
    for n in [37usize, 1000, MAX_STAGES] {
        let s: Vec<i64> = (0..n)
            .map(|i| match i % 5 {
                0 => 100,
                1 => -100,
                2 => 0,
                3 => 37,
                _ => -63,
            })
            .collect();
        let r = run(&d, &values(Some(&s), true)).unwrap();
        assert_eq!(r.len(), notes.len(), "{n} stages keep every note");
        let mut by_period: std::collections::BTreeMap<u64, Vec<u64>> = Default::default();
        for (orig, out) in notes.iter().zip({
            // Results are sorted; the map is monotone, so sorted results pair with sorted originals.
            r.iter()
        }) {
            let p = orig.start_tick / P;
            assert_eq!(out.0 / P, p, "{n} stages: a note left its period");
            by_period.entry(p).or_default().push(out.0);
        }
        for v in by_period.values() {
            assert!(v.windows(2).all(|w| w[0] <= w[1]), "{n} stages: order kept");
        }
    }
}

/// Stage lists travel in presets up to the limit; a longer one is refused with a sentence, never truncated silently.
#[test]
fn presets_hold_up_to_the_stage_limit_and_refuse_more() {
    let def = definition::find("claw").unwrap();
    let specs = def.specs();
    let many: Vec<i64> = (0..MAX_STAGES as i64).map(|i| (i % 201) - 100).collect();
    let mut ps = values(Some(&many), true);
    ps.set("a1.stages", ParamValue::List(many.clone()));
    let text = preset::to_text(&preset::Preset { tool: "claw".into(), name: "16k stages".into(), values: ps.clone() });
    assert!(text.len() < preset::MAX_BYTES, "{} bytes", text.len());
    let (back, _) = preset::parse(&text, "claw", &specs).unwrap();
    assert_eq!(back.values.get_raw("a1.stages"), Some(&ParamValue::List(many)));
    let over = text.replace("p.a1.stages=", "p.a1.stages=5,");
    assert!(preset::parse(&over, "claw", &specs).is_err());
}
