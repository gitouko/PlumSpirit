//! v1.4 Song → Visual BPM Manipulation (Experimental) — P14-VBPM-04.
//!
//! The user draws a new tempo curve over the song's elapsed time (seconds, which do not change); the notes stretch and
//! compress on the grid so every note, event and Conductor anchor keeps its time. The window shows the current tempo
//! and the target curve, a bounded sample of the active track's notes before / after on the new grid, the PPQN, and the
//! planner's report (worst error, distribution, the exported file's error). Preview runs [`preview_visual_bpm`] on a
//! worker; Apply swaps the planned timebase in as one undo step, only when the report passes the strict 1 ms gate (or
//! the user allowed an approximate result).

use super::PlumSpiritApp;
use crate::ui::status_bar::StatusKind;
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use plumspirit_engine::editor::melody_tempo::{self, JumpSettings, JumpShape, MOST_ANCHORS, MelodyNote, SHAPE_NAMES};
use plumspirit_engine::editor::visual_bpm::{VbpmPlan, preview_visual_bpm, regional_tempo_curve};
use plumspirit_engine::history::Operation;
use plumspirit_engine::midi::group_digits;
use plumspirit_engine::model::conductor::{Interp, TempoPoint, tempo_bpm_f64};
use plumspirit_engine::model::retime::{self, RetimeMap, guaranteed_ppqn};
use plumspirit_engine::model::{Bpm, PlumDocument, TempoMap, TempoValue};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// One point of the target curve over elapsed time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct VbpmPoint {
    pub secs: f64,
    pub bpm: f64,
    /// The BPM ramps (linearly in the new ticks) to the next point.
    pub linear: bool,
}

/// The ready-made curves of the window.
pub(super) const PRESETS: &[&str] = &[
    "Current tempo", "Slow – fast – slow", "Stairs", "Wild periodic", "Local warp (middle third)",
    "Before the last Visual BPM",
];

/// v1.4 (parity S06): Spiderweb's Melody — tempo jumps that follow the melody
/// (its "Keep the audio" way: made as this window's target curve).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MelodyOpts {
    /// 0: the active track's notes, 1: the top note of all tracks, 2: every step (no melody).
    pub follow: usize,
    /// Note value index into [`MELODY_VALUES`]: notes shorter are skipped.
    pub shortest: usize,
    /// Back to the normal tempo after a rest longer than this (beats).
    pub rest: f64,
    /// Jump every n-th note.
    pub every: u32,
    /// Every step's note value (follow 2).
    pub step: usize,
    pub shape: usize,
    pub lo: f64,
    pub hi: f64,
    pub normal: f64,
    /// 0: Keep the audio (a Visual BPM curve), 1: a catch-up after each jump
    /// (written into the Conductor; the notes keep their ticks).
    pub way: usize,
    /// The catch-up way: how much of each gap holds the jump (percent).
    pub hold: f64,
    /// The catch-ups' shape ([`melody_tempo::CATCH_SHAPE_NAMES`]).
    pub catch_shape: usize,
    /// Strength over the jumps ([`melody_tempo::STRENGTH_NAMES`]).
    pub strength: usize,
    /// Higher notes jump further; the lowest note's share in percent.
    pub pitch: bool,
    pub lowest: f64,
    pub seed: u64,
}

pub(super) const MELODY_FOLLOW: &[&str] = &["The active track", "The top note of all tracks", "Every step (no melody)"];
pub(super) const MELODY_VALUES: &[&str] = &["1/4", "1/8", "1/16", "1/32", "1/64"];
pub(super) const MELODY_WAYS: &[&str] =
    &["Keep the audio (the notes keep their time)", "A catch-up after each jump (the notes keep their ticks)"];

impl MelodyOpts {
    fn new(normal: f64) -> MelodyOpts {
        MelodyOpts {
            follow: 0,
            shortest: 3,
            rest: 1.0,
            every: 1,
            step: 0,
            shape: 0,
            lo: (normal / 2.0).max(1.0),
            hi: normal * 2.0,
            normal,
            way: 0,
            hold: 50.0,
            catch_shape: 0,
            pitch: false,
            lowest: 25.0,
            seed: 1,
            strength: 0,
        }
    }
}

/// A note value's ticks at `ppq` (whole note = 4 beats).
fn melody_value(i: usize, ppq: u32) -> u64 {
    ((4 * u64::from(ppq)) >> (i.min(MELODY_VALUES.len() - 1) + 2)).max(1)
}

/// The melody notes in song ticks: the active track's, or every track's.
fn melody_notes(doc: &PlumDocument, tracks: std::ops::Range<usize>) -> Vec<MelodyNote> {
    let mut out = Vec::new();
    for i in tracks {
        for c in doc.placed_contents(i) {
            let (lo, hi) = c.window();
            let shift = c.shift();
            for v in c.notes.iter() {
                if v.start_tick < lo || v.start_tick >= hi {
                    continue;
                }
                let at = |t: u64| (i128::from(t) + shift).clamp(0, i128::from(u64::MAX >> 1)) as u64;
                out.push(MelodyNote { start: at(v.start_tick), end: at(v.end_tick()), key: v.attrs.pitch() });
            }
        }
    }
    out
}

/// The tempo jumps as this window's curve over seconds (the anchors' elapsed times, which Visual BPM keeps).
pub(super) fn melody_points(
    doc: &PlumDocument, active: usize, o: &MelodyOpts,
) -> Result<(Vec<VbpmPoint>, usize), String> {
    let (runs, sizes, s, count) = melody_runs_for(doc, active, o)?;
    let map = TempoMap::for_document(doc, 48_000);
    let secs = |t: f64| {
        let a = t.floor().max(0.0) as u64;
        let (s0, s1) = (map.seconds_at_tick(a), map.seconds_at_tick(a + 1));
        s0 + (s1 - s0) * (t - a as f64)
    };
    let pts = melody_tempo::jump_curve(&runs, &s, sizes.as_deref())
        .into_iter()
        .map(|p| VbpmPoint { secs: secs(p.tick), bpm: p.bpm, linear: p.linear })
        .collect();
    Ok((pts, count))
}

