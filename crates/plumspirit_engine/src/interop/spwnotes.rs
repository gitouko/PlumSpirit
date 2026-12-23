//! v1.4 parity S44 (P14-INTEROP): the "Spiderweb Notes" finished-music format, version 1 (`SPIDERWEB-NOTES-FORMAT.md`
//! of Spiderweb 1.8.3, MIT © 2026 Kanade Tachibana; the format is free to read and write). The tag `SPWNOTES` and the
//! Windows clipboard format name `Spiderweb Notes` are protocol identifiers kept exactly for interoperability.
//!
//! [`read`] follows the format's "Damaged data" table: bounded varints (≤ 10 bytes, ≤ 64 bits), blocks skipped by size
//! when unknown, records cut off stop their block, a Zipped block is inflated only up to its stated size and a caller's
//! byte limit, a note limit is enforced before anything is kept, and every refusal or repair becomes a warning or the
//! `damaged` sentence. [`write`] makes version 1 bytes (columns for same-tick stacked keys).

use crate::codec::{zlib_compress, zlib_decompress};

pub const TAG: &[u8; 8] = b"SPWNOTES";
/// The Windows clipboard format name (`RegisterClipboardFormatW`).
pub const CLIPBOARD_FORMAT: &str = "Spiderweb Notes";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpwTrack {
    pub channel: u8,
    pub port: u8,
    pub name: Option<String>,
    pub color: Option<[u8; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SpwNote {
    pub tick: u64,
    pub len: u64,
    pub key: u8,
    pub vel: u8,
    pub track: u32,
    pub group: u64,
    /// `None` = the track's channel.
    pub channel: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpwEvent {
    pub tick: u64,
    pub track: u32,
    /// Status and one or two data bytes (`len` of them used).
    pub bytes: [u8; 3],
    pub len: u8,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpwNotes {
    pub ppq: u32,
    pub declared_notes: u64,
    pub bar_offset: u64,
    pub length: u64,
    pub tracks: Vec<SpwTrack>,
    pub channel_colors: Option<[[u8; 3]; 16]>,
    pub notes: Vec<SpwNote>,
    pub tempos: Vec<(u64, u32)>,
    pub time_sigs: Vec<(u64, u8, u8)>,
    pub key_sigs: Vec<(u64, i8, bool)>,
    pub events: Vec<SpwEvent>,
    pub warnings: Vec<String>,
    /// Set when reading stopped early ("damaged"): what was read is kept.
    pub damaged: Option<String>,
}

/// Limits of one read.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_notes: u64,
    /// Largest unzipped size of one Zipped block (bytes).
    pub max_unzipped: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_notes: 500_000_000, max_unzipped: 1 << 30 }
    }
}

struct Cur<'a> {
    b: &'a [u8],
    i: usize,
}

impl Cur<'_> {
    fn done(&self) -> bool {
        self.i >= self.b.len()
    }
    fn byte(&mut self) -> Option<u8> {
        let v = *self.b.get(self.i)?;
        self.i += 1;
        Some(v)
    }
    /// LEB128, at most 10 bytes and 64 bits.
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for k in 0..10 {
            let c = self.byte()?;
            let part = u64::from(c & 0x7F);
            if k == 9 && part > 1 {
                return None;
            }
            v |= part << (7 * k);
            if c & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    fn bytes(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.i.checked_add(n)?;
        let s = self.b.get(self.i..end)?;
        self.i = end;
        Some(s)
    }
    fn text(&mut self) -> Option<Option<String>> {
        let n = usize::try_from(self.varint()?).ok()?;
        let raw = self.bytes(n)?;
        Some(String::from_utf8(raw.to_vec()).ok())
    }
}

