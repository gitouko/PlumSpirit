//! v1.1 V11-AUT-01 / V11-AUT-02 — CC Automation Clips with curves and an
//! LFO (contract §015). See `docs/v1_1/AUTOMATION.md`.
//!
//! An **Automation Clip** binds one genuinely controllable MIDI parameter — a Control Change number (0–127) or Pitch
//! Bend on one channel — to a curve over a span of a track (or of a clip content): draggable points with a tension
//! handle between each pair, step / linear / curve interpolation, an optional LFO (rate in ticks, so it follows tempo
//! changes; phase, waveform, pulse width, skew, depth, offset) and an end behaviour.
//!
//! **No second CC engine.** Applying a clip writes its sampled values as ordinary channel events into the host's
//! existing event store (the same store the Event Graph edits and the scheduler, Pre-Render and export read), replacing
//! that parameter's events in the clip's span (and in its previous span when re-applied). The definition is kept as
//! PlumSpirit project metadata (owner [`AUTOMATION_OWNER`]) so the clip can be edited again; definition and events
//! change together in one undo step.
//!
//! **Sampling.** MIDI CC values are 7-bit (Pitch Bend 14-bit) events, so the continuous curve is sampled every `step`
//! ticks from the clip's start, each value rounded to the parameter's range; a sample equal to the previous one is
//! dropped (de-duplication), the last tick of the span is always written, and at most [`MAX_EVENTS`] events are written
//! (the step grows until they fit — reported, never silent). **Collisions:** the latest applied clip owns its span
//! (Replace); clips of other parameters or channels never interact. Events written at a tick follow the events already
//! there and precede that tick's notes (`prepare_replace`).
//!
//! **Not bound:** plugin parameters without a Standard MIDI equivalent (FL mixer / VST knobs) — PlumSpirit never
//! pretends to control an absent plugin.

use super::controllers::{ControllerKind, prepare_replace};
use super::{EditError, NoteTarget};
use crate::history::Operation;
use crate::model::metadata::{Metadata, Record, Value};
use crate::model::{ContentId, PlumDocument, RawEvent, TrackId};
use std::collections::BTreeMap;

pub const AUTOMATION_OWNER: &str = "plumspirit.automation";
pub const AUTOMATION_RECORD_VERSION: u32 = 1;
/// Events one clip writes at most.
pub const MAX_EVENTS: usize = 65_536;
/// Automation clips one project keeps.
pub const MAX_CLIPS: usize = 256;
/// Points one curve has at most.
pub const MAX_POINTS: usize = 128;

/// Interpolation between points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interp {
    /// Holds each point's value until the next.
    Step,
    Linear,
    /// Linear shaped by each segment's tension.
    #[default]
    Curve,
}

impl Interp {
    pub const ALL: [Interp; 3] = [Interp::Step, Interp::Linear, Interp::Curve];
    pub fn label(self) -> &'static str {
        match self {
            Interp::Step => "Step",
            Interp::Linear => "Linear",
            Interp::Curve => "Curve",
        }
    }
    fn key(self) -> i64 {
        self as i64
    }
    fn from_key(k: i64) -> Interp {
        match k {
            0 => Interp::Step,
            1 => Interp::Linear,
            _ => Interp::Curve,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wave {
    #[default]
    Sine,
    Triangle,
    /// Pulse (width = `pulse_width`).
    Square,
    Saw,
}

impl Wave {
    pub const ALL: [Wave; 4] = [Wave::Sine, Wave::Triangle, Wave::Square, Wave::Saw];
    pub fn label(self) -> &'static str {
        match self {
            Wave::Sine => "Sine",
            Wave::Triangle => "Triangle",
            Wave::Square => "Pulse",
            Wave::Saw => "Saw",
        }
    }
    fn key(self) -> i64 {
        self as i64
    }
    fn from_key(k: i64) -> Wave {
        match k {
            1 => Wave::Triangle,
            2 => Wave::Square,
            3 => Wave::Saw,
            _ => Wave::Sine,
        }
    }
}

/// The LFO added to the curve (all amounts in the parameter's 0–1 range).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lfo {
    /// One cycle in ticks (bar-based: follows the tempo map); when `seconds` is set, in milliseconds instead (clock
    /// time: the rate stays the same through tempo changes).
    pub period: u64,
    pub seconds: bool,
    /// Start phase, 0–1.
    pub phase: f64,
    pub wave: Wave,
    /// Pulse width / skew of the cycle, 0.01–0.99 (0.5 symmetric).
    pub pulse_width: f64,
    /// Peak deviation, 0–1.
    pub depth: f64,
    /// Added to the result, −1 – 1.
    pub offset: f64,
}

impl Default for Lfo {
    fn default() -> Self {
        Lfo { period: 1920, seconds: false, phase: 0.0, wave: Wave::Sine, pulse_width: 0.5, depth: 0.25, offset: 0.0 }
    }
}

