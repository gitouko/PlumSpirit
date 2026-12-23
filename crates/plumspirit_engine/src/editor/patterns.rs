//! v1.1 V11-PAT-01 / V11-PAT-02 — the Pattern library and Playlist
//! placement (contract §014). See `docs/v1_1/PATTERNS.md`.
//!
//! A **Pattern** is a named, reusable musical definition that may span several tracks (an FL Studio pattern holds notes
//! for several instruments): one *member* per track, each an owned clip content with its window relative to the
//! pattern's start. An **instance** is the set of clips that show every member's content at one start — ordinary linked
//! clips, so playback, export, undo and the Piano Roll need no second sequencer, and editing a member's notes in any
//! instance changes every instance (they share the content). *Make Unique* gives one instance its own copies and a new
//! Pattern.
//!
//! The library is PlumSpirit project metadata (owner [`PATTERN_OWNER`]): saved in the `.lup`, journaled and undoable
//! with the clip changes it belongs to; MIDI export never sees it. Instances are derived from the clip table (no
//! per-clip field), matching starts within one tick so a PPQN change's rounding cannot break them ([`rescale_library`]
//! keeps the library in the new resolution).

use super::clips::{ClipEditError, copy_content, new_clip_id, new_content_id, placement, put};
use crate::history::Operation;
use crate::model::metadata::{Metadata, Record, Value};
use crate::model::{ClipId, ClipLayout, ClipPlacement, ContentId, ContentRef, OwnedContent, PlumDocument, TrackId};
use std::collections::BTreeMap;

type Planned = Result<Operation, ClipEditError>;

fn err<T>(m: &str) -> Result<T, ClipEditError> {
    Err(ClipEditError(m.into()))
}

/// The metadata owner of the Pattern library (reserved for PlumSpirit).
pub const PATTERN_OWNER: &str = "plumspirit.patterns";
/// Library record version written while the library fits the v1.1 layout (one record, readable by v1.1/v1.1.1).
pub const PATTERN_RECORD_VERSION: u32 = 1;
/// v1.1.2 V112-FL-PAT-01 / V112-MID-PAT-02: the compact paged layout, written only when the library outgrows a v1
/// record. One text line per pattern (`id,color,track,content,at,offset,length,…|name`), up to [`MAX_PAGES`] records
/// (`plumspirit.patterns`, `plumspirit.patterns.p2` …). v1.1.1 reads such a project's clips normally but shows no
/// pattern list.
pub const PATTERN_RECORD_VERSION_PAGED: u32 = 2;
/// Records the paged layout may use (each ≤ 64 KiB / 2,048 values).
pub const MAX_PAGES: usize = 12;
/// The most patterns one project keeps (v1.1: 256, one record). Measured in `tests/v112_patterns.rs`
/// (`a_full_library_of_4096_four_track_patterns_round_trips`): 4,096 patterns of four members with 40-character names
/// take ~0.6 MiB of the project's 1 MiB metadata budget (12 pages of ≤ 60 KiB). Past the count or the pages, Create /
/// Clone / Make Unique refuse with a sentence.
pub const MAX_PATTERNS: usize = 4096;
/// The v1.1 single-record layout's own bound (kept for older readers).
pub const MAX_PATTERNS_V1: usize = 256;
const LIBRARY_FULL: &str =
    "The pattern library is full (4,096 patterns). Remove unused patterns from the library first.";
/// The most members (tracks) one pattern has.
pub const MAX_MEMBERS: usize = 64;

/// One track's part of a pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternMember {
    pub track: TrackId,
    pub content: ContentId,
    /// Ticks from the pattern's start to this member's clip start.
    pub at: u64,
    /// The clip's offset and length (its window of the content).
    pub offset: u64,
    pub length: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub id: u32,
    pub name: String,
    pub color: Option<u32>,
    pub members: Vec<PatternMember>,
}

