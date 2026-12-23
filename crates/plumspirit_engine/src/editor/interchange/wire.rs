//! The wire format of the native musical clipboard (docs/MUSICAL_CLIPBOARD.md).
//!
//! Versions 1 and 2 have a 32-bit length and are what PlumSpirit up to v1.4.2 reads, up to the `COMPAT_*` sizes;
//! everything that fits them is still written that way. Version 3 is the same body behind a 64-bit length, for copies
//! past those sizes. Nothing here limits how much can be copied or pasted: a reader only trusts counts the received
//! bytes can really hold.

use super::{ClipBlock, Music, Origin, Result, add_tick, valid_division};
use crate::codec::{Crc32, get_uvarint, put_uvarint_at, uvarint_len};
use crate::editor::EditControl;
use crate::editor::clipboard::Clipboard;
use crate::editor::clips::{ClipClipboard, ClipEntry};
use crate::editor::controllers::{ControllerKind, EventClip};
use crate::model::clip::{ContentId, MAX_CLIP_NAME_CHARS};
use crate::model::conductor::MASTER_VOLUME_MAX;
use crate::model::events::{EventStore, RawEvent, RawKind, channel_data_len};
use crate::model::group::MAX_GROUP_NAME_CHARS;
use crate::model::note::NoteAttrs;
use crate::model::project::KeyRange;
use crate::model::timing::Division;
use crate::model::track::{MAX_SUBCHANNEL_NAME_CHARS, Subchannel};
use crate::model::{GroupInfo, GroupTable, NoteRecord, OwnedContent, SubchannelId};
use std::io::Write;

const MAGIC: &[u8; 8] = b"PLUMCLIP";
const VERSION: u16 = 1;
/// V11-CLIP-02 / D26: version 2 adds a clip's loop period. Written only when a copied clip loops, so everything else
/// stays version 1 and pastes into v1.0.x; v1.0.x refuses a version 2 payload ("unsupported version").
const VERSION_LOOPS: u16 = 2;
/// v1.5: version 2's body with a 64-bit length after the anchor (the 32-bit field is 0). v1.4.2 and older refuse it.
const VERSION_LARGE: u16 = 3;

const HEADER: usize = 28;
const HEADER_LARGE: usize = HEADER + 8;
const TRAILER: usize = 4;
/// The most v1.4.2 and older read.
const COMPAT_BYTES: u64 = 64 * 1024 * 1024;
const COMPAT_NOTES: usize = 4_000_000;
const COMPAT_DESCRIPTORS: usize = 65_536;
const COMPAT_CLIPS: usize = 16_384;
const COMPAT_EVENTS: usize = 1_000_000;

/// The oldest wire version whose readers take `music`, by its item counts.
fn version_of(music: &Music) -> u16 {
    let groups_and_subs = |groups: usize, subs: usize| groups > COMPAT_DESCRIPTORS || subs > COMPAT_DESCRIPTORS;
    match music {
        Music::Notes(c) if c.records.len() > COMPAT_NOTES || groups_and_subs(c.groups.len(), c.subs.len()) => {
            VERSION_LARGE
        }
        Music::Clips(b) => {
            let entries = &b.clips.entries;
            let sum = |f: &dyn Fn(&ClipEntry) -> usize| entries.iter().map(f).sum::<usize>();
            if entries.len() > COMPAT_CLIPS
                || sum(&|e| e.content.notes.len()) > COMPAT_NOTES
                || sum(&|e| e.content.events.events().len()) > COMPAT_EVENTS
                || groups_and_subs(b.groups.len(), b.subs.iter().map(Vec::len).sum())
            {
                VERSION_LARGE
            } else if entries.iter().any(|e| e.looping.is_some()) {
                VERSION_LOOPS
            } else {
                VERSION
            }
        }
        Music::Controller { clip, .. } if clip.points.len() > COMPAT_EVENTS => VERSION_LARGE,
        Music::Master(points) if points.len() > COMPAT_EVENTS => VERSION_LARGE,
        _ => VERSION,
    }
}
const INVALID: &str = "Invalid or damaged PlumSpirit musical clipboard.";
const MEMORY: &str = "There is not enough memory for this musical clipboard.";

