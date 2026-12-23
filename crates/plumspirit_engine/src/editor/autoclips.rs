//! v1.1.2 V112-AUT-CLIP-01 — FL Studio-style Automation Clips on the Track
//! List (see `docs/v1_1_2/AUTOMATION_CLIPS.md`).
//!
//! An **Automation Clip** is a named curve — points with a tension between each pair — bound to one MIDI parameter (a
//! Control Change number, a 14-bit controller or Pitch Bend) on one or more MIDI channels. Like an FL Studio automation
//! clip it is placed on the Track List as often as wanted; every placement is an ordinary linked clip of one shared
//! content, so moving, duplicating, trimming, looping, muting, undo, playback and MIDI export need no second engine,
//! and editing the points of one placement edits every placement.
//!
//! **The content is derived.** The definition (this library, project metadata owner [`AUTOCLIP_OWNER`]) is the source;
//! the shared content holds the curve rendered as channel events at the exact ticks where the parameter's (7- or
//! 14-bit) value changes ([`AutoClip::render`]), so the events are the curve at tick resolution, not an approximation
//! on a grid. A placement whose window starts inside the curve plays the value at its start: the content (tagged
//! `model::placed::AUTOMATION_TAG`) carries its controller state into a window (`model::placed::chase`) and plays its
//! end tick, as FL Studio does.
//!
//! Undo: an edit replaces the content's events and the definition in one step.

use super::automation::{AutoPoint, Interp, Param, shape};
use super::clips::{ClipEditError, new_clip_id, new_content_id, put, set_clips};
use super::controllers::prepare_replace;
use super::target::{NoteTarget, note_view};
use crate::history::Operation;
use crate::model::events::{EventStore, RawEvent, RawKind};
use crate::model::metadata::{Metadata, Record, Value};
use crate::model::{ClipId, ClipLayout, ClipPlacement, ContentId, ContentRef, OwnedContent, PlumDocument, TrackId};
use std::collections::BTreeMap;

type Planned = Result<Operation, ClipEditError>;

fn err<T>(m: &str) -> Result<T, ClipEditError> {
    Err(ClipEditError(m.into()))
}

/// The metadata owner of the Automation Clip library (pages: `.p2` …).
pub const AUTOCLIP_OWNER: &str = "plumspirit.autoclips";
pub const AUTOCLIP_RECORD_VERSION: u32 = 1;
/// Records the library may use (each ≤ 60 KiB).
pub const MAX_PAGES: usize = 8;
/// Automation Clips one project keeps.
pub const MAX_AUTOCLIPS: usize = 4096;
/// Points one Automation Clip has at most.
pub const MAX_POINTS: usize = 2048;
/// Events one Automation Clip's content holds at most.
pub const MAX_EVENTS: usize = 1 << 20;
const FULL: &str = "The automation clip library is full. Remove unused automation clips first.";

/// One Automation Clip.
#[derive(Clone, Debug, PartialEq)]
pub struct AutoClip {
    pub id: u32,
    pub name: String,
    pub color: Option<u32>,
    /// The shared content every placement shows.
    pub content: ContentId,
    pub param: Param,
    /// MIDI channels written (bit `n`: channel `n + 1`); at least one.
    pub channels: u16,
    /// The clip's length in ticks (a new placement's length).
    pub length: u64,
    /// Sorted by `at` (content ticks); `value` 0–1; `tension` shapes the segment that starts at the point.
    pub points: Vec<AutoPoint>,
    pub interp: Interp,
    /// The values a point at 0 and at 1 stand for (default `(0, max)`); the result is clamped to the parameter's range.
    /// FL Studio's channel volume maps 0–1 to 0–128 (so 0.78125 is 100), Pitch Bend to 0–16,384, a MIDI Out control to
    /// its min–max.
    pub range: (u16, u16),
}