impl Lfo {
    /// The wave's value (−1 – 1) at `t` ticks from the clip's start (a tick rate).
    pub fn at(&self, t: u64) -> f64 {
        self.at_cycles(t as f64 / self.period.max(1) as f64)
    }

    /// The wave's value after `cycles` cycles from the clip's start.
    pub fn at_cycles(&self, cycles: f64) -> f64 {
        let x = (cycles + self.phase).rem_euclid(1.0);
        let w = self.pulse_width.clamp(0.01, 0.99);
        // Skew: the first half of the cycle lasts `w`.
        let u = if x < w { 0.5 * x / w } else { 0.5 + 0.5 * (x - w) / (1.0 - w) };
        match self.wave {
            Wave::Sine => (u * std::f64::consts::TAU).sin(),
            Wave::Triangle => {
                if u < 0.25 {
                    4.0 * u
                } else if u < 0.75 {
                    2.0 - 4.0 * u
                } else {
                    4.0 * u - 4.0
                }
            }
            Wave::Square => {
                if x < w {
                    1.0
                } else {
                    -1.0
                }
            }
            Wave::Saw => 2.0 * u - 1.0,
        }
    }
}

/// A curve point: `at` ticks from the clip's start, `value` 0–1, `tension` (−1 – 1) of the segment that starts here (0
/// straight; > 0 slow start, < 0 fast start).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoPoint {
    pub at: u64,
    pub value: f64,
    pub tension: f64,
}

/// What happens after the clip's span.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EndMode {
    /// The last value stays (nothing written after the span).
    #[default]
    Hold,
    /// One event at the span's end returns the parameter to this value.
    Reset(u16),
}

/// The parameter an Automation Clip controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    Cc(u8),
    /// V11-AUT-02: a 14-bit controller (0–31) written as its MSB and its LSB (the controller + 32), MSB first.
    Cc14(u8),
    PitchBend,
}