/// The jumps' runs, their pitch shares, the settings and the jump count.
#[allow(clippy::type_complexity)]
fn melody_runs_for(
    doc: &PlumDocument, active: usize, o: &MelodyOpts,
) -> Result<(Vec<melody_tempo::Run>, Option<Vec<Vec<f64>>>, JumpSettings, usize), String> {
    let ppq = ppqn_of(doc).ok_or("Visual BPM needs a project with PPQN timing.")?;
    if !(o.lo > 0.0 && o.hi > 0.0 && o.normal > 0.0) {
        return Err("Every BPM must be above 0.".into());
    }
    let end = {
        let all = melody_notes(doc, 0..doc.track_count());
        all.iter().map(|n| n.end).max().unwrap_or(0)
    };
    let runs = if o.follow == 2 {
        melody_tempo::snap_runs(melody_value(o.step, ppq), 0, end)
            .ok_or(format!("More than {} jumps: pick a longer step.", group_digits(MOST_ANCHORS as u64)))?
    } else {
        let mut notes =
            if o.follow == 1 { melody_notes(doc, 0..doc.track_count()) } else { melody_notes(doc, active..active + 1) };
        if o.follow == 1 {
            let top = melody_tempo::top_notes(&notes);
            let mut k = top.iter();
            notes.retain(|_| *k.next().unwrap_or(&false));
        }
        let rest = (o.rest.max(0.0) * f64::from(ppq)).round() as u64;
        melody_tempo::melody_runs(&notes, melody_value(o.shortest, ppq), rest, o.every.max(1) as usize)
    };
    let count = melody_tempo::anchor_count(&runs);
    if count == 0 {
        return Err(if o.follow == 0 {
            "The active track has no notes long enough to follow.".into()
        } else {
            "No notes long enough to follow.".into()
        });
    }
    if count > MOST_ANCHORS {
        return Err(format!(
            "More than {} jumps: raise Skip notes shorter than, or jump every few notes.",
            group_digits(MOST_ANCHORS as u64)
        ));
    }
    let mut sizes = o.pitch.then(|| melody_tempo::pitch_sizes(&runs, (o.lowest / 100.0).clamp(0.0, 1.0)));
    // Strength (upstream's graph from the first jump to the last).
    if let Some(g) = melody_tempo::strength_graph(o.strength) {
        sizes = Some(melody_tempo::strength_sizes(&runs, &g, sizes.as_deref()));
    }
    let s = JumpSettings { shape: JumpShape::from_index(o.shape), lo: o.lo, hi: o.hi, normal: o.normal, seed: o.seed };
    Ok((runs, sizes, s, count))
}

/// v1.4 (parity S06): the catch-up way — the tempo jumps written into the Conductor, each gap's jump followed by the
/// catch-up that brings the next jump back on time; the notes keep their ticks (so the ones between jumps are heard
/// earlier or later). Needs a held tempo over the runs.
pub(super) fn melody_catch_ups(
    doc: &PlumDocument, active: usize, o: &MelodyOpts,
) -> Result<
    (
        Vec<(u64, plumspirit_engine::model::TempoValue, plumspirit_engine::model::conductor::Interp)>,
        melody_tempo::CatchUps,
    ),
    String,
> {
    use plumspirit_engine::model::conductor::Interp;
    use plumspirit_engine::model::{Bpm, TempoValue};
    let ppq = ppqn_of(doc).ok_or("Visual BPM needs a project with PPQN timing.")?;
    let (runs, sizes, s, _) = melody_runs_for(doc, active, o)?;
    let lo = runs.iter().filter_map(|r| r.anchors.first()).min().copied().unwrap_or(0);
    let hi = runs.iter().map(|r| r.end).max().unwrap_or(0);
    let tp = doc.conductor().tempo_points();
    // A ramp reaching into the runs can't be caught up exactly.
    for (i, p) in tp.iter().enumerate() {
        let next = tp.get(i + 1).map_or(u64::MAX, |q| q.tick);
        if p.interp != Interp::Step && next > lo && p.tick < hi {
            return Err("The catch-up way needs a held tempo where the melody plays (no ramps there); use Keep the audio, or hold the ramps first.".into());
        }
    }
    let map = TempoMap::for_document(doc, 48_000);
    let mut orig: Vec<(u64, f64)> = tp.iter().map(|p| (p.tick, map.bpm_at_tick(p.tick, u64::from(ppq)))).collect();
    if orig.first().is_none_or(|p| p.0 > 0) {
        orig.insert(0, (0, map.bpm_at_tick(0, u64::from(ppq))));
    }
    let c = melody_tempo::catch_up_points(
        &runs,
        &orig,
        ppq,
        &s,
        o.hold / 100.0,
        sizes.as_deref(),
        melody_tempo::CatchShape::from_index(o.catch_shape),
    );
    if c.caught == 0 {
        return Err("No gap between jumps can take a catch-up: lower the jump BPM, hold it for less of each gap, or skip fewer notes.".into());
    }
    let mut pts = Vec::with_capacity(c.points.len());
    for &(t, b) in &c.points {
        let v = Bpm::parse(&format!("{b:.6}")).map_err(|e| format!("{b:.3} BPM: {e:?}"))?;
        pts.push((t, TempoValue::Bpm(v), Interp::Step));
    }
    Ok((pts, c))
}

/// Notes drawn in the before / after preview at most.
const SAMPLE_NOTES: usize = 2_000;

struct PlanJob {
    key: u64,
    draft_key: u64,
    source: usize,
    cancel: Arc<AtomicBool>,
    reply: Receiver<Result<Box<VbpmPlan>, String>>,
}

impl Drop for PlanJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub(super) struct VisualBpmWindow {
    pub points: Vec<VbpmPoint>,
    pub ppqn: u32,
    pub approximate: bool,
    /// Length of the song (seconds) the curve spans.
    pub song_secs: f64,
    /// The current tempo as points over seconds (the grey curve).
    pub current: Vec<VbpmPoint>,
    /// Bounds captured from the song ruler, in the current project PPQN.
    region: Option<(u64, u64)>,
    pub lines: Vec<String>,
    pub error: Option<String>,
    /// The planned change and the inputs + project state it belongs to.
    pub plan: Option<(u64, Box<VbpmPlan>)>,
    job: Option<PlanJob>,
    dragging: Option<usize>,
    /// v1.4 (parity S06): Follow the melody.
    pub melody: MelodyOpts,
    /// The catch-up way's Write button was pressed.
    melody_write: bool,
}

/// The project state a plan read (as Change PPQN's key).
fn state_key(doc: &PlumDocument) -> u64 {
    super::ppqn::state_key(doc)
}

fn ppqn_of(doc: &PlumDocument) -> Option<u32> {
    plumspirit_engine::editor::ppqn::current_ppqn(doc).ok()
}

/// The document's tempo curve as points over seconds.
pub(super) fn current_points(doc: &PlumDocument) -> Vec<VbpmPoint> {
    let map = TempoMap::for_document(doc, 48_000);
    doc.conductor()
        .tempo_points()
        .iter()
        .map(|p| VbpmPoint {
            secs: map.seconds_at_tick(p.tick),
            bpm: tempo_bpm_f64(p.value),
            linear: p.interp == Interp::Linear,
        })
        .collect()
}

/// The song's length in seconds (last note end, at least 1 s).
fn song_seconds(doc: &PlumDocument) -> f64 {
    let map = TempoMap::for_document(doc, 48_000);
    map.seconds_at_tick(doc.duration_ticks()).max(1.0)
}