impl AutoClip {
    /// The curve, 0–1, at content tick `t`: the first point's value before
    /// it, the last point's after it, the later point at a jump.
    pub fn value(&self, t: u64) -> f64 {
        let p = &self.points;
        let Some(first) = p.first() else {
            return 0.0;
        };
        if p.len() == 1 || t < first.at {
            return first.value;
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

    /// The parameter's value at content tick `t` (0–127 or 0–16,383).
    pub fn level(&self, t: u64) -> u16 {
        self.level_of(self.value(t))
    }

    /// The parameter's value for curve value `v` (0–1).
    pub fn level_of(&self, v: f64) -> u16 {
        let (a, b) = (f64::from(self.range.0), f64::from(self.range.1));
        (a + v.clamp(0.0, 1.0) * (b - a)).round().clamp(0.0, f64::from(self.param.max())) as u16
    }

    /// The last tick the curve changes at (its last point).
    pub fn curve_end(&self) -> u64 {
        self.points.last().map_or(0, |p| p.at)
    }

    /// `(tick, value)` wherever the value changes, from tick 0 (always written) to the last point. A 7-bit controller
    /// is exact to the tick; a 14-bit one (Pitch Bend) is read every 1/96 beat (`ppq / 96` ticks, FL Studio's base
    /// resolution) and at every point, since its value can change on every tick. For 7 bits: the ticks before a point
    /// follow one segment, which is monotonic, so halving an interval whose ends differ finds every change exactly; the
    /// point's own tick is compared with the tick before it (a jump).
    pub fn changes(&self, ppq: u32) -> Result<Vec<(u64, u16)>, String> {
        let mut out = vec![(0, self.level(0))];
        let mut knots: Vec<u64> = self.points.iter().map(|p| p.at).collect();
        knots.dedup();
        if self.param.max() > 127 {
            let grid = u64::from(ppq / 96).max(1);
            let end = self.curve_end();
            let mut k = 0usize;
            let mut t = grid;
            loop {
                // The next tick to read: the next grid tick or point.
                while k < knots.len() && knots[k] == 0 {
                    k += 1;
                }
                let next = match knots.get(k) {
                    Some(&p) if p <= t => {
                        k += 1;
                        p
                    }
                    _ => t,
                };
                if next > end {
                    break;
                }
                if next == t {
                    t += grid;
                }
                let v = self.level(next);
                if out.last().is_some_and(|l| l.1 != v) && out.last().is_some_and(|l| l.0 < next) {
                    if out.len() >= MAX_EVENTS {
                        return Err(format!(
                            "The curve changes more than {MAX_EVENTS} times; use fewer or gentler points."
                        ));
                    }
                    out.push((next, v));
                }
            }
            return Ok(out);
        }
        let mut a = 0u64;
        for &b in knots.iter().filter(|&&k| k > 0) {
            // Ticks a..b follow one segment (monotonic); tick b may already
            // take the next point's value (a jump), so it is compared alone.
            if b - 1 > a {
                self.split(a, b - 1, &mut out)?;
            }
            let (prev, at_b) = (self.level(b - 1), self.level(b));
            if prev != at_b {
                if out.len() >= MAX_EVENTS {
                    return Err(format!(
                        "The curve changes more than {MAX_EVENTS} times; use fewer or gentler points."
                    ));
                }
                out.push((b, at_b));
            }
            a = b;
        }
        Ok(out)
    }

    fn split(&self, a: u64, b: u64, out: &mut Vec<(u64, u16)>) -> Result<(), String> {
        // Iterative halving on a stack, in time order (right half pushed first).
        let mut stack = vec![(a, b)];
        while let Some((a, b)) = stack.pop() {
            let (va, vb) = (self.level(a), self.level(b));
            if va == vb {
                continue;
            }
            if b - a == 1 {
                if out.len() >= MAX_EVENTS {
                    return Err(format!(
                        "The curve changes more than {MAX_EVENTS} times; use fewer or gentler points."
                    ));
                }
                out.push((b, vb));
                continue;
            }
            let m = a + (b - a) / 2;
            stack.push((m, b));
            stack.push((a, m));
        }
        Ok(())
    }

    /// The content's events: every change on every channel (channel order
    /// within a tick; a 14-bit controller writes its MSB then its LSB).
    pub fn render(&self, ppq: u32) -> Result<Vec<RawEvent>, String> {
        self.check()?;
        let ch: Vec<u8> = (0..16u8).filter(|c| self.channels & (1 << c) != 0).collect();
        let mut ev = Vec::new();
        for (t, v) in self.changes(ppq)? {
            for &c in &ch {
                ev.extend(self.param.events(c, t, v));
            }
        }
        if ev.len() > MAX_EVENTS {
            return Err(format!(
                "The clip would write {} events (at most {MAX_EVENTS}); use fewer channels or a gentler curve.",
                ev.len()
            ));
        }
        Ok(ev)
    }

    /// Checks the definition.
    pub fn check(&self) -> Result<(), String> {
        if self.channels == 0 {
            return Err("An automation clip needs at least one MIDI channel.".into());
        }
        if self.points.is_empty() {
            return Err("An automation clip needs at least one point.".into());
        }
        if self.points.len() > MAX_POINTS {
            return Err(format!("An automation clip has at most {MAX_POINTS} points."));
        }
        if self.points.windows(2).any(|w| w[0].at > w[1].at) {
            return Err("The points are not in time order.".into());
        }
        if self.points.iter().any(|p| !(0.0..=1.0).contains(&p.value) || !(-1.0..=1.0).contains(&p.tension)) {
            return Err("A point's value or tension is out of range.".into());
        }
        if let Param::Cc(n) | Param::Cc14(n) = self.param
            && (n > 127 || matches!(self.param, Param::Cc14(_)) && n > 31)
        {
            return Err("That controller does not exist.".into());
        }
        if self.length == 0 {
            return Err("An automation clip needs a length of at least one tick.".into());
        }
        Ok(())
    }

    /// The label the Track List shows ("Name · CC 7 · ch 1").
    pub fn label(&self) -> String {
        format!("{} · {} · {}", self.name, self.param.label(), channels_label(self.channels))
    }
}

/// "ch 1", "ch 1, 3", "ch 1–16".
pub fn channels_label(mask: u16) -> String {
    let ch: Vec<u8> = (0..16u8).filter(|c| mask & (1 << c) != 0).collect();
    match ch.as_slice() {
        [] => "no channel".into(),
        [c] => format!("ch {}", c + 1),
        _ if ch.len() == 16 => "ch 1–16".into(),
        _ => format!("ch {}", ch.iter().map(|c| (c + 1).to_string()).collect::<Vec<_>>().join(", ")),
    }
}

/// The library.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutoLibrary {
    pub clips: Vec<AutoClip>,
    pub next: u32,
}

impl AutoLibrary {
    pub fn get(&self, id: u32) -> Option<&AutoClip> {
        self.clips.iter().find(|c| c.id == id)
    }
    pub fn of_content(&self, content: ContentId) -> Option<&AutoClip> {
        self.clips.iter().find(|c| c.content == content)
    }
}

pub fn page_owner(k: usize) -> String {
    if k == 0 { AUTOCLIP_OWNER.to_string() } else { format!("{AUTOCLIP_OWNER}.p{}", k + 1) }
}

fn param_code(p: Param) -> String {
    match p {
        Param::Cc(n) => format!("c{n}"),
        Param::Cc14(n) => format!("w{n}"),
        Param::PitchBend => "b".into(),
    }
}

fn param_of(s: &str) -> Option<Param> {
    match s.as_bytes().first()? {
        b'c' => Some(Param::Cc(s[1..].parse().ok()?)),
        b'w' => Some(Param::Cc14(s[1..].parse().ok()?)),
        b'b' if s.len() == 1 => Some(Param::PitchBend),
        _ => None,
    }
}

fn interp_code(i: Interp) -> &'static str {
    match i {
        Interp::Step => "s",
        Interp::Linear => "l",
        Interp::Curve => "c",
    }
}