impl Pattern {
    /// The pattern's length: from its start to its last member's end.
    pub fn length(&self) -> u64 {
        self.members.iter().map(|m| m.at.saturating_add(m.length)).max().unwrap_or(0)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Library {
    pub patterns: Vec<Pattern>,
    pub next: u32,
}

impl Library {
    pub fn get(&self, id: u32) -> Option<&Pattern> {
        self.patterns.iter().find(|p| p.id == id)
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    match v {
        Some(Value::Integer(i)) => Some(*i),
        _ => None,
    }
}

fn uint(v: Option<&Value>) -> Option<u64> {
    int(v).and_then(|i| u64::try_from(i).ok())
}

/// The library stored in `meta` (empty when there is none; a malformed record reads as empty, and members whose track
/// or content is gone are left out — the record itself is not changed by reading).
pub fn library_of(meta: &Metadata) -> Library {
    let Some(r) = meta.get(PATTERN_OWNER) else {
        return Library::default();
    };
    if r.version == PATTERN_RECORD_VERSION_PAGED {
        return paged_library_of(meta);
    }
    let Value::Object(o) = &r.value else {
        return Library::default();
    };
    let next = uint(o.get("next")).and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
    let mut out = Library { patterns: Vec::new(), next };
    let Some(Value::Array(ps)) = o.get("patterns") else {
        return out;
    };
    for p in ps {
        let Value::Object(p) = p else { continue };
        let (Some(id), Some(Value::Text(name))) = (uint(p.get("id")), p.get("name")) else {
            continue;
        };
        let Ok(id) = u32::try_from(id) else { continue };
        let color = uint(p.get("color")).and_then(|c| u32::try_from(c).ok());
        let mut members = Vec::new();
        if let Some(Value::Array(ms)) = p.get("members") {
            for m in ms {
                let Value::Object(m) = m else { continue };
                let (Some(t), Some(c), Some(at), Some(off), Some(len)) = (
                    uint(m.get("track")),
                    uint(m.get("content")),
                    uint(m.get("at")),
                    uint(m.get("offset")),
                    uint(m.get("length")),
                ) else {
                    continue;
                };
                let (Ok(t), Ok(c)) = (u32::try_from(t), u32::try_from(c)) else {
                    continue;
                };
                members.push(PatternMember {
                    track: TrackId(t),
                    content: ContentId(c),
                    at,
                    offset: off,
                    length: len.max(1),
                });
            }
        }
        out.patterns.push(Pattern { id, name: name.clone(), color, members });
    }
    out
}

/// The library of `doc`, members of removed tracks or contents left out.
pub fn library(doc: &PlumDocument) -> Library {
    let mut lib = library_of(&doc.project().metadata);
    for p in &mut lib.patterns {
        p.members.retain(|m| doc.index_of(m.track).is_some() && doc.clips().content(m.content).is_some());
    }
    lib
}

fn i(v: u64) -> Value {
    Value::Integer(i64::try_from(v).unwrap_or(i64::MAX))
}

fn record_of(lib: &Library) -> Record {
    let patterns = lib
        .patterns
        .iter()
        .map(|p| {
            let mut o = BTreeMap::new();
            o.insert("id".into(), i(u64::from(p.id)));
            o.insert("name".into(), Value::Text(p.name.clone()));
            if let Some(c) = p.color {
                o.insert("color".into(), i(u64::from(c)));
            }
            o.insert(
                "members".into(),
                Value::Array(
                    p.members
                        .iter()
                        .map(|m| {
                            let mut x = BTreeMap::new();
                            x.insert("track".into(), i(u64::from(m.track.0)));
                            x.insert("content".into(), i(u64::from(m.content.0)));
                            x.insert("at".into(), i(m.at));
                            x.insert("offset".into(), i(m.offset));
                            x.insert("length".into(), i(m.length));
                            Value::Object(x)
                        })
                        .collect(),
                ),
            );
            Value::Object(o)
        })
        .collect();
    let mut o = BTreeMap::new();
    o.insert("next".into(), i(u64::from(lib.next)));
    o.insert("patterns".into(), Value::Array(patterns));
    Record { version: PATTERN_RECORD_VERSION, value: Value::Object(o) }
}

/// The metadata owner of page `k` (0-based) of the paged layout.
pub fn page_owner(k: usize) -> String {
    if k == 0 { PATTERN_OWNER.to_string() } else { format!("{PATTERN_OWNER}.p{}", k + 1) }
}

/// One pattern as a v2 text line: `id,color,(track,content,at,offset,length)*|name`
/// (`-` for no colour; the name is the rest of the line, any characters).
fn pattern_line(p: &Pattern) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(16 + p.name.len() + 24 * p.members.len());
    let _ = write!(out, "{}", p.id);
    match p.color {
        Some(c) => {
            let _ = write!(out, ",{c}");
        }
        None => out.push_str(",-"),
    }
    for m in &p.members {
        let _ = write!(out, ",{},{},{},{},{}", m.track.0, m.content.0, m.at, m.offset, m.length);
    }
    out.push('|');
    out.push_str(&p.name);
    out
}

fn parse_line(line: &str) -> Option<Pattern> {
    let (nums, name) = line.split_once('|')?;
    let mut it = nums.split(',');
    let id: u32 = it.next()?.parse().ok()?;
    let color = match it.next()? {
        "-" => None,
        c => Some(c.parse::<u32>().ok()?),
    };
    let rest: Vec<u64> = it.map(|x| x.parse::<u64>()).collect::<Result<_, _>>().ok()?;
    if !rest.len().is_multiple_of(5) {
        return None;
    }
    let members = rest
        .chunks_exact(5)
        .filter_map(|c| {
            Some(PatternMember {
                track: TrackId(u32::try_from(c[0]).ok()?),
                content: ContentId(u32::try_from(c[1]).ok()?),
                at: c[2],
                offset: c[3],
                length: c[4].max(1),
            })
        })
        .collect();
    Some(Pattern { id, name: name.to_string(), color, members })
}

/// Reads the paged (v2) layout: page 1 holds `next` and the page count.
fn paged_library_of(meta: &Metadata) -> Library {
    let mut out = Library { patterns: Vec::new(), next: 1 };
    let Some(Value::Object(first)) = meta.get(PATTERN_OWNER).map(|r| &r.value) else {
        return out;
    };
    out.next = uint(first.get("next")).and_then(|n| u32::try_from(n).ok()).unwrap_or(1);
    let pages = uint(first.get("pages")).map_or(1, |n| n as usize).clamp(1, MAX_PAGES);
    for k in 0..pages {
        let Some(r) = meta.get(&page_owner(k)) else {
            continue;
        };
        if r.version != PATTERN_RECORD_VERSION_PAGED {
            continue;
        }
        let Value::Object(o) = &r.value else { continue };
        let Some(Value::Array(lines)) = o.get("p") else {
            continue;
        };
        for l in lines {
            if let Value::Text(t) = l
                && let Some(p) = parse_line(t)
            {
                out.patterns.push(p);
            }
        }
    }
    out
}

/// Whether `lib` fits one v1 record (what v1.1 / v1.1.1 can read).
fn fits_v1(lib: &Library) -> bool {
    if lib.patterns.len() > MAX_PATTERNS_V1 {
        return false;
    }
    let mut m = Metadata::default();
    m.set(PATTERN_OWNER, Some(record_of(lib))).is_ok()
}

/// The v2 pages: greedy, each under the record limits with margin.
fn paged_records(lib: &Library) -> Result<Vec<Record>, ClipEditError> {
    const PAGE_BYTES: usize = 60 * 1024;
    const PAGE_LINES: usize = 1_900;
    let mut pages: Vec<Vec<Value>> = vec![Vec::new()];
    let mut bytes = 0usize;
    for p in &lib.patterns {
        let line = pattern_line(p);
        let cost = line.len() + 8;
        let cur = pages.last().map_or(0, Vec::len);
        if cur > 0 && (bytes + cost > PAGE_BYTES || cur >= PAGE_LINES) {
            pages.push(Vec::new());
            bytes = 0;
        }
        bytes += cost;
        if let Some(pg) = pages.last_mut() {
            pg.push(Value::Text(line));
        }
    }
    if pages.len() > MAX_PAGES {
        return Err(ClipEditError(format!(
            "The pattern library is full: {} patterns need more than the {} KiB of project metadata patterns may use. Remove unused patterns from the library.",
            lib.patterns.len(),
            MAX_PAGES * 64
        )));
    }
    let n = pages.len();
    Ok(pages
        .into_iter()
        .enumerate()
        .map(|(k, lines)| {
            let mut o = BTreeMap::new();
            if k == 0 {
                o.insert("next".into(), i(u64::from(lib.next)));
                o.insert("pages".into(), i(n as u64));
            }
            o.insert("p".into(), Value::Array(lines));
            Record { version: PATTERN_RECORD_VERSION_PAGED, value: Value::Object(o) }
        })
        .collect())
}

/// `meta` with `lib` stored (an empty library removes the record). v1.1.2: the v1 record while it fits (older versions
/// keep reading it), else the paged v2 layout; stale pages are removed either way.
pub fn with_library(meta: &Metadata, lib: &Library) -> Result<Metadata, ClipEditError> {
    let mut m = meta.clone();
    let fail = |e: String| ClipEditError(format!("The pattern library cannot be saved: {e}"));
    let records: Vec<Record> = if lib.patterns.is_empty() {
        Vec::new()
    } else if fits_v1(lib) {
        vec![record_of(lib)]
    } else {
        paged_records(lib)?
    };
    for k in 0..MAX_PAGES {
        m.set(&page_owner(k), records.get(k).cloned()).map_err(fail)?;
    }
    Ok(m)
}

/// Whether the project's library is stored in the paged v2 layout (older
/// PlumSpirit versions then show the clips but not the pattern list).
pub fn library_is_paged(meta: &Metadata) -> bool {
    meta.get(PATTERN_OWNER).is_some_and(|r| r.version == PATTERN_RECORD_VERSION_PAGED)
}

fn set_library(doc: &PlumDocument, lib: &Library, label: &'static str) -> Planned {
    Ok(Operation::SetMetadata { table: Box::new(with_library(&doc.project().metadata, lib)?), label })
}

/// V11-PAT-01: the library's ticks in a new resolution (Change PPQN),
/// rounded by `tick` exactly as the clip placements are.
pub fn rescale_library(
    meta: &Metadata, mut tick: impl FnMut(u64) -> Result<u64, String>,
) -> Result<Option<Metadata>, String> {
    if meta.get(PATTERN_OWNER).is_none() {
        return Ok(None);
    }
    let mut lib = library_of(meta);
    for p in &mut lib.patterns {
        for m in &mut p.members {
            let at = tick(m.at)?;
            let off = tick(m.offset)?;
            let end = tick(m.offset.saturating_add(m.length))?;
            m.at = at;
            m.offset = off;
            m.length = end.saturating_sub(off).max(1);
        }
    }
    with_library(meta, &lib).map(Some).map_err(|e| e.0)
}

fn near(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= 1
}

fn matches(p: &ClipPlacement, m: &PatternMember, start: u64) -> bool {
    p.content == ContentRef::Owned(m.content)
        && p.track == m.track
        && !p.is_layer()
        && near(p.start, start.saturating_add(m.at))
        && near(p.offset, m.offset)
        && p.length.is_some_and(|l| near(l, m.length))
}

/// The starts of `pattern`'s instances: every start where a clip of each member is placed (within one tick), in order.
pub fn instances(doc: &PlumDocument, pattern: &Pattern) -> Vec<u64> {
    let Some(first) = pattern.members.first() else {
        return Vec::new();
    };
    let placements = doc.clips().explicit_placements();
    let mut out: Vec<u64> = placements
        .iter()
        .filter(|p| p.content == ContentRef::Owned(first.content) && p.track == first.track)
        .filter_map(|p| p.start.checked_sub(first.at))
        .filter(|&s| pattern.members.iter().all(|m| placements.iter().any(|p| matches(p, m, s))))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The clips of `pattern`'s instance at `start` (one per member).
pub fn instance_clips(doc: &PlumDocument, pattern: &Pattern, start: u64) -> Vec<ClipId> {
    let placements = doc.clips().explicit_placements();
    pattern.members.iter().filter_map(|m| placements.iter().find(|p| matches(p, m, start)).map(|p| p.id)).collect()
}

/// The pattern (and instance start) that clip `id` belongs to, if any.
pub fn pattern_of_clip(doc: &PlumDocument, id: ClipId) -> Option<(u32, u64)> {
    let p = doc.clips().placement(id)?;
    let lib = library(doc);
    for pat in &lib.patterns {
        for m in &pat.members {
            if p.content == ContentRef::Owned(m.content)
                && let Some(s) = p.start.checked_sub(m.at)
                && instances(doc, pat).contains(&s)
            {
                return Some((pat.id, s));
            }
        }
    }
    None
}

/// Create Pattern from the selected clips: one member per clip (at most one clip per track; their earliest start is the
/// pattern's start). A clip showing a track's own notes first gets its own copy of them (the track keeps its notes; the
/// clip then shows the copy) so the pattern never shares a track's own content. One undo step.
pub fn create_from_clips(doc: &PlumDocument, ids: &[ClipId], name: Option<&str>) -> Planned {
    let mut clips: Vec<ClipPlacement> = Vec::new();
    for &id in ids {
        let p = placement(doc, id)?;
        if p.is_layer() {
            return err("Layers cannot be part of a pattern.");
        }
        if p.loops() {
            return err("A looping clip cannot be part of a pattern: turn its loop off first.");
        }
        if clips.iter().any(|q| q.track == p.track) {
            return err("A pattern takes one clip per track: select one clip on each track.");
        }
        clips.push(p);
    }
    if clips.is_empty() {
        return err("Select the clips (one per track) that make the pattern.");
    }
    if clips.len() > MAX_MEMBERS {
        return err("A pattern can span at most 64 tracks.");
    }
    let mut lib = library(doc);
    if lib.patterns.len() >= MAX_PATTERNS {
        return err(LIBRARY_FULL);
    }
    let start = clips.iter().map(|p| p.start).min().unwrap_or(0);
    let mut layout = doc.clips().layout();
    let mut contents = Vec::new();
    let mut members = Vec::new();
    for p in &clips {
        let length = match p.length {
            Some(l) => l,
            None => {
                let (a, b) = super::clips::clip_span(doc, p);
                (b - a).max(1)
            }
        };
        let content = match p.content {
            ContentRef::Owned(c) => c,
            ContentRef::Track(_) => {
                let c = new_content_id(&mut layout)?;
                let mut copy = copy_content(doc, p.content, c)?;
                copy.name = None;
                contents.push(copy);
                c
            }
        };
        let mut q = p.clone();
        q.content = ContentRef::Owned(content);
        q.length = Some(length);
        if matches!(q.id, ClipId::Primary(_)) {
            // The track's primary leaves the timeline (its own notes stay
            // stored, unplaced) and the pattern member, a new clip showing
            // their copy, plays them in its place — the sound is unchanged.
            q.id = new_clip_id(&mut layout)?;
            put(&mut layout, q);
            super::clips::take(&mut layout, p.id);
        } else {
            put(&mut layout, q);
        }
        members.push(PatternMember { track: p.track, content, at: p.start - start, offset: p.offset, length });
    }
    let id = lib.next.max(1);
    lib.next = id + 1;
    let name =
        name.map(str::trim).filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| format!("Pattern {id}"));
    lib.patterns.push(Pattern { id, name, color: None, members });
    let meta = with_library(&doc.project().metadata, &lib)?;
    Ok(Operation::Group {
        ops: vec![
            super::clips::set_clips(layout, contents, "Create Pattern"),
            Operation::SetMetadata { table: Box::new(meta), label: "Create Pattern" },
        ],
        label: "Create Pattern",
    })
}

/// "Pattern N" with the lowest N ≥ 1 no pattern of `lib` is named (FL's default names; deterministic).
pub fn next_default_name(lib: &Library) -> String {
    (1u64..)
        .map(|k| format!("Pattern {k}"))
        .find(|n| !lib.patterns.iter().any(|p| &p.name == n))
        .unwrap_or_else(|| "Pattern".into())
}

/// v1.1.2 V112-FL-PAT-01: a new **empty** Pattern, created and placed in one undo step — FL Studio's "click the empty
/// Playlist" and New Pattern (+) without selecting clips first. One member on track `track`: an owned, empty content
/// (no note, no event — nothing sounds or exports until notes are drawn), a window of `length` ticks, its first
/// instance at `start`. Returns the operation and the new pattern's id.
pub fn create_empty(
    doc: &PlumDocument, track: usize, start: u64, length: u64, name: Option<&str>,
) -> Result<(Operation, u32), ClipEditError> {
    let host = doc.track(track).ok_or_else(|| ClipEditError("That track no longer exists.".into()))?.id();
    if length == 0 || start.checked_add(length).is_none() {
        return err("A pattern needs a length of at least one tick.");
    }
    let mut lib = library(doc);
    if lib.patterns.len() >= MAX_PATTERNS {
        return err(LIBRARY_FULL);
    }
    let mut layout = doc.clips().layout();
    let content = new_content_id(&mut layout)?;
    let id = lib.next.max(1);
    let name =
        name.map(str::trim).filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| next_default_name(&lib));
    let mut owned = OwnedContent::new(content);
    owned.name = Some(name.chars().take(crate::model::clip::MAX_CLIP_NAME_CHARS).collect());
    let cid = new_clip_id(&mut layout)?;
    put(
        &mut layout,
        ClipPlacement {
            id: cid,
            track: host,
            content: ContentRef::Owned(content),
            start,
            offset: 0,
            length: Some(length),
            muted: false,
            name: None,
            color: None,
            looping: None,
            layer: None,
            revision: 0,
        },
    );
    lib.next = id.checked_add(1).ok_or_else(|| ClipEditError(LIBRARY_FULL.into()))?;
    lib.patterns.push(Pattern {
        id,
        name,
        color: None,
        members: vec![PatternMember { track: host, content, at: 0, offset: 0, length }],
    });
    let meta = with_library(&doc.project().metadata, &lib)?;
    Ok((
        Operation::Group {
            ops: vec![
                super::clips::set_clips(layout, vec![owned], "New Pattern"),
                Operation::SetMetadata { table: Box::new(meta), label: "New Pattern" },
            ],
            label: "New Pattern",
        },
        id,
    ))
}

/// v1.1.2 V112-FL-PAT-02: Delete Pattern — the library entry **and** every instance's clips (the shared contents go
/// with them). One undo step. The picker asks first when instances exist; Remove from Library keeps them.
pub fn delete_with_instances(doc: &PlumDocument, id: u32) -> Planned {
    let mut lib = library_of(&doc.project().metadata);
    let Some(pat) = library(doc).get(id).cloned() else {
        return err("That pattern no longer exists.");
    };
    let mut layout = doc.clips().layout();
    for s in instances(doc, &pat) {
        for c in instance_clips(doc, &pat, s) {
            super::clips::take(&mut layout, c);
        }
    }
    lib.patterns.retain(|p| p.id != id);
    let meta = with_library(&doc.project().metadata, &lib)?;
    Ok(Operation::Group {
        ops: vec![
            super::clips::set_clips(layout, Vec::new(), "Delete Pattern"),
            Operation::SetMetadata { table: Box::new(meta), label: "Delete Pattern" },
        ],
        label: "Delete Pattern",
    })
}

/// v1.1.2 V112-FL-PAT-02: Clone (FL's Shift+Ctrl+C) — a new pattern ("Name 2") with its own copies of the members'
/// contents, placed once at `start` (an owned content lives in a placement). The source is unchanged.
pub fn clone_pattern(doc: &PlumDocument, id: u32, start: u64) -> Result<(Operation, u32), ClipEditError> {
    let mut lib = library(doc);
    let Some(p) = lib.get(id).cloned() else {
        return err("That pattern no longer exists.");
    };
    if p.members.is_empty() {
        return err("That pattern has no clips left (its tracks were deleted).");
    }
    if lib.patterns.len() >= MAX_PATTERNS {
        return err(LIBRARY_FULL);
    }
    let mut layout = doc.clips().layout();
    let mut contents = Vec::new();
    let mut members = Vec::new();
    for m in &p.members {
        let c = new_content_id(&mut layout)?;
        contents.push(copy_content(doc, ContentRef::Owned(m.content), c)?);
        let at = start
            .checked_add(m.at)
            .filter(|a| a.checked_add(m.length).is_some())
            .ok_or_else(|| ClipEditError("A pattern cannot be placed that far.".into()))?;
        let cid = new_clip_id(&mut layout)?;
        put(
            &mut layout,
            ClipPlacement {
                id: cid,
                track: m.track,
                content: ContentRef::Owned(c),
                start: at,
                offset: m.offset,
                length: Some(m.length),
                muted: false,
                name: None,
                color: p.color,
                looping: None,
                layer: None,
                revision: 0,
            },
        );
        members.push(PatternMember { content: c, ..m.clone() });
    }
    let nid = lib.next.max(1);
    lib.next = nid + 1;
    lib.patterns.push(Pattern { id: nid, name: unique_name(&lib, &p.name), color: p.color, members });
    let meta = with_library(&doc.project().metadata, &lib)?;
    Ok((
        Operation::Group {
            ops: vec![
                super::clips::set_clips(layout, contents, "Clone Pattern"),
                Operation::SetMetadata { table: Box::new(meta), label: "Clone Pattern" },
            ],
            label: "Clone Pattern",
        },
        nid,
    ))
}

/// Places instances of pattern `id` at `starts` (Pencil: one, Paint: a
/// stroke) as linked clips on the members' tracks. One undo step.
pub fn place(doc: &PlumDocument, id: u32, starts: &[u64]) -> Planned {
    let lib = library(doc);
    let Some(p) = lib.get(id) else {
        return err("That pattern no longer exists.");
    };
    if p.members.is_empty() {
        return err("That pattern has no clips left (its tracks were deleted).");
    }
    let have = instances(doc, p);
    let mut layout: ClipLayout = doc.clips().layout();
    let mut placed = 0;
    for &s in starts {
        if have.contains(&s) {
            continue;
        }
        for m in &p.members {
            let Some(start) = s.checked_add(m.at) else {
                return err("A pattern cannot be placed that far.");
            };
            if start.checked_add(m.length).is_none() {
                return err("A pattern cannot be placed that far.");
            }
            let cid = new_clip_id(&mut layout)?;
            put(
                &mut layout,
                ClipPlacement {
                    id: cid,
                    track: m.track,
                    content: ContentRef::Owned(m.content),
                    start,
                    offset: m.offset,
                    length: Some(m.length),
                    muted: false,
                    name: None,
                    color: p.color,
                    looping: None,
                    layer: None,
                    revision: 0,
                },
            );
        }
        placed += 1;
    }
    if placed == 0 {
        return err("The pattern is already placed there.");
    }
    Ok(super::clips::set_clips(layout, Vec::new(), "Place Pattern"))
}

/// Make Unique: the instance of `id` at `start` gets its own copies of the members' contents and becomes the first
/// instance of a new pattern ("Name 2"); the other instances keep sharing the old one.
pub fn make_unique(doc: &PlumDocument, id: u32, start: u64) -> Planned {
    let mut lib = library(doc);
    let Some(p) = lib.get(id).cloned() else {
        return err("That pattern no longer exists.");
    };
    let clips = instance_clips(doc, &p, start);
    if clips.len() != p.members.len() {
        return err("That is not a whole instance of the pattern.");
    }
    if lib.patterns.len() >= MAX_PATTERNS {
        return err(LIBRARY_FULL);
    }
    let mut layout = doc.clips().layout();
    let mut contents: Vec<OwnedContent> = Vec::new();
    let mut members = Vec::new();
    for (m, cid) in p.members.iter().zip(clips) {
        let c = new_content_id(&mut layout)?;
        contents.push(copy_content(doc, ContentRef::Owned(m.content), c)?);
        let mut q = placement(doc, cid)?;
        q.content = ContentRef::Owned(c);
        put(&mut layout, q);
        members.push(PatternMember { content: c, ..m.clone() });
    }
    let nid = lib.next.max(1);
    lib.next = nid + 1;
    lib.patterns.push(Pattern { id: nid, name: unique_name(&lib, &p.name), color: p.color, members });
    let meta = with_library(&doc.project().metadata, &lib)?;
    Ok(Operation::Group {
        ops: vec![
            super::clips::set_clips(layout, contents, "Make Pattern Unique"),
            Operation::SetMetadata { table: Box::new(meta), label: "Make Pattern Unique" },
        ],
        label: "Make Pattern Unique",
    })
}

fn unique_name(lib: &Library, base: &str) -> String {
    (2..)
        .map(|k| format!("{base} {k}"))
        .find(|n| !lib.patterns.iter().any(|p| &p.name == n))
        .unwrap_or_else(|| base.to_string())
}

/// Renames pattern `id`.
pub fn rename(doc: &PlumDocument, id: u32, name: &str) -> Planned {
    let mut lib = library_of(&doc.project().metadata);
    let Some(p) = lib.patterns.iter_mut().find(|p| p.id == id) else {
        return err("That pattern no longer exists.");
    };
    let n = name.trim();
    if n.is_empty() {
        return err("A pattern needs a name.");
    }
    p.name = n.to_string();
    set_library(doc, &lib, "Rename Pattern")
}

/// Colours pattern `id` and its instances' clips (`None`: track colour).
pub fn recolor(doc: &PlumDocument, id: u32, color: Option<u32>) -> Planned {
    let mut lib = library_of(&doc.project().metadata);
    let Some(p) = lib.patterns.iter_mut().find(|p| p.id == id) else {
        return err("That pattern no longer exists.");
    };
    p.color = color;
    let pat = p.clone();
    let mut layout = doc.clips().layout();
    for s in instances(doc, &pat) {
        for cid in instance_clips(doc, &pat, s) {
            let mut q = placement(doc, cid)?;
            q.color = color;
            put(&mut layout, q);
        }
    }
    let meta = with_library(&doc.project().metadata, &lib)?;
    Ok(Operation::Group {
        ops: vec![
            super::clips::set_clips(layout, Vec::new(), "Color Pattern"),
            Operation::SetMetadata { table: Box::new(meta), label: "Color Pattern" },
        ],
        label: "Color Pattern",
    })
}

/// Removes pattern `id` from the library; its clips stay (as linked clips).
pub fn remove(doc: &PlumDocument, id: u32) -> Planned {
    let mut lib = library_of(&doc.project().metadata);
    let before = lib.patterns.len();
    lib.patterns.retain(|p| p.id != id);
    if lib.patterns.len() == before {
        return err("That pattern no longer exists.");
    }
    set_library(doc, &lib, "Remove Pattern from Library")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{History, HistoryLimits};
    use crate::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord};