/// Reads Spiderweb Notes bytes (a clipboard block may be longer than the data: reading stops at the End block).
pub fn read(data: &[u8], limits: Limits) -> Result<SpwNotes, String> {
    if data.len() < 9 || &data[..8] != TAG {
        return Err("This is not Spiderweb Notes data (no SPWNOTES tag).".into());
    }
    if data[8] != 1 {
        return Err(format!("Spiderweb Notes version {} cannot be read (only version 1).", data[8]));
    }
    let mut out = SpwNotes::default();
    let mut st = State::default();
    let mut c = Cur { b: data, i: 9 };
    match blocks(&mut c, &mut out, &mut st, limits, false) {
        Ok(true) => {}
        Ok(false) => {
            out.damaged.get_or_insert("The data ends without its End block.".into());
        }
        Err(e) => {
            out.damaged.get_or_insert(e);
        }
    }
    if !st.info {
        return Err(out
            .damaged
            .unwrap_or_else(|| "Spiderweb Notes data without its Info block cannot be read.".into()));
    }
    Ok(out)
}

#[derive(Default)]
struct State {
    info: bool,
    /// Notes read (columns count each note).
    count: u64,
}

/// Reads blocks until End (`Ok(true)`), the data's end (`Ok(false)`) or damage (`Err`).
fn blocks(c: &mut Cur<'_>, out: &mut SpwNotes, st: &mut State, limits: Limits, zipped: bool) -> Result<bool, String> {
    loop {
        if c.done() {
            return Ok(false);
        }
        let ty = c.varint().ok_or("A block type is damaged.")?;
        if ty == 0 {
            return Ok(true);
        }
        let size = c.varint().and_then(|s| usize::try_from(s).ok()).ok_or("A block size is damaged.")?;
        let body = c.bytes(size).ok_or("A block runs past the end of the data.")?;
        let mut b = Cur { b: body, i: 0 };
        if ty != 1 && !st.info {
            return Err("The Info block does not come first.".into());
        }
        match ty {
            1 => {
                if st.info || zipped {
                    out.warnings.push("A second Info block was ignored.".into());
                    continue;
                }
                let ppq = b.varint().ok_or("Info is damaged.")?;
                let n = b.varint().ok_or("Info is damaged.")?;
                let bar = b.varint().ok_or("Info is damaged.")?;
                let len = b.varint().unwrap_or(0);
                if ppq == 0 || ppq > u64::from(u32::MAX) {
                    return Err("Info has no usable PPQ.".into());
                }
                if n > limits.max_notes {
                    return Err(format!("The data holds {n} notes, more than the limit of {}.", limits.max_notes));
                }
                (out.ppq, out.declared_notes, out.bar_offset, out.length) = (ppq as u32, n, bar, len);
                st.info = true;
            }
            2 => {
                let n = b.varint().ok_or("Tracks is damaged.")?;
                out.tracks.clear();
                for _ in 0..n {
                    let Some(ch) = b.byte() else {
                        out.warnings.push("The Tracks block ends before its count.".into());
                        break;
                    };
                    if ch > 15 {
                        return Err("A track channel is above 15.".into());
                    }
                    out.tracks.push(SpwTrack { channel: ch, ..SpwTrack::default() });
                }
            }
            3 => notes(&mut b, out, st, limits)?,
            4 => {
                let n = b.varint().unwrap_or(0);
                for _ in 0..n {
                    let (Some(t), Some(rgb)) = (b.varint(), b.bytes(3)) else {
                        out.warnings.push("Track colors end before their count.".into());
                        break;
                    };
                    if let Some(tr) = usize::try_from(t).ok().and_then(|t| out.tracks.get_mut(t)) {
                        tr.color = Some([rgb[0], rgb[1], rgb[2]]);
                    }
                }
            }
            5 => {
                if zipped {
                    return Err("A Zipped block inside a Zipped block.".into());
                }
                let size = b.varint().and_then(|s| usize::try_from(s).ok()).ok_or("A Zipped block is damaged.")?;
                if size > limits.max_unzipped {
                    return Err(format!("A Zipped block unzips to {size} bytes, more than the limit."));
                }
                let raw = zlib_decompress(&body[b.i..], size)
                    .filter(|d| d.len() == size)
                    .ok_or("A Zipped block does not unzip to its size.")?;
                let mut z = Cur { b: &raw, i: 0 };
                blocks(&mut z, out, st, limits, true)?;
            }
            6 => {
                let n = b.varint().unwrap_or(0);
                for _ in 0..n {
                    let (Some(t), Some(name)) = (b.varint(), b.text()) else {
                        out.warnings.push("Track names end before their count.".into());
                        break;
                    };
                    if let (Some(tr), Some(name)) = (usize::try_from(t).ok().and_then(|t| out.tracks.get_mut(t)), name)
                    {
                        tr.name = Some(name);
                    }
                }
            }
            7 => {
                if let Some(raw) = b.bytes(48) {
                    let mut cc = [[0u8; 3]; 16];
                    for (k, c3) in cc.iter_mut().enumerate() {
                        c3.copy_from_slice(&raw[k * 3..k * 3 + 3]);
                    }
                    out.channel_colors = Some(cc);
                }
            }
            8 => {
                let n = b.varint().unwrap_or(0);
                for t in 0..n {
                    let Some(p) = b.byte() else {
                        out.warnings.push("Track ports end before their count.".into());
                        break;
                    };
                    if let Some(tr) = usize::try_from(t).ok().and_then(|t| out.tracks.get_mut(t)) {
                        tr.port = p;
                    }
                }
            }
            16 | 17 | 19 | 20 => timed(ty, &mut b, out),
            // Unknown and reserved types: skipped by their size.
            _ => {}
        }
    }
}