/// One clip as a text line: `id,color,content,param,channels,length,interp,lo,hi,at:value:tension;…|name` (floats in
/// Rust's shortest round-trip form, so they read back exactly).
fn line(c: &AutoClip) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(48 + c.name.len() + 24 * c.points.len());
    let _ = write!(
        s,
        "{},{},{},{},{},{},{},{},{},",
        c.id,
        c.color.map_or("-".to_string(), |v| v.to_string()),
        c.content.0,
        param_code(c.param),
        c.channels,
        c.length,
        interp_code(c.interp),
        c.range.0,
        c.range.1
    );
    for (k, p) in c.points.iter().enumerate() {
        if k > 0 {
            s.push(';');
        }
        let _ = write!(s, "{}:{}:{}", p.at, p.value, p.tension);
    }
    s.push('|');
    s.push_str(&c.name);
    s
}

fn parse_line(l: &str) -> Option<AutoClip> {
    let (nums, name) = l.split_once('|')?;
    let f: Vec<&str> = nums.splitn(10, ',').collect();
    if f.len() != 10 {
        return None;
    }
    let points = if f[9].is_empty() {
        Vec::new()
    } else {
        f[9].split(';')
            .map(|p| {
                let mut it = p.split(':');
                let at = it.next()?.parse().ok()?;
                let value: f64 = it.next()?.parse().ok()?;
                let tension: f64 = it.next()?.parse().ok()?;
                (value.is_finite() && tension.is_finite()).then_some(AutoPoint {
                    at,
                    value: value.clamp(0.0, 1.0),
                    tension: tension.clamp(-1.0, 1.0),
                })
            })
            .collect::<Option<Vec<_>>>()?
    };
    Some(AutoClip {
        id: f[0].parse().ok()?,
        color: match f[1] {
            "-" => None,
            c => Some(c.parse().ok()?),
        },
        content: ContentId(f[2].parse().ok()?),
        param: param_of(f[3])?,
        channels: f[4].parse().ok()?,
        length: f[5].parse::<u64>().ok()?.max(1),
        interp: match f[6] {
            "s" => Interp::Step,
            "l" => Interp::Linear,
            _ => Interp::Curve,
        },
        range: (f[7].parse().ok()?, f[8].parse().ok()?),
        points,
        name: name.to_string(),
    })
}