impl Param {
    pub fn kind(self) -> ControllerKind {
        match self {
            Param::Cc(n) | Param::Cc14(n) => ControllerKind::Cc(n),
            Param::PitchBend => ControllerKind::PitchBend,
        }
    }
    /// The controllers the parameter writes (MSB first).
    pub fn kinds(self) -> Vec<ControllerKind> {
        match self {
            Param::Cc14(n) => vec![ControllerKind::Cc(n), ControllerKind::Cc(n + 32)],
            p => vec![p.kind()],
        }
    }
    /// The parameter's largest value (127, or 16,383 for Pitch Bend and 14-bit controllers).
    pub fn max(self) -> u16 {
        match self {
            Param::Cc(_) => 127,
            Param::Cc14(_) | Param::PitchBend => 16_383,
        }
    }
    pub fn label(self) -> String {
        match self {
            Param::Cc(n) => format!("CC {n}"),
            Param::Cc14(n) => format!("CC {n}/{} (14-bit)", n + 32),
            Param::PitchBend => "Pitch Bend".into(),
        }
    }
    /// The events of one value at `tick` (two for a 14-bit controller).
    pub fn events(self, channel: u8, tick: u64, v: u16) -> Vec<RawEvent> {
        match self {
            Param::Cc14(n) => vec![
                ControllerKind::Cc(n).event(channel, tick, v >> 7),
                ControllerKind::Cc(n + 32).event(channel, tick, v & 127),
            ],
            p => vec![p.kind().event(channel, tick, v)],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AutomationClip {
    pub id: u32,
    pub name: String,
    pub track: TrackId,
    /// `None`: the track's own events; else an owned clip content's (e.g. a pattern member) on that track.
    pub content: Option<ContentId>,
    pub channel: u8,
    pub param: Param,
    /// Host ticks of the span `[start, start + length]`.
    pub start: u64,
    pub length: u64,
    pub points: Vec<AutoPoint>,
    pub interp: Interp,
    pub lfo: Option<Lfo>,
    /// Sampling interval in ticks (≥ 1).
    pub step: u64,
    pub end: EndMode,
}

impl AutomationClip {
    /// A new clip: a ramp from 0 to full over `length`.
    pub fn new(track: TrackId, channel: u8, param: Param, start: u64, length: u64, ppqn: u64) -> Self {
        AutomationClip {
            id: 0,
            name: format!("{} Automation", param.label()),
            track,
            content: None,
            channel,
            param,
            start,
            length: length.max(1),
            points: vec![
                AutoPoint { at: 0, value: 0.0, tension: 0.0 },
                AutoPoint { at: length.max(1), value: 1.0, tension: 0.0 },
            ],
            interp: Interp::Curve,
            lfo: None,
            step: (ppqn / 16).max(1),
            end: EndMode::Hold,
        }
    }

    /// The curve (before the LFO), 0–1, at `t` ticks from the start.
    pub fn envelope(&self, t: u64) -> f64 {
        let p = &self.points;
        match p.len() {
            0 => 0.0,
            1 => p[0].value,
            _ => {
                if t <= p[0].at {
                    return p[0].value;
                }
                let i = p.partition_point(|q| q.at <= t);
                if i >= p.len() {
                    return p[p.len() - 1].value;
                }
                let (a, b) = (p[i - 1], p[i]);
                let span = b.at.saturating_sub(a.at).max(1) as f64;
                let x = ((t - a.at) as f64 / span).clamp(0.0, 1.0);
                let y = match self.interp {
                    Interp::Step => 0.0,
                    Interp::Linear => x,
                    Interp::Curve => shape(x, a.tension),
                };
                a.value + (b.value - a.value) * y
            }
        }
    }

    /// The parameter's value at `t` ticks from the start (curve + LFO, clamped to the range). A seconds-rate LFO is
    /// placed by tick here (a steady tempo of 120 BPM at 480 PPQN); [`AutomationClip::value_in`] uses the song's tempo
    /// map.
    pub fn value_at(&self, t: u64) -> u16 {
        self.value_in(t, &|x| x as f64 / 960.0)
    }

    /// The value at `t` ticks from the start, `seconds(tick)` giving the
    /// song time of a host tick (for a seconds-rate LFO).
    pub fn value_in(&self, t: u64, seconds: &dyn Fn(u64) -> f64) -> u16 {
        let mut v = self.envelope(t);
        if let Some(l) = &self.lfo {
            let cycles = if l.seconds {
                let s = seconds(self.start.saturating_add(t)) - seconds(self.start);
                s * 1000.0 / l.period.max(1) as f64
            } else {
                t as f64 / l.period.max(1) as f64
            };
            v += l.depth * l.at_cycles(cycles) + l.offset;
        }
        let max = f64::from(self.param.max());
        (v.clamp(0.0, 1.0) * max).round() as u16
    }

    /// The events the clip writes, as `(host tick, value)`: one sample every `step` ticks (grown until at most
    /// [`MAX_EVENTS`] fit), equal neighbours dropped, the span's last tick always present, plus the end reset. Returns
    /// the points and the step used.
    pub fn sample(&self) -> (Vec<(u64, u16)>, u64) {
        self.sample_in(&|x| x as f64 / 960.0)
    }

    /// [`AutomationClip::sample`] with the song's time (seconds-rate LFO).
    pub fn sample_in(&self, seconds: &dyn Fn(u64) -> f64) -> (Vec<(u64, u16)>, u64) {
        let mut step = self.step.max(1);
        while self.length / step + 2 > MAX_EVENTS as u64 {
            step = step.saturating_mul(2);
        }
        let mut out: Vec<(u64, u16)> = Vec::new();
        let push = |t: u64, v: u16, out: &mut Vec<(u64, u16)>, force: bool| {
            if force || out.last().is_none_or(|&(_, last)| last != v) {
                out.push((self.start.saturating_add(t), v));
            }
        };
        let mut t = 0u64;
        while t < self.length {
            push(t, self.value_in(t, seconds), &mut out, false);
            t = t.saturating_add(step);
        }
        let end = self.start.saturating_add(self.length);
        if out.last().is_none_or(|&(tt, _)| tt != end) {
            push(self.length, self.value_in(self.length, seconds), &mut out, true);
        }
        if let EndMode::Reset(v) = self.end {
            let v = v.min(self.param.max());
            let at = self.start.saturating_add(self.length).saturating_add(1);
            out.push((at, v));
        }
        (out, step)
    }

    /// The host ticks this clip's events occupy.
    pub fn span(&self) -> (u64, u64) {
        let end = self.start.saturating_add(self.length);
        let end = if matches!(self.end, EndMode::Reset(_)) { end.saturating_add(1) } else { end };
        (self.start, end)
    }

    fn target(&self, doc: &PlumDocument) -> Option<NoteTarget> {
        let host = doc.index_of(self.track)?;
        Some(match self.content {
            None => NoteTarget::Track(host),
            Some(c) => NoteTarget::Content { host, content: c },
        })
    }

    fn check(&self) -> Result<(), String> {
        if self.channel > 15 {
            return Err("Choose a MIDI channel from 1 to 16.".into());
        }
        if let Param::Cc(n) = self.param
            && n > 127
        {
            return Err("Choose a controller from 0 to 127.".into());
        }
        if let Param::Cc14(n) = self.param
            && n > 31
        {
            return Err("A 14-bit controller is one of 0 to 31 (with 32 to 63).".into());
        }
        if self.points.is_empty() || self.points.len() > MAX_POINTS {
            return Err(format!("A curve needs 1 to {MAX_POINTS} points."));
        }
        if self.points.windows(2).any(|w| w[0].at > w[1].at) {
            return Err("The points must be in time order.".into());
        }
        if self.points.iter().any(|p| !(p.value.is_finite() && p.tension.is_finite()) || p.at > self.length) {
            return Err("A point lies outside the clip.".into());
        }
        if self.start.checked_add(self.length + 1).is_none() {
            return Err("The clip ends too late.".into());
        }
        Ok(())
    }
}

/// The tension curve: `x` in 0–1 bent by `k` (−1 – 1); 0 is straight.
pub fn shape(x: f64, k: f64) -> f64 {
    let k = k.clamp(-0.99, 0.99);
    if k.abs() < 1e-9 {
        return x;
    }
    // A power curve: k > 0 starts slowly (exponent > 1).
    let e = if k > 0.0 { 1.0 + 9.0 * k } else { 1.0 / (1.0 - 9.0 * k) };
    x.powf(e)
}

// ----------------------------------------------------------- library

fn int(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Integer(i)) => Some(*i),
        _ => None,
    }
}

fn u(v: Option<&Value>) -> Option<u64> {
    int(v).and_then(|i| u64::try_from(i).ok())
}

const FIX: f64 = 1_000_000.0;

fn fx(v: f64) -> Value {
    Value::Integer((v * FIX).round() as i64)
}

fn unfx(v: Option<&Value>) -> Option<f64> {
    int(v).map(|i| i as f64 / FIX)
}

/// The automation clips stored in `meta` (malformed entries are skipped).
pub fn clips_of(meta: &Metadata) -> (Vec<AutomationClip>, u32) {
    let Some(r) = meta.get(AUTOMATION_OWNER) else {
        return (Vec::new(), 1);
    };
    let Value::Object(o) = &r.value else {
        return (Vec::new(), 1);
    };
    let next = u(o.get("next")).and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
    let mut out = Vec::new();
    if let Some(Value::Array(cs)) = o.get("clips") {
        for c in cs {
            if let Some(c) = parse_clip(c) {
                out.push(c);
            }
        }
    }
    (out, next)
}

fn parse_clip(v: &Value) -> Option<AutomationClip> {
    let Value::Object(o) = v else { return None };
    let Some(Value::Text(name)) = o.get("name") else {
        return None;
    };
    let param = match int(o.get("cc"))? {
        -1 => Param::PitchBend,
        n if o.get("bits14") == Some(&Value::Bool(true)) => Param::Cc14(u8::try_from(n).ok().filter(|n| *n < 32)?),
        n => Param::Cc(u8::try_from(n).ok().filter(|n| *n < 128)?),
    };
    let mut points = Vec::new();
    if let Some(Value::Array(ps)) = o.get("points") {
        for p in ps {
            let Value::Array(t) = p else { return None };
            points.push(AutoPoint { at: u(t.first())?, value: unfx(t.get(1))?, tension: unfx(t.get(2))? });
        }
    }
    let lfo = match o.get("lfo") {
        Some(Value::Object(l)) => Some(Lfo {
            period: u(l.get("period"))?.max(1),
            seconds: l.get("seconds") == Some(&Value::Bool(true)),
            phase: unfx(l.get("phase"))?,
            wave: Wave::from_key(int(l.get("wave"))?),
            pulse_width: unfx(l.get("pw"))?,
            depth: unfx(l.get("depth"))?,
            offset: unfx(l.get("offset"))?,
        }),
        _ => None,
    };
    let end = match int(o.get("reset")) {
        Some(v) if v >= 0 => EndMode::Reset(u16::try_from(v).ok()?),
        _ => EndMode::Hold,
    };
    Some(AutomationClip {
        id: u32::try_from(u(o.get("id"))?).ok()?,
        name: name.clone(),
        track: TrackId(u32::try_from(u(o.get("track"))?).ok()?),
        content: match int(o.get("content")) {
            Some(c) if c >= 0 => Some(ContentId(u32::try_from(c).ok()?)),
            _ => None,
        },
        channel: u8::try_from(u(o.get("channel"))?).ok().filter(|c| *c < 16)?,
        param,
        start: u(o.get("start"))?,
        length: u(o.get("length"))?.max(1),
        points,
        interp: Interp::from_key(int(o.get("interp"))?),
        lfo,
        step: u(o.get("step"))?.max(1),
        end,
    })
}

fn clip_value(c: &AutomationClip) -> Value {
    let i = |v: u64| Value::Integer(i64::try_from(v).unwrap_or(i64::MAX));
    let mut o = BTreeMap::new();
    o.insert("id".into(), i(u64::from(c.id)));
    o.insert("name".into(), Value::Text(c.name.clone()));
    o.insert("track".into(), i(u64::from(c.track.0)));
    o.insert("content".into(), Value::Integer(c.content.map_or(-1, |c| i64::from(c.0))));
    o.insert("channel".into(), i(u64::from(c.channel)));
    o.insert(
        "cc".into(),
        Value::Integer(match c.param {
            Param::Cc(n) | Param::Cc14(n) => i64::from(n),
            Param::PitchBend => -1,
        }),
    );
    if matches!(c.param, Param::Cc14(_)) {
        o.insert("bits14".into(), Value::Bool(true));
    }
    o.insert("start".into(), i(c.start));
    o.insert("length".into(), i(c.length));
    o.insert("interp".into(), Value::Integer(c.interp.key()));
    o.insert("step".into(), i(c.step));
    o.insert(
        "reset".into(),
        Value::Integer(match c.end {
            EndMode::Reset(v) => i64::from(v),
            EndMode::Hold => -1,
        }),
    );
    o.insert(
        "points".into(),
        Value::Array(c.points.iter().map(|p| Value::Array(vec![i(p.at), fx(p.value), fx(p.tension)])).collect()),
    );
    if let Some(l) = &c.lfo {
        let mut m = BTreeMap::new();
        m.insert("period".into(), i(l.period));
        if l.seconds {
            m.insert("seconds".into(), Value::Bool(true));
        }
        m.insert("phase".into(), fx(l.phase));
        m.insert("wave".into(), Value::Integer(l.wave.key()));
        m.insert("pw".into(), fx(l.pulse_width));
        m.insert("depth".into(), fx(l.depth));
        m.insert("offset".into(), fx(l.offset));
        o.insert("lfo".into(), Value::Object(m));
    }
    Value::Object(o)
}

fn with_clips(meta: &Metadata, clips: &[AutomationClip], next: u32) -> Result<Metadata, String> {
    let mut m = meta.clone();
    let rec = (!clips.is_empty()).then(|| {
        let mut o = BTreeMap::new();
        o.insert("next".into(), Value::Integer(i64::from(next)));
        o.insert("clips".into(), Value::Array(clips.iter().map(clip_value).collect()));
        Record { version: AUTOMATION_RECORD_VERSION, value: Value::Object(o) }
    });
    m.set(AUTOMATION_OWNER, rec).map_err(|e| format!("The automation clips cannot be saved: {e}"))?;
    Ok(m)
}

/// The automation clips of `doc` whose track (and content) still exist.
pub fn clips(doc: &PlumDocument) -> Vec<AutomationClip> {
    let (mut v, _) = clips_of(&doc.project().metadata);
    v.retain(|c| c.target(doc).is_some() && c.content.is_none_or(|k| doc.clips().content(k).is_some()));
    v
}

/// What applying a clip did (for the dialog's fidelity line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApplyReport {
    pub samples: u64,
    pub events: usize,
    pub step: u64,
}