fn notes(b: &mut Cur<'_>, out: &mut SpwNotes, st: &mut State, limits: Limits) -> Result<(), String> {
    let (mut t, mut len, mut vel, mut track, mut group, mut ch) = (0u64, 0u64, 0u8, 0u64, 0u64, 255u8);
    let mut warned_track = false;
    while !b.done() {
        let start = b.i;
        let rec = (|| -> Option<(u64, u8, u64)> {
            let head = b.varint()?;
            let (gap, flags) = (head >> 6, (head & 63) as u8);
            let key = b.byte()?;
            let count = if flags & 16 != 0 { b.varint()?.saturating_add(1) } else { 1 };
            if flags & 1 != 0 {
                len = b.varint()?;
            }
            if flags & 2 != 0 {
                vel = b.byte()?;
            }
            if flags & 4 != 0 {
                track = b.varint()?;
            }
            if flags & 8 != 0 {
                group = b.varint()?;
            }
            if flags & 32 != 0 {
                ch = b.byte()?;
            }
            t = t.checked_add(gap)?;
            Some((count, key, gap))
        })();
        let Some((count, key, _)) = rec else {
            b.i = start;
            out.warnings.push("A note record is cut off; its block stops there.".into());
            return Ok(());
        };
        if ch != 255 && ch > 15 {
            return Err("A note's channel is above 15.".into());
        }
        if u64::from(key) + count > 256 {
            return Err("A column of notes runs past key 255.".into());
        }
        st.count = st.count.saturating_add(count);
        if st.count > limits.max_notes {
            return Err(format!("More notes than the limit of {}.", limits.max_notes));
        }
        if len == 0 {
            continue;
        }
        let track32 = match u32::try_from(track) {
            Ok(v) if (v as usize) < out.tracks.len() => v,
            _ => {
                if !warned_track {
                    out.warnings.push("A note names a track that is not listed; channel 1 is used.".into());
                    warned_track = true;
                }
                u32::try_from(track).unwrap_or(u32::MAX)
            }
        };
        let channel =
            if ch == 255 { if (track32 as usize) < out.tracks.len() { None } else { Some(0) } } else { Some(ch) };
        for k in 0..count as u8 {
            out.notes.push(SpwNote {
                tick: t,
                len,
                key: key + k,
                vel: vel.clamp(1, 127),
                track: track32,
                group,
                channel,
            });
        }
    }
    Ok(())
}