    const BAR: u64 = 1920;

    fn note(t: u64, p: u8, c: u8) -> NoteRecord {
        NoteRecord::new(t, 240, NoteAttrs::new(p, 100, c, 0, NoteOffKind::NoteOff).unwrap())
    }

    /// Three tracks; clips of one bar on tracks 0 (drums, ch 9) and 1 (bass).
    fn song() -> (PlumDocument, History, Vec<ClipId>) {
        let mut d = PlumDocument::new_project("pat".into(), Bpm::DEFAULT, 480);
        d.add_track().unwrap();
        d.add_track().unwrap();
        let mut h = History::new(HistoryLimits::default());
        let mut ids = Vec::new();
        for (t, key, ch) in [(0usize, 36u8, 9u8), (1, 40, 1)] {
            let op = super::super::clips::add_clip(&d, t, BAR, BAR).unwrap();
            h.apply(&mut d, op).unwrap();
            let p = d
                .clips()
                .explicit_placements()
                .iter()
                .find(|p| d.index_of(p.track) == Some(t) && p.start == BAR)
                .unwrap()
                .clone();
            let ContentRef::Owned(c) = p.content else { panic!() };
            let v: Vec<NoteRecord> = (0..4u64).map(|k| note(k * 480, key + k as u8, ch)).collect();
            d.clips_mut().content_mut(c).unwrap().notes.insert_sorted_batch(&v, false).unwrap();
            ids.push(p.id);
        }
        (d, h, ids)
    }

