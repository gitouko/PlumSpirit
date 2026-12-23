//! FL Studio `.flp` decoder (V11-FMT-01): the `FLhd` header chunk, then the `FLdt` event stream.
//!
//! ```text
//! file  = "FLhd" u32:header_len(6) i16:format u16:channels u16:ppq
//!         "FLdt" u32:data_len event*            (data_len bytes exactly)
//! event = u8:id value
//!   id   0..=63  value = u8
//!   id  64..=127 value = u16 LE
//!   id 128..=191 value = u32 LE
//!   id 192..=255 value = varint length (7 bits per byte, low first) + bytes
//! ```
//!
//! Meaning depends on order: a Pattern note blob (event 224) belongs to the pattern selected by the last "new pattern"
//! event (65), a channel's settings follow its "new channel" event (64), and so on. This module keeps that context for
//! pattern notes only and passes every other event through raw, in order.
//!
//! Event 224 payloads are streamed as 24-byte note records; the record layout is the one documented by the PyFLP
//! project and is checked structurally on the supplied FL 12.3 fixture (`docs/v1_1/FORMAT_EVIDENCE.md`). A 224 payload
//! whose length is not a multiple of 24 is not guessed at: it is reported through [`FlpVisitor::large_data`] /
//! [`FlpVisitor::event`] with the other unknown data and counted in [`FlpSummary::unrecognized_note_blobs`].

use super::{Cancel, DecodeError, DecodeErrorKind, DecodeLimits, Pull};
use crate::codec::Crc32;
use std::collections::BTreeMap;
use std::io::Read;

pub const MAGIC_HEADER: &[u8] = b"FLhd";
pub const MAGIC_DATA: &[u8] = b"FLdt";
/// Channel Rack: start of a channel's events (u16 channel index).
pub const EV_CHANNEL_NEW: u8 = 64;
/// Pattern: start of a pattern's events (u16 pattern number).
pub const EV_PATTERN_NEW: u8 = 65;
/// Project tempo in thousandths of a BPM (u32).
pub const EV_TEMPO: u8 = 156;
/// Project version text.
pub const EV_VERSION: u8 = 199;
/// Pattern notes: packed note records.
pub const EV_PATTERN_NOTES: u8 = 224;
/// Playlist items of the current arrangement.
pub const EV_PLAYLIST: u8 = 233;
/// Project time signature (u8 each): beats per bar, and steps per beat (FL
/// Studio's step grid — its beat is always a quarter note of the PPQ).
pub const EV_TIMESIG_NUM: u8 = 17;
pub const EV_TIMESIG_BEAT: u8 = 18;
/// Channel type (u8): 0 sampler, 2 generator plugin, 3 layer, 4 audio clip, 5 automation clip.
pub const EV_CHANNEL_TYPE: u8 = 21;
/// Pattern name text.
pub const EV_PATTERN_NAME: u8 = 193;
/// Plugin's internal (default) name for the current channel or effect slot.
pub const EV_PLUGIN_NAME: u8 = 201;
/// Channel name text (user-visible).
pub const EV_CHANNEL_NAME: u8 = 203;
/// Bytes per pattern note record.
pub const NOTE_RECORD: usize = 24;
/// Bytes per playlist item (event 233) in the FL 12 layout.
pub const PLAYLIST_ITEM: usize = 32;

/// One pattern note record exactly as stored (all fields kept, none defaulted).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlpNote {
    /// Start in project ticks (header PPQ), relative to the pattern start.
    pub position: u32,
    pub flags: u16,
    /// Channel Rack index the note plays on.
    pub rack_channel: u16,
    /// Length in ticks.
    pub length: u32,
    /// Key, 0 = C0 in FL numbering (stored as u16).
    pub key: u16,
    pub group: u16,
    pub fine_pitch: u8,
    pub unknown1: u8,
    pub release: u8,
    pub midi_channel: u8,
    pub pan: u8,
    pub velocity: u8,
    pub mod_x: u8,
    pub mod_y: u8,
}