/// The library stored in `meta` (unreadable lines are skipped).
pub fn library_of(meta: &Metadata) -> AutoLibrary {
    let mut lib = AutoLibrary::default();
    for k in 0..MAX_PAGES {
        let Some(Value::Object(o)) = meta.get(&page_owner(k)).map(|r| &r.value) else {
            break;
        };
        if k == 0
            && let Some(Value::Integer(n)) = o.get("next")
        {
            lib.next = u32::try_from(*n).unwrap_or(0);
        }
        if let Some(Value::Array(lines)) = o.get("c") {
            lib.clips.extend(lines.iter().filter_map(|v| match v {
                Value::Text(t) => parse_line(t),
                _ => None,
            }));
        }
    }
    let max = lib.clips.iter().map(|c| c.id).max().unwrap_or(0);
    lib.next = lib.next.max(max.saturating_add(1)).max(1);
    lib
}

/// The library of `doc`, without clips whose content is gone.
pub fn library(doc: &PlumDocument) -> AutoLibrary {
    let mut lib = library_of(&doc.project().metadata);
    lib.clips.retain(|c| doc.clips().content(c.content).is_some());
    lib
}

/// `meta` with `lib` stored (an empty library removes the records).
pub fn with_library(meta: &Metadata, lib: &AutoLibrary) -> Result<Metadata, ClipEditError> {
    const PAGE_BYTES: usize = 60 * 1024;
    let mut pages: Vec<Vec<Value>> = Vec::new();
    let mut bytes = 0usize;
    for c in &lib.clips {
        let l = line(c);
        if l.len() > PAGE_BYTES {
            return Err(ClipEditError(format!(
                "The automation clip “{}” has too many points to save; remove some points.",
                c.name
            )));
        }
        let cost = l.len() + 8;
        if pages.is_empty() || bytes + cost > PAGE_BYTES || pages.last().is_some_and(|p| p.len() >= 1_900) {
            pages.push(Vec::new());
            bytes = 0;
        }
        bytes += cost;
        if let Some(p) = pages.last_mut() {
            p.push(Value::Text(l));
        }
    }
    if pages.len() > MAX_PAGES {
        return err(FULL);
    }
    let mut m = meta.clone();
    let fail = |e: String| ClipEditError(format!("The automation clips cannot be saved: {e}"));
    for k in 0..MAX_PAGES {
        let rec = pages.get(k).map(|lines| {
            let mut o = BTreeMap::new();
            if k == 0 {
                o.insert("next".into(), Value::Integer(i64::from(lib.next)));
            }
            o.insert("c".into(), Value::Array(lines.clone()));
            Record { version: AUTOCLIP_RECORD_VERSION, value: Value::Object(o) }
        });
        m.set(&page_owner(k), rec).map_err(fail)?;
    }
    Ok(m)
}

/// The Automation Clip a placement shows, if it shows one.
pub fn of_placement(doc: &PlumDocument, id: ClipId) -> Option<AutoClip> {
    let p = doc.clips().placement(id)?;
    let ContentRef::Owned(k) = p.content else {
        return None;
    };
    library(doc).of_content(k).cloned()
}

/// Placements showing clip `c`, by start.
pub fn placements(doc: &PlumDocument, c: &AutoClip) -> Vec<ClipPlacement> {
    let mut v = doc.clips().placements_of(ContentRef::Owned(c.content));
    v.sort_by_key(|p| (p.start, p.id));
    v
}

