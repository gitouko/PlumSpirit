//! Domino `.dms` decoder (V11-FMT-02): magic, bounded streaming zlib, then the
//! nested `[u16 id][u32 length]` chunk tree, all little-endian.
//!
//! ```text
//! file   = "PortalSequenceData" u32:inflated_length zlib-stream
//! stream = chunk*                       (root)
//! chunk  = u16:id u32:length payload[length]
//! root 1003   = Track container         (chunks: properties 1000..1022, events 2001..2019)
//! track 2001  = Note container          (fields 1001 u32 position, 2001 u8 key,
//!                                         2002 u8 velocity, 2003 u32 gate)
//! track 2002..2019 = other event containers (fields passed through raw)
//! ```
//!
//! The same numeric id means different things in different parents (2001 is a Note container inside a Track and the key
//! field inside a Note), so the walker is context-sensitive and only descends where the structure is established. Field
//! meanings beyond the note fields and PPQ are recorded, unverified, in `docs/v1_1/FORMAT_EVIDENCE.md`; this module
//! does not interpret them.
//!
//! Memory: the inflated stream is never held whole. One root/track property is buffered at a time (bounded by
//! [`DecodeLimits::max_buffered_payload`]) and one event container (bounded by [`DecodeLimits::max_event_container`]).

use super::inflate::ZlibReader;
use super::{Cancel, DecodeError, DecodeErrorKind, DecodeLimits, Pull};
use crate::codec::Crc32;
use std::collections::BTreeMap;
use std::io::Read;

/// The 18 leading bytes of every Domino project.
pub const MAGIC: &[u8] = b"PortalSequenceData";
/// Root: song PPQ (u16).
pub const ROOT_PPQ: u16 = 1002;
/// Root: Track container.
pub const ROOT_TRACK: u16 = 1003;
/// Track: first and last event-container ids (2001 = Note).
pub const EVENT_FIRST: u16 = 2001;
pub const EVENT_LAST: u16 = 2019;
/// Track: Note container.
pub const EVENT_NOTE: u16 = 2001;
/// Note fields.
pub const NOTE_POSITION: u16 = 1001;
pub const NOTE_KEY: u16 = 2001;
pub const NOTE_VELOCITY: u16 = 2002;
pub const NOTE_GATE: u16 = 2003;

/// One decoded Domino note, in source ticks (song PPQ), before any Track
/// correction (tick / gate adjust, transpose), which stays track metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmsNote {
    pub position: u32,
    pub key: u8,
    pub velocity: u8,
    pub gate: u32,
}

impl DmsNote {
    /// The canonical 10-byte form used for digests (position, key, velocity,
    /// gate; little-endian), shared with `tools/v11_fixture_probe.py`.
    pub fn digest_bytes(&self) -> [u8; 10] {
        let mut b = [0u8; 10];
        b[..4].copy_from_slice(&self.position.to_le_bytes());
        b[4] = self.key;
        b[5] = self.velocity;
        b[6..].copy_from_slice(&self.gate.to_le_bytes());
        b
    }
}

/// A raw field of an event container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field<'a> {
    pub id: u16,
    pub data: &'a [u8],
}