impl FlpNote {
    pub fn from_bytes(b: &[u8; NOTE_RECORD]) -> FlpNote {
        let u16at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        FlpNote {
            position: u32at(0),
            flags: u16at(4),
            rack_channel: u16at(6),
            length: u32at(8),
            key: u16at(12),
            group: u16at(14),
            fine_pitch: b[16],
            unknown1: b[17],
            release: b[18],
            midi_channel: b[19],
            pan: b[20],
            velocity: b[21],
            mod_x: b[22],
            mod_y: b[23],
        }
    }

    pub fn to_bytes(&self) -> [u8; NOTE_RECORD] {
        let mut b = [0u8; NOTE_RECORD];
        b[0..4].copy_from_slice(&self.position.to_le_bytes());
        b[4..6].copy_from_slice(&self.flags.to_le_bytes());
        b[6..8].copy_from_slice(&self.rack_channel.to_le_bytes());
        b[8..12].copy_from_slice(&self.length.to_le_bytes());
        b[12..14].copy_from_slice(&self.key.to_le_bytes());
        b[14..16].copy_from_slice(&self.group.to_le_bytes());
        b[16] = self.fine_pitch;
        b[17] = self.unknown1;
        b[18] = self.release;
        b[19] = self.midi_channel;
        b[20] = self.pan;
        b[21] = self.velocity;
        b[22] = self.mod_x;
        b[23] = self.mod_y;
        b
    }
}

/// One playlist item (event 233), every field kept. Structure verified on the FL 12.3 fixture (2,209 items):
/// `item_index - pattern_base` is the pattern number when `item_index > pattern_base`; the offsets are signed ticks
/// into the pattern (-1 = none) and `end_offset - start_offset == length` when both are set. `track_rvidx` is FL's
/// reversed playlist-track index; turning it into a track number depends on the FL version's track count
/// (FORMAT_EVIDENCE.md).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaylistItem {
    pub position: u32,
    pub pattern_base: u16,
    pub item_index: u16,
    pub length: u32,
    pub track_rvidx: u16,
    pub group: u16,
    pub unknown1: u16,
    pub flags: u16,
    pub unknown2: u32,
    pub start_offset: i32,
    pub end_offset: i32,
}

impl PlaylistItem {
    pub fn from_bytes(b: &[u8; PLAYLIST_ITEM]) -> PlaylistItem {
        let u16at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        PlaylistItem {
            position: u32at(0),
            pattern_base: u16at(4),
            item_index: u16at(6),
            length: u32at(8),
            track_rvidx: u16at(12),
            group: u16at(14),
            unknown1: u16at(16),
            flags: u16at(18),
            unknown2: u32at(20),
            start_offset: u32at(24) as i32,
            end_offset: u32at(28) as i32,
        }
    }

    pub fn to_bytes(&self) -> [u8; PLAYLIST_ITEM] {
        let mut b = [0u8; PLAYLIST_ITEM];
        b[0..4].copy_from_slice(&self.position.to_le_bytes());
        b[4..6].copy_from_slice(&self.pattern_base.to_le_bytes());
        b[6..8].copy_from_slice(&self.item_index.to_le_bytes());
        b[8..12].copy_from_slice(&self.length.to_le_bytes());
        b[12..14].copy_from_slice(&self.track_rvidx.to_le_bytes());
        b[14..16].copy_from_slice(&self.group.to_le_bytes());
        b[16..18].copy_from_slice(&self.unknown1.to_le_bytes());
        b[18..20].copy_from_slice(&self.flags.to_le_bytes());
        b[20..24].copy_from_slice(&self.unknown2.to_le_bytes());
        b[24..28].copy_from_slice(&self.start_offset.to_le_bytes());
        b[28..32].copy_from_slice(&self.end_offset.to_le_bytes());
        b
    }

    /// The pattern this item places, or `None` for a channel (audio / automation) clip.
    pub fn pattern(&self) -> Option<u16> {
        (self.item_index > self.pattern_base).then(|| self.item_index - self.pattern_base)
    }
}

/// An event value as stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlpValue<'a> {
    Byte(u8),
    Word(u16),
    Dword(u32),
    Data(&'a [u8]),
}