/// An Automation Clip content's events: the tag ([`crate::model::placed::AUTOMATION_TAG`]) at tick 0, then `events`.
pub fn store(events: &[RawEvent]) -> Result<EventStore, ClipEditError> {
    let fail = || ClipEditError("The automation clip's events could not be stored.".into());
    let mut s = EventStore::new();
    let tag = s.store_payload(crate::model::placed::AUTOMATION_TAG).map_err(|_| fail())?;
    s.push(RawEvent { tick: 0, anchor: 0, kind: RawKind::Meta { meta_type: 0x7F, payload: tag } })
        .map_err(|_| fail())?;
    for e in events {
        s.push(*e).map_err(|_| ClipEditError("The automation clip's events could not be stored.".into()))?;
    }
    Ok(s)
}

/// The document's ticks per quarter note (480 for an SMPTE division).
pub fn ppq_of(doc: &PlumDocument) -> u32 {
    match doc.division().kind() {
        crate::model::TimingKind::Ppqn(p) => p.max(1),
        _ => 480,
    }
}

fn content_of(c: &AutoClip, ppq: u32) -> Result<OwnedContent, ClipEditError> {
    let ev = c.render(ppq).map_err(ClipEditError)?;
    let mut o = OwnedContent::new(c.content);
    o.events = store(&ev)?;
    o.name = Some(c.name.chars().take(crate::model::clip::MAX_CLIP_NAME_CHARS).collect());
    o.color = c.color;
    Ok(o)
}

fn placement(id: ClipId, track: TrackId, c: &AutoClip, start: u64) -> ClipPlacement {
    ClipPlacement {
        id,
        track,
        content: ContentRef::Owned(c.content),
        start,
        offset: 0,
        length: Some(c.length),
        muted: false,
        name: None,
        color: c.color,
        looping: None,
        layer: None,
        revision: 0,
    }
}

/// The default curve of a new clip: a rise from 0 to the top for a controller, a flat center line for Pitch Bend.
pub fn default_points(param: Param, length: u64) -> Vec<AutoPoint> {
    let (a, b) = match param {
        Param::PitchBend => (0.5, 0.5),
        _ => (0.0, 1.0),
    };
    vec![AutoPoint { at: 0, value: a, tension: 0.0 }, AutoPoint { at: length, value: b, tension: 0.0 }]
}

/// "Automation 1", "Automation 2" …
pub fn next_default_name(lib: &AutoLibrary) -> String {
    (1..)
        .map(|n| format!("Automation {n}"))
        .find(|n| !lib.clips.iter().any(|c| &c.name == n))
        .unwrap_or_else(|| "Automation".into())
}

/// New Automation Clip: a definition, its content and one placement on
/// track `track` at `start`. Returns the operation and the new id.
pub fn create(doc: &PlumDocument, track: usize, start: u64, clip: AutoClip) -> Result<(Operation, u32), ClipEditError> {
    let host = doc.track(track).ok_or_else(|| ClipEditError("That track no longer exists.".into()))?.id();
    create_on(doc, host, start, clip)
}

/// New Automation Clip as FL Studio places one: on a playlist track of its own — a new track right after track `below`
/// (and its subtracks, at its level), named after the clip — at `start`. One undo step; Undo removes the track too.
/// Returns the operation and the new id.
pub fn create_on_new_track(
    doc: &PlumDocument, below: usize, start: u64, mut clip: AutoClip,
) -> Result<(Operation, u32), ClipEditError> {
    use super::folders::{AddTracksAt, plan_add_tracks};
    if clip.name.trim().is_empty() {
        clip.name = next_default_name(&library(doc));
    }
    let at = if doc.track(below).is_some() { AddTracksAt::Below(below) } else { AddTracksAt::End };
    let mut insert = plan_add_tracks(doc, at, 1).map_err(ClipEditError)?;
    let host = TrackId(doc.next_track_id());
    let new_track = match &mut insert {
        Operation::InsertTracks { tracks, .. } => tracks.first_mut(),
        Operation::Group { ops, .. } => match ops.first_mut() {
            Some(Operation::InsertTracks { tracks, .. }) => tracks.first_mut(),
            _ => None,
        },
        _ => None,
    }
    .ok_or_else(|| ClipEditError("The new track could not be prepared.".into()))?;
    name_track(new_track, &clip.name)?;
    let (place, id) = create_on(doc, host, start, clip)?;
    Ok((group(vec![insert, place], "New Automation Clip"), id))
}