/// The events edit on `c`'s host removing the events of each `(parameter, channel, span)` in `remove` and adding
/// `points` of `c`'s parameter (one edit: one base revision).
fn replace_edit(
    doc: &PlumDocument, c: &AutomationClip, remove: &[(ControllerKind, u8, (u64, u64))], points: &[(u64, u16)],
) -> Result<crate::editor::controllers::EventsEdit, EditError> {
    let t = c.target(doc).ok_or(EditError::Stale)?;
    let view = super::note_view(doc, t)?;
    let events = view.events().events();
    let idx: Vec<usize> = events
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            remove.iter().any(|&(k, ch, (a, b))| e.tick >= a && e.tick <= b && k.value_of(e, ch).is_some())
        })
        .map(|(i, _)| i)
        .collect();
    let add: Vec<RawEvent> = points.iter().flat_map(|&(t, v)| c.param.events(c.channel, t, v)).collect();
    prepare_replace(view, &idx, &add)
}

/// Applies `clip` (new when its id is 0 or unknown, else re-applied over its stored definition): one undo step writing
/// the events and the definition.
pub fn plan_apply(doc: &PlumDocument, clip: &AutomationClip) -> Result<(Operation, ApplyReport), String> {
    clip.check()?;
    let (mut all, mut next) = clips_of(&doc.project().metadata);
    let mut c = clip.clone();
    let old = all.iter().position(|x| x.id == c.id && c.id != 0);
    if old.is_none() {
        if all.len() >= MAX_CLIPS {
            return Err(format!("A project keeps at most {MAX_CLIPS} automation clips."));
        }
        c.id = next.max(1);
        next = c.id + 1;
    }
    let mut remove: Vec<_> = c.param.kinds().into_iter().map(|k| (k, c.channel, c.span())).collect();
    if let Some(i) = old {
        let prev = &all[i];
        if prev.track != c.track || prev.content != c.content {
            return Err("An automation clip stays on its track; create a new one instead.".into());
        }
        // The previous definition's events go (also when the parameter or channel changed).
        for k in prev.param.kinds() {
            remove.push((k, prev.channel, prev.span()));
        }
    }
    let (points, step) = sample_for(doc, &c);
    let edit = replace_edit(doc, &c, &remove, &points).map_err(|e| e.to_string())?;
    let report = ApplyReport { samples: c.length / step + 1, events: points.len() * c.param.kinds().len(), step };
    let label = if old.is_some() { "Edit Automation Clip" } else { "Create Automation Clip" };
    match old {
        Some(i) => all[i] = c,
        None => all.push(c),
    }
    let meta = with_clips(&doc.project().metadata, &all, next)?;
    Ok((
        Operation::Group {
            ops: vec![Operation::Events { edit, label }, Operation::SetMetadata { table: Box::new(meta), label }],
            label,
        },
        report,
    ))
}

