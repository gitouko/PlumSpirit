//! V112-FLP-AUT-01 — FL Studio automation clips → MIDI controller events.
//!
//! Layouts read from the owner's FL Studio 12.3 project (hashes and counts
//! only, `docs/v1_1_2/FLP_IMPORT.md`; nothing from it is in the repository):
//!
//! * **Event 227** (20 bytes, before the first channel), one per link:
//!   u16 0, u16 source automation channel, u32 0, u16 parameter, u16 target,
//!   u32, u32. A parameter with bit 15 set is a plugin parameter (control
//!   `(p & 0x7fff) − 1`); without it a channel parameter (0 volume,
//!   4 pitch). Target 0x4000 is the project (2 master pitch, 5 tempo).
//! * **Event 234** (on an automation channel): a 21-byte header with the point count at byte 17, then 24-byte points —
//!   f64 beats since the previous point, f64 value 0–1, f32 tension of the segment that ends at the point, 4 bytes not
//!   interpreted — then a trailer.
//! * **Playlist items** of an automation channel: `item_index` is the channel, the length is in ticks, the start/end
//!   offsets are f32 beats into the curve stored as their bits (−1.0: untrimmed).
//! * **Event 213** of a MIDI Out channel: u32 4, u32 MIDI channel (0-based), …, a control table from byte 322 — u8
//!   control, u32 controller (low byte; bit 31 is set on controls that are switched off), u32 type (0 = CC), u32 min,
//!   u32 max, i32, Pascal name, Pascal short name — ended by 0xff.
//!
//! Values: channel volume → CC 7 = value × 128 (FL Studio's default 0.78125
//! gives 100), channel pitch → Pitch Bend = value × 16,384 (0.5 is the
//! center), a MIDI Out control → its controller scaled to the control's
//! min–max, tempo → 60 + value × 462 BPM (FL Studio 12.3; applied only when
//! the clip at the song start gives the project's own tempo). Between points
//! the value follows the segment's tension with PlumSpirit's curve (an
//! approximation of FL Studio's); after the last point it holds.

use super::flp::PlaylistItem;
use crate::editor::automation::shape;
use crate::editor::controllers::ControllerKind;
use crate::model::events::RawEvent;
use std::collections::{BTreeMap, BTreeSet};

pub const EV_PLUGIN_STATE: u8 = 213;
pub const EV_AUTOMATION_LINK: u8 = 227;
pub const EV_AUTOMATION_POINTS: u8 = 234;
pub const LINK_LEN: usize = 20;
pub const POINTS_HEADER: usize = 21;
pub const POINT_LEN: usize = 24;
pub const MIDI_OUT_CONTROLS_AT: usize = 322;
/// The link target that means the project rather than a channel.
pub const PROJECT: u16 = 0x4000;
pub const MAX_POINTS: usize = 1 << 16;
/// Controller and tempo events one import writes at most.
pub const MAX_EVENTS: u64 = 4_000_000;
/// Samples one clip window is read at most.
const MAX_SAMPLES: u64 = 1 << 20;
pub const TEMPO_MIN: f64 = 60.0;
pub const TEMPO_SPAN: f64 = 462.0;

/// One automation link (event 227).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub source: u16,
    pub param: u16,
    pub target: u16,
}

impl Link {
    pub fn parse(d: &[u8]) -> Option<Link> {
        if d.len() != LINK_LEN {
            return None;
        }
        let w = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
        Some(Link { source: w(2), param: w(8), target: w(10) })
    }

    pub fn to_bytes(self) -> Vec<u8> {
        let mut b = vec![0u8; LINK_LEN];
        b[2..4].copy_from_slice(&self.source.to_le_bytes());
        b[8..10].copy_from_slice(&self.param.to_le_bytes());
        b[10..12].copy_from_slice(&self.target.to_le_bytes());
        b[12..16].copy_from_slice(&8u32.to_le_bytes());
        b[16..20].copy_from_slice(&0x1d5u32.to_le_bytes());
        b
    }

    /// The plugin control this link drives (0-based), if it is a plugin parameter.
    pub fn control(self) -> Option<u16> {
        (self.param & 0x8000 != 0).then_some(self.param & 0x7fff).and_then(|p| p.checked_sub(1))
    }
}

/// A curve point: its position in beats from the curve's start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub beat: f64,
    pub value: f64,
    /// Tension (−1 – 1) of the segment that ends here.
    pub tension: f64,
}

/// The points of event 234, or `None` when the payload is not that layout.
pub fn parse_points(d: &[u8]) -> Option<Vec<Point>> {
    if d.len() < POINTS_HEADER {
        return None;
    }
    let n = u32::from_le_bytes([d[17], d[18], d[19], d[20]]) as usize;
    if n > MAX_POINTS || POINTS_HEADER + n * POINT_LEN > d.len() {
        return None;
    }
    let f64at = |o: usize| f64::from_le_bytes(d[o..o + 8].try_into().expect("8 bytes"));
    let mut at = 0.0f64;
    let mut v = Vec::with_capacity(n);
    for k in 0..n {
        let o = POINTS_HEADER + k * POINT_LEN;
        let delta = f64at(o);
        let value = f64at(o + 8);
        let tension = f64::from(f32::from_le_bytes(d[o + 16..o + 20].try_into().expect("4 bytes")));
        if !(delta.is_finite() && delta >= 0.0 && value.is_finite() && tension.is_finite()) {
            return None;
        }
        at += delta;
        v.push(Point { beat: at, value: value.clamp(0.0, 1.0), tension: tension.clamp(-1.0, 1.0) });
    }
    Some(v)
}