fn selected_points(doc: &PlumDocument, (start, end): (u64, u64)) -> (Vec<VbpmPoint>, f64) {
    let source = doc.conductor().tempo_points();
    let map = TempoMap::for_document(doc, retime::NS_RATE);
    let ppqn = u64::from(ppqn_of(doc).unwrap_or(960));
    let first = doc.conductor().tempo_index_at(start);
    let last = source.partition_point(|p| p.tick < end) - 1;
    let zero = map.fx_at_tick(start);
    let secs = |tick| (map.fx_at_tick(tick) - zero) as f64 / (1u64 << 32) as f64 / 1e9;
    let duration = secs(end);
    let mut points = vec![VbpmPoint {
        secs: 0.0,
        bpm: map.bpm_at_tick(start, ppqn),
        linear: source[first].interp == Interp::Linear,
    }];
    points.extend(source.iter().filter(|p| start < p.tick && p.tick < end).map(|p| VbpmPoint {
        secs: secs(p.tick),
        bpm: p.bpm_f64(),
        linear: p.interp == Interp::Linear,
    }));
    let last_bpm =
        if source[last].interp == Interp::Linear { map.bpm_at_tick(end, ppqn) } else { source[last].bpm_f64() };
    points.push(VbpmPoint { secs: duration, bpm: last_bpm, linear: false });
    (points, duration)
}

/// A BPM value from a float (6 decimals, within PlumSpirit's range).
fn bpm_value(b: f64) -> Result<Bpm, String> {
    let b = b.clamp(0.000_001, 1e12);
    Bpm::parse(&format!("{b:.6}")).map_err(|e| format!("{b} BPM: {e:?}"))
}

/// The curve over seconds as Conductor tempo points at `ppqn`: each segment
/// lasts exactly its seconds under native semantics (a step holds its BPM; a
/// ramp is linear in the new ticks, whose length follows from
/// `t = 60·L/(P·(b1−b0))·ln(b1/b0)`). Boundaries are whole ticks (the plan
/// measures the effect); points on one tick merge.
pub(super) fn target_points(points: &[VbpmPoint], ppqn: u32) -> Result<Vec<TempoPoint>, String> {
    let mut pts: Vec<VbpmPoint> =
        points.iter().copied().filter(|p| p.secs.is_finite() && p.bpm.is_finite() && p.bpm > 0.0).collect();
    if pts.is_empty() {
        return Err("Add at least one tempo point.".into());
    }
    pts.sort_by(|a, b| a.secs.total_cmp(&b.secs));
    pts[0].secs = 0.0;
    let p = f64::from(ppqn);
    let mut out: Vec<TempoPoint> = Vec::with_capacity(pts.len());
    let mut q = 0.0f64;
    for (i, pt) in pts.iter().enumerate() {
        if i > 0 {
            let a = pts[i - 1];
            let ds = (pt.secs - a.secs).max(0.0);
            let (b0, b1) = (a.bpm, pt.bpm);
            q += if a.linear && (b1 - b0).abs() > 1e-12 {
                ds * p * (b1 - b0) / (60.0 * (b1 / b0).ln())
            } else {
                ds * b0 * p / 60.0
            };
        }
        let tick = q.round().max(0.0) as u64;
        let tp = retime::point(
            tick,
            TempoValue::Bpm(bpm_value(pt.bpm)?),
            if pt.linear { Interp::Linear } else { Interp::Step },
        );
        if out.last().is_some_and(|l| l.tick == tick) {
            out.pop();
        }
        out.push(tp);
    }
    Ok(out)
}

/// A ready-made curve over `len` seconds around tempo `b`.
pub(super) fn preset(i: usize, len: f64, b: f64, current: &[VbpmPoint]) -> Vec<VbpmPoint> {
    let pt = |secs: f64, bpm: f64, linear: bool| VbpmPoint { secs, bpm, linear };
    match i {
        1 => vec![pt(0.0, b / 2.0, true), pt(len / 2.0, b * 2.0, true), pt(len, b / 2.0, false)],
        2 => (0..6).map(|k| pt(len * k as f64 / 6.0, b * (0.6 + 0.3 * k as f64), false)).collect(),
        3 => (0..=16).map(|k| pt(len * k as f64 / 16.0, if k % 2 == 0 { b * 0.45 } else { b * 2.4 }, k < 16)).collect(),
        4 => {
            vec![pt(0.0, b, false), pt(len / 3.0, b, true), pt(len / 2.0, b * 2.5, true), pt(len * 2.0 / 3.0, b, false)]
        }
        _ => current.to_vec(),
    }
}

impl VisualBpmWindow {
    fn new(doc: &PlumDocument) -> VisualBpmWindow {
        let current = current_points(doc);
        let ppqn = ppqn_of(doc).unwrap_or(960);
        let first = current.first().map_or(120.0, |p| p.bpm);
        VisualBpmWindow {
            melody: MelodyOpts::new(first),
            melody_write: false,
            points: current.clone(),
            ppqn,
            approximate: false,
            song_secs: song_seconds(doc),
            current,
            region: None,
            lines: Vec::new(),
            error: None,
            plan: None,
            job: None,
            dragging: None,
        }
    }

    fn set_region(&mut self, doc: &PlumDocument, region: Option<(u64, u64)>) {
        let (points, duration) =
            region.map_or_else(|| (current_points(doc), song_seconds(doc)), |range| selected_points(doc, range));
        self.region = region;
        self.ppqn = ppqn_of(doc).unwrap_or(self.ppqn);
        self.points = points.clone();
        self.current = points;
        self.song_secs = duration;
        self.dragging = None;
        self.lines.clear();
        self.error = None;
        self.plan = None;
    }

    fn local_target(&self, doc: &PlumDocument) -> Result<Vec<TempoPoint>, String> {
        if self.region.is_some() && ppqn_of(doc) != Some(self.ppqn) {
            return Err("The project PPQN changed. Load the current time selection again.".into());
        }
        target_points(&self.points, self.ppqn)
    }

    fn song_target(&self, doc: &PlumDocument) -> Result<Vec<TempoPoint>, String> {
        let local = self.local_target(doc)?;
        match self.region {
            Some(range) => regional_tempo_curve(doc, range, &local).map(|(curve, _)| curve),
            None => Ok(local),
        }
    }

    /// The inputs as one number (a plan for other inputs is never applied).
    fn inputs_key(&self, doc_key: u64) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        doc_key.hash(&mut h);
        self.ppqn.hash(&mut h);
        self.region.hash(&mut h);
        for p in &self.points {
            p.secs.to_bits().hash(&mut h);
            p.bpm.to_bits().hash(&mut h);
            p.linear.hash(&mut h);
        }
        h.finish()
    }

    fn min_bpm(&self) -> f64 {
        self.points.iter().map(|p| p.bpm).fold(f64::INFINITY, f64::min)
    }
}

impl PlumSpiritApp {
    pub(super) fn open_visual_bpm(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        if ppqn_of(doc).is_none() {
            self.set_status(
                "Visual BPM needs a project with PPQN timing (SMPTE keeps real time already).",
                StatusKind::Warning,
            );
            return;
        }
        self.visual_bpm = Some(VisualBpmWindow::new(doc));
    }