/// Receives the events of an `.flp` file in file order (empty defaults).
pub trait FlpVisitor {
    /// Every event except recognised pattern-note blobs and data too large to
    /// buffer. `offset` is the byte offset of the event id in the file.
    fn event(&mut self, _offset: u64, _id: u8, _value: FlpValue<'_>) {}
    /// A variable-length event larger than the buffer limit: length and CRC-32.
    fn large_data(&mut self, _offset: u64, _id: u8, _len: u64, _crc32: u32) {}
    /// Where a recognised pattern-note blob lies in the file: `offset` is the byte offset of its first 24-byte record.
    /// Called just before `notes_begin`, so a second pass can read the records in place (the importer's merge).
    fn notes_blob(&mut self, _pattern: Option<u16>, _offset: u64, _records: u64) {}
    /// A pattern-note blob starts: `records` notes follow for `pattern` (the last
    /// pattern selected by event 65; `None` before any).
    fn notes_begin(&mut self, _pattern: Option<u16>, _records: u64) {}
    fn note(&mut self, _pattern: Option<u16>, _note: &FlpNote) {}
    /// The blob ended; CRC-32 of its raw bytes.
    fn notes_end(&mut self, _pattern: Option<u16>, _crc32: u32) {}
    /// One decoded playlist item, in file order, after the raw 233 event was passed to [`event`](Self::event). Only for
    /// blobs whose size is a multiple of [`PLAYLIST_ITEM`].
    fn playlist_item(&mut self, _index: u64, _item: &PlaylistItem) {}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlpHeader {
    pub header_len: u32,
    pub format: i16,
    pub channels: u16,
    pub ppq: u16,
    pub data_len: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlpSummary {
    pub header: FlpHeader,
    pub events: u64,
    pub event_counts: BTreeMap<u8, u64>,
    pub note_blobs: u32,
    pub note_records: u64,
    pub unrecognized_note_blobs: u32,
    pub playlist_items: u64,
    pub unrecognized_playlist_blobs: u32,
    /// Bytes after the declared event data; a well-formed file has none.
    pub trailing_bytes: u64,
    pub version: Option<String>,
    pub tempo_milli_bpm: Option<u32>,
}

fn malformed(off: u64, msg: &str) -> DecodeError {
    DecodeError::new(DecodeErrorKind::Malformed, off, msg)
}

/// Decodes a whole `.flp` from `file` (positioned at its first byte), calling `v`
/// for every event. The source is only read.
pub fn decode<R: Read, V: FlpVisitor>(
    file: R, limits: &DecodeLimits, cancel: Cancel<'_>, v: &mut V,
) -> Result<FlpSummary, DecodeError> {
    let mut p = Pull::new(file, 1 << 20);
    let head = p.peek(4)?;
    if head != MAGIC_HEADER {
        return Err(DecodeError::new(
            DecodeErrorKind::NotThisFormat,
            0,
            "The file does not start with the FL Studio signature.",
        ));
    }
    p.take(4)?;
    let hl = u32::from_le_bytes(p.take(4)?.try_into().expect("4"));
    if !(6..=1024).contains(&hl) {
        return Err(malformed(4, "The FL Studio header has an unexpected size."));
    }
    let h = p.take(6)?;
    let mut s = FlpSummary {
        header: FlpHeader {
            header_len: hl,
            format: i16::from_le_bytes([h[0], h[1]]),
            channels: u16::from_le_bytes([h[2], h[3]]),
            ppq: u16::from_le_bytes([h[4], h[5]]),
            data_len: 0,
        },
        ..FlpSummary::default()
    };
    if u32::from(s.header.channels) > limits.max_tracks {
        return Err(DecodeError::new(
            DecodeErrorKind::LimitExceeded,
            10,
            "The project declares more channels than allowed.",
        ));
    }
    p.stream(u64::from(hl - 6), |_| {})?;
    let off = p.offset();
    if p.take(4)? != MAGIC_DATA {
        return Err(malformed(off, "The FL Studio event data chunk is missing."));
    }
    let dl = u32::from_le_bytes(p.take(4)?.try_into().expect("4"));
    s.header.data_len = dl;
    let start = p.offset();
    let end = start + u64::from(dl);
    let mut pattern: Option<u16> = None;

    while p.offset() < end {
        let off = p.offset();
        let id = p.take(1)?[0];
        s.events += 1;
        if s.events > limits.max_records {
            return Err(DecodeError::new(
                DecodeErrorKind::LimitExceeded,
                off,
                "The project has more events than allowed.",
            ));
        }
        if s.events & 0x3ff == 0 {
            cancel.check(off)?;
        }
        *s.event_counts.entry(id).or_default() += 1;
        let fixed = match id {
            0..=63 => 1,
            64..=127 => 2,
            128..=191 => 4,
            _ => 0,
        };
        if fixed > 0 {
            if p.offset() + fixed > end {
                return Err(malformed(off, "An event value runs past the event data."));
            }
            let b = p.take(fixed as usize)?;
            let value = match fixed {
                1 => FlpValue::Byte(b[0]),
                2 => FlpValue::Word(u16::from_le_bytes([b[0], b[1]])),
                _ => FlpValue::Dword(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            };
            match (id, value) {
                (EV_PATTERN_NEW, FlpValue::Word(w)) => pattern = Some(w),
                (EV_TEMPO, FlpValue::Dword(d)) => s.tempo_milli_bpm = Some(d),
                _ => {}
            }
            v.event(off, id, value);
            continue;
        }
        // variable length
        let mut len: u64 = 0;
        let mut shift = 0u32;
        loop {
            if p.offset() >= end {
                return Err(malformed(off, "An event length runs past the event data."));
            }
            let b = p.take(1)?[0];
            len |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift > 28 {
                return Err(malformed(off, "An event length is longer than five bytes."));
            }
        }
        if p.offset() + len > end {
            return Err(malformed(off, "An event's data runs past the event data."));
        }
        if id == EV_PATTERN_NOTES && len.is_multiple_of(NOTE_RECORD as u64) {
            let records = len / NOTE_RECORD as u64;
            s.note_blobs += 1;
            s.note_records += records;
            if s.note_records > limits.max_records {
                return Err(DecodeError::new(
                    DecodeErrorKind::LimitExceeded,
                    off,
                    "The project has more note records than allowed.",
                ));
            }
            v.notes_blob(pattern, p.offset(), records);
            v.notes_begin(pattern, records);
            let mut crc = Crc32::new();
            for i in 0..records {
                if i & 0xffff == 0 {
                    cancel.check(p.offset())?;
                }
                let b: &[u8; NOTE_RECORD] = p.take(NOTE_RECORD)?.try_into().expect("24");
                crc.update(b);
                v.note(pattern, &FlpNote::from_bytes(b));
            }
            v.notes_end(pattern, crc.finish());
            continue;
        }
        if id == EV_PATTERN_NOTES {
            s.unrecognized_note_blobs += 1;
        }
        if len as usize <= limits.max_buffered_payload && len as usize <= p.capacity() {
            let data = p.take(len as usize)?;
            if id == EV_VERSION {
                let t = data.split(|&c| c == 0).next().unwrap_or(&[]);
                s.version = Some(t.iter().map(|&c| c as char).collect());
            }
            v.event(off, id, FlpValue::Data(data));
            if id == EV_PLAYLIST {
                if data.len().is_multiple_of(PLAYLIST_ITEM) {
                    for (k, c) in data.chunks_exact(PLAYLIST_ITEM).enumerate() {
                        let item = PlaylistItem::from_bytes(c.try_into().expect("32"));
                        v.playlist_item(s.playlist_items + k as u64, &item);
                    }
                    s.playlist_items += (data.len() / PLAYLIST_ITEM) as u64;
                } else {
                    s.unrecognized_playlist_blobs += 1;
                }
            }
        } else {
            if id == EV_PLAYLIST {
                s.unrecognized_playlist_blobs += 1;
            }
            let mut crc = Crc32::new();
            p.stream(len, |b| crc.update(b))?;
            v.large_data(off, id, len, crc.finish());
        }
    }
    let mut trailing = 0u64;
    while !p.at_end()? {
        let n = p.peek(p.capacity())?.len();
        p.take(n)?;
        trailing += n as u64;
    }
    s.trailing_bytes = trailing;
    Ok(s)
}

/// Builds a minimal `.flp` from (event id, payload) pairs for tests; variable
/// payloads get their varint length automatically.
pub fn write_events(ppq: u16, channels: u16, events: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut data = Vec::new();
    for (id, payload) in events {
        data.push(*id);
        if *id >= 192 {
            let mut n = payload.len();
            loop {
                let b = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 {
                    data.push(b);
                    break;
                }
                data.push(b | 0x80);
            }
        }
        data.extend_from_slice(payload);
    }
    let mut f = MAGIC_HEADER.to_vec();
    f.extend_from_slice(&6u32.to_le_bytes());
    f.extend_from_slice(&0i16.to_le_bytes());
    f.extend_from_slice(&channels.to_le_bytes());
    f.extend_from_slice(&ppq.to_le_bytes());
    f.extend_from_slice(MAGIC_DATA);
    f.extend_from_slice(&(data.len() as u32).to_le_bytes());
    f.extend_from_slice(&data);
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Collect {
        notes: Vec<(Option<u16>, FlpNote)>,
        events: Vec<(u8, String)>,
        crcs: Vec<u32>,
    }
    impl FlpVisitor for Collect {
        fn event(&mut self, _o: u64, id: u8, v: FlpValue<'_>) {
            self.events.push((id, format!("{v:?}")));
        }
        fn note(&mut self, p: Option<u16>, n: &FlpNote) {
            self.notes.push((p, *n));
        }
        fn notes_end(&mut self, _p: Option<u16>, c: u32) {
            self.crcs.push(c);
        }
    }

    fn note(position: u32, rack: u16, key: u16, length: u32, velocity: u8) -> FlpNote {
        FlpNote {
            position,
            rack_channel: rack,
            key,
            length,
            velocity,
            pan: 64,
            midi_channel: 128,
            ..FlpNote::default()
        }
    }

    #[test]
    fn pattern_notes_keep_their_pattern_rack_channel_and_every_field() {
        let a = [note(0, 1, 60, 96, 100), note(0, 1, 60, 96, 100)];
        let mut b = note(4_294_967_000, 12, 131, 1, 127);
        b.flags = 0x4000;
        b.fine_pitch = 120;
        b.mod_x = 3;
        let blob = |ns: &[FlpNote]| ns.iter().flat_map(|n| n.to_bytes()).collect::<Vec<u8>>();
        let f = write_events(
            960,
            17,
            &[
                (EV_VERSION, b"12.3.0.72\0".to_vec()),
                (EV_TEMPO, 320_000u32.to_le_bytes().to_vec()),
                (EV_PATTERN_NEW, 1u16.to_le_bytes().to_vec()),
                (EV_PATTERN_NOTES, blob(&a)),
                (EV_PATTERN_NEW, 25u16.to_le_bytes().to_vec()),
                (EV_PATTERN_NOTES, blob(&[b])),
                (17, vec![4]),
            ],
        );
        let mut c = Collect::default();
        let s = decode(&f[..], &DecodeLimits::default(), Cancel::default(), &mut c).unwrap();
        assert_eq!(s.header.ppq, 960);
        assert_eq!(s.header.channels, 17);
        assert_eq!(s.version.as_deref(), Some("12.3.0.72"));
        assert_eq!(s.tempo_milli_bpm, Some(320_000));
        assert_eq!((s.note_blobs, s.note_records, s.events), (2, 3, 7));
        assert_eq!(c.notes, vec![(Some(1), a[0]), (Some(1), a[1]), (Some(25), b)]);
        assert_eq!(c.crcs[1], Crc32::of(&b.to_bytes()));
        assert_eq!(FlpNote::from_bytes(&b.to_bytes()), b);
        assert_eq!(s.trailing_bytes, 0);
        assert!(c.events.iter().any(|e| e.0 == 17));
    }

    #[test]
    fn playlist_items_decode_every_field_and_odd_sizes_are_reported() {
        let a = PlaylistItem {
            position: 322_560,
            pattern_base: 20_480,
            item_index: 20_484,
            length: 5_760,
            track_rvidx: 195,
            unknown1: 120,
            flags: 64,
            unknown2: 0x8080_8080,
            start_offset: 1_920,
            end_offset: 7_680,
            ..PlaylistItem::default()
        };
        let b = PlaylistItem { start_offset: -1, end_offset: -1, item_index: 7, ..a };
        assert_eq!((a.pattern(), b.pattern()), (Some(4), None));
        let blob: Vec<u8> = [a, b].iter().flat_map(|i| i.to_bytes()).collect();
        #[derive(Default)]
        struct P(Vec<(u64, PlaylistItem)>);
        impl FlpVisitor for P {
            fn playlist_item(&mut self, i: u64, it: &PlaylistItem) {
                self.0.push((i, *it));
            }
        }
        let f = write_events(960, 1, &[(EV_PLAYLIST, blob), (EV_PLAYLIST, vec![0; 33])]);
        let mut p = P::default();
        let s = decode(&f[..], &DecodeLimits::default(), Cancel::default(), &mut p).unwrap();
        assert_eq!(p.0, vec![(0, a), (1, b)]);
        assert_eq!((s.playlist_items, s.unrecognized_playlist_blobs), (2, 1));
    }

    #[test]
    fn note_blobs_of_unexpected_size_are_reported_not_guessed() {
        let f = write_events(96, 1, &[(EV_PATTERN_NOTES, vec![0u8; 25])]);
        let mut c = Collect::default();
        let s = decode(&f[..], &DecodeLimits::default(), Cancel::default(), &mut c).unwrap();
        assert_eq!((s.note_records, s.unrecognized_note_blobs), (0, 1));
        assert_eq!(c.events[0].0, EV_PATTERN_NOTES);
    }

    #[test]
    fn hostile_lengths_and_truncation_fail_cleanly() {
        let good = write_events(
            96,
            2,
            &[(EV_PATTERN_NEW, vec![1, 0]), (EV_PATTERN_NOTES, note(1, 0, 1, 1, 1).to_bytes().to_vec())],
        );
        let lim = DecodeLimits::default();
        for cut in 0..good.len() {
            assert!(decode(&good[..cut], &lim, Cancel::default(), &mut Collect::default()).is_err(), "cut {cut}");
        }
        // data length larger than the file / an over-long varint / a value past the data
        let mut x = good.clone();
        x[18..22].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&x[..], &lim, Cancel::default(), &mut Collect::default()).is_err());
        let x = write_events(96, 1, &[]);
        let mut y = x.clone();
        y.extend_from_slice(&[200, 0xff, 0xff, 0xff, 0xff, 0x7f]);
        let dl = (y.len() - x.len()) as u32;
        y[18..22].copy_from_slice(&dl.to_le_bytes());
        assert_eq!(
            decode(&y[..], &lim, Cancel::default(), &mut Collect::default()).unwrap_err().kind,
            DecodeErrorKind::Malformed
        );
        let mut z = x.clone();
        z.extend_from_slice(&[130, 1, 2]); // a dword with two bytes
        z[18..22].copy_from_slice(&3u32.to_le_bytes());
        assert!(decode(&z[..], &lim, Cancel::default(), &mut Collect::default()).is_err());
        // trailing bytes are counted
        let mut t = good.clone();
        t.extend_from_slice(b"tail");
        let s = decode(&t[..], &lim, Cancel::default(), &mut Collect::default()).unwrap();
        assert_eq!(s.trailing_bytes, 4);
        // not an FLP
        assert_eq!(
            decode(&b"MThd"[..], &lim, Cancel::default(), &mut Collect::default()).unwrap_err().kind,
            DecodeErrorKind::NotThisFormat
        );
    }
}