/// Gives a new, empty track the Track Name `name` (a meta event at tick 0, saved and exported like any track name).
pub fn name_track(track: &mut crate::model::Track, name: &str) -> Result<(), ClipEditError> {
    let fail = || ClipEditError("The track name could not be stored.".into());
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let payload = track.events.store_payload(name.trim().as_bytes()).map_err(|_| fail())?;
    track
        .events
        .push(RawEvent {
            tick: 0,
            anchor: 0,
            kind: RawKind::Meta { meta_type: crate::model::events::meta::TRACK_NAME, payload },
        })
        .map_err(|_| fail())?;
    track.refresh_name();
    Ok(())
}

fn create_on(
    doc: &PlumDocument, host: TrackId, start: u64, mut clip: AutoClip,
) -> Result<(Operation, u32), ClipEditError> {
    if start.checked_add(clip.length).is_none() {
        return err("An automation clip cannot be placed that far.");
    }
    let mut lib = library(doc);
    if lib.clips.len() >= MAX_AUTOCLIPS {
        return err(FULL);
    }
    let mut layout = doc.clips().layout();
    clip.content = new_content_id(&mut layout)?;
    clip.id = lib.next.max(1);
    if clip.name.trim().is_empty() {
        clip.name = next_default_name(&lib);
    }
    let owned = content_of(&clip, ppq_of(doc))?;
    let cid = new_clip_id(&mut layout)?;
    put(&mut layout, placement(cid, host, &clip, start));
    lib.next = clip.id.checked_add(1).ok_or_else(|| ClipEditError(FULL.into()))?;
    let id = clip.id;
    lib.clips.push(clip);
    let meta = with_library(&doc.project().metadata, &lib)?;
    Ok((
        group(
            vec![
                set_clips(layout, vec![owned], "New Automation Clip"),
                Operation::SetMetadata { table: Box::new(meta), label: "New Automation Clip" },
            ],
            "New Automation Clip",
        ),
        id,
    ))
}

fn group(ops: Vec<Operation>, label: &'static str) -> Operation {
    Operation::Group { ops, label }
}

/// Places clip `id` on track `track` at each of `starts` (FL Studio: paint
/// the selected clip into the playlist). One undo step.
pub fn place(doc: &PlumDocument, id: u32, track: usize, starts: &[u64]) -> Planned {
    let lib = library(doc);
    let Some(c) = lib.get(id) else {
        return err("That automation clip no longer exists.");
    };
    let host = doc.track(track).ok_or_else(|| ClipEditError("That track no longer exists.".into()))?.id();
    let mut layout: ClipLayout = doc.clips().layout();
    let mut placed = 0;
    for &s in starts {
        if s.checked_add(c.length).is_none() {
            return err("An automation clip cannot be placed that far.");
        }
        let cid = new_clip_id(&mut layout)?;
        put(&mut layout, placement(cid, host, c, s));
        placed += 1;
    }
    if placed == 0 {
        return err("Nothing to place.");
    }
    Ok(set_clips(layout, Vec::new(), "Place Automation Clip"))
}

/// Edits clip `new.id` (points, parameter, channels, name, color, length): the shared content's events are rendered
/// again, so every placement changes. One undo step.
pub fn edit(doc: &PlumDocument, new: &AutoClip, label: &'static str) -> Planned {
    let mut lib = library(doc);
    let Some(i) = lib.clips.iter().position(|c| c.id == new.id) else {
        return err("That automation clip no longer exists.");
    };
    let old = lib.clips[i].clone();
    if old.content != new.content {
        return err("An automation clip keeps its content.");
    }
    let ev = new.render(ppq_of(doc)).map_err(ClipEditError)?;
    // The host track only gives the view its subchannel table; channel
    // events need none, so any track hosting a placement (or track 0) does.
    let host = placements(doc, &old).first().and_then(|p| doc.index_of(p.track)).unwrap_or(0);
    let view =
        note_view(doc, NoteTarget::Content { host, content: new.content }).map_err(|e| ClipEditError(e.to_string()))?;
    let remove: Vec<usize> = view
        .events()
        .events()
        .iter()
        .enumerate()
        .filter(|(_, e)| matches!(e.kind, RawKind::Channel { .. }))
        .map(|(k, _)| k)
        .collect();
    let edit = prepare_replace(view, &remove, &ev).map_err(|e| ClipEditError(e.to_string()))?;
    let mut ops = vec![Operation::Events { edit, label }];
    if old.color != new.color {
        // Placements that showed the clip's color follow it.
        let mut layout = doc.clips().layout();
        let mut changed = false;
        for p in layout.placements.iter_mut() {
            if p.content == ContentRef::Owned(new.content) && p.color == old.color {
                p.color = new.color;
                changed = true;
            }
        }
        if changed {
            ops.push(set_clips(layout, Vec::new(), label));
        }
    }
    lib.clips[i] = new.clone();
    ops.push(Operation::SetMetadata { table: Box::new(with_library(&doc.project().metadata, &lib)?), label });
    Ok(group(ops, label))
}