    /// Starts a preflight worker for the displayed draft and source document.
    pub(super) fn visual_bpm_preview(&mut self, ctx: &egui::Context) {
        let Some(o) = self.open.as_ref() else {
            return;
        };
        let doc = o.doc.clone();
        let Some(w) = self.visual_bpm.as_mut() else {
            return;
        };
        if w.job.is_some() {
            return;
        }
        let target = match w.local_target(&doc) {
            Ok(t) => t,
            Err(e) => {
                w.error = Some(e);
                return;
            }
        };
        w.error = None;
        w.plan = None;
        w.lines = vec!["Computing the plan…".into()];
        let key = w.inputs_key(state_key(&doc));
        let ppqn = w.ppqn;
        let region = w.region;
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let source = Arc::as_ptr(&doc) as usize;
        let ctx2 = ctx.clone();
        let spawned = std::thread::Builder::new().name("plumspirit-visual-bpm".into()).spawn(move || {
            let plan = preview_visual_bpm(&doc, &target, ppqn, region, &worker_cancel);
            let r = plan.map(Box::new);
            drop(doc);
            let _ = tx.send(r);
            ctx2.request_repaint();
        });
        match spawned {
            Ok(_) => w.job = Some(PlanJob { key, draft_key: w.inputs_key(0), source, cancel, reply: rx }),
            Err(e) => w.error = Some(format!("Could not start the plan: {e}.")),
        }
    }

    /// Collects a finished Preview (once per frame); true while one runs.
    pub(super) fn visual_bpm_poll(&mut self) -> bool {
        let doc = self.open.as_ref().map(|o| &o.doc);
        let Some(w) = self.visual_bpm.as_mut() else {
            return false;
        };
        let Some(job) = w.job.as_ref() else {
            return false;
        };
        if job.draft_key != w.inputs_key(0) || doc.is_none_or(|d| Arc::as_ptr(d) as usize != job.source) {
            job.cancel.store(true, Ordering::Relaxed);
            w.lines = vec!["Closing the previous preview…".into()];
        }
        let result = match job.reply.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => {
                Err("The Visual BPM preview worker exited. Press Preview to try again.".into())
            }
        };
        let key = job.key;
        let current = !job.cancel.load(Ordering::Relaxed) && doc.is_some_and(|d| key == w.inputs_key(state_key(d)));
        w.job = None;
        if !current {
            w.lines = vec!["Press Preview to check the current settings.".into()];
            return false;
        }
        match result {
            Ok(plan) => {
                w.lines = plan.report.lines();
                if let Err(why) = plan.report.check(w.approximate) {
                    w.lines.push(why);
                }
                w.plan = Some((key, plan));
            }
            Err(e) => {
                w.lines.clear();
                w.error = Some(e);
            }
        }
        false
    }

    /// Applies the Preview as one undo step (refused when the inputs or the
    /// project changed since, or when the strict gate does not pass).
    pub(super) fn visual_bpm_apply(&mut self) {
        let Some(doc) = self.open.as_ref().map(|o| o.doc.as_ref()) else {
            return;
        };
        let doc_key = state_key(doc);
        let old_points = doc.conductor().tempo_points().to_vec();
        let Some(from) = ppqn_of(doc) else {
            return;
        };
        let original = current_points(doc);
        let Some(w) = self.visual_bpm.as_mut() else {
            return;
        };
        let key = w.inputs_key(doc_key);
        let Some((k, plan)) = w.plan.take() else {
            w.error = Some("Press Preview first.".into());
            return;
        };
        if k != key {
            w.error = Some("The curve or the project changed since the Preview; press Preview again.".into());
            return;
        }
        if let Err(why) = plan.report.check(w.approximate) {
            w.error = Some(why);
            w.plan = Some((k, plan));
            return;
        }
        let to = w.ppqn;
        let target = match w.song_target(doc) {
            Ok(t) => t,
            Err(e) => {
                w.error = Some(e);
                return;
            }
        };
        let worst = plan.report.retime.max_err_ms();
        self.halt_for_retime();
        self.roll.cancel_gesture();
        self.graphs.cancel();
        let op = Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" };
        if self.apply_op(op).is_some() {
            // The views, cursor, playheads and time selection follow the map.
            if let Ok(map) = RetimeMap::new(from, &old_points, to, &target) {
                self.retime_views_by(from, to, |t| map.map_tick(t).tick.min(u64::MAX / 2));
            }
            self.visual_bpm_before = Some(original);
            self.visual_bpm = None;
            self.set_status(
                format!(
                    "Visual BPM: new tempo curve at {} PPQN; every note keeps its time (worst {:.3} ms). Undo restores the previous grid.",
                    group_digits(u64::from(to)),
                    worst
                ),
                StatusKind::Info,
            );
        }
    }

    /// The window (once per frame while open).
    pub(super) fn visual_bpm_ui(&mut self, ctx: &egui::Context) {
        if self.visual_bpm.is_none() {
            return;
        }
        let busy = self.visual_bpm_poll();
        // The dialog only reads the project. Holding another Arc through
        // Apply would prevent the edit from taking exclusive ownership.
        let Some(doc) = self.open.as_ref().map(|o| o.doc.as_ref()) else {
            self.visual_bpm = None;
            return;
        };
        let active = self.active_track();
        let selection = self.time_selection.filter(|&(start, end)| start < end);
        let before = self.visual_bpm_before.clone();
        let (mut preview, mut apply, mut close) = (false, false, false);
        let mut open = true;
        let Some(w) = self.visual_bpm.as_mut() else {
            return;
        };
        egui::Window::new("Visual BPM Manipulation (Experimental)")
            .id(egui::Id::new("v14-visual-bpm"))
            .open(&mut open)
            .default_width(680.0)
            .resizable(true)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "Draw a new tempo over the song's time. The notes stretch and compress on the grid; what you hear stays where it is.",
                    )
                    .small(),
                );
                ui.horizontal(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new("Preview")).clicked() {
                        preview = true;
                    }
                    if busy {
                        ui.spinner();
                    }
                    let can = !busy
                        && w.plan
                            .as_ref()
                            .is_some_and(|(_, p)| p.report.check(w.approximate).is_ok());
                    if ui
                        .add_enabled(can, egui::Button::new("Apply"))
                        .on_disabled_hover_text("Preview first. Strict Apply requires native and MIDI export timing within 1 ms.")
                        .clicked()
                    {
                        apply = true;
                    }
                    if ui.button("Close").clicked() {
                        close = true;
                    }
                });
                if let Some(e) = &w.error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 125.0).max(80.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if ui.add_enabled(!busy && selection.is_some(), egui::Button::new("Use time selection")).clicked() {
                                w.set_region(doc, selection);
                            }
                            if let Some((start, end)) = w.region {
                                if ui.add_enabled(!busy, egui::Button::new("Use whole song")).clicked() {
                                    w.set_region(doc, None);
                                } else {
                                    ui.label(format!("Ticks {} to {}", group_digits(start), group_digits(end)));
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Preset:");
                            for (i, name) in PRESETS.iter().enumerate() {
                                let usable = i != 5 || (before.is_some() && w.region.is_none());
                                if ui.add_enabled(usable, egui::Button::new(*name).small()).clicked() {
                                    let b = w.current.first().map_or(120.0, |p| p.bpm);
                                    w.points = if i == 5 {
                                        before.clone().unwrap_or_default()
                                    } else {
                                        preset(i, w.song_secs, b, &w.current)
                                    };
                                    w.plan = None;
                                }
                            }
                        });
                        if w.region.is_none() {
                            melody_ui(ui, w, doc, active);
                        }
                        curve_plot(ui, w);
                        sample_plot(ui, w, doc, active);
                        points_table(ui, w);
                        ui.horizontal(|ui| {
                            ui.label("PPQN:");
                            if w.region.is_some() {
                                ui.label(format!("{} (project resolution)", group_digits(u64::from(w.ppqn))));
                                return;
                            }
                            if ui
                                .add(egui::DragValue::new(&mut w.ppqn).range(1..=2_147_483_647))
                                .changed()
                            {
                                w.plan = None;
                            }
                            let need = guaranteed_ppqn(w.min_bpm(), 1.0, true);
                            if ui
                                .button("Auto (1 ms)")
                                .on_hover_text("Pick a PPQN for 1 ms native tick precision at the slowest tempo. Preview also checks MIDI tempo encoding.")
                                .clicked()
                                && let Some(p) = need
                            {
                                w.ppqn = p.max(ppqn_of(doc).unwrap_or(1));
                                w.plan = None;
                            }
                            if w.ppqn > 32_767 {
                                ui.label(RichText::new("Above 32,767: MIDI export rescales the PPQN.").small().weak());
                            }
                        });
                        if ui
                            .checkbox(&mut w.approximate, "Allow an approximate result (errors over 1 ms)")
                            .changed()
                        {
                            w.plan = None;
                        }
                        ui.separator();
                        for l in &w.lines {
                            ui.label(RichText::new(l).small());
                        }
                    });
            });
        if !open || close {
            self.visual_bpm = None;
            return;
        }
        if preview {
            self.visual_bpm_preview(ctx);
        }
        if apply {
            self.visual_bpm_apply();
        }
        if self.visual_bpm.as_mut().is_some_and(|w| std::mem::take(&mut w.melody_write)) {
            self.melody_write_catch_ups();
        }
    }

    /// v1.4 (parity S06): the catch-up way's Write — the jumps and their catch-ups into the Conductor in one Undo step;
    /// the window closes (its curves describe the old tempo).
    pub(super) fn melody_write_catch_ups(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        let active = self.active_track();
        let Some(o) = self.visual_bpm.as_ref().map(|w| w.melody.clone()) else {
            return;
        };
        let made = melody_catch_ups(doc, active, &o).and_then(|(pts, c)| {
            doc.conductor().prepare_tempo_points(&pts, true).map(|edit| (edit, c)).map_err(|e| e.to_string())
        });
        match made {
            Ok((edit, c)) => {
                self.halt_for_retime();
                if self.apply_op(Operation::Conductor { edit, label: "Melody Tempo Jumps" }).is_some() {
                    self.visual_bpm = None;
                    let kept = if c.plain > 0 {
                        format!(" ({} gaps kept their tempo)", group_digits(c.plain as u64))
                    } else {
                        String::new()
                    };
                    self.set_status(
                        format!("{} tempo jumps with catch-ups written{kept}.", group_digits(c.caught as u64)),
                        StatusKind::Info,
                    );
                }
            }
            Err(e) => {
                if let Some(w) = self.visual_bpm.as_mut() {
                    w.error = Some(e);
                }
            }
        }
    }
}

