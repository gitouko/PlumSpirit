//! v1.4 (parity S45, contract §019): Domino's own note clipboard (`MidiPortalSequence`), both ways — what Domino's
//! Ctrl+C puts on the Windows clipboard and what its Ctrl+V reads.
//!
//! Layout (from Spiderweb 1.8.3 `scripts/files/domino_clip.py`, © 2026 Kanade Tachibana, MIT, measured there against
//! Domino's own copies): `PortalSequenceData`, the unpacked size (u32 LE), then zlib data. Unpacked it is items `[tag
//! u16][length u32][data]`, some holding more items: song settings (1002 = the PPQ), one item 1003 per copied track
//! (track settings, its notes, item 2009 holding the copied stretch's length, more settings), more song settings. A
//! note is item 2001 holding 1001 (start tick u32), 2001 (key u8), 2002 (velocity u8), 2003 (gate u32). Ticks count
//! from the copied stretch's start; Domino pastes it at its play cursor and does not convert the PPQ. The track's
//! channel is not in the data. Everything but the notes, the PPQ and the length is the template of a real Domino copy
//! (copyright text empty). Domino's longest gate is 65,535 ticks: longer notes are cut there and counted.

use crate::codec::{zlib_compress, zlib_decompress};

/// The registered clipboard format's name.
pub const CLIPBOARD_FORMAT: &str = "MidiPortalSequence";
/// The bytes the data starts with.
pub const MAGIC: &[u8] = b"PortalSequenceData";
/// Domino's longest gate.
pub const GATE_MAX: u32 = 65_535;
/// The longest a pasted stretch may run (32-bit ticks).
pub const LONGEST: u64 = (1 << 31) - 1;
/// Largest copy also offered to Domino beside PlumSpirit's own format.
pub const MAX_COPY_NOTES: usize = 1_000_000;

const SONG_START: &str = "e80300000000e90300000000";
const SONG_REST: &str = "ef030400000030000000f1030400000000000000f403080000000000000000000000f5030400000000000000f6030400000000000000fb0300000000fc030400000010000000fd030100000001fe030100000001ff03040000001100000000040100000001";
const TRACK_HEAD: &str = "e803020000000000e9030100000000ea0300000000eb030100000000ec030100000000f003010000003cf1031100000047656e6572616c204d494449204472756df303020000000000f4030400000000000000f8030400000064000000f9030400000000000000f5030100000001f603020000000100f7030100000001fa0301000000fffb030400000001000000fc031000000000000000000000000000000000000000fd030100000000fe03010000007f";
const TRACK_TAIL: &str =
    "ed030400000032000000ee030100000064ef0304000000e0010000f2030e000000e8030100000000e9030100000000";
const SONG_TAIL: &str = "ee0300000000f0031a000000e80300000000e9030400000001000000ea030400000001000000f903420000006400010000000065000100000000660001000000006700040000006400000068000100000000690004000000640000006a000c000000050505050505050505050505";

/// The templates for the `.dms` writer (`dms_write`).
pub(super) fn track_head_hex() -> &'static str {
    TRACK_HEAD
}
pub(super) fn track_tail_hex() -> &'static str {
    TRACK_TAIL
}
pub(super) fn song_start_hex() -> &'static str {
    SONG_START
}
pub(super) fn song_tail_hex() -> &'static str {
    SONG_TAIL
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("template hex")).collect()
}

fn item(out: &mut Vec<u8>, tag: u16, body: &[u8]) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
}

/// One note of a Domino copy: ticks from the copied stretch's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DominoNote {
    pub tick: u32,
    pub gate: u32,
    pub key: u8,
    pub vel: u8,
    /// Which copied track (0 = the first; Domino's Conductor not counted).
    pub track: u16,
}