/// The size of a payload, known before any of it is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    version: u16,
    len: u64,
}

impl Layout {
    /// Bytes of the whole payload.
    pub fn bytes(&self) -> u64 {
        self.len
    }
}

/// Validates and measures `music` (one pass, nothing stored).
pub fn layout(origin: Origin, music: &Music, control: EditControl<'_>) -> Result<Layout> {
    let mut version = version_of(music);
    let measure = |version: u16| -> Result<u64> {
        let mut w = Writer::new(None, header_len(version), control);
        write_body(&mut w, origin, music, version)?;
        Ok(w.len + TRAILER as u64)
    };
    let mut len = measure(version)?;
    if version < VERSION_LARGE && len > COMPAT_BYTES {
        version = VERSION_LARGE;
        len = measure(version)?;
    }
    Ok(Layout { version, len })
}

fn header_len(version: u16) -> usize {
    if version >= VERSION_LARGE { HEADER_LARGE } else { HEADER }
}

/// Writes the payload `layout` measured to `out`, without holding it in memory.
pub fn encode_to(
    layout: Layout, origin: Origin, music: &Music, control: EditControl<'_>, out: &mut dyn Write,
) -> Result<()> {
    let mut head = Vec::with_capacity(HEADER_LARGE);
    head.extend_from_slice(MAGIC);
    head.extend_from_slice(&layout.version.to_le_bytes());
    head.push(match music {
        Music::Notes(_) => 1,
        Music::Clips(_) => 2,
        Music::Controller { .. } => 3,
        Music::Master(_) => 4,
    });
    head.push(0);
    let large = layout.version >= VERSION_LARGE;
    let short_len = if large { 0 } else { layout.len as u32 };
    head.extend_from_slice(&short_len.to_le_bytes());
    head.extend_from_slice(&origin.division.encoded().to_le_bytes());
    head.extend_from_slice(&origin.anchor.to_le_bytes());
    if large {
        head.extend_from_slice(&layout.len.to_le_bytes());
    }
    let mut w = Writer::new(Some(out), 0, control);
    w.bytes(&head)?;
    write_body(&mut w, origin, music, layout.version)?;
    w.finish(layout.len)
}

pub fn encode(origin: Origin, music: &Music) -> Result<Vec<u8>> {
    encode_controlled(origin, music, EditControl::default())
}

pub fn encode_controlled(origin: Origin, music: &Music, control: EditControl<'_>) -> Result<Vec<u8>> {
    encode_measured(layout(origin, music, control)?, origin, music, control)
}

/// The payload of `music`, which [`layout`] measured.
pub fn encode_measured(layout: Layout, origin: Origin, music: &Music, control: EditControl<'_>) -> Result<Vec<u8>> {
    let len = usize::try_from(layout.len).map_err(|_| MEMORY)?;
    let mut data = Vec::new();
    data.try_reserve_exact(len).map_err(|_| MEMORY)?;
    encode_to(layout, origin, music, control, &mut data)?;
    Ok(data)
}

/// The payload length a complete header declares, for a payload of at most `available` bytes. Needs the first
/// [`DECLARED_HEADER`] bytes (or all of a shorter payload); `None` when this is no valid header.
pub fn declared_len(header: &[u8], available: u64) -> Option<u64> {
    if header.get(..8)? != MAGIC {
        return None;
    }
    let version = u16::from_le_bytes(header.get(8..10)?.try_into().ok()?);
    let short = u32::from_le_bytes(header.get(12..16)?.try_into().ok()?);
    let (len, head) = if version >= VERSION_LARGE {
        if short != 0 {
            return None;
        }
        let at = HEADER..HEADER_LARGE;
        (u64::from_le_bytes(header.get(at)?.try_into().ok()?), HEADER_LARGE)
    } else {
        (u64::from(short), HEADER)
    };
    ((head + 1 + TRAILER) as u64..=available).contains(&len).then_some(len)
}

/// Bytes [`declared_len`] may need.
pub const DECLARED_HEADER: usize = HEADER_LARGE;

pub fn decode(bytes: &[u8]) -> Result<(Origin, Music)> {
    decode_controlled(bytes, EditControl::default())
}