/// Make Unique: placement `clip` gets its own copy of the curve as a new
/// Automation Clip ("Name 2"); the other placements keep the old one.
pub fn make_unique(doc: &PlumDocument, clip: ClipId) -> Result<(Operation, u32), ClipEditError> {
    let Some(c) = of_placement(doc, clip) else {
        return err("That clip is not an automation clip.");
    };
    let mut lib = library(doc);
    if lib.clips.len() >= MAX_AUTOCLIPS {
        return err(FULL);
    }
    let mut layout = doc.clips().layout();
    let mut copy = c.clone();
    copy.content = new_content_id(&mut layout)?;
    copy.id = lib.next.max(1);
    copy.name = (2..)
        .map(|n| format!("{} {n}", c.name))
        .find(|n| !lib.clips.iter().any(|x| &x.name == n))
        .unwrap_or_else(|| c.name.clone());
    let owned = content_of(&copy, ppq_of(doc))?;
    for p in layout.placements.iter_mut() {
        if p.id == clip {
            p.content = ContentRef::Owned(copy.content);
        }
    }
    lib.next = copy.id.checked_add(1).ok_or_else(|| ClipEditError(FULL.into()))?;
    let id = copy.id;
    lib.clips.push(copy);
    Ok((
        group(
            vec![
                set_clips(layout, vec![owned], "Make Automation Clip Unique"),
                Operation::SetMetadata {
                    table: Box::new(with_library(&doc.project().metadata, &lib)?),
                    label: "Make Automation Clip Unique",
                },
            ],
            "Make Automation Clip Unique",
        ),
        id,
    ))
}

/// Deletes clip `id` with every placement (and its content). One undo step.
pub fn delete(doc: &PlumDocument, id: u32) -> Planned {
    let mut lib = library(doc);
    let Some(i) = lib.clips.iter().position(|c| c.id == id) else {
        return err("That automation clip no longer exists.");
    };
    let c = lib.clips.remove(i);
    let mut layout = doc.clips().layout();
    layout.placements.retain(|p| p.content != ContentRef::Owned(c.content));
    layout.contents.retain(|&k| k != c.content);
    Ok(group(
        vec![
            set_clips(layout, Vec::new(), "Delete Automation Clip"),
            Operation::SetMetadata {
                table: Box::new(with_library(&doc.project().metadata, &lib)?),
                label: "Delete Automation Clip",
            },
        ],
        "Delete Automation Clip",
    ))
}

/// The library's ticks in a new resolution (Change PPQN): every point and
/// length through `tick`, as the clip placements are.
pub fn rescale_library(meta: &Metadata, tick: &mut dyn FnMut(u64) -> u64) -> Result<Metadata, ClipEditError> {
    let mut lib = library_of(meta);
    if lib.clips.is_empty() {
        return Ok(meta.clone());
    }
    for c in &mut lib.clips {
        for p in &mut c.points {
            p.at = tick(p.at);
        }
        c.length = tick(c.length).max(1);
    }
    with_library(meta, &lib)
}