/// v1.4 (parity S06): Follow the melody — tempo jumps at the melody's notes.
fn melody_ui(ui: &mut egui::Ui, w: &mut VisualBpmWindow, doc: &PlumDocument, active: usize) {
    egui::CollapsingHeader::new("Follow the melody (tempo jumps)")
        .id_salt("v14-vbpm-melody")
        .show(ui, |ui| {
            let m = &mut w.melody;
            ui.label(
                RichText::new(
                    "The tempo jumps at the melody's notes (Spiderweb's Melody); the notes keep their time.",
                )
                .small(),
            );
            let pick = |ui: &mut egui::Ui, id: &str, v: &mut usize, names: &[&str]| {
                egui::ComboBox::from_id_salt(id)
                    .selected_text(names[(*v).min(names.len() - 1)])
                    .show_ui(ui, |ui| {
                        for (i, n) in names.iter().enumerate() {
                            ui.selectable_value(v, i, *n);
                        }
                    });
            };
            ui.horizontal(|ui| {
                ui.label("Jump at:");
                pick(ui, "v14-melody-follow", &mut m.follow, MELODY_FOLLOW);
                if m.follow == 2 {
                    pick(ui, "v14-melody-step", &mut m.step, MELODY_VALUES);
                }
            });
            if m.follow != 2 {
                ui.horizontal(|ui| {
                    ui.label("Skip notes shorter than");
                    pick(ui, "v14-melody-shortest", &mut m.shortest, MELODY_VALUES);
                    ui.label("Back to normal after a rest over");
                    ui.add(egui::DragValue::new(&mut m.rest).range(0.0..=1_000.0).speed(0.25).suffix(" beats"));
                });
                ui.horizontal(|ui| {
                    ui.label("Jump every");
                    ui.add(egui::DragValue::new(&mut m.every).range(1..=1_000).suffix(" notes"));
                    ui.checkbox(&mut m.pitch, "Higher notes jump further; the lowest");
                    ui.add_enabled(m.pitch, egui::DragValue::new(&mut m.lowest).range(0.0..=100.0).suffix(" %"));
                });
            }
            ui.horizontal(|ui| {
                ui.label("Between jumps:");
                pick(ui, "v14-melody-shape", &mut m.shape, SHAPE_NAMES);
                ui.add(egui::DragValue::new(&mut m.lo).range(0.001..=100_000.0).speed(1.0).suffix(" BPM"));
                ui.label(if m.shape == 0 { "to" } else { "and" });
                ui.add(egui::DragValue::new(&mut m.hi).range(0.001..=100_000.0).speed(1.0).suffix(" BPM"));
                ui.label("normal");
                ui.add(egui::DragValue::new(&mut m.normal).range(0.001..=100_000.0).speed(1.0).suffix(" BPM"));
                if m.shape == 3 && ui.small_button("New random").clicked() {
                    m.seed = m.seed.wrapping_add(1);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Strength:");
                pick(ui, "v14-melody-strength", &mut m.strength, melody_tempo::STRENGTH_NAMES)
                    ;
                ui.label(RichText::new("each jump goes this share of the way from the normal tempo, first jump to last").small().weak());
            });
            ui.horizontal(|ui| {
                ui.label("Way:");
                pick(ui, "v14-melody-way", &mut m.way, MELODY_WAYS);
                if m.way == 1 {
                    ui.label("hold each jump for");
                    ui.add(egui::DragValue::new(&mut m.hold).range(1.0..=99.0).suffix(" % of the gap"));
                    ui.label("catch up");
                    pick(ui, "v14-melody-catch", &mut m.catch_shape, melody_tempo::CATCH_SHAPE_NAMES);
                }
            });
            if m.way == 1 {
                if ui
                    .button("Write the tempo jumps")
                    .on_hover_text("Writes the jumps and their catch-ups into the Conductor (one Undo step): every jump on time, the notes between earlier or later.")
                    .clicked()
                {
                    w.melody_write = true;
                }
            } else if ui
                .button("Make the curve")
                .on_hover_text("Replaces the target curve with the jumps; Preview and Apply as usual.")
                .clicked()
            {
                match melody_points(doc, active, m) {
                    Ok((pts, n)) => {
                        w.points = pts;
                        w.plan = None;
                        w.error = None;
                        w.lines = vec![format!("{} jumps made.", group_digits(n as u64))];
                    }
                    Err(e) => w.error = Some(e),
                }
            }
        });
}

/// The current (grey) and target (accent) tempo over seconds; points drag.
fn curve_plot(ui: &mut egui::Ui, w: &mut VisualBpmWindow) {
    let (resp, painter) = ui.allocate_painter(Vec2::new(ui.available_width(), 180.0), Sense::click_and_drag());
    let r = resp.rect.shrink(6.0);
    painter.rect_filled(resp.rect, 0.0, ui.visuals().extreme_bg_color);
    let len = w.song_secs.max(1e-3);
    let top = w.points.iter().chain(&w.current).map(|p| p.bpm).fold(1.0f64, f64::max) * 1.15;
    let to_screen = |s: f64, b: f64| {
        Pos2::new(
            r.left() + (s / len).clamp(0.0, 1.0) as f32 * r.width(),
            r.bottom() - (b / top).clamp(0.0, 1.0) as f32 * r.height(),
        )
    };
    let line = |pts: &[VbpmPoint], color: Color32| {
        let mut v = Vec::with_capacity(pts.len() * 2 + 1);
        for (i, p) in pts.iter().enumerate() {
            v.push(to_screen(p.secs, p.bpm));
            let next = pts.get(i + 1).map_or(len, |n| n.secs);
            let nb = match pts.get(i + 1) {
                Some(n) if p.linear => n.bpm,
                _ => p.bpm,
            };
            v.push(to_screen(next, nb));
        }
        painter.add(egui::Shape::line(v, Stroke::new(1.5, color)));
    };
    line(&w.current, Color32::from_gray(130));
    let accent = ui.visuals().selection.bg_fill;
    line(&w.points, accent);
    for p in &w.points {
        painter.circle_filled(to_screen(p.secs, p.bpm), 4.0, accent);
    }
    painter.text(
        r.left_top(),
        egui::Align2::LEFT_TOP,
        format!("{:.0} BPM", top),
        egui::FontId::proportional(10.0),
        ui.visuals().weak_text_color(),
    );
    let from_screen = |pos: Pos2| {
        (
            ((pos.x - r.left()) / r.width()).clamp(0.0, 1.0) as f64 * len,
            ((r.bottom() - pos.y) / r.height()).clamp(0.0, 1.0) as f64 * top,
        )
    };
    if resp.drag_started()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        w.dragging = w
            .points
            .iter()
            .enumerate()
            .map(|(i, p)| (i, to_screen(p.secs, p.bpm).distance(pos)))
            .filter(|x| x.1 < 10.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|x| x.0);
    }
    if let (Some(i), Some(pos)) = (w.dragging, resp.interact_pointer_pos())
        && resp.dragged()
    {
        let (s, b) = from_screen(pos);
        w.points[i].bpm = b.max(0.01);
        if i > 0 {
            w.points[i].secs = s;
        }
        w.plan = None;
    }
    if resp.drag_stopped() {
        w.dragging = None;
        w.points.sort_by(|a, b| a.secs.total_cmp(&b.secs));
    }
    if resp.double_clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let (s, b) = from_screen(pos);
        w.points.push(VbpmPoint { secs: s, bpm: b.max(0.01), linear: false });
        w.points.sort_by(|a, b| a.secs.total_cmp(&b.secs));
        w.plan = None;
    }
}

