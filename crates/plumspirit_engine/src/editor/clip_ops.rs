//! v1.2 (contract §024, V12-CLIP-PROPERTIES): Clip Properties — **Advanced Operations**: 21 operations on the selected
//! clips and the notes they play, run as one chain in an explicit order (F21) and committed as one undo step. Linked
//! clips share their notes, so every note changes once (each content is edited once, over the union of its clips'
//! windows / loops); notes outside every window and the clips' unknown metadata are left alone.
//!
//! Clip operations (per clip, the clips taken in start order):
//! F01 place (the first clip at a tick, the others keeping their spacing),
//! F02 shift, F03 resize (set / scale / to the notes' end), F04 window
//! offset, F05 loop (period and count), F06 mute / unmute / toggle, F07 a
//! name template (`{name}`, `{n}`), F08 colours from a palette in turn.
//!
//! Note operations (per content, in time order; `x` the value, `i` / `n` the note's index and count in the
//! expressions): F09 transpose, F10 velocity set / add, F11 gate scale and offset, F12 time-stretch (starts and lengths
//! from the window's start; the clips' lengths and loops follow), F13 – F16 key / start / gate / velocity expressions
//! (Domino forms or `=formula`), F17 a Subchannel map, F18 a MIDI-channel map, F19 a filter (only the notes where it is
//! true are changed), F20 an index graph (a curve over the notes in time order).

use super::clips::{ClipProps, set_props_each};
use super::expr::Expr;
use super::mass_change::{MassOp, parse_op};
use super::{NoteTarget, PreparedEdit, notes_mut, try_records};
use crate::history::Operation;
use crate::model::note::NoteRecord;
use crate::model::{ClipId, ClipPlacement, ContentRef, PlumDocument};

/// What F03 does with the length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resize {
    Set(u64),
    Scale(f64),
    ToNotes,
}

/// F06.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuteOp {
    Mute,
    Unmute,
    Toggle,
}

/// F20's target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphTarget {
    Velocity,
    Gate,
    Key,
}

/// One operation of the chain.
#[derive(Clone, Debug, PartialEq)]
pub enum ClipOp {
    Place(u64),
    Shift(i64),
    Resize(Resize),
    Window(i64),
    Loop {
        period: u64,
        count: u32,
    },
    Mute(MuteOp),
    Name(String),
    Color(Vec<[u8; 3]>),
    Transpose(i32),
    Velocity {
        set: Option<u8>,
        add: i32,
    },
    Gate {
        scale: f64,
        offset: i64,
    },
    Stretch(f64),
    Key(MassOp),
    Start(MassOp),
    GateExpr(MassOp),
    VelExpr(MassOp),
    SubMap(Vec<u32>),
    ChannelMap(Vec<u8>),
    Filter(Expr),
    IndexGraph {
        from: f64,
        to: f64,
        curve: usize,
        target: GraphTarget,
    },
    /// F20 with a drawn graph: values evenly spaced over the notes in time order (linear between them): factors for
    /// velocity / gate, semitones for the key.
    IndexDrawn {
        samples: Vec<f64>,
        target: GraphTarget,
    },
}

impl ClipOp {
    /// The contract's function number (1 – 20; the chain itself is F21).
    pub fn number(&self) -> u8 {
        match self {
            ClipOp::Place(_) => 1,
            ClipOp::Shift(_) => 2,
            ClipOp::Resize(_) => 3,
            ClipOp::Window(_) => 4,
            ClipOp::Loop { .. } => 5,
            ClipOp::Mute(_) => 6,
            ClipOp::Name(_) => 7,
            ClipOp::Color(_) => 8,
            ClipOp::Transpose(_) => 9,
            ClipOp::Velocity { .. } => 10,
            ClipOp::Gate { .. } => 11,
            ClipOp::Stretch(_) => 12,
            ClipOp::Key(_) => 13,
            ClipOp::Start(_) => 14,
            ClipOp::GateExpr(_) => 15,
            ClipOp::VelExpr(_) => 16,
            ClipOp::SubMap(_) => 17,
            ClipOp::ChannelMap(_) => 18,
            ClipOp::Filter(_) => 19,
            ClipOp::IndexGraph { .. } | ClipOp::IndexDrawn { .. } => 20,
        }
    }

    fn on_notes(&self) -> bool {
        self.number() >= 9
    }
}