/// The content of every clip rendered from `lib` (Change PPQN rebuilds the
/// contents from the rescaled definitions so the curve stays exact).
pub fn rendered_contents(lib: &AutoLibrary, ppq: u32) -> Vec<(ContentId, Result<Vec<RawEvent>, String>)> {
    lib.clips.iter().map(|c| (c.content, c.render(ppq))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(points: &[(u64, f64, f64)], param: Param) -> AutoClip {
        AutoClip {
            id: 1,
            name: "Volume ramp".into(),
            color: Some(0x00ff_8800),
            content: ContentId(3),
            param,
            channels: 0b101,
            length: 960,
            points: points.iter().map(|&(at, value, tension)| AutoPoint { at, value, tension }).collect(),
            interp: Interp::Curve,
            range: (0, param.max()),
        }
    }

    #[test]
    fn a_line_round_trips_exactly() {
        let mut c = clip(&[(0, 0.1, 0.25), (480, 1.0 / 3.0, -0.5), (960, 1.0, 0.0)], Param::Cc(7));
        c.range = (0, 128);
        let mut named = c.clone();
        named.name = "a | b, c".into();
        for x in [c, named] {
            assert_eq!(parse_line(&line(&x)), Some(x));
        }
        let lib = AutoLibrary { clips: vec![clip(&[(0, 0.5, 0.0)], Param::PitchBend)], next: 7 };
        let meta = with_library(&Metadata::default(), &lib).unwrap();
        assert_eq!(library_of(&meta), lib);
        let empty = with_library(&meta, &AutoLibrary::default()).unwrap();
        assert!(empty.get(AUTOCLIP_OWNER).is_none());
    }

    #[test]
    fn changes_are_exact_at_tick_resolution() {
        let c = clip(&[(0, 0.0, 0.0), (1000, 1.0, 0.0)], Param::Cc(7));
        let ch = c.changes(96).unwrap();
        // Every value 0–127 once, at the first tick that rounds to it.
        assert_eq!(ch.len(), 128);
        for w in ch.windows(2) {
            assert_eq!(w[1].1, w[0].1 + 1);
            assert_eq!(c.level(w[1].0), w[1].1);
            assert_eq!(c.level(w[1].0 - 1), w[0].1, "the tick before still has the old value");
        }
        // Between the listed ticks the value is that of the last change.
        for t in (0..=1000).step_by(7) {
            let i = ch.partition_point(|e| e.0 <= t) - 1;
            assert_eq!(c.level(t), ch[i].1, "tick {t}");
        }
    }

    #[test]
    fn render_writes_each_channel_and_a_jump_once() {
        let c = clip(&[(0, 0.0, 0.0), (10, 0.0, 0.0), (10, 1.0, 0.0), (20, 1.0, 0.0)], Param::Cc(1));
        let ev = c.render(96).unwrap();
        // Tick 0 (value 0) and tick 10 (127) on channels 1 and 3.
        let got: Vec<(u64, u8, u8)> = ev
            .iter()
            .map(|e| match e.kind {
                RawKind::Channel { status, data } => (e.tick, status, data[1]),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(got, vec![(0, 0xB0, 0), (0, 0xB2, 0), (10, 0xB0, 127), (10, 0xB2, 127)]);
        let mut pb = clip(&[(0, 0.5, 0.0)], Param::PitchBend);
        pb.channels = 1;
        let ev = pb.render(96).unwrap();
        assert_eq!(ev.len(), 1);
        assert!(matches!(ev[0].kind, RawKind::Channel { status: 0xE0, data: [0, 64] }));
        // A bend ramp is read every 1/96 beat (and at its points).
        let mut ramp = clip(&[(0, 0.5, 0.0), (960, 1.0, 0.0)], Param::PitchBend);
        ramp.channels = 1;
        let ch = ramp.changes(960).unwrap();
        assert_eq!(ch.len(), 97, "tick 0 and every 10 ticks to 960");
        assert!(ch.iter().all(|&(t, v)| t % 10 == 0 && v == ramp.level(t)));
        assert_eq!(ch.last(), Some(&(960, 16_383)));
        // FL Studio's volume scale: 0.78125 is 100, the top clamps at 127.
        let mut v = clip(&[(0, 0.781_25, 0.0)], Param::Cc(7));
        v.range = (0, 128);
        assert_eq!(v.level(0), 100);
        assert_eq!(v.level_of(1.0), 127);
    }

    #[test]
    fn checks_refuse_what_cannot_be_written() {
        let mut c = clip(&[(0, 0.5, 0.0)], Param::Cc(7));
        c.channels = 0;
        assert!(c.check().is_err());
        let c = clip(&[(10, 0.5, 0.0), (5, 0.5, 0.0)], Param::Cc(7));
        assert!(c.check().is_err());
        assert_eq!(channels_label(0b101), "ch 1, 3");
        assert_eq!(channels_label(0xffff), "ch 1–16");
    }
}