/// Receives the records of a `.dms` file in file order. Every method has an
/// empty default so a visitor implements only what it uses.
pub trait DmsVisitor {
    /// A root chunk other than a Track (song name, PPQ, settings…).
    fn root_chunk(&mut self, _id: u16, _data: &[u8]) {}
    /// A chunk too large to buffer: its length and CRC-32 are reported.
    fn oversize_chunk(&mut self, _track: Option<u32>, _id: u16, _len: u64, _crc32: u32) {}
    fn track_begin(&mut self, _track: u32) {}
    /// A Track child that is not an event container (name, channel, …).
    fn track_chunk(&mut self, _track: u32, _id: u16, _data: &[u8]) {}
    /// A Note container with exactly the four note fields and key / velocity in MIDI range.
    fn note(&mut self, _track: u32, _note: DmsNote) {}
    /// Any other event container (and a Note container whose layout differs), with its fields in file order.
    fn event(&mut self, _track: u32, _kind: u16, _fields: &[Field<'_>]) {}
    fn track_end(&mut self, _track: u32) {}
}

/// What a decode saw. Counts are exact; nothing is sampled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DmsSummary {
    pub declared_inflated: u32,
    pub inflated: u64,
    /// Bytes of the zlib stream (header, blocks, Adler-32).
    pub compressed: u64,
    /// Bytes after the zlib stream; a well-formed file has none.
    pub trailing_bytes: u64,
    pub ppq: Option<u16>,
    pub tracks: u32,
    pub notes: u64,
    /// Note containers whose positions go backwards within their Track.
    pub nonmonotonic_notes: u64,
    /// Note containers passed to `event` because their layout or range differs.
    pub note_layout_mismatches: u64,
    pub root_counts: BTreeMap<u16, u64>,
    pub track_counts: BTreeMap<u16, u64>,
    /// (event kind, field id) occurrences inside event containers.
    pub event_field_counts: BTreeMap<(u16, u16), u64>,
}

fn malformed(off: u64, msg: &str) -> DecodeError {
    let mut e = DecodeError::new(DecodeErrorKind::Malformed, off, msg);
    e.in_inflated = true;
    e
}

fn header(b: &[u8]) -> (u16, u32) {
    (u16::from_le_bytes([b[0], b[1]]), u32::from_le_bytes([b[2], b[3], b[4], b[5]]))
}

/// Decodes a whole `.dms` file from `file` (positioned at its first byte),
/// calling `v` for every record. The source is only read.
pub fn decode<R: Read, V: DmsVisitor>(
    mut file: R, limits: &DecodeLimits, cancel: Cancel<'_>, v: &mut V,
) -> Result<DmsSummary, DecodeError> {
    let mut head = [0u8; 22];
    file.read_exact(&mut head).map_err(|e| {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            DecodeError::new(DecodeErrorKind::NotThisFormat, 0, "The file is too short to be a Domino project.")
        } else {
            DecodeError::from_io(e, 0)
        }
    })?;
    if &head[..18] != MAGIC {
        return Err(DecodeError::new(
            DecodeErrorKind::NotThisFormat,
            0,
            "The file does not start with the Domino signature.",
        ));
    }
    let declared = u32::from_le_bytes([head[18], head[19], head[20], head[21]]);
    if u64::from(declared) > limits.max_inflated_bytes {
        return Err(DecodeError::new(
            DecodeErrorKind::LimitExceeded,
            18,
            format!(
                "The project declares {declared} bytes of data, more than the allowed {}.",
                limits.max_inflated_bytes
            ),
        ));
    }
    let z = ZlibReader::new(file, u64::from(declared)).map_err(|e| DecodeError::from_io(e, 22))?;
    let mut s = DmsSummary { declared_inflated: declared, ..DmsSummary::default() };
    let cap = (1usize << 20).max(limits.max_event_container + 6);
    let mut p = Pull::new(z, cap);
    let mut fields: Vec<(u16, usize, usize)> = Vec::new();
    let mut records: u64 = 0;
    let end = u64::from(declared);