/// The names of the 21 operations (F01 – F21), for the window and help.
pub const NAMES: [&str; 21] = [
    "Absolute placement", "Relative shift", "Length / resize", "Window offset", "Loop count and period",
    "Mute / unmute", "Name template", "Color palette", "Transpose (linked-safe)", "Velocity set / add",
    "Gate scale / offset", "Time-stretch the notes", "Key expression", "Start expression", "Gate expression",
    "Velocity expression", "Subchannel map", "MIDI-channel map", "Note filter", "Note-index graph", "Chain order",
];

/// Parses a Domino form / formula for F13 – F16 (empty: an error).
pub fn mass_op(text: &str, what: &str) -> Result<MassOp, String> {
    parse_op(text)
        .map_err(|e| format!("{what}: {e}"))?
        .ok_or_else(|| format!("{what}: enter a change (for example +12 or =x+i)."))
}

/// Parses F19's filter (true when not 0): `p` key, `v` velocity, `t` start
/// in the content, `g` gate, `i` / `n` index and count.
pub fn filter(text: &str) -> Result<Expr, String> {
    Expr::parse_vars(text, &["p", "v", "t", "g", "i", "n"]).map_err(|e| format!("Note filter: {e}"))
}

/// Parses a palette `#rrggbb, #rrggbb, …`.
pub fn palette(text: &str) -> Result<Vec<[u8; 3]>, String> {
    let mut out = Vec::new();
    for part in text.split([',', ' ', ';']).map(str::trim).filter(|s| !s.is_empty()) {
        let h = part.trim_start_matches('#');
        if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("Color palette: \"{part}\" is not a color like #4080ff."));
        }
        let v = u32::from_str_radix(h, 16).unwrap_or(0);
        out.push([(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    }
    if out.is_empty() {
        return Err("Color palette: enter at least one color like #4080ff.".into());
    }
    Ok(out)
}

/// Orders `ops` by an explicit chain (F21): a list of function numbers
/// ("13, 9, 2"); the operations not named follow in their own order.
pub fn ordered(mut ops: Vec<ClipOp>, chain: &str) -> Result<Vec<ClipOp>, String> {
    let mut order: Vec<u8> = Vec::new();
    for part in chain.split([',', ' ', ';', '>']).map(str::trim).filter(|s| !s.is_empty()) {
        let n: u8 = part
            .trim_start_matches(['F', 'f'])
            .parse()
            .ok()
            .filter(|n| (1..=20).contains(n))
            .ok_or_else(|| format!("Chain order: \"{part}\" is not one of F01 – F20."))?;
        if order.contains(&n) {
            return Err(format!("Chain order: F{n:02} is named twice."));
        }
        order.push(n);
    }
    ops.sort_by_key(|o| {
        let n = o.number();
        (order.iter().position(|&x| x == n).unwrap_or(usize::MAX), n)
    });
    Ok(ops)
}

fn curve(c: usize, u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    match c {
        0 => u,
        1 => 1.0 - u,
        2 => 1.0 - (2.0 * u - 1.0).abs(),
        _ => (2.0 * u - 1.0).abs(),
    }
}

/// The content ticks each clip plays, per distinct content.
pub fn windows(doc: &PlumDocument, ps: &[ClipPlacement]) -> Vec<(ContentRef, Vec<(u64, u64)>)> {
    let mut out: Vec<(ContentRef, Vec<(u64, u64)>)> = Vec::new();
    for p in ps {
        let w = match p.loop_region() {
            Some(r) => (r.start, r.end()),
            None => {
                let (lo, hi) = p.content_window();
                if hi == u64::MAX {
                    (lo, doc.notes_of(p.content).and_then(|n| n.max_end()).unwrap_or(lo).max(lo) + 1)
                } else {
                    (lo, hi)
                }
            }
        };
        match out.iter_mut().find(|(c, _)| *c == p.content) {
            Some((_, v)) => v.push(w),
            None => out.push((p.content, vec![w])),
        }
    }
    out
}

/// The note target of a content: the track that holds it, or the owned content on the clip's track.
pub fn target_of(doc: &PlumDocument, p: &ClipPlacement) -> Option<NoteTarget> {
    match p.content {
        ContentRef::Track(id) => doc.index_of(id).map(NoteTarget::Track),
        ContentRef::Owned(content) => Some(NoteTarget::Content { host: doc.index_of(p.track)?, content }),
    }
}

/// What a chain did (for the window's Preview and the status bar).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub clips: usize,
    pub contents: usize,
    pub notes: usize,
    pub filtered_out: usize,
}