/// Domino's copy of `notes`: one track per track index used (in order), the stretch `length` ticks long, at `ppq`.
/// Gates over [`GATE_MAX`] are cut there: returns the bytes and how many were cut.
pub fn write(notes: &[DominoNote], ppq: u16, length: u32) -> (Vec<u8>, usize) {
    let mut by_track: Vec<DominoNote> = notes.to_vec();
    by_track.sort_by_key(|n| (n.track, n.tick, n.key));
    let mut cut = 0usize;
    let mut tracks = Vec::new();
    let mut end = Vec::new();
    let mut len_item = Vec::new();
    item(&mut len_item, 1001, &length.max(1).to_le_bytes());
    item(&mut end, 2009, &len_item);
    let (head, tail) = (hex(TRACK_HEAD), hex(TRACK_TAIL));
    let mut i = 0;
    while i < by_track.len() {
        let t = by_track[i].track;
        let mut body = head.clone();
        while i < by_track.len() && by_track[i].track == t {
            let n = by_track[i];
            let gate = if n.gate > GATE_MAX {
                cut += 1;
                GATE_MAX
            } else {
                n.gate.max(1)
            };
            let mut f = Vec::with_capacity(34);
            item(&mut f, 1001, &n.tick.to_le_bytes());
            item(&mut f, 2001, &[n.key]);
            item(&mut f, 2002, &[n.vel.clamp(1, 127)]);
            item(&mut f, 2003, &gate.to_le_bytes());
            item(&mut body, 2001, &f);
            i += 1;
        }
        body.extend_from_slice(&end);
        body.extend_from_slice(&tail);
        item(&mut tracks, 1003, &body);
    }
    let mut data = hex(SONG_START);
    item(&mut data, 1002, &ppq.max(1).to_le_bytes());
    data.extend_from_slice(&hex(SONG_REST));
    data.extend_from_slice(&tracks);
    data.extend_from_slice(&hex(SONG_TAIL));
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&zlib_compress(&data));
    (out, cut)
}

/// A Domino copy read back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DominoCopy {
    pub notes: Vec<DominoNote>,
    /// The PPQ it was copied at (`None`: missing).
    pub ppq: Option<u16>,
    /// The copied stretch's length (0: missing).
    pub length: u32,
    /// Notes left out for keys above `top`.
    pub dropped_keys: usize,
}

/// Items of `data` from byte `i`: (tag, body); stops at anything that does not fit.
fn items(data: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    let mut i = 0usize;
    std::iter::from_fn(move || {
        if i + 6 > data.len() {
            return None;
        }
        let tag = u16::from_le_bytes([data[i], data[i + 1]]);
        let n = u32::from_le_bytes([data[i + 2], data[i + 3], data[i + 4], data[i + 5]]) as usize;
        let end = (i + 6).checked_add(n)?;
        if end > data.len() {
            return None;
        }
        let body = &data[i + 6..end];
        i = end;
        Some((tag, body))
    })
}

fn field<'a>(body: &'a [u8], tag: u16) -> Option<&'a [u8]> {
    items(body).find(|(t, _)| *t == tag).map(|(_, b)| b)
}