pub fn decode_controlled<'a>(bytes: &'a [u8], control: EditControl<'a>) -> Result<(Origin, Music)> {
    if bytes.get(..8) != Some(MAGIC.as_slice()) {
        return Err(INVALID.into());
    }
    let mut r = Reader { bytes, pos: MAGIC.len(), control, next_check: 0 };
    let version = r.u16()?;
    if !(VERSION..=VERSION_LARGE).contains(&version) {
        return Err("This musical clipboard uses an unsupported version.".into());
    }
    if declared_len(bytes, bytes.len() as u64) != Some(bytes.len() as u64) {
        return Err(INVALID.into());
    }
    let tag = r.byte()?;
    if r.byte()? != 0 {
        return Err(INVALID.into());
    }
    r.u32()?;
    let division = Division::from_encoded(r.u32()?).filter(|d| valid_division(*d)).ok_or(INVALID)?;
    let anchor = r.u64()?;
    if version >= VERSION_LARGE {
        r.u64()?;
    }
    let (body, crc) = bytes.split_at(bytes.len() - TRAILER);
    if checksum(body, control)?.to_le_bytes() != crc {
        return Err(INVALID.into());
    }
    r.bytes = body;
    let keys = if r.flag()? { KeyRange::Extended256 } else { KeyRange::Standard };
    let music = match tag {
        1 => {
            let subs = r.subs()?;
            let groups = r.groups()?;
            let records = r.notes(keys, &subs, &groups)?;
            if records.first().is_none_or(|r| r.start_tick != 0) {
                return Err(INVALID.into());
            }
            Music::Notes(Clipboard { records, subs, groups })
        }
        2 => {
            let groups = r.groups()?;
            let count = r.count(12)?;
            if count == 0 {
                return Err(INVALID.into());
            }
            let mut entries = reserved(count)?;
            let mut all_subs = reserved(count)?;
            for _ in 0..count {
                let rows_below = r.var32()? as usize;
                let after = r.var()?;
                let offset = r.var()?;
                let length = if r.flag()? { Some(r.var()?) } else { None };
                if let Some(len) = length {
                    if len == 0 {
                        return Err(INVALID.into());
                    }
                    add_tick(offset, len)?;
                    add_tick(after, len)?;
                }
                let muted = r.flag()?;
                let looping = if version >= VERSION_LOOPS && r.flag()? {
                    let region = crate::model::clip::LoopRegion { start: r.var()?, len: r.var()? };
                    crate::model::clip::check_loop(offset, length, region).map_err(|_| INVALID)?;
                    Some(region)
                } else {
                    None
                };
                let name = r.text(MAX_CLIP_NAME_CHARS)?;
                let color = r.rgb()?;
                let mut content = OwnedContent::new(ContentId(0));
                content.name = r.text(MAX_CLIP_NAME_CHARS)?;
                content.color = r.rgb()?;
                let subs = r.subs()?;
                let records = r.notes(keys, &subs, &groups)?;
                content.notes.insert_sorted_batch(&records, false).map_err(|e| e.to_string())?;
                drop(records);
                content.events = r.events()?;
                entries.push(ClipEntry { rows_below, after, offset, length, muted, name, color, looping, content });
                all_subs.push(subs);
            }
            if !entries.iter().any(|e| e.after == 0) || !entries.iter().any(|e| e.rows_below == 0) {
                return Err(INVALID.into());
            }
            Music::Clips(ClipBlock { clips: ClipClipboard { entries }, subs: all_subs, groups })
        }
        3 => {
            let channel = r.byte()?;
            if channel >= 16 {
                return Err(INVALID.into());
            }
            let kind = match r.byte()? {
                n @ 0..=127 => ControllerKind::Cc(n),
                128 => ControllerKind::PitchBend,
                _ => return Err(INVALID.into()),
            };
            Music::Controller { clip: EventClip { kind: Some(kind), points: r.points(kind.max())? }, channel }
        }
        4 => Music::Master(r.points(MASTER_VOLUME_MAX)?),
        _ => return Err(INVALID.into()),
    };
    if r.pos != r.bytes.len() {
        return Err(INVALID.into());
    }
    Ok((Origin { division, keys, anchor }, music))
}