/// A bounded sample of the active track's notes: where they sit now (grey)
/// and on the new grid (accent), over ticks — the visual stretch.
fn sample_plot(ui: &mut egui::Ui, w: &VisualBpmWindow, doc: &PlumDocument, track: usize) {
    let Some(from) = ppqn_of(doc) else {
        return;
    };
    let Ok(target) = w.song_target(doc) else {
        return;
    };
    let Ok(map) = RetimeMap::new(from, doc.conductor().tempo_points(), w.ppqn, &target) else {
        return;
    };
    let Some(t) = doc.track(track) else {
        return;
    };
    let notes: Vec<(u64, u64, u8)> =
        t.notes.iter().take(SAMPLE_NOTES).map(|v| (v.start_tick, v.end_tick(), v.attrs.pitch())).collect();
    if notes.is_empty() {
        return;
    }
    let mut c = map.cursor();
    let mapped: Vec<(u64, u64)> = notes.iter().map(|&(s, e, _)| (c.map_tick(s).tick, c.map_tick(e).tick)).collect();
    let end0 = notes.iter().map(|n| n.1).max().unwrap_or(1).max(1) as f32;
    let end1 = mapped.iter().map(|n| n.1).max().unwrap_or(1).max(1) as f32;
    let (lo, hi) = notes.iter().fold((127u8, 0u8), |(a, b), n| (a.min(n.2), b.max(n.2)));
    let (resp, painter) = ui.allocate_painter(Vec2::new(ui.available_width(), 120.0), Sense::hover());
    let r = resp.rect.shrink(4.0);
    painter.rect_filled(resp.rect, 0.0, ui.visuals().extreme_bg_color);
    let half = Rect::from_min_max(r.min, Pos2::new(r.max.x, r.center().y - 2.0));
    let lower = Rect::from_min_max(Pos2::new(r.min.x, r.center().y + 2.0), r.max);
    let y = |rect: Rect, p: u8| rect.bottom() - (f32::from(p - lo) + 0.5) / (f32::from(hi - lo) + 1.0) * rect.height();
    let accent = ui.visuals().selection.bg_fill;
    for (i, n) in notes.iter().enumerate() {
        let (a, b) = (n.0 as f32 / end0, n.1 as f32 / end0);
        painter.line_segment(
            [
                Pos2::new(half.left() + a * half.width(), y(half, n.2)),
                Pos2::new(half.left() + b * half.width(), y(half, n.2)),
            ],
            Stroke::new(1.0, Color32::from_gray(150)),
        );
        let m = mapped[i];
        let (a, b) = (m.0 as f32 / end1, m.1 as f32 / end1);
        painter.line_segment(
            [
                Pos2::new(lower.left() + a * lower.width(), y(lower, n.2)),
                Pos2::new(lower.left() + b * lower.width(), y(lower, n.2)),
            ],
            Stroke::new(1.0, accent),
        );
    }
    ui.label(
        RichText::new(format!(
            "Active track, first {} notes: now (top) and on the new grid (bottom), each scaled to its own width.",
            group_digits(notes.len() as u64)
        ))
        .small()
        .weak(),
    );
}