    while !p.at_end().map_err(inflated_err)? {
        let off = p.offset();
        let (id, len) = header(p.take(6).map_err(inflated_err)?);
        let len64 = u64::from(len);
        if off + 6 + len64 > end {
            return Err(malformed(off, "A root chunk runs past the end of the data."));
        }
        records += 1;
        *s.root_counts.entry(id).or_default() += 1;
        if id == ROOT_TRACK {
            if s.tracks >= limits.max_tracks {
                return Err(DecodeError::new(
                    DecodeErrorKind::LimitExceeded,
                    off,
                    "The project has more tracks than allowed.",
                ));
            }
            let t = s.tracks;
            s.tracks += 1;
            v.track_begin(t);
            let tend = off + 6 + len64;
            let mut last_pos: Option<u32> = None;
            while p.offset() < tend {
                let coff = p.offset();
                if tend - coff < 6 {
                    return Err(malformed(coff, "A track ends inside a chunk header."));
                }
                let (cid, clen) = header(p.take(6).map_err(inflated_err)?);
                let clen64 = u64::from(clen);
                if coff + 6 + clen64 > tend {
                    return Err(malformed(coff, "A track chunk runs past the end of its track."));
                }
                records += 1;
                if records > limits.max_records {
                    return Err(DecodeError::new(
                        DecodeErrorKind::LimitExceeded,
                        coff,
                        "The project has more records than allowed.",
                    ));
                }
                if records & 0xfff == 0 {
                    cancel.check(coff)?;
                }
                *s.track_counts.entry(cid).or_default() += 1;
                if (EVENT_FIRST..=EVENT_LAST).contains(&cid) {
                    let n = clen as usize;
                    if n > limits.max_event_container {
                        return Err(DecodeError {
                            kind: DecodeErrorKind::LimitExceeded,
                            offset: coff,
                            in_inflated: true,
                            message: "An event container is larger than allowed.".into(),
                        });
                    }
                    let data = p.take(n).map_err(inflated_err)?;
                    // fields: (id, start, len) into data
                    fields.clear();
                    let mut q = 0usize;
                    while q < n {
                        if n - q < 6 {
                            return Err(malformed(coff + 6 + q as u64, "An event ends inside a field header."));
                        }
                        let (fid, flen) = header(&data[q..q + 6]);
                        let flen = flen as usize;
                        if flen > n - q - 6 {
                            return Err(malformed(coff + 6 + q as u64, "An event field runs past its event."));
                        }
                        fields.push((fid, q + 6, flen));
                        q += 6 + flen;
                    }
                    for &(fid, _, _) in &fields {
                        *s.event_field_counts.entry((cid, fid)).or_default() += 1;
                    }
                    let note = if cid == EVENT_NOTE { as_note(data, &fields) } else { None };
                    match note {
                        Some(note) => {
                            s.notes += 1;
                            if last_pos.is_some_and(|l| note.position < l) {
                                s.nonmonotonic_notes += 1;
                            }
                            last_pos = Some(note.position);
                            v.note(t, note);
                        }
                        None => {
                            if cid == EVENT_NOTE {
                                s.note_layout_mismatches += 1;
                            }
                            let fs: Vec<Field<'_>> =
                                fields.iter().map(|&(id, a, l)| Field { id, data: &data[a..a + l] }).collect();
                            v.event(t, cid, &fs);
                        }
                    }
                } else if (clen as usize) <= limits.max_buffered_payload && (clen as usize) <= p.capacity() {
                    let data = p.take(clen as usize).map_err(inflated_err)?;
                    v.track_chunk(t, cid, data);
                } else {
                    let mut crc = Crc32::new();
                    p.stream(clen64, |b| crc.update(b)).map_err(inflated_err)?;
                    v.oversize_chunk(Some(t), cid, clen64, crc.finish());
                }
            }
            v.track_end(t);
        } else if (len as usize) <= limits.max_buffered_payload && (len as usize) <= p.capacity() {
            let data = p.take(len as usize).map_err(inflated_err)?;
            if id == ROOT_PPQ && data.len() == 2 {
                s.ppq = Some(u16::from_le_bytes([data[0], data[1]]));
            }
            v.root_chunk(id, data);
        } else {
            let mut crc = Crc32::new();
            p.stream(len64, |b| crc.update(b)).map_err(inflated_err)?;
            v.oversize_chunk(None, id, len64, crc.finish());
        }
    }
    s.inflated = p.offset();
    let z = p.into_inner();
    if !z.finished() || s.inflated != end {
        return Err(malformed(s.inflated, "The decompressed data is shorter than the size the file declares."));
    }
    s.compressed = z.consumed();
    let (mut rest_src, rest) = z.into_parts();
    let mut trailing = rest.len() as u64;
    let mut sink = [0u8; 8192];
    loop {
        match rest_src.read(&mut sink) {
            Ok(0) => break,
            Ok(n) => trailing += n as u64,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(DecodeError::from_io(e, 22 + s.compressed + trailing)),
        }
    }
    s.trailing_bytes = trailing;
    Ok(s)
}