fn write_body(w: &mut Writer<'_>, origin: Origin, music: &Music, version: u16) -> Result<()> {
    if !valid_division(origin.division) {
        return Err("This project does not have a supported MIDI timebase.".into());
    }
    w.flag(origin.keys == KeyRange::Extended256)?;
    match music {
        Music::Notes(clip) => {
            w.subs(&clip.subs)?;
            w.groups(&clip.groups)?;
            let known = Known::new(origin.keys, &clip.subs, &clip.groups);
            let batches =
                |put: &mut dyn FnMut(&[NoteRecord]) -> Result<()>| clip.records.chunks(NOTE_BATCH).try_for_each(put);
            w.notes(clip.records.len(), batches, &known)
        }
        Music::Clips(block) => {
            w.groups(&block.groups)?;
            w.var(block.clips.entries.len() as u64)?;
            for (e, subs) in block.clips.entries.iter().zip(&block.subs) {
                w.var(e.rows_below as u64)?;
                w.var(e.after)?;
                w.var(e.offset)?;
                w.flag(e.length.is_some())?;
                if let Some(len) = e.length {
                    add_tick(e.offset, len)?;
                    add_tick(e.after, len)?;
                    w.var(len)?;
                }
                w.flag(e.muted)?;
                if version >= VERSION_LOOPS {
                    w.flag(e.looping.is_some())?;
                    if let Some(region) = e.looping {
                        w.var(region.start)?;
                        w.var(region.len)?;
                    }
                }
                w.text(e.name.as_deref(), MAX_CLIP_NAME_CHARS)?;
                w.rgb(e.color)?;
                w.text(e.content.name.as_deref(), MAX_CLIP_NAME_CHARS)?;
                w.rgb(e.content.color)?;
                w.subs(subs)?;
                let known = Known::new(origin.keys, subs, &block.groups);
                let notes = &e.content.notes;
                let batches = |put: &mut dyn FnMut(&[NoteRecord]) -> Result<()>| {
                    let mut records = notes.iter().map(|n| n.record());
                    let mut batch = Vec::with_capacity(notes.len().min(NOTE_BATCH));
                    loop {
                        batch.clear();
                        batch.extend(records.by_ref().take(NOTE_BATCH));
                        if batch.is_empty() {
                            return Ok(());
                        }
                        put(&batch)?;
                    }
                };
                w.notes(notes.len(), batches, &known)?;
                w.events(&e.content.events)?;
            }
            Ok(())
        }
        Music::Controller { clip, channel } => {
            let kind = clip.kind.ok_or(INVALID)?;
            if *channel >= 16 {
                return Err(INVALID.into());
            }
            w.bytes(&[
                *channel,
                match kind {
                    ControllerKind::Cc(n @ 0..=127) => n,
                    ControllerKind::PitchBend => 128,
                    _ => return Err(INVALID.into()),
                },
            ])?;
            w.points(&clip.points, kind.max())
        }
        Music::Master(points) => w.points(points, MASTER_VOLUME_MAX),
    }
}

fn checksum(bytes: &[u8], control: EditControl<'_>) -> Result<u32> {
    const PART: usize = 1 << 20;
    // About nine bytes a note.
    let threads = crate::par::threads(bytes.len() / 9);
    let mut crc = Crc32::new();
    for batch in bytes.chunks(PART * 32) {
        control.tick(0).map_err(|e| e.user_message())?;
        let parts: Vec<&[u8]> = batch.chunks(PART).collect();
        let sums = crate::par::map(parts.len(), threads, |p| Crc32::of(parts[p]));
        for (part, sum) in parts.iter().zip(sums) {
            crc.append(sum, part.len() as u64);
        }
    }
    Ok(crc.finish())
}

/// Notes encoded by one thread at a time, and before they are written.
const NOTE_PART: usize = 1 << 15;
const NOTE_BATCH: usize = NOTE_PART * 32;
/// Most bytes one note takes, and a word more that is written over.
const NOTE_BYTES: usize = 10 + 10 + 4 + 5 + 5 + 8;

/// A part of a note list on its way out.
struct EncodedNotes {
    len: u64,
    /// The bytes and their checksum, when the payload is written.
    bytes: Vec<u8>,
    crc: u32,
}