/// Deletes automation clip `id` and the events it wrote (its parameter's events in its span). One undo step.
pub fn plan_delete(doc: &PlumDocument, id: u32) -> Result<Operation, String> {
    let (mut all, next) = clips_of(&doc.project().metadata);
    let Some(i) = all.iter().position(|c| c.id == id) else {
        return Err("That automation clip no longer exists.".into());
    };
    let c = all.remove(i);
    let meta = with_clips(&doc.project().metadata, &all, next)?;
    let mut ops = Vec::new();
    if c.target(doc).is_some() {
        let remove: Vec<_> = c.param.kinds().into_iter().map(|k| (k, c.channel, c.span())).collect();
        let edit = replace_edit(doc, &c, &remove, &[]).map_err(|e| e.to_string())?;
        ops.push(Operation::Events { edit, label: "Delete Automation Clip" });
    }
    ops.push(Operation::SetMetadata { table: Box::new(meta), label: "Delete Automation Clip" });
    Ok(Operation::Group { ops, label: "Delete Automation Clip" })
}

/// The clip's samples with the song's tempo map (a seconds-rate LFO keeps its clock rate through tempo changes). Clips
/// in an owned content use its ticks as song ticks for this (contents start at the clip's offset).
pub fn sample_for(doc: &PlumDocument, c: &AutomationClip) -> (Vec<(u64, u16)>, u64) {
    if c.lfo.is_some_and(|l| l.seconds) {
        let map = crate::model::tempo::TempoMap::for_document(doc, 48_000);
        c.sample_in(&|t| map.seconds_at_tick(t))
    } else {
        c.sample()
    }
}