impl Summary {
    pub fn sentence(&self) -> String {
        let g = |n: usize| crate::midi::group_digits(n as u64);
        let mut s =
            format!("{} clip(s); {} note(s) in {} content(s) change", g(self.clips), g(self.notes), g(self.contents));
        if self.filtered_out > 0 {
            s.push_str(&format!(" ({} left alone by the filter)", g(self.filtered_out)));
        }
        s.push('.');
        s
    }
}

/// Applies the note operations of `ops` (in order) to `records` (one content's notes in its clips' windows, time
/// order). `window0` is the first window's start (F12's anchor); `subs` the track's Subchannels (id, channel) for F17 /
/// F18. Returns the records and how many the filter left alone.
pub fn apply_notes(
    records: &[NoteRecord], ops: &[ClipOp], window0: u64, subs: &[(u32, u8)], keys_top: u8,
) -> Result<(Vec<NoteRecord>, usize), String> {
    let mut out: Vec<NoteRecord> = records.to_vec();
    out.sort_by_key(|r| (r.start_tick, r.attrs.pitch()));
    // F19 decides once, on the notes as they were.
    let mut active = vec![true; out.len()];
    let n = out.len();
    for op in ops {
        if let ClipOp::Filter(e) = op {
            for (i, r) in out.iter().enumerate() {
                let vals = [
                    f64::from(r.attrs.pitch()),
                    f64::from(r.attrs.velocity()),
                    r.start_tick as f64,
                    r.duration_ticks as f64,
                    i as f64,
                    n as f64,
                ];
                let v = e.eval_vars(&vals).map_err(|e| format!("Note filter: {}.", e.message.trim_end_matches('.')))?;
                active[i] = active[i] && v != 0.0;
            }
        }
    }
    let idx: Vec<usize> = (0..n).filter(|&i| active[i]).collect();
    let m = idx.len();
    let top = f64::from(keys_top);
    for op in ops.iter().filter(|o| o.on_notes()) {
        for (k, &i) in idx.iter().enumerate() {
            let r = &mut out[i];
            let key = |r: &mut NoteRecord, v: f64| -> Result<(), String> {
                let p = v.round().clamp(0.0, top) as u8;
                r.attrs = if keys_top > 127 { r.attrs.with_pitch_wide(p) } else { r.attrs.with_pitch(p) }
                    .map_err(|e| format!("Key: {e}"))?;
                Ok(())
            };
            let vel = |r: &mut NoteRecord, v: f64| -> Result<(), String> {
                r.attrs =
                    r.attrs.with_velocity(v.round().clamp(1.0, 127.0) as u8).map_err(|e| format!("Velocity: {e}"))?;
                Ok(())
            };
            match op {
                ClipOp::Transpose(t) => key(r, f64::from(r.attrs.pitch()) + f64::from(*t))?,
                ClipOp::Velocity { set, add } => {
                    let base = set.map_or(f64::from(r.attrs.velocity()), f64::from);
                    vel(r, base + f64::from(*add))?;
                }
                ClipOp::Gate { scale, offset } => {
                    let g = (r.duration_ticks as f64 * scale + *offset as f64).round().max(1.0);
                    r.duration_ticks = g as u64;
                }
                ClipOp::Stretch(f) => {
                    let rel = r.start_tick.saturating_sub(window0) as f64;
                    r.start_tick = window0 + (rel * f).round().max(0.0) as u64;
                    r.duration_ticks = ((r.duration_ticks as f64) * f).round().max(1.0) as u64;
                }
                ClipOp::Key(o) => key(r, o.apply(f64::from(r.attrs.pitch()), k, m)?)?,
                ClipOp::Start(o) => {
                    let v = o.apply(r.start_tick as f64, k, m)?.round();
                    if v < 0.0 {
                        return Err("Start expression: a note would start before the content.".into());
                    }
                    r.start_tick = v as u64;
                }
                ClipOp::GateExpr(o) => {
                    r.duration_ticks = o.apply(r.duration_ticks as f64, k, m)?.round().max(1.0) as u64;
                }
                ClipOp::VelExpr(o) => vel(r, o.apply(f64::from(r.attrs.velocity()), k, m)?)?,
                ClipOp::SubMap(map) if !map.is_empty() && !subs.is_empty() => {
                    let pos = subs.iter().position(|s| s.0 == r.sub.0).unwrap_or(0);
                    let to = map[pos % map.len()] as usize % subs.len();
                    r.sub = crate::model::SubchannelId(subs[to].0);
                    r.attrs = r.attrs.with_channel(subs[to].1).map_err(|e| format!("Subchannel map: {e}"))?;
                }
                ClipOp::ChannelMap(map) if !map.is_empty() => {
                    let c = r.attrs.channel();
                    let want = map[usize::from(c) % map.len()];
                    let Some(&(id, ch)) = subs.iter().find(|s| s.1 == want) else {
                        return Err(format!("MIDI-channel map: the track has no Subchannel on channel {}.", want + 1));
                    };
                    r.sub = crate::model::SubchannelId(id);
                    r.attrs = r.attrs.with_channel(ch).map_err(|e| format!("MIDI-channel map: {e}"))?;
                }
                ClipOp::IndexDrawn { samples, target } if !samples.is_empty() => {
                    let u = if m > 1 { k as f64 / (m - 1) as f64 } else { 0.0 };
                    let pos = u * (samples.len() - 1) as f64;
                    let j = (pos.floor() as usize).min(samples.len() - 1);
                    let nxt = samples[(j + 1).min(samples.len() - 1)];
                    let f = samples[j] + (nxt - samples[j]) * (pos - j as f64);
                    match target {
                        GraphTarget::Velocity => vel(r, f64::from(r.attrs.velocity()) * f)?,
                        GraphTarget::Gate => {
                            r.duration_ticks = ((r.duration_ticks as f64) * f).round().max(1.0) as u64;
                        }
                        GraphTarget::Key => key(r, f64::from(r.attrs.pitch()) + f)?,
                    }
                }
                ClipOp::IndexGraph { from, to, curve: c, target } => {
                    let u = if m > 1 { k as f64 / (m - 1) as f64 } else { 0.0 };
                    let f = from + (to - from) * curve(*c, u);
                    match target {
                        GraphTarget::Velocity => vel(r, f64::from(r.attrs.velocity()) * f)?,
                        GraphTarget::Gate => {
                            r.duration_ticks = ((r.duration_ticks as f64) * f).round().max(1.0) as u64;
                        }
                        GraphTarget::Key => key(r, f64::from(r.attrs.pitch()) + f)?,
                    }
                }
                _ => {}
            }
        }
    }
    out.sort_by_key(|r| r.start_tick);
    Ok((out, n - m))
}