/// Event 234's payload for `(beats since the previous point, value, tension)` (tests and fixtures).
pub fn points_bytes(points: &[(f64, f64, f32)]) -> Vec<u8> {
    let mut b = Vec::new();
    for w in [1u32, 64] {
        b.extend_from_slice(&w.to_le_bytes());
    }
    b.push(0);
    for w in [4u32, 3, points.len() as u32] {
        b.extend_from_slice(&w.to_le_bytes());
    }
    for &(d, v, t) in points {
        b.extend_from_slice(&d.to_le_bytes());
        b.extend_from_slice(&v.to_le_bytes());
        b.extend_from_slice(&t.to_le_bytes());
        b.extend_from_slice(&[0, 0, 0, 0]);
    }
    b.extend_from_slice(&[0u8; 112]);
    b
}

/// The curve's value at `beat`: the first point's before it, the last point's after it, the later point's at a jump.
pub fn value_at(p: &[Point], beat: f64) -> f64 {
    let Some(first) = p.first() else {
        return 0.0;
    };
    let i = p.partition_point(|q| q.beat <= beat);
    if i == 0 {
        return first.value;
    }
    if i >= p.len() {
        return p[p.len() - 1].value;
    }
    let (a, b) = (p[i - 1], p[i]);
    let span = b.beat - a.beat;
    if span <= 0.0 {
        return b.value;
    }
    let x = ((beat - a.beat) / span).clamp(0.0, 1.0);
    a.value + (b.value - a.value) * shape(x, b.tension)
}

/// One MIDI Out control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Control {
    pub index: u8,
    pub controller: u8,
    pub active: bool,
    /// 0: Control Change (other values: RPN and the like).
    pub kind: u32,
    pub min: u32,
    pub max: u32,
    pub name: String,
    pub short: String,
}

/// The parts of a MIDI Out plugin state the importer uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MidiOut {
    pub channel: u8,
    pub controls: Vec<Control>,
}

impl MidiOut {
    pub fn control(&self, index: u16) -> Option<&Control> {
        self.controls.iter().find(|c| u16::from(c.index) == index)
    }
}

fn pascal(d: &[u8], p: &mut usize) -> Option<String> {
    let n = usize::from(*d.get(*p)?);
    let s = d.get(*p + 1..*p + 1 + n)?;
    *p += 1 + n;
    Some(s.iter().map(|&c| c as char).collect())
}

/// MIDI Out's state (event 213), or `None` when it is not that layout.
pub fn parse_midi_out(d: &[u8]) -> Option<MidiOut> {
    let u32at = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?)) };
    if u32at(0)? != 4 {
        return None;
    }
    let channel = u32at(4)?;
    if channel > 15 {
        return None;
    }
    let mut p = MIDI_OUT_CONTROLS_AT;
    let mut controls = Vec::new();
    loop {
        let index = *d.get(p)?;
        if index == 0xff {
            break;
        }
        if controls.len() >= 255 {
            return None;
        }
        let ctl = u32at(p + 1)?;
        let kind = u32at(p + 5)?;
        let min = u32at(p + 9)?;
        let max = u32at(p + 13)?;
        p += 21;
        let name = pascal(d, &mut p)?;
        let short = pascal(d, &mut p)?;
        controls.push(Control {
            index,
            controller: (ctl & 0xff) as u8,
            active: ctl & 0x8000_0000 == 0,
            kind,
            min,
            max,
            name,
            short,
        });
    }
    Some(MidiOut { channel: channel as u8, controls })
}

/// A MIDI Out state for tests: the header fields the importer reads and the control table.
pub fn midi_out_bytes(m: &MidiOut) -> Vec<u8> {
    let mut b = vec![0u8; MIDI_OUT_CONTROLS_AT];
    b[0..4].copy_from_slice(&4u32.to_le_bytes());
    b[4..8].copy_from_slice(&u32::from(m.channel).to_le_bytes());
    for c in &m.controls {
        b.push(c.index);
        let ctl = u32::from(c.controller) | if c.active { 0 } else { 0x8000_0000 };
        for w in [ctl, c.kind, c.min, c.max] {
            b.extend_from_slice(&w.to_le_bytes());
        }
        b.extend_from_slice(&(-1i32).to_le_bytes());
        for s in [&c.name, &c.short] {
            b.push(s.len() as u8);
            b.extend_from_slice(s.as_bytes());
        }
    }
    b.push(0xff);
    b
}

/// The curve span an automation clip plays: (first beat, length in ticks).
pub fn window(it: &PlaylistItem) -> Option<(f64, u64)> {
    if it.length == 0 {
        return None;
    }
    let first = if it.start_offset < 0 { 0.0 } else { f64::from(f32::from_bits(it.start_offset as u32)) };
    first.is_finite().then_some((first, u64::from(it.length)))
}