/// v1.4 (D14-008, Visual BPM): the definitions moved by a song-tick map that need not be straight (`tick`: song tick →
/// new song tick). Every point is mapped at its own song position, so the points stay on the events they wrote; the
/// step is mapped at the clip's start. Refused (with the reason): a lane written into a clip's content (its ticks
/// follow the clip) and a tick-rate LFO (one period would be a different time along the song).
pub fn retime_clips(
    meta: &Metadata, mut tick: impl FnMut(u64) -> Result<u64, String>,
) -> Result<Option<Metadata>, String> {
    if meta.get(AUTOMATION_OWNER).is_none() {
        return Ok(None);
    }
    let (mut all, next) = clips_of(meta);
    if all.is_empty() {
        return Ok(None);
    }
    for c in &mut all {
        if c.content.is_some() {
            return Err(format!(
                "The Automation lane \"{}\" is written into a clip's content; Visual BPM cannot move it yet. Nothing was changed.",
                c.name
            ));
        }
        if c.lfo.is_some_and(|l| !l.seconds) {
            return Err(format!(
                "The Automation lane \"{}\" has an LFO timed in ticks; a tempo curve would change its speed along the song. Time it in seconds first. Nothing was changed.",
                c.name
            ));
        }
        let s = tick(c.start)?;
        let e = tick(c.start.saturating_add(c.length))?;
        let length = e.saturating_sub(s).max(1);
        for p in &mut c.points {
            p.at = tick(c.start.saturating_add(p.at))?.saturating_sub(s).min(length);
        }
        c.step = tick(c.start.saturating_add(c.step))?.saturating_sub(s).max(1);
        c.start = s;
        c.length = length;
    }
    with_clips(meta, &all, next).map(Some)
}