fn timed(ty: u64, b: &mut Cur<'_>, out: &mut SpwNotes) {
    let mut t = 0u64;
    while !b.done() {
        let start = b.i;
        let ok = (|| -> Option<bool> {
            t = t.checked_add(b.varint()?)?;
            match ty {
                16 => {
                    let us = b.varint()?;
                    if us >= 1 && us <= u64::from(u32::MAX) {
                        out.tempos.push((t, us as u32));
                    }
                }
                17 => {
                    let track = u32::try_from(b.varint()?).ok()?;
                    let st = b.byte()?;
                    if !(0xA0..=0xEF).contains(&st) {
                        return Some(false);
                    }
                    let n = if (0xC0..=0xDF).contains(&st) { 1 } else { 2 };
                    let d = b.bytes(n)?;
                    if d.iter().any(|&x| x > 127) {
                        return Some(false);
                    }
                    let mut bytes = [st, d[0], 0];
                    if n == 2 {
                        bytes[2] = d[1];
                    }
                    out.events.push(SpwEvent { tick: t, track, bytes, len: n as u8 + 1 });
                }
                19 => {
                    let (top, bottom) = (b.byte()?, b.byte()?);
                    if top >= 1 && bottom.is_power_of_two() {
                        out.time_sigs.push((t, top, bottom));
                    }
                }
                _ => {
                    let (sh, minor) = (b.byte()? as i8, b.byte()?);
                    if (-7..=7).contains(&sh) && minor <= 1 {
                        out.key_sigs.push((t, sh, minor == 1));
                    }
                }
            }
            Some(true)
        })();
        match ok {
            Some(true) => {}
            Some(false) => {
                out.warnings.push("An event block is damaged; it stops there.".into());
                return;
            }
            None => {
                b.i = start;
                out.warnings.push("A record is cut off; its block stops there.".into());
                return;
            }
        }
    }
}

fn put_varint(v: &mut Vec<u8>, mut x: u64) {
    loop {
        let b = (x & 0x7F) as u8;
        x >>= 7;
        if x == 0 {
            v.push(b);
            return;
        }
        v.push(b | 0x80);
    }
}

fn block(out: &mut Vec<u8>, ty: u64, body: &[u8]) {
    put_varint(out, ty);
    put_varint(out, body.len() as u64);
    out.extend_from_slice(body);
}