fn points_table(ui: &mut egui::Ui, w: &mut VisualBpmWindow) {
    egui::CollapsingHeader::new(format!("Points ({})", w.points.len())).id_salt("v14-vbpm-points").show(ui, |ui| {
        let mut remove = None;
        let mut changed = false;
        egui::Grid::new("v14-vbpm-grid").striped(true).show(ui, |ui| {
            ui.label("Seconds");
            ui.label("BPM");
            ui.label("Ramp to next");
            ui.end_row();
            for (i, p) in w.points.iter_mut().enumerate() {
                changed |=
                    ui.add_enabled(i > 0, egui::DragValue::new(&mut p.secs).speed(0.05).range(0.0..=1e9)).changed();
                changed |= ui.add(egui::DragValue::new(&mut p.bpm).speed(0.5).range(0.001..=1e9)).changed();
                changed |= ui.checkbox(&mut p.linear, "").changed();
                if i > 0 && ui.small_button("✕").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        if let Some(i) = remove {
            w.points.remove(i);
            changed = true;
        }
        if ui.small_button("Add point").clicked() {
            let last = w.points.last().copied().unwrap_or(VbpmPoint { secs: 0.0, bpm: 120.0, linear: false });
            w.points.push(VbpmPoint { secs: (last.secs + w.song_secs / 8.0).min(w.song_secs), ..last });
            changed = true;
        }
        if changed {
            w.points.sort_by(|a, b| a.secs.total_cmp(&b.secs));
            w.plan = None;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::test_support::Harness;
    use super::*;
    use crate::app::commands::Command;
    use plumspirit_engine::model::{NoteAttrs, NoteOffKind, NoteRecord, SubchannelId};

    fn song() -> PlumDocument {
        let mut d = PlumDocument::new_project("v".into(), Bpm::DEFAULT, 960);
        let recs: Vec<NoteRecord> = (0..400u64)
            .map(|k| NoteRecord {
                start_tick: k * 240,
                duration_ticks: 120,
                attrs: NoteAttrs::new(40 + (k % 40) as u8, 100, 0, 64, NoteOffKind::NoteOff).unwrap(),
                sub: SubchannelId(0),
                group: 0,
            })
            .collect();
        d.track_mut(0).unwrap().notes.insert_sorted_batch(&recs, false).unwrap();
        d
    }

    #[test]
    fn seconds_curves_become_tick_points_that_last_their_seconds() {
        let pts = vec![
            VbpmPoint { secs: 0.0, bpm: 60.0, linear: false },
            VbpmPoint { secs: 2.0, bpm: 120.0, linear: true },
            VbpmPoint { secs: 5.0, bpm: 240.0, linear: false },
        ];
        let t = target_points(&pts, 960).unwrap();
        // 2 s at 60 BPM = 2 beats = 1,920 ticks.
        assert_eq!(t[1].tick, 1920);
        let map = TempoMap::from_points(48_000, 960, &t);
        assert!((map.seconds_at_tick(t[1].tick) - 2.0).abs() < 1e-9);
        assert!((map.seconds_at_tick(t[2].tick) - 5.0).abs() < 1e-3);
        assert!(target_points(&[], 960).is_err());
        for i in 0..PRESETS.len() - 1 {
            let p = preset(i, 30.0, 120.0, &pts);
            assert!(target_points(&p, 960).is_ok(), "preset {i}");
        }
    }

    #[test]
    fn the_window_previews_on_a_worker_applies_one_undo_step_and_keeps_time() {
        let mut h = Harness::new(song());
        assert!(h.command(Command::VisualBpm));
        let ctx = h.ctx.clone();
        let before: Vec<f64> = {
            let d = h.doc();
            let m = TempoMap::for_document(d, 48_000);
            d.tracks()[0].notes.iter().map(|v| m.seconds_at_tick(v.start_tick)).collect()
        };
        let fp = h.doc().state_fingerprint();
        {
            let w = h.app.visual_bpm.as_mut().expect("the window");
            w.points = preset(2, w.song_secs, 120.0, &w.current);
            w.ppqn = 7_680;
        }
        // Apply without a Preview is refused.
        h.app.visual_bpm_apply();
        assert!(h.app.visual_bpm.as_ref().unwrap().error.is_some());
        h.app.visual_bpm_preview(&ctx);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while h.app.visual_bpm_poll() {
            assert!(std::time::Instant::now() < until, "the plan finishes");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let w = h.app.visual_bpm.as_ref().unwrap();
        assert!(w.plan.is_some(), "{:?} {:?}", w.error, w.lines);
        assert!(w.lines.iter().any(|l| l.contains("Timing error")));
        assert!(w.plan.as_ref().unwrap().1.report.check(false).is_ok(), "{:?}", w.lines);
        assert!(h.click_text(egui::vec2(1280.0, 900.0), "Apply"));
        assert!(h.app.visual_bpm.is_none(), "applied and closed: {}", h.status());
        let after: Vec<f64> = {
            let d = h.doc();
            let m = TempoMap::for_document(d, 48_000);
            d.tracks()[0].notes.iter().map(|v| m.seconds_at_tick(v.start_tick)).collect()
        };
        assert_eq!(before.len(), after.len());
        for (a, b) in before.iter().zip(&after) {
            assert!((a - b).abs() <= 1e-3, "{a} → {b}");
        }
        assert!(h.doc().conductor().tempo_points().len() >= 3);
        assert!(h.command(Command::Undo));
        assert_eq!(h.doc().state_fingerprint(), fp);
        // The "before" preset now restores the original curve.
        assert!(h.app.visual_bpm_before.is_some());
    }

    #[test]
    fn the_window_applies_visual_bpm_to_the_time_selection() {
        let mut h = Harness::new(song());
        let original = h.doc().state_fingerprint();
        let q = u64::from(ppqn_of(h.doc()).unwrap());
        h.app.time_selection = Some((q, 3 * q));
        assert!(h.command(Command::VisualBpm));
        let size = egui::vec2(1280.0, 900.0);
        assert!(h.click_text(size, "Use time selection"));
        let w = h.app.visual_bpm.as_mut().unwrap();
        assert_eq!(w.region, Some((q, 3 * q)));
        assert_eq!(w.song_secs, 1.0);
        w.points = vec![VbpmPoint { secs: 0.0, bpm: 240.0, linear: false }];
        h.app.visual_bpm_preview(&h.ctx);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while h.app.visual_bpm_poll() {
            assert!(std::time::Instant::now() < until, "the regional plan finishes");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let w = h.app.visual_bpm.as_ref().unwrap();
        assert!(w.lines.iter().any(|line| line.starts_with("Selected time:")), "{:?}", w.error);
        assert!(w.plan.as_ref().unwrap().1.report.check(false).is_ok(), "{:?}", w.lines);
        assert!(h.click_text(size, "Apply"));
        assert!(h.app.visual_bpm.is_none(), "{}", h.status());
        assert_eq!(ppqn_of(h.doc()), Some(q as u32));
        assert_eq!(h.app.time_selection, Some((q, 5 * q)));
        assert!(h.command(Command::Undo));
        assert_eq!(h.doc().state_fingerprint(), original);
    }

    #[test]
    fn changing_the_draft_while_preview_runs_rejects_the_result() {
        let mut h = Harness::new(song());
        let original = h.doc().state_fingerprint();
        assert!(h.command(Command::VisualBpm));
        h.app.visual_bpm_preview(&h.ctx);
        let w = h.app.visual_bpm.as_mut().unwrap();
        let canceled = Arc::clone(&w.job.as_ref().unwrap().cancel);
        w.points[0].bpm = 240.0;
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while h.app.visual_bpm_poll() {
            assert!(std::time::Instant::now() < until, "the obsolete plan stops");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(canceled.load(Ordering::Relaxed));
        let w = h.app.visual_bpm.as_ref().unwrap();
        assert!(w.plan.is_none() && w.job.is_none());
        assert_eq!(h.doc().state_fingerprint(), original);
    }

    #[test]
    fn an_exited_visual_bpm_worker_releases_the_preview_button() {
        let mut h = Harness::new(song());
        assert!(h.command(Command::VisualBpm));
        let doc = &h.app.open.as_ref().unwrap().doc;
        let w = h.app.visual_bpm.as_mut().unwrap();
        let (sender, reply) = channel();
        w.job = Some(PlanJob {
            key: w.inputs_key(state_key(doc)),
            draft_key: w.inputs_key(0),
            source: Arc::as_ptr(doc) as usize,
            cancel: Arc::new(AtomicBool::new(false)),
            reply,
        });
        drop(sender);
        assert!(!h.app.visual_bpm_poll());
        let w = h.app.visual_bpm.as_ref().unwrap();
        assert!(w.job.is_none());
        assert!(w.error.as_ref().unwrap().contains("preview worker exited"));
    }

    /// v1.4 parity S06: Follow the melody makes jumps at the active track's notes (one per note start, back to normal
    /// after the last one), and the planned change keeps every note's time.
    #[test]
    fn following_the_melody_makes_jumps_that_keep_the_notes_in_time() {
        let mut h = Harness::new(song());
        assert!(h.command(Command::VisualBpm));
        let ctx = h.ctx.clone();
        let before: Vec<f64> = {
            let d = h.doc();
            let m = TempoMap::for_document(d, 48_000);
            d.tracks()[0].notes.iter().map(|v| m.seconds_at_tick(v.start_tick)).collect()
        };
        {
            let doc = h.doc().clone();
            let w = h.app.visual_bpm.as_mut().expect("the window");
            // Rests of 120 ticks (1/8) are shorter than one beat: one run.
            w.melody.shape = 1; // Jump
            let (pts, n) = melody_points(&doc, 0, &w.melody).unwrap();
            assert_eq!(n, 400);
            // A jump and a return halfway per note (the run's end at the
            // normal tempo already: left out).
            assert_eq!(pts.len(), 800);
            assert_eq!(pts[0].bpm, w.melody.lo);
            assert!((pts[2].secs - before[1]).abs() < 1e-9);
            // Every other note: half the jumps; the top note of all tracks: the
            // same notes here; every quarter: a jump per beat.
            let mut o = w.melody.clone();
            o.every = 2;
            assert_eq!(melody_points(&doc, 0, &o).unwrap().1, 200);
            o.every = 1;
            o.follow = 1;
            assert_eq!(melody_points(&doc, 0, &o).unwrap().1, 400);
            o.follow = 2;
            assert_eq!(melody_points(&doc, 0, &o).unwrap().1, 400 * 240 / 960);
            // Nothing long enough to follow.
            o.follow = 0;
            o.shortest = 0;
            assert!(melody_points(&doc, 0, &o).is_err());
            w.points = pts;
            w.ppqn = guaranteed_ppqn(w.min_bpm(), 1.0, true).unwrap().max(960);
        }
        h.app.visual_bpm_preview(&ctx);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while h.app.visual_bpm_poll() {
            assert!(std::time::Instant::now() < until, "the plan finishes");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let w = h.app.visual_bpm.as_ref().unwrap();
        assert!(w.plan.is_some(), "{:?} {:?}", w.error, w.lines);
        h.app.visual_bpm_apply();
        assert!(h.app.visual_bpm.is_none(), "applied and closed");
        let d = h.doc();
        let m = TempoMap::for_document(d, 48_000);
        let after: Vec<f64> = d.tracks()[0].notes.iter().map(|v| m.seconds_at_tick(v.start_tick)).collect();
        for (a, b) in before.iter().zip(&after) {
            assert!((a - b).abs() <= 1e-3, "{a} → {b}");
        }
        assert!(d.conductor().tempo_points().len() > 400);
    }

    /// v1.4 parity S06, the catch-up way: the jumps and their catch-ups are written into the Conductor in one Undo
    /// step; every jump (here every note start) stays at its time.
    #[test]
    fn the_catch_up_way_writes_jumps_that_land_on_time() {
        let mut h = Harness::new(song());
        let starts = |d: &PlumDocument| -> Vec<f64> {
            let m = TempoMap::for_document(d, 48_000);
            d.tracks()[0].notes.iter().map(|v| m.seconds_at_tick(v.start_tick)).collect()
        };
        let before = starts(h.doc());
        let tempos = h.doc().conductor().tempo_points().len();
        assert!(h.command(Command::VisualBpm));
        {
            let w = h.app.visual_bpm.as_mut().expect("the window");
            w.melody.way = 1;
            w.melody.shape = 2; // Up–down
            w.melody.lo = 200.0;
            w.melody.hi = 150.0;
            w.melody.rest = 4.0;
        }
        h.app.melody_write_catch_ups();
        assert!(h.app.visual_bpm.is_none(), "written and closed: {}", h.status());
        assert!(h.doc().conductor().tempo_points().len() > tempos + 100);
        let after = starts(h.doc());
        for (a, b) in before.iter().zip(&after) {
            assert!((a - b).abs() <= 1e-3, "{a} → {b}");
        }
        // The notes keep their ticks; one Undo restores the tempo.
        assert!(h.command(Command::Undo));
        assert_eq!(h.doc().conductor().tempo_points().len(), tempos);
    }

    /// v1.4 parity S06: Strength Grow — the first jump stays at the normal tempo, the last goes the whole way.
    #[test]
    fn strength_grows_the_jumps_from_the_first_to_the_last() {
        let doc = song();
        let mut o = MelodyOpts::new(120.0);
        o.shape = 1; // Jump: the first BPM, back to normal halfway
        o.strength = 1; // Grow
        let (pts, n) = melody_points(&doc, 0, &o).unwrap();
        assert_eq!(n, 400);
        assert!((pts[0].bpm - 120.0).abs() < 1e-9, "{:?}", &pts[..3]);
        let last_jump = pts.iter().rev().find(|p| (p.bpm - 120.0).abs() > 1e-9).unwrap();
        assert!((last_jump.bpm - o.lo).abs() < 1e-9);
    }
}