fn inflated_err(mut e: DecodeError) -> DecodeError {
    e.in_inflated = true;
    e
}

fn as_note(data: &[u8], fields: &[(u16, usize, usize)]) -> Option<DmsNote> {
    if fields.len() != 4 {
        return None;
    }
    let (mut pos, mut key, mut vel, mut gate) = (None, None, None, None);
    for &(id, a, l) in fields {
        let d = &data[a..a + l];
        match (id, l) {
            (NOTE_POSITION, 4) if pos.is_none() => pos = Some(u32::from_le_bytes(d.try_into().ok()?)),
            (NOTE_KEY, 1) if key.is_none() => key = Some(d[0]),
            (NOTE_VELOCITY, 1) if vel.is_none() => vel = Some(d[0]),
            (NOTE_GATE, 4) if gate.is_none() => gate = Some(u32::from_le_bytes(d.try_into().ok()?)),
            _ => return None,
        }
    }
    let note = DmsNote { position: pos?, key: key?, velocity: vel?, gate: gate? };
    (note.key <= 127 && note.velocity <= 127).then_some(note)
}

/// Writes a minimal `.dms` (for tests and for the synthetic fixtures in `docs/v1_1/FORMAT_EVIDENCE.md`): root PPQ plus
/// one Track per entry with a name and the given notes, compressed with the engine's zlib encoder.
pub fn write_minimal(ppq: u16, tracks: &[(&str, &[DmsNote])]) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, id: u16, payload: &[u8]) {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
    }
    let mut body = Vec::new();
    chunk(&mut body, ROOT_PPQ, &ppq.to_le_bytes());
    for (name, notes) in tracks {
        let mut t = Vec::new();
        chunk(&mut t, 1002, name.as_bytes());
        for n in *notes {
            let mut e = Vec::new();
            chunk(&mut e, NOTE_POSITION, &n.position.to_le_bytes());
            chunk(&mut e, NOTE_KEY, &[n.key]);
            chunk(&mut e, NOTE_VELOCITY, &[n.velocity]);
            chunk(&mut e, NOTE_GATE, &n.gate.to_le_bytes());
            chunk(&mut t, EVENT_NOTE, &e);
        }
        chunk(&mut body, ROOT_TRACK, &t);
    }
    let mut f = MAGIC.to_vec();
    f.extend_from_slice(&(body.len() as u32).to_le_bytes());
    f.extend_from_slice(&crate::codec::zlib_compress(&body));
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    type OwnedFields = Vec<(u16, Vec<u8>)>;

    #[derive(Default)]
    struct Collect {
        notes: Vec<(u32, DmsNote)>,
        events: Vec<(u32, u16, OwnedFields)>,
        names: Vec<(u32, Vec<u8>)>,
        ends: u32,
    }
    impl DmsVisitor for Collect {
        fn note(&mut self, t: u32, n: DmsNote) {
            self.notes.push((t, n));
        }
        fn event(&mut self, t: u32, k: u16, f: &[Field<'_>]) {
            self.events.push((t, k, f.iter().map(|x| (x.id, x.data.to_vec())).collect()));
        }
        fn track_chunk(&mut self, t: u32, id: u16, d: &[u8]) {
            if id == 1002 {
                self.names.push((t, d.to_vec()));
            }
        }
        fn track_end(&mut self, _t: u32) {
            self.ends += 1;
        }
    }

    fn n(position: u32, key: u8, velocity: u8, gate: u32) -> DmsNote {
        DmsNote { position, key, velocity, gate }
    }

    #[test]
    fn a_synthetic_project_decodes_to_exactly_its_notes_in_order() {
        let a = [n(0, 60, 100, 48), n(0, 60, 100, 48), n(48, 127, 1, 0)];
        let b = [n(4_000_000_000, 0, 127, 192)];
        let f = write_minimal(192, &[("Conductor", &[]), ("Lead", &a), ("Bass", &b)]);
        let mut c = Collect::default();
        let s = decode(&f[..], &DecodeLimits::default(), Cancel::default(), &mut c).unwrap();
        assert_eq!(s.ppq, Some(192));
        assert_eq!(s.tracks, 3);
        assert_eq!(s.notes, 4);
        assert_eq!(c.ends, 3);
        assert_eq!(c.notes, vec![(1, a[0]), (1, a[1]), (1, a[2]), (2, b[0])]);
        assert_eq!(c.names[1], (1, b"Lead".to_vec()));
        assert_eq!(s.trailing_bytes, 0);
        assert_eq!(s.inflated, u64::from(s.declared_inflated));
        assert_eq!(s.compressed as usize, f.len() - 22);
    }

    #[test]
    fn note_containers_with_other_layouts_are_passed_on_not_dropped() {
        // key 200 (out of MIDI range) and an extra field: both become events.
        let mut f = write_minimal(96, &[("T", &[n(10, 200, 5, 1)])]);
        let mut c = Collect::default();
        let s = decode(&f[..], &DecodeLimits::default(), Cancel::default(), &mut c).unwrap();
        assert_eq!((s.notes, s.note_layout_mismatches), (0, 1));
        assert_eq!(c.events.len(), 1);
        assert_eq!(c.events[0].1, EVENT_NOTE);
        assert_eq!(c.events[0].2[1], (NOTE_KEY, vec![200]));
        // trailing junk after the zlib stream is counted, not ignored
        f.extend_from_slice(b"xyz");
        let s = decode(&f[..], &DecodeLimits::default(), Cancel::default(), &mut Collect::default()).unwrap();
        assert_eq!(s.trailing_bytes, 3);
    }

    #[test]
    fn hostile_lengths_sizes_and_truncation_fail_cleanly() {
        let good = write_minimal(192, &[("A", &[n(1, 2, 3, 4)])]);
        let lim = DecodeLimits::default();
        // wrong magic
        let mut x = good.clone();
        x[0] = b'Q';
        assert_eq!(
            decode(&x[..], &lim, Cancel::default(), &mut Collect::default()).unwrap_err().kind,
            DecodeErrorKind::NotThisFormat
        );
        // declared size above the limit is refused before inflating
        let small = DecodeLimits { max_inflated_bytes: 10, ..DecodeLimits::default() };
        assert_eq!(
            decode(&good[..], &small, Cancel::default(), &mut Collect::default()).unwrap_err().kind,
            DecodeErrorKind::LimitExceeded
        );
        // declared size smaller / larger than the real data
        for delta in [-1i64, 1] {
            let mut x = good.clone();
            let d = u32::from_le_bytes(x[18..22].try_into().unwrap()) as i64 + delta;
            x[18..22].copy_from_slice(&(d as u32).to_le_bytes());
            assert!(decode(&x[..], &lim, Cancel::default(), &mut Collect::default()).is_err());
        }
        // every truncation is an error
        for cut in 0..good.len() {
            assert!(decode(&good[..cut], &lim, Cancel::default(), &mut Collect::default()).is_err());
        }
        // a chunk length pointing past its parent
        let body = [3u8, 0x07, 0xff, 0xff, 0, 0];
        let mut f = MAGIC.to_vec();
        f.extend_from_slice(&(body.len() as u32).to_le_bytes());
        f.extend_from_slice(&crate::codec::zlib_compress(&body));
        assert_eq!(
            decode(&f[..], &lim, Cancel::default(), &mut Collect::default()).unwrap_err().kind,
            DecodeErrorKind::Malformed
        );
        // a canceled decode stops
        let many: Vec<DmsNote> = (0..10_000).map(|i| n(i, 1, 1, 1)).collect();
        let f = write_minimal(192, &[("A", &many)]);
        let flag = std::sync::atomic::AtomicBool::new(true);
        assert_eq!(
            decode(&f[..], &lim, Cancel(Some(&flag)), &mut Collect::default()).unwrap_err().kind,
            DecodeErrorKind::Cancelled
        );
    }
}