/// `(tick from the clip's start, value)`: every `step` ticks from 0 to `len` (both ends) and at every point inside the
/// window; a tick that holds a point keeps the value after it.
pub fn sample(points: &[Point], first: f64, len: u64, ppq: u32, step: u64) -> Vec<(u64, f64)> {
    let q = f64::from(ppq.max(1));
    let step = step.max(1).max(len / MAX_SAMPLES + 1);
    let mut at: Vec<(u64, f64)> = Vec::new();
    let mut t = 0u64;
    loop {
        at.push((t, first + t as f64 / q));
        if t >= len {
            break;
        }
        t = (t + step).min(len);
    }
    let end = first + len as f64 / q;
    for p in points {
        if p.beat > first && p.beat < end {
            let tick = (((p.beat - first) * q).round() as u64).min(len);
            at.push((tick, p.beat));
        }
    }
    at.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut out: Vec<(u64, f64)> = Vec::with_capacity(at.len());
    for (tick, beat) in at {
        let v = value_at(points, beat);
        match out.last_mut() {
            Some(last) if last.0 == tick => last.1 = v,
            _ => out.push((tick, v)),
        }
    }
    out
}

/// How a 0–1 value becomes the controller's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scale {
    /// Channel volume → CC 7: value × 128, at most 127.
    Volume,
    /// Channel pitch → Pitch Bend: value × 16,384, at most 16,383.
    Bend,
    /// A MIDI Out control: min + value × (max − min).
    Range(u8, u8),
}

impl Scale {
    /// The value `v` (0–1 in FL Studio) as a 0–1 position in the target parameter's range, so that `round(unit × max)`
    /// is [`Scale::apply`]. What FL Studio's 0 and 1 stand for in the target parameter.
    pub fn range(self) -> (u16, u16) {
        match self {
            Scale::Volume => (0, 128),
            Scale::Bend => (0, 16_384),
            Scale::Range(a, b) => (u16::from(a), u16::from(b)),
        }
    }

    pub fn unit(self, v: f64) -> f64 {
        let v = v.clamp(0.0, 1.0);
        match self {
            Scale::Volume => (v * 128.0 / 127.0).min(1.0),
            Scale::Bend => (v * 16_384.0 / 16_383.0).min(1.0),
            Scale::Range(a, b) => {
                let (a, b) = (f64::from(a), f64::from(b));
                ((a + v * (b - a)) / 127.0).clamp(0.0, 1.0)
            }
        }
    }

    pub fn apply(self, v: f64) -> u16 {
        let v = v.clamp(0.0, 1.0);
        match self {
            Scale::Volume => (v * 128.0).round().min(127.0) as u16,
            Scale::Bend => (v * 16_384.0).round().min(16_383.0) as u16,
            Scale::Range(a, b) => {
                let (a, b) = (f64::from(a), f64::from(b));
                (a + v * (b - a)).round().clamp(0.0, 127.0) as u16
            }
        }
    }
}

/// An FL channel as the mapping needs it.
#[derive(Clone, Debug, Default)]
pub struct Channel {
    pub kind: Option<u8>,
    pub name: Option<String>,
    pub plugin: Option<String>,
    /// The PlumSpirit track of a channel that plays notes.
    pub track: Option<usize>,
    /// The MIDI channels (bits 0–15) the channel's imported notes use.
    pub midi_channels: u16,
    pub midi_out: Option<MidiOut>,
    /// Automation points (automation channels).
    pub points: Option<Vec<Point>>,
}

pub struct Input<'a> {
    pub ppq: u32,
    pub items: &'a [PlaylistItem],
    pub channels: &'a BTreeMap<u16, Channel>,
    pub links: &'a [Link],
    pub project_milli_bpm: Option<u32>,
    /// Payloads of event 227 / 234 that were not the expected layout.
    pub odd_links: u32,
    pub odd_points: u32,
}

/// An event the import adds to a track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Added {
    Event(RawEvent),
    /// A tempo change (microseconds per quarter note) for the Conductor.
    Tempo(u32),
}

/// V112-AUT-CLIP-01: one FL automation clip (channel) as a PlumSpirit Automation Clip for one target track: its curve
/// already in the target's value scale, and every playlist placement.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipSpec {
    pub name: String,
    /// The tracks whose channels it drives (their notes' channels are in `channels`).
    pub targets: BTreeSet<usize>,
    pub param: crate::editor::automation::Param,
    pub channels: u16,
    pub points: Vec<crate::editor::automation::AutoPoint>,
    /// What FL Studio's 0 and 1 stand for in the parameter.
    pub range: (u16, u16),
    /// A new placement's length (the most used one).
    pub length: u64,
    /// (FL playlist row from 1, song start, offset into the curve, length) per playlist clip.
    pub places: Vec<(u32, u64, u64, u64)>,
}