/// Writes version 1 bytes: Info, Tracks, Track ports / names / colors when needed, Channel colors when known, Tempo,
/// signatures, Notes (sorted by tick, columns for consecutive keys sharing everything), Events, End. Notes blocks
/// larger than 4 KiB are zipped when that makes them smaller.
pub fn write(d: &SpwNotes) -> Vec<u8> {
    let mut out = TAG.to_vec();
    out.push(1);
    let mut b = Vec::new();
    put_varint(&mut b, u64::from(d.ppq.max(1)));
    put_varint(&mut b, d.notes.len() as u64);
    put_varint(&mut b, d.bar_offset);
    put_varint(&mut b, d.length);
    block(&mut out, 1, &b);
    b.clear();
    put_varint(&mut b, d.tracks.len() as u64);
    b.extend(d.tracks.iter().map(|t| t.channel.min(15)));
    block(&mut out, 2, &b);
    if d.tracks.iter().any(|t| t.port != 0) {
        b.clear();
        put_varint(&mut b, d.tracks.len() as u64);
        b.extend(d.tracks.iter().map(|t| t.port));
        block(&mut out, 8, &b);
    }
    let named: Vec<(usize, &String)> =
        d.tracks.iter().enumerate().filter_map(|(i, t)| t.name.as_ref().map(|n| (i, n))).collect();
    if !named.is_empty() {
        b.clear();
        put_varint(&mut b, named.len() as u64);
        for (i, n) in named {
            put_varint(&mut b, i as u64);
            put_varint(&mut b, n.len() as u64);
            b.extend_from_slice(n.as_bytes());
        }
        block(&mut out, 6, &b);
    }
    let colored: Vec<(usize, [u8; 3])> =
        d.tracks.iter().enumerate().filter_map(|(i, t)| t.color.map(|c| (i, c))).collect();
    if !colored.is_empty() {
        b.clear();
        put_varint(&mut b, colored.len() as u64);
        for (i, c) in colored {
            put_varint(&mut b, i as u64);
            b.extend_from_slice(&c);
        }
        block(&mut out, 4, &b);
    }
    if let Some(cc) = d.channel_colors {
        block(&mut out, 7, &cc.concat());
    }
    let timed_block = |out: &mut Vec<u8>, ty: u64, recs: Vec<(u64, Vec<u8>)>| {
        if recs.is_empty() {
            return;
        }
        let mut b = Vec::new();
        let mut last = 0u64;
        for (t, body) in recs {
            put_varint(&mut b, t.saturating_sub(last));
            last = last.max(t);
            b.extend(body);
        }
        block(out, ty, &b);
    };
    let mut tempos = d.tempos.clone();
    tempos.sort_by_key(|x| x.0);
    timed_block(
        &mut out,
        16,
        tempos
            .iter()
            .map(|&(t, us)| {
                let mut v = Vec::new();
                put_varint(&mut v, u64::from(us.max(1)));
                (t, v)
            })
            .collect(),
    );
    let mut ts = d.time_sigs.clone();
    ts.sort_by_key(|x| x.0);
    timed_block(&mut out, 19, ts.iter().map(|&(t, a, b)| (t, vec![a, b])).collect());
    let mut ks = d.key_sigs.clone();
    ks.sort_by_key(|x| x.0);
    timed_block(&mut out, 20, ks.iter().map(|&(t, s, m)| (t, vec![s as u8, u8::from(m)])).collect());
    // Notes with columns.
    let mut notes = d.notes.clone();
    notes.sort_by_key(|n| (n.tick, n.track, n.len, n.vel, n.group, n.channel, n.key));
    let mut nb = Vec::new();
    let (mut t, mut len, mut vel, mut track, mut group, mut ch) = (0u64, 0u64, 0u8, 0u32, 0u64, 255u8);
    let mut i = 0;
    while i < notes.len() {
        let n = notes[i];
        let mut count = 1usize;
        while i + count < notes.len() {
            let m = notes[i + count];
            if (m.tick, m.len, m.vel, m.track, m.group, m.channel)
                == (n.tick, n.len, n.vel, n.track, n.group, n.channel)
                && usize::from(m.key) == usize::from(n.key) + count
            {
                count += 1;
            } else {
                break;
            }
        }
        let nch = n.channel.unwrap_or(255);
        let mut flags = 0u64;
        if count > 1 {
            flags |= 16;
        }
        if n.len != len {
            flags |= 1;
        }
        if n.vel != vel {
            flags |= 2;
        }
        if n.track != track {
            flags |= 4;
        }
        if n.group != group {
            flags |= 8;
        }
        if nch != ch {
            flags |= 32;
        }
        put_varint(&mut nb, ((n.tick - t) << 6) | flags);
        nb.push(n.key);
        if count > 1 {
            put_varint(&mut nb, count as u64 - 1);
        }
        if flags & 1 != 0 {
            put_varint(&mut nb, n.len);
        }
        if flags & 2 != 0 {
            nb.push(n.vel);
        }
        if flags & 4 != 0 {
            put_varint(&mut nb, u64::from(n.track));
        }
        if flags & 8 != 0 {
            put_varint(&mut nb, n.group);
        }
        if flags & 32 != 0 {
            nb.push(nch);
        }
        (t, len, vel, track, group, ch) = (n.tick, n.len, n.vel, n.track, n.group, nch);
        i += count;
    }
    if !nb.is_empty() {
        let mut plain = Vec::new();
        block(&mut plain, 3, &nb);
        let z = zlib_compress(&plain);
        if plain.len() > 4096 && z.len() + 12 < plain.len() {
            let mut zb = Vec::new();
            put_varint(&mut zb, plain.len() as u64);
            zb.extend_from_slice(&z);
            block(&mut out, 5, &zb);
        } else {
            out.extend_from_slice(&plain);
        }
    }
    let mut ev = d.events.clone();
    ev.sort_by_key(|e| e.tick);
    timed_block(
        &mut out,
        17,
        ev.iter()
            .map(|e| {
                let mut v = Vec::new();
                put_varint(&mut v, u64::from(e.track));
                v.extend_from_slice(&e.bytes[..usize::from(e.len.clamp(2, 3))]);
                (e.tick, v)
            })
            .collect(),
    );
    out.push(0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The format document's example, byte for byte.
    const EXAMPLE: &[u8] = &[
        0x53, 0x50, 0x57, 0x4E, 0x4F, 0x54, 0x45, 0x53, 0x01, //
        0x01, 0x06, 0xC0, 0x07, 0x04, 0x00, 0xD0, 0x05, //
        0x02, 0x02, 0x01, 0x00, //
        0x06, 0x07, 0x01, 0x00, 0x04, 0x4C, 0x65, 0x61, 0x64, //
        0x10, 0x04, 0x00, 0xA0, 0xC2, 0x1E, //
        0x13, 0x03, 0x00, 0x04, 0x04, //
        0x03, 0x0C, 0x1F, 0x3C, 0x02, 0xF0, 0x01, 0x64, 0x00, 0x00, 0x80, 0xF0, 0x01, 0x40, //
        0x11, 0x05, 0x00, 0x00, 0xB0, 0x07, 0x64, //
        0x00,
    ];

    #[test]
    fn the_documents_example_reads_exactly() {
        let d = read(EXAMPLE, Limits::default()).unwrap();
        assert_eq!((d.ppq, d.declared_notes, d.bar_offset, d.length), (960, 4, 0, 720));
        assert_eq!(d.tracks.len(), 1);
        assert_eq!(d.tracks[0].name.as_deref(), Some("Lead"));
        assert_eq!(d.tempos, vec![(0, 500_000)]);
        assert_eq!(d.time_sigs, vec![(0, 4, 4)]);
        let keys: Vec<(u64, u8, u64, u8)> = d.notes.iter().map(|n| (n.tick, n.key, n.len, n.vel)).collect();
        assert_eq!(keys, vec![(0, 60, 240, 100), (0, 61, 240, 100), (0, 62, 240, 100), (480, 64, 240, 100)]);
        assert!(d.notes.iter().all(|n| n.channel.is_none() && n.track == 0));
        assert_eq!(d.events.len(), 1);
        assert_eq!(&d.events[0].bytes[..3], &[0xB0, 7, 100]);
        assert!(d.damaged.is_none() && d.warnings.is_empty());
    }

    #[test]
    fn written_bytes_read_back_identically_including_zipped_notes() {
        let mut d = read(EXAMPLE, Limits::default()).unwrap();
        d.channel_colors = Some([[1, 2, 3]; 16]);
        d.tracks.push(SpwTrack { channel: 9, port: 1, name: Some("Drums".into()), color: Some([9, 8, 7]) });
        for k in 0..5000u64 {
            d.notes.push(SpwNote {
                tick: 960 + k * 7,
                len: 30,
                key: (k % 100) as u8,
                vel: 90,
                track: (k % 2) as u32,
                group: k / 100,
                channel: if k % 3 == 0 { Some(4) } else { None },
            });
        }
        d.key_sigs.push((960, -3, true));
        d.warnings.clear();
        let bytes = write(&d);
        let back = read(&bytes, Limits::default()).unwrap();
        let mut a = d.notes.clone();
        let mut b = back.notes.clone();
        a.sort();
        b.sort();
        assert_eq!(a, b);
        assert_eq!(back.tracks, d.tracks);
        assert_eq!(
            (back.tempos, back.time_sigs, back.key_sigs),
            (d.tempos.clone(), d.time_sigs.clone(), d.key_sigs.clone())
        );
        assert_eq!(back.channel_colors, d.channel_colors);
        assert!(bytes.len() < 5004 * 4, "columns and zip keep it small: {}", bytes.len());
    }

    #[test]
    fn damaged_data_is_bounded_and_reported() {
        // Not the tag; another version.
        assert!(read(b"MThd....", Limits::default()).is_err());
        let mut v2 = EXAMPLE.to_vec();
        v2[8] = 2;
        assert!(read(&v2, Limits::default()).unwrap_err().contains("version 2"));
        // Cut anywhere: never panics; whole blocks before the cut are kept.
        for cut in 9..EXAMPLE.len() {
            if let Ok(d) = read(&EXAMPLE[..cut], Limits::default()) {
                assert!(d.damaged.is_some() || d.warnings.iter().any(|w| w.contains("cut off")));
            }
        }
        // An 11-byte varint is damaged.
        let mut bad = EXAMPLE[..9].to_vec();
        bad.extend_from_slice(&[0xFF; 11]);
        assert!(read(&bad, Limits::default()).is_err());
        // The note limit is enforced before keeping notes.
        let lim = Limits { max_notes: 2, ..Limits::default() };
        assert!(read(EXAMPLE, lim).unwrap_err().contains("4 notes"));
        // Unknown block types are skipped by size.
        let mut x = EXAMPLE[..EXAMPLE.len() - 1].to_vec();
        x.extend_from_slice(&[0xE8, 0x07, 0x02, 0xAA, 0xBB, 0x00]);
        assert_eq!(read(&x, Limits::default()).unwrap().notes.len(), 4);
    }
}

/// v1.4 (S44): the notes as a PlumSpirit paste — note records at the copy's own PPQ (the paste rescales them into the
/// project like any foreign musical clipboard), each on its own channel (the track's unless the note names one).
/// Velocity and keys as read; release velocity 64; no groups (shape groups are Spiderweb's own). `Err` for keys above
/// the 256-key range.
pub fn to_clipboard(d: &SpwNotes) -> Result<(crate::editor::interchange::Origin, crate::editor::Clipboard), String> {
    use crate::model::project::KeyRange;
    use crate::model::{NoteAttrs, NoteOffKind, NoteRecord, SubchannelId};
    let mut keys = KeyRange::Standard;
    let mut recs = Vec::with_capacity(d.notes.len());
    for n in &d.notes {
        if n.key > 127 {
            keys = KeyRange::Extended256;
        }
        let ch = n.channel.unwrap_or_else(|| d.tracks.get(n.track as usize).map_or(0, |t| t.channel));
        let attrs = NoteAttrs::new(n.key, n.vel.clamp(1, 127), ch.min(15), 64, NoteOffKind::NoteOff)
            .map_err(|e| format!("A Spiderweb note cannot be pasted ({e})."))?;
        recs.push(NoteRecord {
            start_tick: n.tick,
            duration_ticks: n.len.max(1),
            attrs,
            sub: SubchannelId(0),
            group: 0,
        });
    }
    recs.sort_by_key(|r| (r.start_tick, r.attrs.pitch()));
    let origin =
        crate::editor::interchange::Origin { division: crate::model::Division::ppqn(d.ppq.max(1)), keys, anchor: 0 };
    Ok((origin, crate::editor::Clipboard::from_channel_records(recs)))
}

/// Largest copy that is also offered as Spiderweb Notes (the bytes sit on
/// the clipboard beside PlumSpirit's own format).
pub const MAX_COPY_NOTES: usize = 1_000_000;

/// v1.4 (parity S44, copy out): PlumSpirit notes as Spiderweb Notes — one track per MIDI channel used, ticks relative
/// to the copy, PPQN kept. `None` when they cannot be represented: a non-PPQN division, keys above 127, no notes, or
/// more than [`MAX_COPY_NOTES`].
pub fn from_clipboard(
    origin: &crate::editor::interchange::Origin, clip: &crate::editor::Clipboard,
) -> Option<SpwNotes> {
    let recs = clip.records();
    if recs.is_empty() || recs.len() > MAX_COPY_NOTES {
        return None;
    }
    let crate::model::TimingKind::Ppqn(ppq) = origin.division.kind() else {
        return None;
    };
    if recs.iter().any(|r| r.attrs.pitch() > 127) {
        return None;
    }
    let mut used = [false; 16];
    for r in recs {
        used[usize::from(r.attrs.channel() & 15)] = true;
    }
    let mut track_of = [0u32; 16];
    let mut tracks = Vec::new();
    for (ch, _) in used.iter().enumerate().filter(|(_, u)| **u) {
        track_of[ch] = tracks.len() as u32;
        tracks.push(SpwTrack { channel: ch as u8, ..SpwTrack::default() });
    }
    let mut notes: Vec<SpwNote> = recs
        .iter()
        .map(|r| SpwNote {
            tick: r.start_tick,
            len: r.duration_ticks.max(1),
            key: r.attrs.pitch(),
            vel: r.attrs.velocity().clamp(1, 127),
            track: track_of[usize::from(r.attrs.channel() & 15)],
            group: 0,
            channel: None,
        })
        .collect();
    notes.sort_by_key(|n| (n.tick, n.track, n.key, n.len));
    let length = notes.iter().map(|n| n.tick.saturating_add(n.len)).max().unwrap_or(0);
    Some(SpwNotes { ppq, declared_notes: notes.len() as u64, length, tracks, notes, ..SpwNotes::default() })
}

#[cfg(test)]
mod paste_tests {
    use super::*;

    #[test]
    fn spiderweb_notes_become_a_paste_on_their_channels() {
        let mut d =
            SpwNotes { ppq: 960, tracks: vec![SpwTrack { channel: 3, ..SpwTrack::default() }], ..SpwNotes::default() };
        d.notes.push(SpwNote { tick: 0, len: 240, key: 60, vel: 100, track: 0, group: 0, channel: None });
        d.notes.push(SpwNote { tick: 480, len: 10, key: 64, vel: 90, track: 0, group: 2, channel: Some(9) });
        let (origin, clip) = to_clipboard(&d).unwrap();
        assert_eq!(origin.division, crate::model::Division::ppqn(960));
        assert!(!clip.has_groups());
        let n = clip.records();
        assert_eq!(n.len(), 2);
        assert_eq!((n[0].attrs.channel(), n[1].attrs.channel()), (3, 9));
    }

    #[test]
    fn copied_notes_round_trip_through_spiderweb_notes() {
        use crate::model::{NoteAttrs, NoteOffKind, NoteRecord};
        let a = |k, v, c| NoteAttrs::new(k, v, c, 64, NoteOffKind::NoteOff).unwrap();
        let clip = crate::editor::Clipboard::from_records(vec![
            NoteRecord::new(0, 120, a(60, 100, 0)),
            NoteRecord::new(240, 30, a(64, 90, 9)),
            NoteRecord::new(240, 60, a(67, 1, 0)),
        ]);
        let origin = crate::editor::interchange::Origin {
            division: crate::model::Division::ppqn(480),
            keys: crate::model::project::KeyRange::Standard,
            anchor: 1_000,
        };
        let d = from_clipboard(&origin, &clip).unwrap();
        assert_eq!((d.ppq, d.tracks.len(), d.length), (480, 2, 300));
        let back = read(&write(&d), Limits::default()).unwrap();
        let (mut x, mut y) = (back.notes.clone(), d.notes.clone());
        x.sort();
        y.sort();
        assert_eq!(x, y);
        let (o2, c2) = to_clipboard(&back).unwrap();
        assert_eq!(o2.division, origin.division);
        let got: Vec<_> = c2
            .records()
            .iter()
            .map(|r| (r.start_tick, r.duration_ticks, r.attrs.pitch(), r.attrs.velocity(), r.attrs.channel()))
            .collect();
        assert_eq!(got, [(0, 120, 60, 100, 0), (240, 30, 64, 90, 9), (240, 60, 67, 1, 0)]);
        let big = crate::editor::Clipboard::from_records(vec![NoteRecord::new(0, 1, a(60, 1, 0)); MAX_COPY_NOTES + 1]);
        assert!(from_clipboard(&origin, &big).is_none());
    }
}