fn encode_notes(notes: &[NoteRecord], mut previous: u64, known: &Known, store: bool) -> Result<EncodedNotes> {
    let mut valid = true;
    let mut out = EncodedNotes { len: 0, bytes: Vec::new(), crc: 0 };
    if !store {
        for n in notes {
            valid &= known.takes(n) && n.start_tick >= previous;
            let len = uvarint_len(n.start_tick.wrapping_sub(previous))
                + uvarint_len(n.duration_ticks)
                + 4
                + uvarint_len(u64::from(n.sub.0))
                + uvarint_len(u64::from(n.group));
            out.len += len as u64;
            previous = n.start_tick;
        }
        return if valid { Ok(out) } else { Err(INVALID.into()) };
    }
    out.bytes.try_reserve(notes.len() * 9 + NOTE_BYTES).map_err(|_| MEMORY)?;
    // Notes are gathered in a small block, which is cheaper than growing the list for each of them.
    let mut b = [0u8; 4096];
    let mut at = 0;
    for n in notes {
        valid &= known.takes(n) && n.start_tick >= previous;
        if at + NOTE_BYTES > b.len() {
            out.bytes.extend_from_slice(&b[..at]);
            at = 0;
        }
        at = put_uvarint_at(&mut b, at, n.start_tick.wrapping_sub(previous));
        at = put_uvarint_at(&mut b, at, n.duration_ticks);
        b[at..at + 4].copy_from_slice(&n.attrs.raw().to_le_bytes());
        at = put_uvarint_at(&mut b, at + 4, u64::from(n.sub.0));
        at = put_uvarint_at(&mut b, at, u64::from(n.group));
        previous = n.start_tick;
    }
    out.bytes.extend_from_slice(&b[..at]);
    if !valid {
        return Err(INVALID.into());
    }
    out.len = out.bytes.len() as u64;
    out.crc = Crc32::of(&out.bytes);
    Ok(out)
}

/// What a note may refer to: the payload's key range, subchannels and groups.
struct Known {
    top: u8,
    subs: Ids,
    groups: Ids,
}

impl Known {
    fn new(keys: KeyRange, subs: &[Subchannel], groups: &[GroupInfo]) -> Known {
        Known {
            top: keys.max_pitch(),
            subs: Ids::new(subs.iter().map(|s| s.id.0)),
            // A note without a group has 0.
            groups: Ids::new(std::iter::once(0).chain(groups.iter().map(|g| g.id))),
        }
    }

    #[inline(always)]
    fn takes(&self, n: &NoteRecord) -> bool {
        n.attrs.pitch() <= self.top && n.end_tick().is_some() && self.subs.has(n.sub.0) && self.groups.has(n.group)
    }
}

/// A set of ids: small ones in a table of bits, the others sorted.
struct Ids {
    small: [u64; 64],
    large: Vec<u32>,
}

impl Ids {
    fn new(ids: impl Iterator<Item = u32>) -> Ids {
        let mut set = Ids { small: [0; 64], large: Vec::new() };
        for id in ids {
            match set.small.get_mut(id as usize / 64) {
                Some(word) => *word |= 1 << (id % 64),
                None => set.large.push(id),
            }
        }
        set.large.sort_unstable();
        set
    }

    #[inline(always)]
    fn has(&self, id: u32) -> bool {
        match self.small.get(id as usize / 64) {
            Some(word) => word >> (id % 64) & 1 == 1,
            None => self.large.binary_search(&id).is_ok(),
        }
    }
}

/// Bytes gathered before they are summed and handed on.
const WRITE_BUFFER: usize = 64 * 1024;

/// Counts the bytes of a payload and, with a sink, writes them.
struct Writer<'a> {
    out: Option<&'a mut dyn Write>,
    buffer: Vec<u8>,
    crc: Crc32,
    len: u64,
    control: EditControl<'a>,
    next_check: u64,
}

impl<'a> Writer<'a> {
    fn new(out: Option<&'a mut dyn Write>, len: usize, control: EditControl<'a>) -> Self {
        Writer {
            buffer: Vec::with_capacity(if out.is_some() { WRITE_BUFFER } else { 0 }),
            out,
            crc: Crc32::new(),
            len: len as u64,
            control,
            next_check: 0,
        }
    }