/// What [`build`] found: tempo changes for the Conductor (track 0, tick order), the Automation Clips and the report.
#[derive(Default)]
pub struct Built {
    pub per_track: BTreeMap<usize, Vec<(u64, Added)>>,
    pub autoclips: Vec<ClipSpec>,
    /// (fidelity: 0 exact, 1 converted, 2 assumed, 3 not imported; subject, detail)
    pub lines: Vec<(u8, &'static str, String)>,
    pub clips: u64,
    pub events: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Skip {
    TooManyPoints,
    Unlinked,
    NoPoints,
    BadWindow,
    MasterPitch,
    ProjectParam(u16),
    ChannelParam(u16),
    NotInstrument,
    NoTrack,
    OtherPlugin,
    NoControl,
    ControlOff,
    NotCc,
    TempoUnconfirmed,
}

impl Skip {
    fn text(self) -> String {
        match self {
            Skip::TooManyPoints => format!(
                "have more than {} points (a PlumSpirit Automation Clip's limit)",
                crate::editor::autoclips::MAX_POINTS
            ),
            Skip::Unlinked => "are linked to no parameter".into(),
            Skip::NoPoints => "have points that could not be read".into(),
            Skip::BadWindow => "have a window that could not be read".into(),
            Skip::MasterPitch => {
                "drive Master pitch, which has no MIDI equivalent (each device's bend range differs)"
                    .into()
            }
            Skip::ProjectParam(p) => format!("drive project parameter {p}, which is not decoded"),
            Skip::ChannelParam(p) => format!(
                "drive channel parameter {p}, which is not decoded (only volume and pitch are)"
            ),
            Skip::NotInstrument => "drive a channel that is not an instrument channel".into(),
            Skip::NoTrack => {
                "drive a channel that plays no notes, so it has no track to carry them".into()
            }
            Skip::OtherPlugin => {
                "drive a plugin parameter of a plugin other than MIDI Out (no MIDI equivalent)"
                    .into()
            }
            Skip::NoControl => "drive a MIDI Out control the plugin state does not list".into(),
            Skip::ControlOff => {
                "drive a MIDI Out control that is switched off (FL Studio does not send it)".into()
            }
            Skip::NotCc => {
                "drive a MIDI Out control that sends RPN, NRPN or aftertouch rather than a controller"
                    .into()
            }
            Skip::TempoUnconfirmed => "drive the tempo, but the value scale (60–522 BPM, read from FL Studio 12.3) does not give this project's own tempo at the song start, so no tempo change is guessed".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Ctl { track: usize, kind: ControllerKind, scale: Scale, channels: u16 },
    Tempo,
}

struct Run<V> {
    start: u64,
    end: u64,
    order: usize,
    samples: Vec<(u64, V)>,
}

/// One stream of runs: the latest-starting run takes over from its start.
fn resolve<V: Copy + PartialEq>(mut runs: Vec<Run<V>>, overlaps: &mut BTreeSet<usize>) -> Vec<(u64, V)> {
    runs.sort_by_key(|r| (r.start, r.order));
    let mut out: Vec<(u64, V)> = Vec::new();
    for i in 0..runs.len() {
        let cut = runs.get(i + 1).map(|n| n.start);
        if cut.is_some_and(|c| runs[i].end > c) {
            overlaps.insert(runs[i].order);
        }
        for &(t, v) in &runs[i].samples {
            if cut.is_some_and(|c| t >= c) {
                break;
            }
            if out.last().is_some_and(|l| l.1 == v) {
                continue;
            }
            out.push((t, v));
        }
    }
    out
}

fn classify(l: Link, input: &Input<'_>) -> Result<Target, Skip> {
    if l.target == PROJECT {
        return match l.param {
            5 => Ok(Target::Tempo),
            2 => Err(Skip::MasterPitch),
            p => Err(Skip::ProjectParam(p)),
        };
    }
    let ch = input.channels.get(&l.target);
    let Some(ch) = ch.filter(|c| c.kind == Some(2) || c.track.is_some()) else {
        return Err(Skip::NotInstrument);
    };
    let Some(track) = ch.track else {
        return Err(Skip::NoTrack);
    };
    let channels =
        if ch.midi_channels != 0 { ch.midi_channels } else { 1 << ch.midi_out.as_ref().map_or(0, |m| m.channel) };
    let (kind, scale) = match l.control() {
        None => match l.param {
            0 => (ControllerKind::Cc(7), Scale::Volume),
            4 => (ControllerKind::PitchBend, Scale::Bend),
            p => return Err(Skip::ChannelParam(p)),
        },
        Some(k) => {
            if ch.plugin.as_deref() != Some("MIDI Out") {
                return Err(Skip::OtherPlugin);
            }
            let Some(c) = ch.midi_out.as_ref().and_then(|m| m.control(k)) else {
                return Err(Skip::NoControl);
            };
            if !c.active {
                return Err(Skip::ControlOff);
            }
            if c.kind != 0 || c.controller > 127 || c.min > 127 || c.max > 127 {
                return Err(Skip::NotCc);
            }
            (ControllerKind::Cc(c.controller), Scale::Range(c.min as u8, c.max as u8))
        }
    };
    Ok(Target::Ctl { track, kind, scale, channels })
}

fn micros(bpm: f64) -> u32 {
    (60_000_000.0 / bpm.max(1.0)).round().clamp(1.0, 16_777_215.0) as u32
}

/// FL points as Automation Clip points: ticks from the curve's start, FL Studio's 0–1 value (the clip's range maps it),
/// the tension moved to the segment's first point (FL Studio stores it on the point that ends the segment).
fn unit_points(p: &[Point], ppq: u32) -> Option<Vec<crate::editor::automation::AutoPoint>> {
    if p.len() > crate::editor::autoclips::MAX_POINTS {
        return None;
    }
    let q = f64::from(ppq.max(1));
    Some(
        p.iter()
            .enumerate()
            .map(|(i, x)| crate::editor::automation::AutoPoint {
                at: (x.beat * q).round().max(0.0) as u64,
                value: x.value.clamp(0.0, 1.0),
                tension: p.get(i + 1).map_or(0.0, |n| n.tension),
            })
            .collect(),
    )
}

/// Maps every automation clip of the playlist onto controller and tempo
/// events (V112-FLP-AUT-01). Sampled every 1/16 beat and at each point.
pub fn build(input: &Input<'_>) -> Built {
    let mut out = Built::default();
    let step = u64::from((input.ppq / 16).max(1));
    let mut links: BTreeMap<u16, BTreeSet<Link>> = BTreeMap::new();
    for &l in input.links {
        links.entry(l.source).or_default().insert(l);
    }
    // Clips of automation channels, in playlist order.
    let clips: Vec<(usize, &PlaylistItem)> = input
        .items
        .iter()
        .enumerate()
        .filter(|(_, it)| it.pattern().is_none() && input.channels.get(&it.item_index).and_then(|c| c.kind) == Some(5))
        .collect();
    out.clips = clips.len() as u64;
    if clips.is_empty() {
        return out;
    }
    let mut skipped: BTreeMap<Skip, (BTreeSet<usize>, BTreeMap<String, u64>)> = BTreeMap::new();
    let mut skip = |why: Skip, i: usize, name: &str| {
        let e = skipped.entry(why).or_default();
        if e.0.insert(i) {
            *e.1.entry(name.to_owned()).or_default() += 1;
        }
    };
    // (FL channel, parameter, range) → spec index: one Automation Clip per
    // FL automation clip and controller, driving every target's channels.
    let mut items_of: Vec<BTreeSet<usize>> = Vec::new();
    // FL Studio 12 numbers playlist tracks 198 (top) down to 0; FL 20+ from 499.
    let top = if input.items.iter().any(|it| it.track_rvidx > 198) { 499u32 } else { 198 };
    let mut spec_of: BTreeMap<(u16, ControllerKind, (u16, u16)), usize> = BTreeMap::new();
    // (spec, playlist order) per placement.
    let mut place_order: Vec<Vec<usize>> = Vec::new();
    let mut tempo_runs: Vec<Run<f64>> = Vec::new();
    let mut done: BTreeSet<usize> = BTreeSet::new();
    let (mut vol, mut pitch, mut knobs) = (0u64, 0u64, 0u64);
    for &(i, it) in &clips {
        let ch = &input.channels[&it.item_index];
        let name = ch.name.clone().unwrap_or_else(|| format!("channel {}", it.item_index + 1));
        let Some(ls) = links.get(&it.item_index) else {
            skip(Skip::Unlinked, i, &name);
            continue;
        };
        let Some(points) = ch.points.as_deref().filter(|p| !p.is_empty()) else {
            skip(Skip::NoPoints, i, &name);
            continue;
        };
        let Some((first, len)) = window(it) else {
            skip(Skip::BadWindow, i, &name);
            continue;
        };
        let start = u64::from(it.position);
        let samples = sample(points, first, len, input.ppq, step);
        for &l in ls {
            match classify(l, input) {
                Err(why) => skip(why, i, &name),
                Ok(Target::Tempo) => {
                    tempo_runs.push(Run {
                        start,
                        end: start + len,
                        order: i,
                        samples: samples.iter().map(|&(t, v)| (start + t, TEMPO_MIN + v * TEMPO_SPAN)).collect(),
                    });
                }
                Ok(Target::Ctl { track, kind, scale, channels }) => {
                    let range = scale.range();
                    let param = match kind {
                        ControllerKind::PitchBend => crate::editor::automation::Param::PitchBend,
                        ControllerKind::Cc(n) => crate::editor::automation::Param::Cc(n),
                    };
                    let key = (it.item_index, kind, range);
                    let k = match spec_of.get(&key) {
                        Some(&k) => k,
                        None => {
                            let Some(points) = unit_points(points, input.ppq) else {
                                skip(Skip::TooManyPoints, i, &name);
                                continue;
                            };
                            out.autoclips.push(ClipSpec {
                                name: name.clone(),
                                targets: BTreeSet::new(),
                                param,
                                channels: 0,
                                points,
                                range,
                                length: len,
                                places: Vec::new(),
                            });
                            place_order.push(Vec::new());
                            items_of.push(BTreeSet::new());
                            spec_of.insert(key, out.autoclips.len() - 1);
                            out.autoclips.len() - 1
                        }
                    };
                    out.autoclips[k].targets.insert(track);
                    out.autoclips[k].channels |= channels;
                    if items_of[k].insert(i) {
                        let offset = (first * f64::from(input.ppq)).round().max(0.0) as u64;
                        let row = top.saturating_sub(u32::from(it.track_rvidx)) + 1;
                        out.autoclips[k].places.push((row, start, offset, len));
                        place_order[k].push(i);
                    }
                    match scale {
                        Scale::Volume => vol += 1,
                        Scale::Bend => pitch += 1,
                        Scale::Range(..) => knobs += 1,
                    }
                    done.insert(i);
                }
            }
        }
    }
    // Tempo: the scale is applied only when it gives the project's tempo at the song start.
    if !tempo_runs.is_empty() {
        let project = input.project_milli_bpm.map(|m| f64::from(m) / 1000.0);
        let confirmed = project.is_some_and(|bpm| {
            tempo_runs
                .iter()
                .filter(|r| r.start == 0)
                .filter_map(|r| r.samples.first())
                .any(|&(_, v)| (v - bpm).abs() < 0.01)
        });
        if confirmed {
            let tempo_clips = tempo_runs.len() as u64;
            let mut overlaps = BTreeSet::new();
            let start = micros(project.unwrap_or(120.0));
            let mut last = start;
            let mut changes = 0u64;
            for (t, bpm) in resolve(tempo_runs, &mut overlaps) {
                let m = micros(bpm);
                if m == last || out.events >= MAX_EVENTS {
                    continue;
                }
                last = m;
                out.per_track.entry(0).or_default().push((t, Added::Tempo(m)));
                out.events += 1;
                changes += 1;
            }
            if changes == 0 {
                out.lines.push((
                    0,
                    "Tempo automation",
                    format!(
                        "{tempo_clips} tempo automation clips hold {:.3} BPM, the project's tempo (scale 60–522 BPM, confirmed by the clip at the song start); no tempo change is needed.",
                        project.unwrap_or(0.0)
                    ),
                ));
            } else {
                out.lines.push((
                    1,
                    "Tempo automation",
                    format!(
                        "{tempo_clips} tempo automation clips became {} tempo changes (scale 60–522 BPM, confirmed by the clip at the song start; sampled every 1/16 beat and at each point, rounded to whole microseconds per quarter note).",
                        super::import::group_digits(changes)
                    ),
                ));
            }
        } else {
            for r in &tempo_runs {
                let it = &input.items[r.order];
                let name =
                    input.channels.get(&it.item_index).and_then(|c| c.name.clone()).unwrap_or_else(|| "Tempo".into());
                skip(Skip::TempoUnconfirmed, r.order, &name);
            }
        }
    }
    // Controllers.
    let mut overlaps: BTreeSet<usize> = BTreeSet::new();
    // Names: an FL clip that drives several controllers names each.
    let mut per_fl: BTreeMap<u16, usize> = BTreeMap::new();
    for &(fl, _, _) in spec_of.keys() {
        *per_fl.entry(fl).or_default() += 1;
    }
    for (&(fl, _, _), &k) in &spec_of {
        if per_fl.get(&fl).copied().unwrap_or(0) > 1 {
            let label = out.autoclips[k].param.label();
            out.autoclips[k].name = format!("{} ({label})", out.autoclips[k].name);
        }
    }
    // Overlaps of one controller on the same channels: the later-starting clip takes over from its start (the earlier
    // one is shortened). (start, FL order, spec, placement) per (controller, channels).
    type Starts = Vec<(u64, usize, usize, usize)>;
    let mut by_target: BTreeMap<(ControllerKind, u16), Starts> = BTreeMap::new();
    for (k, c) in out.autoclips.iter().enumerate() {
        for (j, &(_, start, _, _)) in c.places.iter().enumerate() {
            by_target.entry((c.param.kind(), c.channels)).or_default().push((start, place_order[k][j], k, j));
        }
    }
    let mut cut: Vec<(usize, usize, u64)> = Vec::new();
    for v in by_target.values_mut() {
        v.sort_unstable();
        for w in v.windows(2) {
            let (s0, o0, k0, j0) = w[0];
            let (s1, _, _, _) = w[1];
            let len = out.autoclips[k0].places[j0].3;
            if s0 + len > s1 {
                overlaps.insert(o0);
                cut.push((k0, j0, s1 - s0));
            }
        }
    }
    for (k, j, len) in cut {
        out.autoclips[k].places[j].3 = len;
    }
    let mut placements = 0u64;
    for c in &mut out.autoclips {
        c.places.retain(|p| p.3 > 0);
        placements += c.places.len() as u64;
        // A new placement's length: the most used one.
        let mut n: BTreeMap<u64, u64> = BTreeMap::new();
        for p in &c.places {
            *n.entry(p.3).or_default() += 1;
        }
        if let Some((&len, _)) = n.iter().max_by_key(|(l, c)| (**c, std::cmp::Reverse(**l))) {
            c.length = len.max(1);
        }
    }
    out.autoclips.retain(|c| !c.places.is_empty());
    let tracks: BTreeSet<u32> = out.autoclips.iter().flat_map(|c| c.places.iter().map(|p| p.0)).collect();
    let ctl_events = placements;
    let truncated = false;
    let mapped = done.len() as u64;
    if ctl_events > 0 || mapped > 0 {
        let mut kinds = Vec::new();
        if vol > 0 {
            kinds.push("channel volume → CC 7 (value × 128)");
        }
        if pitch > 0 {
            kinds.push("channel pitch → Pitch Bend (0.5 is the center)");
        }
        if knobs > 0 {
            kinds.push("MIDI Out controls → their controller, scaled to the control's range");
        }
        out.lines.push((
            1,
            "Automation",
            format!(
                "{} FL automation clips became {} placements of {} PlumSpirit Automation Clips on {} automation tracks — one per FL playlist track that holds them, after the instrument tracks — shown and edited on the Track List: {}. Each keeps its points (positions exact to the tick) and its playlist window; the value holds after a clip's last point and before its first. They write the MIDI channels their targets' notes use (note colors).",
                super::import::group_digits(mapped),
                super::import::group_digits(ctl_events),
                out.autoclips.len(),
                tracks.len(),
                kinds.join("; ")
            ),
        ));
        out.lines.push((
            2,
            "Automation curves",
            "A segment's tension shapes it with PlumSpirit's curve, an approximation of FL Studio's; point modes other than a single curve are not decoded.".into(),
        ));
        if vol + pitch > 0 {
            out.lines.push((
                2,
                "Automation",
                "FL Studio sends a MIDI Out channel's volume and pitch only when its 'Send pan, volume and pitch' option is on; that option is not decoded, so they are written for every automated channel.".into(),
            ));
        }
    }
    if !overlaps.is_empty() {
        out.lines.push((
            2,
            "Automation",
            format!(
                "{} clips overlap a later clip of the same parameter; the later-starting clip takes over from its start.",
                super::import::group_digits(overlaps.len() as u64)
            ),
        ));
    }
    if truncated {
        out.lines.push((
            3,
            "Automation",
            format!(
                "Only the first {} automation events were written (the import's limit).",
                super::import::group_digits(MAX_EVENTS)
            ),
        ));
    }
    for (why, (set, names)) in skipped {
        let mut list: Vec<String> =
            names.iter().take(6).map(|(n, c)| if *c > 1 { format!("{n} × {c}") } else { n.clone() }).collect();
        if names.len() > 6 {
            list.push(format!("{} more", names.len() - 6));
        }
        out.lines.push((
            3,
            "Automation",
            format!(
                "{} automation clips ({}) {}.",
                super::import::group_digits(set.len() as u64),
                list.join(", "),
                why.text()
            ),
        ));
    }
    if input.odd_links > 0 || input.odd_points > 0 {
        out.lines.push((
            3,
            "Automation",
            format!(
                "{} automation links and {} point lists are not in the layout read from FL Studio 12.3 and were not used.",
                input.odd_links, input.odd_points
            ),
        ));
    }
    out
}

/// V112-AUT-CLIP-01: adds `specs` to `doc` as Automation Clips — one definition and shared content each, one placement
/// per playlist clip — and stores the library. Returns (events written, placements).
pub fn attach(doc: &mut crate::model::PlumDocument, specs: &[ClipSpec]) -> Result<(u64, u64), String> {
    use crate::editor::autoclips::{self, AutoClip};
    use crate::model::{ClipId, ClipPlacement, ClipTable, ContentId, ContentRef, OwnedContent};
    if specs.is_empty() {
        return Ok((0, 0));
    }
    // One track per FL playlist row that holds automation clips, after the
    // instrument tracks, named after its clip when it holds one only.
    let mut rows: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    for spec in specs {
        for p in &spec.places {
            rows.entry(p.0).or_default().insert(spec.name.clone());
        }
    }
    let mut row_track: BTreeMap<u32, crate::model::TrackId> = BTreeMap::new();
    for (&row, names) in &rows {
        let i = doc.add_track().map_err(|e| format!("{e:?}"))?;
        let name = match names.len() {
            1 => names.iter().next().cloned().unwrap_or_default(),
            _ => format!("Automation (FL playlist track {row})"),
        };
        let t = doc.track_mut(i).ok_or("the new track is missing")?;
        autoclips::name_track(t, &name).map_err(|e| e.0)?;
        row_track.insert(row, t.id());
    }
    let table = doc.clips();
    let mut contents: Vec<OwnedContent> = table.contents().to_vec();
    let mut placements: Vec<ClipPlacement> = table.explicit_placements().to_vec();
    let removed = table.removed_primaries().to_vec();
    let (mut next_clip, mut next_content) = table.next_ids();
    let mut lib = autoclips::library_of(&doc.project().metadata);
    let (mut events, mut placed) = (0u64, 0u64);
    for spec in specs {
        let content = ContentId(next_content);
        next_content = next_content.checked_add(1).ok_or("too many clips")?;
        let clip = AutoClip {
            id: lib.next.max(1),
            name: spec.name.clone(),
            color: None,
            content,
            param: spec.param,
            channels: spec.channels,
            length: spec.length.max(1),
            points: spec.points.clone(),
            interp: crate::editor::automation::Interp::Curve,
            range: spec.range,
        };
        let ev = clip.render(crate::editor::autoclips::ppq_of(doc))?;
        let mut owned = OwnedContent::new(content);
        owned.events = autoclips::store(&ev).map_err(|e| e.0)?;
        owned.name = Some(clip.name.chars().take(crate::model::clip::MAX_CLIP_NAME_CHARS).collect());
        events += ev.len() as u64;
        contents.push(owned);
        for &(row, start, offset, length) in &spec.places {
            let Some(&track) = row_track.get(&row) else {
                continue;
            };
            placements.push(ClipPlacement {
                id: ClipId::Placed(next_clip),
                track,
                content: ContentRef::Owned(content),
                start,
                offset,
                length: Some(length),
                muted: false,
                name: None,
                color: None,
                looping: None,
                layer: None,
                revision: 0,
            });
            next_clip = next_clip.checked_add(1).ok_or("too many clips")?;
            placed += 1;
        }
        lib.next = clip.id + 1;
        lib.clips.push(clip);
    }
    let table = ClipTable::from_parts(contents, placements, removed, next_clip, next_content)?;
    let meta = autoclips::with_library(&doc.project().metadata, &lib).map_err(|e| e.0)?;
    *doc.clips_mut() = table;
    doc.validate_clips().map_err(|e| format!("{e:?}"))?;
    doc.project_mut().metadata = meta;
    Ok((events, placed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(p: &[(f64, f64, f32)]) -> Vec<Point> {
        parse_points(&points_bytes(p)).expect("layout")
    }

    #[test]
    fn links_points_and_midi_out_state_round_trip() {
        let l = Link { source: 44, param: 0x8007, target: 2 };
        assert_eq!(Link::parse(&l.to_bytes()), Some(l));
        assert_eq!(l.control(), Some(6));
        assert_eq!(Link::parse(&[0; 19]), None);
        let p = pts(&[(0.0, 0.5, 0.0), (4.0, 1.0, 0.0), (0.0, 0.25, 0.0)]);
        assert_eq!(p.iter().map(|q| (q.beat, q.value)).collect::<Vec<_>>(), vec![(0.0, 0.5), (4.0, 1.0), (4.0, 0.25)]);
        // A truncated list is refused, not half-read.
        let b = points_bytes(&[(0.0, 0.5, 0.0), (1.0, 0.5, 0.0)]);
        assert!(parse_points(&b[..POINTS_HEADER + POINT_LEN]).is_none());
        let m = MidiOut {
            channel: 3,
            controls: vec![
                Control {
                    index: 6,
                    controller: 74,
                    active: true,
                    kind: 0,
                    min: 0,
                    max: 127,
                    name: "VCF".into(),
                    short: String::new(),
                },
                Control {
                    index: 0,
                    controller: 1,
                    active: false,
                    kind: 0,
                    min: 0,
                    max: 127,
                    name: "Modulation wheel".into(),
                    short: "Mod".into(),
                },
            ],
        };
        assert_eq!(parse_midi_out(&midi_out_bytes(&m)), Some(m.clone()));
        assert_eq!(m.control(6).map(|c| c.controller), Some(74));
        let mut bad = midi_out_bytes(&m);
        bad[0] = 3;
        assert_eq!(parse_midi_out(&bad), None);
    }

    #[test]
    fn values_hold_outside_the_points_and_jump_to_the_later_point() {
        let p = pts(&[(1.0, 0.0, 0.0), (2.0, 1.0, 0.0), (0.0, 0.5, 0.0)]);
        assert_eq!(value_at(&p, 0.0), 0.0);
        assert_eq!(value_at(&p, 2.0), 0.5);
        assert!((value_at(&p, 2.999_999) - 1.0).abs() < 1e-5);
        assert_eq!(value_at(&p, 3.0), 0.5, "a jump gives the later point");
        assert_eq!(value_at(&p, 10.0), 0.5, "the last value holds");
        // Tension bends the segment that ends at its point.
        let bent = pts(&[(0.0, 0.0, 0.0), (1.0, 1.0, 0.5)]);
        assert!(value_at(&bent, 0.5) < 0.5);
    }

    #[test]
    fn samples_cover_the_window_ends_and_every_point() {
        // A ramp over 4 beats at 96 PPQ, window from beat 1 to beat 3.
        let p = pts(&[(0.0, 0.0, 0.0), (4.0, 1.0, 0.0)]);
        let s = sample(&p, 1.0, 192, 96, 48);
        assert_eq!(s, vec![(0, 0.25), (48, 0.375), (96, 0.5), (144, 0.625), (192, 0.75)]);
        // A point between samples is sampled at its own tick.
        let q = pts(&[(0.0, 0.0, 0.0), (0.5, 1.0, 0.0), (0.0, 0.0, 0.0)]);
        let s = sample(&q, 0.0, 96, 96, 96);
        assert_eq!(s, vec![(0, 0.0), (48, 0.0), (96, 0.0)]);
    }

    #[test]
    fn scales_match_fl_studios_defaults() {
        assert_eq!(Scale::Volume.apply(0.781_25), 100, "FL's default volume");
        assert_eq!(Scale::Volume.apply(1.0), 127);
        assert_eq!(Scale::Bend.apply(0.5), 8192);
        assert_eq!(Scale::Bend.apply(1.0), 16_383);
        assert_eq!(Scale::Bend.apply(0.0), 0);
        assert_eq!(Scale::Range(0, 1).apply(0.7), 1);
        assert_eq!(Scale::Range(127, 0).apply(0.0), 127);
        assert!((TEMPO_MIN + 0.541_125_535_964_965_8 * TEMPO_SPAN - 310.0).abs() < 1e-4);
    }

    #[test]
    fn a_later_clip_takes_over_and_equal_values_are_written_once() {
        let mut o = BTreeSet::new();
        let r = resolve(
            vec![
                Run { start: 0, end: 100, order: 0, samples: vec![(0, 1u16), (50, 2), (90, 3)] },
                Run { start: 60, end: 120, order: 1, samples: vec![(60, 2), (100, 5)] },
            ],
            &mut o,
        );
        assert_eq!(r, vec![(0, 1), (50, 2), (100, 5)]);
        assert_eq!(o, BTreeSet::from([0]));
    }
}