    fn played(d: &PlumDocument, t: usize) -> Vec<(u64, u8, u8)> {
        let mut v: Vec<(u64, u8, u8)> = d
            .placed_contents(t)
            .iter()
            .flat_map(|pc| {
                let shift = pc.placement.start as i128 - pc.placement.offset as i128;
                let (lo, hi) = pc.placement.content_window();
                pc.notes
                    .iter()
                    .filter(move |n| n.start_tick >= lo && n.start_tick < hi)
                    .map(move |n| ((n.start_tick as i128 + shift) as u64, n.attrs.pitch(), n.attrs.channel()))
                    .collect::<Vec<_>>()
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_multi_track_pattern_is_reused_edited_once_and_made_unique() {
        let (mut d, mut h, ids) = song();
        let op = create_from_clips(&d, &ids, Some("Groove")).unwrap();
        h.apply(&mut d, op).unwrap();
        let lib = library(&d);
        assert_eq!(lib.patterns.len(), 1);
        let p = lib.patterns[0].clone();
        assert_eq!(p.name, "Groove");
        assert_eq!(p.members.len(), 2, "one member per track, channels kept");
        assert_eq!(p.length(), BAR);
        assert_eq!(instances(&d, &p), vec![BAR]);
        // Paint three more instances (one already there is skipped).
        let op = place(&d, p.id, &[BAR, 2 * BAR, 3 * BAR, 5 * BAR]).unwrap();
        h.apply(&mut d, op).unwrap();
        assert_eq!(instances(&d, &p), vec![BAR, 2 * BAR, 3 * BAR, 5 * BAR]);
        assert_eq!(played(&d, 0).len(), 16);
        assert_eq!(played(&d, 1).len(), 16);
        // Editing the shared bass content changes every instance.
        let c = p.members[1].content;
        d.clips_mut().content_mut(c).unwrap().notes.insert_sorted_batch(&[note(1900, 70, 1)], false).unwrap();
        assert_eq!(played(&d, 1).len(), 20, "every instance plays the edit");
        assert_eq!(played(&d, 0).len(), 16);
        // A clip of an instance names its pattern.
        let clip = instance_clips(&d, &p, 3 * BAR)[1];
        assert_eq!(pattern_of_clip(&d, clip), Some((p.id, 3 * BAR)));
        // Make Unique: that instance stops following the pattern.
        let op = make_unique(&d, p.id, 3 * BAR).unwrap();
        h.apply(&mut d, op).unwrap();
        let lib = library(&d);
        assert_eq!(lib.patterns.len(), 2);
        assert_eq!(lib.patterns[1].name, "Groove 2");
        assert_eq!(instances(&d, &lib.patterns[0]), vec![BAR, 2 * BAR, 5 * BAR]);
        assert_eq!(instances(&d, &lib.patterns[1]), vec![3 * BAR]);
        let c2 = lib.patterns[1].members[1].content;
        d.clips_mut().content_mut(c2).unwrap().notes.insert_sorted_batch(&[note(10, 90, 1)], false).unwrap();
        assert_eq!(played(&d, 1).len(), 21, "only the unique instance changed");
        // Rename / colour / remove; undo back to no library.
        let op = rename(&d, p.id, "Main Groove").unwrap();
        h.apply(&mut d, op).unwrap();
        let op = recolor(&d, p.id, Some(0xFF8800)).unwrap();
        h.apply(&mut d, op).unwrap();
        assert!(
            instance_clips(&d, &library(&d).patterns[0], BAR)
                .iter()
                .all(|c| d.clips().placement(*c).unwrap().color == Some(0xFF8800))
        );
        let op = remove(&d, p.id).unwrap();
        h.apply(&mut d, op).unwrap();
        assert_eq!(library(&d).patterns.len(), 1);
        while h.can_undo() {
            h.undo(&mut d).unwrap();
        }
        assert!(library(&d).patterns.is_empty());
        assert!(d.project().metadata.get(PATTERN_OWNER).is_none());
    }

    #[test]
    fn invalid_selections_are_refused_and_a_ppqn_change_keeps_instances() {
        let (mut d, mut h, ids) = song();
        assert!(create_from_clips(&d, &[], None).is_err());
        let op = super::super::clips::add_clip(&d, 0, 4 * BAR, BAR).unwrap();
        h.apply(&mut d, op).unwrap();
        let two_on_one: Vec<ClipId> =
            d.clips().explicit_placements().iter().filter(|p| d.index_of(p.track) == Some(0)).map(|p| p.id).collect();
        assert!(create_from_clips(&d, &two_on_one, None).is_err());
        let op = create_from_clips(&d, &ids, None).unwrap();
        h.apply(&mut d, op).unwrap();
        let p = library(&d).patterns[0].clone();
        assert_eq!(p.name, "Pattern 1");
        let op = place(&d, p.id, &[3 * BAR]).unwrap();
        h.apply(&mut d, op).unwrap();
        // 480 -> 960 PPQN and 480 -> 7 (rounding): instances survive.
        for to in [960u32, 7] {
            let mut e = d.clone();
            let mut h2 = History::new(HistoryLimits::default());
            let (tb, _) = super::super::ppqn::prepare_change_ppqn(&e, to, super::super::ppqn::PpqnMode::Beats).unwrap();
            h2.apply(&mut e, Operation::SetTimebase { timebase: Box::new(tb), label: "Change PPQN" }).unwrap();
            let q = library(&e).patterns[0].clone();
            assert_eq!(instances(&e, &q).len(), 2, "PPQN {to}");
        }
    }
}