    fn bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.len += bytes.len() as u64;
        if self.len >= self.next_check {
            self.control.tick(self.len).map_err(|e| e.user_message())?;
            self.next_check = self.len + 256 * 1024;
        }
        if self.out.is_some() {
            if self.buffer.len() + bytes.len() > WRITE_BUFFER {
                self.flush()?;
            }
            self.buffer.extend_from_slice(bytes);
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if let Some(out) = &mut self.out {
            self.crc.update(&self.buffer);
            out.write_all(&self.buffer).map_err(|e| e.to_string())?;
            self.buffer.clear();
        }
        Ok(())
    }

    /// Writes the checksum; the payload must have the measured length.
    fn finish(mut self, expected: u64) -> Result<()> {
        self.flush()?;
        if self.len + TRAILER as u64 != expected {
            return Err("The copied music changed while it was written. Copy it again.".into());
        }
        let sum = self.crc.finish().to_le_bytes();
        match self.out {
            Some(out) => out.write_all(&sum).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    fn flag(&mut self, flag: bool) -> Result<()> {
        self.bytes(&[u8::from(flag)])
    }

    fn var(&mut self, mut value: u64) -> Result<()> {
        let mut bytes = [0; 10];
        let len = uvarint_len(value);
        for byte in &mut bytes[..len - 1] {
            *byte = (value as u8) | 0x80;
            value >>= 7;
        }
        bytes[len - 1] = value as u8;
        self.bytes(&bytes[..len])
    }

    fn text(&mut self, text: Option<&str>, max: usize) -> Result<()> {
        if let Some(text) = text {
            if text.chars().count() > max {
                return Err(INVALID.into());
            }
            self.var(text.len() as u64 + 1)?;
            self.bytes(text.as_bytes())
        } else {
            self.var(0)
        }
    }

    fn rgb(&mut self, color: Option<u32>) -> Result<()> {
        self.flag(color.is_some())?;
        if let Some(rgb) = color {
            if rgb > 0xFF_FF_FF {
                return Err(INVALID.into());
            }
            self.bytes(&rgb.to_le_bytes()[..3])?;
        }
        Ok(())
    }

    fn subs(&mut self, subs: &[Subchannel]) -> Result<()> {
        self.var(subs.len() as u64)?;
        for sub in subs {
            sub.validate()?;
            self.var(u64::from(sub.id.0))?;
            self.bytes(&[sub.midi_channel])?;
            self.text(sub.name.as_deref(), MAX_SUBCHANNEL_NAME_CHARS)?;
        }
        Ok(())
    }

    fn groups(&mut self, groups: &[GroupInfo]) -> Result<()> {
        self.var(groups.len() as u64)?;
        for g in groups {
            self.var(u64::from(g.id))?;
            self.var(u64::from(g.parent))?;
            self.var(u64::from(g.link))?;
            self.flag(g.locked)?;
            self.flag(g.temporary)?;
            self.text(g.name.as_deref(), MAX_GROUP_NAME_CHARS)?;
            self.flag(g.color.is_some())?;
            if let Some(color) = g.color {
                self.bytes(&color)?;
            }
        }
        Ok(())
    }

    /// A list of `count` notes that arrives in batches, in order.
    fn notes(
        &mut self, count: usize, batches: impl FnOnce(&mut dyn FnMut(&[NoteRecord]) -> Result<()>) -> Result<()>,
        known: &Known,
    ) -> Result<()> {
        self.var(count as u64)?;
        let mut previous = 0;
        batches(&mut |batch| {
            // Every part is checked, encoded and summed on its own thread.
            let store = self.out.is_some();
            let parts = crate::par::map(batch.len().div_ceil(NOTE_PART), crate::par::threads(batch.len()), |p| {
                let from = p * NOTE_PART;
                let before = from.checked_sub(1).map_or(previous, |i| batch[i].start_tick);
                let part = &batch[from..batch.len().min(from + NOTE_PART)];
                encode_notes(part, before, known, store)
            });
            self.flush()?;
            for part in parts {
                let part = part?;
                self.len += part.len;
                if let Some(out) = &mut self.out {
                    self.crc.append(part.crc, part.len);
                    out.write_all(&part.bytes).map_err(|e| e.to_string())?;
                }
            }
            self.control.tick(self.len).map_err(|e| e.user_message())?;
            previous = batch.last().map_or(previous, |n| n.start_tick);
            Ok(())
        })
    }

    fn events(&mut self, events: &EventStore) -> Result<()> {
        self.var(events.events().len() as u64)?;
        let mut previous = 0;
        for e in events.events() {
            let RawKind::Channel { status, data } = e.kind else {
                return Err(INVALID.into());
            };
            let len = event_data_len(status, data)?;
            self.var(e.tick.checked_sub(previous).ok_or(INVALID)?)?;
            self.var(u64::from(e.anchor))?;
            self.bytes(&[status])?;
            self.bytes(&data[..len])?;
            previous = e.tick;
        }
        Ok(())
    }

    fn points(&mut self, points: &[(u64, u16)], max: u16) -> Result<()> {
        if points.is_empty() || points[0].0 != 0 {
            return Err(INVALID.into());
        }
        self.var(points.len() as u64)?;
        let mut previous = 0;
        for (i, &(tick, value)) in points.iter().enumerate() {
            if value > max || (i != 0 && tick <= previous) {
                return Err(INVALID.into());
            }
            self.var(tick - previous)?;
            self.var(u64::from(value))?;
            previous = tick;
        }
        Ok(())
    }
}

/// The note at `pos`, `None` when it is damaged. Every value must be in its shortest form.
#[inline(always)]
fn read_note(bytes: &[u8], pos: &mut usize, start: u64) -> Option<NoteRecord> {
    #[inline(always)]
    fn value(bytes: &[u8], pos: &mut usize) -> Option<u64> {
        let at = *pos;
        let v = get_uvarint(bytes, pos)?;
        (*pos - at == uvarint_len(v)).then_some(v)
    }
    let start_tick = start.checked_add(value(bytes, pos)?)?;
    let duration_ticks = value(bytes, pos)?;
    let word = bytes.get(*pos..)?.first_chunk()?;
    *pos += 4;
    Some(NoteRecord {
        start_tick,
        duration_ticks,
        attrs: NoteAttrs::from_raw(u32::from_le_bytes(*word))?,
        sub: SubchannelId(u32::try_from(value(bytes, pos)?).ok()?),
        group: u32::try_from(value(bytes, pos)?).ok()?,
    })
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    control: EditControl<'a>,
    next_check: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(size).ok_or(INVALID)?;
        let bytes = self.bytes.get(self.pos..end).ok_or(INVALID)?;
        self.pos = end;
        if end >= self.next_check {
            self.control.tick(end as u64).map_err(|e| e.user_message())?;
            self.next_check = end + 256 * 1024;
        }
        Ok(bytes)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| INVALID.into())
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.fixed::<1>()?[0])
    }

    fn flag(&mut self) -> Result<bool> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(INVALID.into()),
        }
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.fixed()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.fixed()?))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.fixed()?))
    }

    fn var(&mut self) -> Result<u64> {
        let pos = self.pos;
        let v = get_uvarint(self.bytes, &mut self.pos).ok_or(INVALID)?;
        if self.pos - pos != uvarint_len(v) {
            return Err(INVALID.into());
        }
        Ok(v)
    }

    fn var32(&mut self) -> Result<u32> {
        u32::try_from(self.var()?).map_err(|_| INVALID.into())
    }

    /// A count of items of at least `minimum` bytes each: never more than the
    /// bytes that follow can hold, so a damaged count allocates nothing.
    fn count(&mut self, minimum: usize) -> Result<usize> {
        let n = usize::try_from(self.var()?).map_err(|_| INVALID)?;
        if n > (self.bytes.len() - self.pos) / minimum {
            return Err(INVALID.into());
        }
        Ok(n)
    }

    fn text(&mut self, max: usize) -> Result<Option<String>> {
        let Some(n) = self.var32()?.checked_sub(1) else {
            return Ok(None);
        };
        if n as usize > max * 4 {
            return Err(INVALID.into());
        }
        let text = std::str::from_utf8(self.take(n as usize)?).map_err(|_| INVALID)?;
        if text.chars().count() > max {
            return Err(INVALID.into());
        }
        Ok(Some(text.to_owned()))
    }

    fn rgb(&mut self) -> Result<Option<u32>> {
        if !self.flag()? {
            return Ok(None);
        }
        let [r, g, b] = self.fixed()?;
        Ok(Some(u32::from_le_bytes([r, g, b, 0])))
    }

    fn subs(&mut self) -> Result<Vec<Subchannel>> {
        let count = self.count(3)?;
        let mut subs = reserved::<Subchannel>(count)?;
        for _ in 0..count {
            let id = SubchannelId(self.var32()?);
            if subs.last().is_some_and(|s| s.id >= id) {
                return Err(INVALID.into());
            }
            let sub = Subchannel { id, midi_channel: self.byte()?, name: self.text(MAX_SUBCHANNEL_NAME_CHARS)? };
            sub.validate()?;
            subs.push(sub);
        }
        Ok(subs)
    }

    fn groups(&mut self) -> Result<Vec<GroupInfo>> {
        let count = self.count(7)?;
        let mut groups = reserved::<GroupInfo>(count)?;
        for _ in 0..count {
            let id = self.var32()?;
            if groups.last().is_some_and(|g| g.id >= id) {
                return Err(INVALID.into());
            }
            groups.push(GroupInfo {
                id,
                parent: self.var32()?,
                link: self.var32()?,
                locked: self.flag()?,
                temporary: self.flag()?,
                name: self.text(MAX_GROUP_NAME_CHARS)?,
                color: if self.flag()? { Some(self.fixed()?) } else { None },
            });
        }
        GroupTable::from_entries(groups.clone(), 1)?;
        Ok(groups)
    }

    fn notes(&mut self, keys: KeyRange, subs: &[Subchannel], groups: &[GroupInfo]) -> Result<Vec<NoteRecord>> {
        let count = self.count(8)?;
        let known = Known::new(keys, subs, groups);
        let mut records = reserved(count)?;
        let mut start = 0;
        while records.len() < count {
            // The progress is told and a cancel seen between parts.
            self.control.tick(self.pos as u64).map_err(|e| e.user_message())?;
            let part = (count - records.len()).min(NOTE_PART);
            let mut valid = true;
            for _ in 0..part {
                let n = read_note(self.bytes, &mut self.pos, start).ok_or(INVALID)?;
                start = n.start_tick;
                valid &= known.takes(&n);
                records.push(n);
            }
            if !valid {
                return Err(INVALID.into());
            }
        }
        Ok(records)
    }

    fn events(&mut self) -> Result<EventStore> {
        let count = self.count(4)?;
        let mut tick = 0;
        let mut store = EventStore::new();
        for _ in 0..count {
            tick = add_tick(tick, self.var()?)?;
            let anchor = self.var32()?;
            let status = self.byte()?;
            let mut data = [0; 2];
            let len = channel_data_len(status);
            data[..len].copy_from_slice(self.take(len)?);
            event_data_len(status, data)?;
            store
                .push(RawEvent { tick, anchor, kind: RawKind::Channel { status, data } })
                .map_err(|e| e.to_string())?;
        }
        Ok(store)
    }

    fn points(&mut self, max: u16) -> Result<Vec<(u64, u16)>> {
        let count = self.count(2)?;
        if count == 0 {
            return Err(INVALID.into());
        }
        let mut points = reserved(count)?;
        let mut tick = 0;
        for i in 0..count {
            let delta = self.var()?;
            let value = u16::try_from(self.var()?).map_err(|_| INVALID)?;
            if value > max || (delta == 0) != (i == 0) {
                return Err(INVALID.into());
            }
            tick = add_tick(tick, delta)?;
            points.push((tick, value));
        }
        Ok(points)
    }
}

fn reserved<T>(count: usize) -> Result<Vec<T>> {
    let mut out = Vec::new();
    out.try_reserve_exact(count).map_err(|_| MEMORY)?;
    Ok(out)
}

fn event_data_len(status: u8, data: [u8; 2]) -> Result<usize> {
    let len = channel_data_len(status);
    if !(0x80..=0xEF).contains(&status) || data[..len].iter().any(|&v| v > 127) {
        return Err(INVALID.into());
    }
    Ok(len)
}