fn u32_of(b: &[u8]) -> Option<u32> {
    (b.len() == 4).then(|| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Domino's clipboard bytes → its notes (every track; keys above `top` left out: 127, or 255 with Domino's 256-key
/// mode), at most `most_notes`, the unpacked data at most `limit` bytes. The sentence on damaged data.
pub fn read(raw: &[u8], top: u8, most_notes: usize, limit: usize) -> Result<DominoCopy, String> {
    if !raw.starts_with(MAGIC) || raw.len() < MAGIC.len() + 4 {
        return Err("The clipboard does not hold notes copied in Domino.".into());
    }
    let s = &raw[MAGIC.len()..];
    let size = u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize;
    if size > limit {
        return Err("The notes copied in Domino are more than PlumSpirit can paste at once.".into());
    }
    let data = zlib_decompress(&s[4..], size).ok_or_else(|| "The notes copied in Domino are damaged.".to_string())?;
    let mut out = DominoCopy::default();
    let mut track: i32 = -1;
    for (tag, body) in items(&data) {
        if tag == 1002 && body.len() == 2 {
            out.ppq = Some(u16::from_le_bytes([body[0], body[1]]));
        }
        if tag != 1003 {
            continue;
        }
        track += 1;
        let mut conductor = false;
        for (t, f) in items(body) {
            match t {
                1003 if f.len() == 1 && f[0] == 1 && !conductor => {
                    // Domino's Conductor track: tempos, no notes.
                    conductor = true;
                    track -= 1;
                }
                2009 => {
                    if let Some(at) = field(f, 1001).and_then(u32_of) {
                        out.length = out.length.max(at);
                    }
                }
                2001 if !conductor => {
                    let (Some(tick), Some(key), Some(gate)) = (
                        field(f, 1001).and_then(u32_of),
                        field(f, 2001).filter(|b| b.len() == 1).map(|b| b[0]),
                        field(f, 2003).and_then(u32_of),
                    ) else {
                        continue;
                    };
                    let vel = field(f, 2002).and_then(|b| b.first().copied()).unwrap_or(100);
                    if key > top {
                        out.dropped_keys += 1;
                        continue;
                    }
                    if u64::from(tick) + u64::from(gate) > LONGEST {
                        return Err("The notes copied in Domino are damaged.".into());
                    }
                    if out.notes.len() >= most_notes {
                        return Err("The notes copied in Domino are more than PlumSpirit can paste at once.".into());
                    }
                    out.notes.push(DominoNote {
                        tick,
                        gate: gate.max(1),
                        key,
                        vel: vel.clamp(1, 127),
                        track: track.clamp(0, i32::from(u16::MAX)) as u16,
                    });
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

/// A Domino copy as a PlumSpirit paste: track k on channel k mod 16 (Domino
/// keeps no channel), at its PPQ (`fallback_ppq` when missing).
pub fn to_clipboard(
    d: &DominoCopy, fallback_ppq: u16,
) -> Result<(crate::editor::interchange::Origin, crate::editor::Clipboard), String> {
    use crate::model::project::KeyRange;
    use crate::model::{NoteAttrs, NoteOffKind, NoteRecord, SubchannelId};
    let mut keys = KeyRange::Standard;
    let mut recs = Vec::with_capacity(d.notes.len());
    for n in &d.notes {
        if n.key > 127 {
            keys = KeyRange::Extended256;
        }
        let attrs = NoteAttrs::new(n.key, n.vel, (n.track % 16) as u8, 64, NoteOffKind::NoteOff)
            .map_err(|e| format!("A note copied in Domino cannot be pasted ({e})."))?;
        recs.push(NoteRecord {
            start_tick: u64::from(n.tick),
            duration_ticks: u64::from(n.gate.max(1)),
            attrs,
            sub: SubchannelId(0),
            group: 0,
        });
    }
    recs.sort_by_key(|r| (r.start_tick, r.attrs.pitch()));
    let origin = crate::editor::interchange::Origin {
        division: crate::model::Division::ppqn(u32::from(d.ppq.unwrap_or(fallback_ppq).max(1))),
        keys,
        anchor: 0,
    };
    Ok((origin, crate::editor::Clipboard::from_channel_records(recs)))
}

/// PlumSpirit notes as Domino's copy: one Domino track per MIDI channel used (in channel order), ticks from the copy's
/// start, the stretch to the last end. `None` for a non-PPQN division, a PPQ over 65,535, no notes, more than
/// [`MAX_COPY_NOTES`], or a stretch past 32-bit ticks.
pub fn from_clipboard(
    origin: &crate::editor::interchange::Origin, clip: &crate::editor::Clipboard,
) -> Option<(Vec<u8>, usize)> {
    let recs = clip.records();
    if recs.is_empty() || recs.len() > MAX_COPY_NOTES {
        return None;
    }
    let crate::model::TimingKind::Ppqn(ppq) = origin.division.kind() else {
        return None;
    };
    let ppq = u16::try_from(ppq).ok()?;
    let mut used = [false; 16];
    for r in recs {
        used[usize::from(r.attrs.channel() & 15)] = true;
    }
    let mut track_of = [0u16; 16];
    let mut k = 0u16;
    for (ch, u) in used.iter().enumerate() {
        if *u {
            track_of[ch] = k;
            k += 1;
        }
    }
    let mut end = 0u64;
    let mut notes = Vec::with_capacity(recs.len());
    for r in recs {
        let e = r.start_tick.checked_add(r.duration_ticks)?;
        if e > LONGEST {
            return None;
        }
        end = end.max(e);
        notes.push(DominoNote {
            tick: r.start_tick as u32,
            gate: r.duration_ticks.min(u64::from(u32::MAX)) as u32,
            key: r.attrs.pitch(),
            vel: r.attrs.velocity(),
            track: track_of[usize::from(r.attrs.channel() & 15)],
        });
    }
    Some(write(&notes, ppq, end as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(tick: u32, gate: u32, key: u8, vel: u8, track: u16) -> DominoNote {
        DominoNote { tick, gate, key, vel, track }
    }

    #[test]
    fn the_templates_are_the_measured_bytes() {
        // Track head: 1000, 1001 (channel), 1002 (name), 1003 (0 = not the
        // Conductor), … "General MIDI Drum" as in Domino's own copy.
        let h = hex(TRACK_HEAD);
        assert_eq!(&h[..6], &[0xe8, 0x03, 2, 0, 0, 0]);
        assert_eq!(h[27], 0, "item 1003 of a note track");
        assert!(h.windows(17).any(|w| w == b"General MIDI Drum"));
        let names: Vec<u16> = items(&hex(SONG_REST)).map(|(t, _)| t).collect();
        assert_eq!(names[0], 1007);
        assert!(items(&hex(SONG_TAIL)).count() >= 3);
    }

    #[test]
    fn a_copy_reads_back_note_for_note_per_track() {
        let notes =
            vec![n(0, 120, 60, 100, 0), n(240, 30, 64, 90, 1), n(240, 60, 67, 1, 0), n(10, 100_000, 48, 127, 1)];
        let (raw, cut) = write(&notes, 480, 960);
        assert!(raw.starts_with(MAGIC));
        assert_eq!(cut, 1, "a gate over 65,535 is cut");
        let back = read(&raw, 127, 1 << 20, 1 << 26).unwrap();
        assert_eq!((back.ppq, back.length), (Some(480), 960));
        let mut want = notes.clone();
        want[3].gate = GATE_MAX;
        want.sort();
        let mut got = back.notes.clone();
        got.sort();
        assert_eq!(got, want);
        // The paste: track k on channel k.
        let (o, c) = to_clipboard(&back, 96).unwrap();
        assert_eq!(o.division, crate::model::Division::ppqn(480));
        let chans: Vec<u8> = c.records().iter().map(|r| r.attrs.channel()).collect();
        assert_eq!(chans, [0, 1, 1, 0]);
    }

    #[test]
    fn keys_above_the_top_are_left_out_and_damage_is_refused() {
        let (raw, _) = write(&[n(0, 10, 200, 100, 0), n(0, 10, 60, 100, 0)], 96, 10);
        let d = read(&raw, 127, 100, 1 << 20).unwrap();
        assert_eq!((d.notes.len(), d.dropped_keys), (1, 1));
        assert_eq!(read(&raw, 255, 100, 1 << 20).unwrap().notes.len(), 2);
        assert!(read(b"PortalSequenceData", 127, 10, 1 << 20).is_err());
        assert!(read(b"something else entirely", 127, 10, 1 << 20).is_err());
        let mut bad = raw.clone();
        let l = bad.len();
        bad.truncate(l - 7);
        assert!(read(&bad, 127, 10, 1 << 20).is_err());
        assert!(read(&raw, 255, 1, 1 << 20).is_err(), "more notes than allowed");
        assert!(read(&raw, 127, 10, 8).is_err(), "bigger than the limit");
    }

    #[test]
    fn plumspirit_notes_become_one_domino_track_per_channel() {
        use crate::model::{NoteAttrs, NoteOffKind, NoteRecord};
        let a = |k, v, c| NoteAttrs::new(k, v, c, 64, NoteOffKind::NoteOff).unwrap();
        let clip = crate::editor::Clipboard::from_records(vec![
            NoteRecord::new(0, 120, a(60, 100, 3)),
            NoteRecord::new(240, 30, a(64, 90, 9)),
        ]);
        let origin = crate::editor::interchange::Origin {
            division: crate::model::Division::ppqn(960),
            keys: crate::model::project::KeyRange::Standard,
            anchor: 0,
        };
        let (raw, cut) = from_clipboard(&origin, &clip).unwrap();
        assert_eq!(cut, 0);
        let d = read(&raw, 127, 100, 1 << 20).unwrap();
        assert_eq!(d.ppq, Some(960));
        assert_eq!(d.length, 270);
        let got: Vec<_> = d.notes.iter().map(|x| (x.tick, x.gate, x.key, x.track)).collect();
        assert_eq!(got, [(0, 120, 60, 0), (240, 30, 64, 1)]);
    }
}
