//! Shared harness of the v1.2 tests: a one- or two-track project, a tool's
//! values, a run over the selection with its notes sorted.
#![allow(dead_code)]

use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument, SubchannelId};
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use plumspirit_engine::transform::registry::BuildCtx;
use plumspirit_engine::transform::run::collect_in;
use plumspirit_engine::transform::{Ctx, Limits, ParamSet, TrackScope, run_kernel, tool};

pub fn rec(start: u64, dur: u64, pitch: u8, vel: u8) -> NoteRecord {
    NoteRecord {
        start_tick: start,
        duration_ticks: dur,
        attrs: NoteAttrs::new(pitch, vel, 0, 64, NoteOffKind::NoteOff).unwrap(),
        sub: SubchannelId(0),
        group: 0,
    }
}

/// Track 0 holds `notes` (all selected); track 1 `other` (when given).
pub fn doc2(notes: &[NoteRecord], other: Option<&[NoteRecord]>) -> PlumDocument {
    let mut d = PlumDocument::new_project("v12".into(), Bpm::DEFAULT, 960);
    let mut v = notes.to_vec();
    v.sort_by_key(|r| r.start_tick);
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, true).unwrap();
    if let Some(o) = other {
        d.add_track().unwrap();
        let mut w = o.to_vec();
        w.sort_by_key(|r| r.start_tick);
        d.track_mut(1).unwrap().notes.insert_sorted_batch(&w, false).unwrap();
    }
    d
}

pub fn doc(notes: &[NoteRecord]) -> PlumDocument {
    doc2(notes, None)
}

/// The tool's defaults with `set` applied.
pub fn values(id: &str, set: &[(&str, ParamValue)]) -> ParamSet {
    let def = definition::find(id).unwrap();
    let mut ps = ParamSet::defaults(&def.specs());
    for (k, v) in set {
        ps.set(k, v.clone());
    }
    ps
}

/// (start, dur, pitch, vel, sub, group).
pub type Notes = Vec<(u64, u64, u8, u8, u32, u32)>;

pub fn run(d: &PlumDocument, id: &str, ps: &ParamSet) -> Result<Notes, String> {
    run_on(d, id, ps, 0)
}

/// [`run`] with track `index` edited (its notes all selected).
pub fn run_on(d: &PlumDocument, id: &str, ps: &ParamSet, index: usize) -> Result<Notes, String> {
    let t = tool(id).ok_or("no such tool")?;
    let sc = [TrackScope { index, all: false, content: None }];
    let ctx = Ctx::simple(960);
    let src = collect_in(t, d, &sc, ps, 1 << 24, Some(&ctx)).map_err(|e| e.user_message())?;
    let b = BuildCtx { ctx: &ctx, stats: &src.stats, tracks: &src.tracks };
    let k = t.kernel(ps, &b).map_err(|e| e.user_message())?;
    let r = run_kernel(k.as_ref(), &src, t.boundary(ps), &Limits::preview(Some(1 << 30)), None)
        .map_err(|e| e.user_message())?;
    let mut v: Notes = r.notes.iter().map(|n| (n.start, n.dur, n.pitch, n.vel, n.sub, n.group)).collect();
    v.sort_unstable();
    Ok(v)
}

pub fn on() -> ParamValue {
    ParamValue::Bool(true)
}
pub fn int(v: i64) -> ParamValue {
    ParamValue::Int(v)
}
pub fn fl(v: f64) -> ParamValue {
    ParamValue::Float(v)
}
pub fn ch(v: u32) -> ParamValue {
    ParamValue::Choice(v)
}
pub fn list(v: &[i64]) -> ParamValue {
    ParamValue::List(v.to_vec())
}
pub fn text(v: &str) -> ParamValue {
    ParamValue::Text(v.into())
}

/// [`doc`] with subchannels 0 … `subs` − 1 on track 0.
pub fn doc_subs(notes: &[NoteRecord], subs: u32) -> PlumDocument {
    use plumspirit_engine::history::{History, Operation};
    use plumspirit_engine::model::Subchannel;
    let mut d = PlumDocument::new_project("v12".into(), Bpm::DEFAULT, 960);
    let s: Vec<Subchannel> = (1..subs).map(|i| Subchannel::new(SubchannelId(i), (i % 16) as u8)).collect();
    if !s.is_empty() {
        History::default().apply(&mut d, Operation::AddSubchannels { track: 0, subs: s }).unwrap();
    }
    let mut v = notes.to_vec();
    v.sort_by_key(|r| r.start_tick);
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, true).unwrap();
    d
}