/// Builds the chain for clips `ids`: the note edits (one per content), then the clip changes, as one undo step "Clip
/// Properties — Advanced". Selects the notes the clips play in their contents (the edits replace the selection), like
/// Clip Properties' Transpose.
pub fn build(doc: &mut PlumDocument, ids: &[ClipId], ops: &[ClipOp]) -> Result<(Option<Operation>, Summary), String> {
    let mut ps: Vec<ClipPlacement> = ids
        .iter()
        .map(|&id| doc.clips().placement(id).ok_or_else(|| "A selected clip no longer exists.".to_string()))
        .collect::<Result<_, _>>()?;
    ps.sort_by_key(|p| (p.start, p.id));
    let mut summary = Summary { clips: ps.len(), ..Summary::default() };
    let mut out: Vec<Operation> = Vec::new();
    let note_ops: Vec<ClipOp> =
        ops.iter().filter(|o| o.on_notes() || matches!(o, ClipOp::Filter(_))).cloned().collect();
    let stretch = ops.iter().find_map(|o| if let ClipOp::Stretch(f) = o { Some(*f) } else { None });
    if note_ops.iter().any(ClipOp::on_notes) {
        let top = match doc.project().keys {
            crate::model::project::KeyRange::Extended256 => 255,
            _ => 127,
        };
        for (content, ws) in windows(doc, &ps) {
            let Some(p) = ps.iter().find(|p| p.content == content) else {
                continue;
            };
            let Some(target) = target_of(doc, p) else {
                continue;
            };
            let host = match target {
                NoteTarget::Track(i) => i,
                NoteTarget::Content { host, .. } => host,
            };
            let subs: Vec<(u32, u8)> = doc
                .track(host)
                .map(|t| t.subchannels().entries().iter().map(|s| (s.id.0, s.midi_channel)).collect())
                .unwrap_or_default();
            let n = notes_mut(doc, target).map_err(|e| e.to_string())?;
            n.clear_selection();
            for &(a, b) in &ws {
                n.select_range(a, b, false);
            }
            let count = n.selected_count();
            if count == 0 {
                continue;
            }
            let mut records = try_records(count).map_err(|e| e.to_string())?;
            n.for_each_selected(|v| records.push(v.record()));
            let base_revision = n.revision();
            let w0 = ws.iter().map(|w| w.0).min().unwrap_or(0);
            let (records, left) = apply_notes(&records, &note_ops, w0, &subs, top)?;
            summary.contents += 1;
            summary.notes += count - left;
            summary.filtered_out += left;
            let host_ref = super::target::note_view(doc, target).map_err(|e| e.to_string())?.host();
            out.push(Operation::Prepared {
                edit: PreparedEdit::ReplaceSelected {
                    host: host_ref,
                    base_revision,
                    records: records.into(),
                    shift: None,
                },
                label: "Clip Properties — Advanced",
            });
        }
    }
    // Clip changes, clip by clip (start order), into one layout.
    let first = ps.first().map(|p| p.start).unwrap_or(0);
    let mut changes: Vec<(ClipId, ClipProps)> = Vec::new();
    for (k, p) in ps.iter().enumerate() {
        let mut e = ClipProps::default();
        let mut start = p.start;
        let mut length = p.length;
        let mut offset = p.offset;
        let mut muted = p.muted;
        let mut looping: Option<(bool, u64)> = None;
        for op in ops.iter().filter(|o| !o.on_notes() && !matches!(o, ClipOp::Filter(_))) {
            match op {
                ClipOp::Place(t) => {
                    let rel = p.start - first;
                    start = t.saturating_add(rel);
                }
                ClipOp::Shift(by) => {
                    let s = start as i128 + i128::from(*by);
                    if s < 0 {
                        return Err("Relative shift: a clip would start before the song.".into());
                    }
                    start = s as u64;
                }
                ClipOp::Resize(r) => {
                    let cur = length.unwrap_or_else(|| {
                        doc.notes_of(p.content).and_then(|n| n.max_end()).unwrap_or(0).saturating_sub(offset).max(1)
                    });
                    length = Some(match r {
                        Resize::Set(l) => (*l).max(1),
                        Resize::Scale(f) => ((cur as f64) * f).round().max(1.0) as u64,
                        Resize::ToNotes => doc
                            .notes_of(p.content)
                            .and_then(|n| n.max_end())
                            .unwrap_or(offset + 1)
                            .saturating_sub(offset)
                            .max(1),
                    });
                }
                ClipOp::Window(by) => {
                    let o = offset as i128 + i128::from(*by);
                    if o < 0 {
                        return Err("Window offset: a window would start before its content.".into());
                    }
                    offset = o as u64;
                }
                ClipOp::Loop { period, count } => {
                    let period = (*period).max(1);
                    looping = Some((true, period));
                    length = Some(period.saturating_mul(u64::from((*count).max(1))));
                }
                ClipOp::Mute(m) => {
                    muted = match m {
                        MuteOp::Mute => true,
                        MuteOp::Unmute => false,
                        MuteOp::Toggle => !muted,
                    }
                }
                ClipOp::Name(t) => {
                    let name =
                        t.replace("{name}", p.name.as_deref().unwrap_or("")).replace("{n}", &(k + 1).to_string());
                    e.name = Some(Some(name).filter(|n| !n.trim().is_empty()));
                }
                ClipOp::Color(pal) if !pal.is_empty() => e.color = Some(Some(pal[k % pal.len()])),
                _ => {}
            }
        }
        if let Some(f) = stretch {
            if let Some(l) = length {
                length = Some(((l as f64) * f).round().max(1.0) as u64);
            }
            if let Some(r) = p.loop_region() {
                looping = Some((true, ((r.len as f64) * f).round().max(1.0) as u64));
            }
        }
        if start != p.start {
            e.start = Some(start);
        }
        if length != p.length {
            e.length = length;
        }
        if offset != p.offset {
            e.offset = Some(offset);
        }
        if muted != p.muted {
            e.muted = Some(muted);
        }
        if let Some((on, len)) = looping {
            e.looping = Some(on);
            e.loop_len = Some(len);
        }
        if !e.is_empty() {
            changes.push((p.id, e));
        }
    }
    if !changes.is_empty() {
        out.push(set_props_each(doc, &changes).map_err(|e| e.0)?);
    }
    Ok((
        match out.len() {
            0 => None,
            _ => Some(Operation::Group { ops: out, label: "Clip Properties — Advanced" }),
        },
        summary,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::note::{NoteAttrs, NoteOffKind};

    fn rec(start: u64, dur: u64, key: u8, vel: u8) -> NoteRecord {
        NoteRecord::new(start, dur, NoteAttrs::new(key, vel, 0, 64, NoteOffKind::NoteOff).unwrap())
    }

    #[test]
    fn note_operations_in_chain_order_with_a_filter() {
        let r = [rec(0, 100, 60, 100), rec(100, 100, 62, 80), rec(200, 100, 64, 60)];
        let ops = vec![
            ClipOp::Filter(filter("v >= 80").unwrap()),
            ClipOp::Transpose(12),
            ClipOp::VelExpr(mass_op("=x - 10*i", "V").unwrap()),
        ];
        let (out, left) = apply_notes(&r, &ops, 0, &[(0, 0)], 127).unwrap();
        assert_eq!(left, 1);
        assert_eq!(
            out.iter().map(|r| (r.attrs.pitch(), r.attrs.velocity())).collect::<Vec<_>>(),
            vec![(72, 100), (74, 70), (64, 60)]
        );
        // Stretch ×2 from the window's start 0, then gate +10.
        let ops = vec![ClipOp::Stretch(2.0), ClipOp::Gate { scale: 1.0, offset: 10 }];
        let (out, _) = apply_notes(&r, &ops, 0, &[(0, 0)], 127).unwrap();
        assert_eq!(
            out.iter().map(|r| (r.start_tick, r.duration_ticks)).collect::<Vec<_>>(),
            vec![(0, 210), (200, 210), (400, 210)]
        );
        // A drawn graph: velocity × 1, 0.2, 1 (a valley).
        let ops = vec![ClipOp::IndexDrawn { samples: vec![1.0, 0.2, 1.0], target: GraphTarget::Velocity }];
        let (out, _) = apply_notes(&r, &ops, 0, &[(0, 0)], 127).unwrap();
        assert_eq!(out.iter().map(|r| r.attrs.velocity()).collect::<Vec<_>>(), vec![100, 16, 60]);
        // Index graph: velocity × 1 → 0.5 over the notes.
        let ops = vec![ClipOp::IndexGraph { from: 1.0, to: 0.5, curve: 0, target: GraphTarget::Velocity }];
        let (out, _) = apply_notes(&r, &ops, 0, &[(0, 0)], 127).unwrap();
        assert_eq!(out.iter().map(|r| r.attrs.velocity()).collect::<Vec<_>>(), vec![100, 60, 30]);
        // Subchannel map / channel map.
        let subs = [(0, 0), (5, 3)];
        let (out, _) = apply_notes(&r, &[ClipOp::SubMap(vec![1])], 0, &subs, 127).unwrap();
        assert!(out.iter().all(|r| r.sub.0 == 5 && r.attrs.channel() == 3));
        let e = apply_notes(&r, &[ClipOp::ChannelMap(vec![9])], 0, &subs, 127).unwrap_err();
        assert!(e.contains("channel 10"), "{e}");
    }

    #[test]
    fn chain_order_palette_and_sentences() {
        let ops = vec![ClipOp::Transpose(1), ClipOp::Shift(5), ClipOp::Gate { scale: 1.0, offset: 0 }];
        let o = ordered(ops, "F11, 2").unwrap();
        assert_eq!(o.iter().map(ClipOp::number).collect::<Vec<_>>(), vec![11, 2, 9]);
        assert!(ordered(vec![], "F99").unwrap_err().contains("F99"));
        assert!(ordered(vec![], "2, 2").unwrap_err().contains("twice"));
        assert_eq!(palette("#ff0000, 00ff00").unwrap(), vec![[255, 0, 0], [0, 255, 0]]);
        assert!(palette("red").unwrap_err().contains("red"));
        assert!(mass_op("", "Key expression").unwrap_err().starts_with("Key expression"));
    }
}