/// V11-AUT-02: the definitions' ticks in a new resolution (Change PPQN), rounded by `tick` as the events are.
pub fn rescale_clips(
    meta: &Metadata, mut tick: impl FnMut(u64) -> Result<u64, String>,
) -> Result<Option<Metadata>, String> {
    if meta.get(AUTOMATION_OWNER).is_none() {
        return Ok(None);
    }
    let (mut all, next) = clips_of(meta);
    for c in &mut all {
        let s = tick(c.start)?;
        let e = tick(c.start.saturating_add(c.length))?;
        c.start = s;
        let old_len = c.length;
        c.length = e.saturating_sub(s).max(1);
        for p in &mut c.points {
            p.at = (tick(p.at)?).min(c.length);
        }
        c.step = tick(c.step)?.max(1);
        if let Some(l) = c.lfo.as_mut()
            && !l.seconds
        {
            l.period = tick(l.period)?.max(1);
        }
        let _ = old_len;
    }
    with_clips(meta, &all, next).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{History, HistoryLimits};
    use crate::model::Bpm;

    fn doc() -> PlumDocument {
        PlumDocument::new_project("auto".into(), Bpm::DEFAULT, 480)
    }

    fn cc_events(d: &PlumDocument, ch: u8, cc: u8) -> Vec<(u64, u16)> {
        let k = ControllerKind::Cc(cc);
        d.track(0).unwrap().events.events().iter().filter_map(|e| k.value_of(e, ch).map(|v| (e.tick, v))).collect()
    }

    #[test]
    fn curves_tension_step_and_lfo_shapes() {
        let t = TrackId(0);
        let mut c = AutomationClip::new(t, 0, Param::Cc(74), 0, 1000, 480);
        c.interp = Interp::Linear;
        assert_eq!(c.value_at(0), 0);
        assert_eq!(c.value_at(500), 64);
        assert_eq!(c.value_at(1000), 127);
        c.interp = Interp::Curve;
        c.points[0].tension = 0.8;
        assert!(c.value_at(500) < 20, "slow start: {}", c.value_at(500));
        c.points[0].tension = -0.8;
        assert!(c.value_at(500) > 100, "fast start: {}", c.value_at(500));
        c.interp = Interp::Step;
        assert_eq!(c.value_at(999), 0);
        assert_eq!(c.value_at(1000), 127);
        // A flat curve at 0.5 with a full-depth square LFO of 200 ticks.
        c.points = vec![AutoPoint { at: 0, value: 0.5, tension: 0.0 }];
        c.lfo = Some(Lfo { period: 200, wave: Wave::Square, depth: 0.5, ..Lfo::default() });
        assert_eq!((c.value_at(10), c.value_at(110), c.value_at(210)), (127, 0, 127));
        let l = Lfo { period: 400, wave: Wave::Sine, depth: 1.0, ..Lfo::default() };
        assert!((l.at(100) - 1.0).abs() < 1e-9 && l.at(300) < -0.99);
        let tri = Lfo { wave: Wave::Triangle, ..l };
        assert!((tri.at(100) - 1.0).abs() < 1e-9 && tri.at(0).abs() < 1e-9);
        let saw = Lfo { wave: Wave::Saw, ..l };
        assert!(saw.at(0) < -0.99 && saw.at(399) > 0.98);
    }

    /// Sampling: every step, equal neighbours dropped, the last tick always
    /// written, bounded by MAX_EVENTS with a grown step.
    #[test]
    fn sampling_deduplicates_and_is_bounded() {
        let t = TrackId(0);
        let mut c = AutomationClip::new(t, 0, Param::Cc(1), 1000, 1920, 480);
        c.step = 10;
        let (pts, step) = c.sample();
        assert_eq!(step, 10);
        assert_eq!(pts.first(), Some(&(1000, 0)));
        assert_eq!(pts.last(), Some(&(2920, 127)));
        assert!(pts.windows(2).all(|w| w[0].1 != w[1].1 && w[0].0 < w[1].0));
        assert!(pts.len() <= 128 + 1, "a 0–127 ramp has at most 128 values");
        // A long wobble is bounded.
        c.length = 50_000_000;
        c.points[1].at = c.length;
        c.lfo = Some(Lfo { period: 3, depth: 0.5, ..Lfo::default() });
        c.step = 1;
        let (pts, step) = c.sample();
        assert!(pts.len() <= MAX_EVENTS + 2, "{}", pts.len());
        assert!(step > 1);
        // Reset at the end.
        let mut r = AutomationClip::new(t, 3, Param::PitchBend, 0, 100, 480);
        r.end = EndMode::Reset(8192);
        let (pts, _) = r.sample();
        assert_eq!(pts.last(), Some(&(101, 8192)));
        assert_eq!(pts[pts.len() - 2].1, 16_383);
    }

    /// V11-AUT-02: a 14-bit controller writes its MSB and LSB at each tick (MSB first) from one 0–16,383 curve; a
    /// seconds-rate LFO keeps its clock rate through a tempo change (twice the tempo: the same number of cycles takes
    /// twice the ticks).
    #[test]
    fn fourteen_bit_pairs_and_seconds_rate_lfo() {
        let mut d = doc();
        let mut h = History::new(HistoryLimits::default());
        let t = d.track(0).unwrap().id();
        let mut c = AutomationClip::new(t, 2, Param::Cc14(1), 0, 960, 480);
        c.interp = Interp::Linear;
        c.step = 120;
        let (op, rep) = plan_apply(&d, &c).unwrap();
        h.apply(&mut d, op).unwrap();
        let msb = cc_events(&d, 2, 1);
        let lsb = cc_events(&d, 2, 33);
        assert_eq!(msb.len(), lsb.len());
        assert_eq!(rep.events, msb.len() * 2);
        let full: Vec<u16> = msb.iter().zip(&lsb).map(|(a, b)| (a.1 << 7) | b.1).collect();
        assert_eq!(full.first(), Some(&0));
        assert_eq!(full.last(), Some(&16_383));
        assert!(full.windows(2).all(|w| w[0] < w[1]), "a rising 14-bit ramp: {full:?}");
        let ev = d.track(0).unwrap().events.events();
        let i = ev.iter().position(|e| ControllerKind::Cc(1).value_of(e, 2).is_some()).unwrap();
        assert!(ControllerKind::Cc(33).value_of(&ev[i + 1], 2).is_some(), "LSB right after MSB");
        let stored = clips(&d)[0].clone();
        assert_eq!(stored.param, Param::Cc14(1));
        assert!(plan_delete(&d, stored.id).map(|op| h.apply(&mut d, op)).is_ok());
        assert!(cc_events(&d, 2, 1).is_empty() && cc_events(&d, 2, 33).is_empty());
        // Seconds-rate LFO: 4 Hz (250 ms) square, at 120 then 240 BPM.
        let mut c = AutomationClip::new(t, 0, Param::Cc(1), 0, 4 * 480, 480);
        c.points = vec![AutoPoint { at: 0, value: 0.5, tension: 0.0 }];
        c.step = 4;
        c.lfo = Some(Lfo { period: 250, seconds: true, wave: Wave::Square, depth: 0.5, ..Lfo::default() });
        let flips = |d: &PlumDocument| {
            let (pts, _) = sample_for(d, &c);
            pts.windows(2).filter(|w| w[0].1 != w[1].1).count()
        };
        let slow = flips(&d); // 2 s at 120 BPM: 8 cycles, ~16 flips
        // Double the tempo: the same ticks last half as long: half the flips.
        let fast_song = PlumDocument::new_project("auto".into(), Bpm::from_integer(240).unwrap(), 480);
        let fast = flips(&fast_song);
        assert!(slow >= 14 && slow <= 17, "{slow}");
        assert!(fast * 2 <= slow + 2 && fast * 2 + 2 >= slow, "{fast} vs {slow}");
    }

    /// Apply writes the events (replacing that CC in the span only), re-apply over a shorter span clears the old tail,
    /// a different CC moves the events, delete removes them, undo restores; definitions round-trip.
    #[test]
    fn apply_reapply_delete_and_undo() {
        let mut d = doc();
        let mut h = History::new(HistoryLimits::default());
        // Unrelated events: CC 7 on channel 0 and CC 74 on channel 1, and a CC 74 outside the span.
        let k74 = ControllerKind::Cc(74);
        let pre = vec![ControllerKind::Cc(7).event(0, 500, 90), k74.event(1, 500, 10), k74.event(0, 5000, 33)];
        let v = super::super::note_view(&d, NoteTarget::Track(0)).unwrap();
        let edit = prepare_replace(v, &[], &pre).unwrap();
        h.apply(&mut d, Operation::Events { edit, label: "x" }).unwrap();
        let t = d.track(0).unwrap().id();
        let mut c = AutomationClip::new(t, 0, Param::Cc(74), 0, 1920, 480);
        c.interp = Interp::Linear;
        let (op, rep) = plan_apply(&d, &c).unwrap();
        h.apply(&mut d, op).unwrap();
        let ev = cc_events(&d, 0, 74);
        assert_eq!(ev.first(), Some(&(0, 0)));
        assert!(ev.contains(&(1920, 127)));
        assert!(ev.contains(&(5000, 33)), "outside the span: kept");
        assert_eq!(rep.events, ev.len() - 1);
        assert_eq!(cc_events(&d, 0, 7), vec![(500, 90)]);
        assert_eq!(cc_events(&d, 1, 74), vec![(500, 10)]);
        let stored = clips(&d);
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].points, c.points);
        // Re-apply shorter: nothing of the old curve is left after 960.
        let mut c2 = stored[0].clone();
        c2.length = 960;
        c2.points[1].at = 960;
        let (op, _) = plan_apply(&d, &c2).unwrap();
        h.apply(&mut d, op).unwrap();
        let ev = cc_events(&d, 0, 74);
        assert!(ev.iter().all(|&(t, _)| t <= 960 || t == 5000), "{ev:?}");
        assert_eq!(clips(&d).len(), 1);
        // Another CC: the CC 74 curve goes, CC 11 appears.
        let mut c3 = clips(&d)[0].clone();
        c3.param = Param::Cc(11);
        let (op, _) = plan_apply(&d, &c3).unwrap();
        h.apply(&mut d, op).unwrap();
        assert_eq!(cc_events(&d, 0, 74), vec![(5000, 33)]);
        assert!(!cc_events(&d, 0, 11).is_empty());
        // Delete: its events go; undo all: back to the three events.
        let op = plan_delete(&d, c3.id).unwrap();
        h.apply(&mut d, op).unwrap();
        assert!(cc_events(&d, 0, 11).is_empty());
        assert!(clips(&d).is_empty());
        for _ in 0..4 {
            h.undo(&mut d).unwrap();
        }
        assert_eq!(cc_events(&d, 0, 74), vec![(5000, 33)]);
        assert!(clips(&d).is_empty());
        assert_eq!(d.track(0).unwrap().events.events().len(), 3);
    }
}
