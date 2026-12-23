//! v1.4 (parity S45, contract §019): **Export to Domino (.dms)** — Domino's own
//! song file, which holds a PPQ up to 65,535 (a MIDI file stops at 32,767).
//!
//! The project is rendered exactly as the MIDI export renders it (clips, patterns, mutes, timing:
//! [`crate::midi::export_to_bytes`]), then those events are written as Domino items: a Conductor track first (tempos,
//! time and key signatures), then one Domino track per track and channel with notes (Domino refuses a track mixing
//! channels; channel 10 is marked a drum track as Domino does). Layout and templates from Spiderweb 1.8.3
//! `scripts/files/domino_clip.py` `dms_pack` (© 2026 Kanade Tachibana, MIT), which measured them against files Domino
//! saved. Tempos are written as the f32 BPM that Domino turns back into exactly the same microseconds per beat
//! (`trunc(60e6 / bpm)`, `dms_bpm`); the few that cannot be exact are counted.

use super::domino_clip::{GATE_MAX, LONGEST, MAGIC};
use crate::codec::zlib_compress;
use crate::midi::error::{ImportWarning, MidiError};
use crate::midi::reader::{ByteSource, SmfHandler, Token, read_smf};
use crate::model::PlumDocument;
use std::collections::{HashMap, VecDeque};

const DMS_SONG_REST: &str = "ef030400000001000000f1030400000000000000f403080000000000000000000000f5030400000001000000f6030400000000000000fb0300000000fc03040000000b000000fd030100000001fe030100000001ff03040000001100000000040100000001";

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("template hex")).collect()
}

fn item(out: &mut Vec<u8>, tag: u16, body: &[u8]) {
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
}

fn sub(tag: u16, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(6 + body.len());
    item(&mut v, tag, body);
    v
}

/// What an export did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DmsReport {
    pub notes: u64,
    /// Domino tracks with notes (the Conductor not counted).
    pub tracks: usize,
    /// Notes on keys above 127 (Domino's standard 128 keys) left out.
    pub dropped_keys: u64,
    /// Tempos whose f32 BPM cannot come back exactly in Domino.
    pub inexact_tempos: u64,
    /// Notes longer than Domino's longest gate (65,535): kept as they are in
    /// the file (Domino shortens them only when they are edited there).
    pub long_gates: u64,
}

/// (f32 BPM, exact): the f32 Domino turns back into exactly `us` µs a beat
/// (its maths: `trunc(60e6 / bpm)` in doubles); the nearest when none does.
pub fn dms_bpm(us: u32) -> (f32, bool) {
    let back = |g: f32| (60_000_000.0 / f64::from(g)) as i64;
    let f = (60_000_000.0 / f64::from(us.max(1))) as f32;
    let mut best = f;
    for step in 0..9i32 {
        let cands: Vec<f32> = if step == 0 {
            vec![f]
        } else {
            vec![f32::from_bits((f.to_bits() as i32 + step) as u32), f32::from_bits((f.to_bits() as i32 - step) as u32)]
        };
        for g in cands {
            if !(g.is_finite() && g > 0.0) {
                continue;
            }
            if back(g) == i64::from(us) {
                return (g, true);
            }
            if (back(g) - i64::from(us)).abs() < (back(best) - i64::from(us)).abs() {
                best = g;
            }
        }
    }
    (best, false)
}

/// Domino's key code: sharps n = n, flats n = 8 + n, + 16 when minor.
fn key_code(sharps: i8, minor: bool) -> u8 {
    let s = if sharps >= 0 { sharps as u8 } else { (8 - i16::from(sharps)) as u8 };
    s + if minor { 16 } else { 0 }
}

#[derive(Default)]
struct Track {
    name: Vec<u8>,
    /// Per channel: (start, end, key, velocity).
    notes: [Vec<(u64, u64, u8, u8)>; 16],
}

#[derive(Default)]
struct Collect {
    division: u16,
    tracks: Vec<Track>,
    open: HashMap<(u8, u8), VecDeque<(u64, u8)>>,
    tempos: Vec<(u64, u32)>,
    sigs: Vec<(u64, u8, u8)>,
    keys: Vec<(u64, i8, bool)>,
    end: u64,
}

impl SmfHandler for Collect {
    fn header(&mut self, _: u16, _: u16, division: u16) -> Result<(), MidiError> {
        self.division = division;
        Ok(())
    }
    fn begin_track(&mut self, _: usize) -> Result<(), MidiError> {
        self.tracks.push(Track::default());
        self.open.clear();
        Ok(())
    }
    fn token(&mut self, t: Token<'_>) -> Result<(), MidiError> {
        let track = self.tracks.last_mut().expect("a track has begun");
        match t {
            Token::Channel { tick, status, data } => {
                let ch = status & 15;
                let on = status & 0xF0 == 0x90 && data[1] > 0;
                let off = status & 0xF0 == 0x80 || (status & 0xF0 == 0x90 && data[1] == 0);
                if on {
                    self.open.entry((ch, data[0])).or_default().push_back((tick, data[1]));
                } else if off {
                    if let Some((start, vel)) = self.open.get_mut(&(ch, data[0])).and_then(VecDeque::pop_front) {
                        track.notes[usize::from(ch)].push((start, tick, data[0], vel));
                        self.end = self.end.max(tick);
                    }
                }
            }
            Token::Meta { tick, meta_type, payload } => match meta_type {
                0x03 if track.name.is_empty() => {
                    // Domino's track names are Shift-JIS: ASCII kept, the rest '?'.
                    track.name = String::from_utf8_lossy(payload)
                        .chars()
                        .map(|c| if c.is_ascii() && !c.is_ascii_control() { c as u8 } else { b'?' })
                        .take(255)
                        .collect();
                }
                0x51 if payload.len() == 3 => {
                    let us = u32::from(payload[0]) << 16 | u32::from(payload[1]) << 8 | u32::from(payload[2]);
                    self.tempos.push((tick, us.max(1)));
                }
                0x58 if payload.len() >= 2 => self.sigs.push((tick, payload[0], payload[1])),
                0x59 if payload.len() == 2 => {
                    self.keys.push((tick, payload[0] as i8, payload[1] == 1));
                }
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }
    fn end_track(&mut self, _: usize, _: Option<u64>) -> Result<(), MidiError> {
        Ok(())
    }
    fn extra_chunk(&mut self, _: [u8; 4], _: Vec<u8>, _: usize) -> Result<(), MidiError> {
        Ok(())
    }
    fn warning(&mut self, _: ImportWarning) {}
}

/// Domino's `.dms` of `doc`, or the sentence why not (a non-PPQN project,
/// ticks past Domino's 32-bit range, a MIDI export error).
pub fn export_dms(doc: &PlumDocument) -> Result<(Vec<u8>, DmsReport), String> {
    let smf = crate::midi::export_to_bytes(doc).map_err(|e| e.to_string())?;
    let mut c = Collect::default();
    let mut src = ByteSource::new(std::io::Cursor::new(&smf[..]), Some(smf.len() as u64));
    read_smf(&mut src, &mut c).map_err(|e| e.to_string())?;
    if c.division & 0x8000 != 0 || c.division == 0 {
        return Err(
            "Domino songs count ticks per quarter note: this project's SMPTE time cannot be written as a .dms.".into(),
        );
    }
    if c.end > LONGEST {
        return Err("The project runs past the 2,147,483,647 ticks a Domino song can hold.".into());
    }
    let ppq = c.division;
    let mut report = DmsReport::default();
    let settings = hex(&super::domino_clip::track_head_hex()[70..]);
    let tail = hex(super::domino_clip::track_tail_hex());
    let track_tail = |end: u64| {
        let mut v = sub(2009, &sub(1001, &(end.min(LONGEST) as u32).to_le_bytes()));
        v.extend_from_slice(&tail[..17]);
        item(&mut v, 1007, &u32::from(ppq).to_le_bytes());
        v.extend_from_slice(&tail[27..]);
        v
    };
    let head = |channel: u8, name: &[u8], conductor: bool, drums: bool| {
        let mut v = sub(1000, &0u16.to_le_bytes());
        item(&mut v, 1001, &[channel]);
        item(&mut v, 1002, name);
        item(&mut v, 1003, &[u8::from(conductor)]);
        item(&mut v, 1004, &[u8::from(drums)]);
        v.extend_from_slice(&settings);
        v
    };
    // The Conductor track.
    let mut ev: Vec<(u64, u8, Vec<u8>)> = Vec::new();
    if !c.tempos.iter().any(|t| t.0 == 0) {
        c.tempos.push((0, 500_000));
    }
    c.tempos.sort_by_key(|t| t.0);
    c.tempos.dedup_by(|b, a| {
        if a.0 == b.0 {
            a.1 = b.1;
            true
        } else {
            false
        }
    });
    for &(tick, us) in &c.tempos {
        let (bpm, exact) = dms_bpm(us);
        report.inexact_tempos += u64::from(!exact);
        let mut b = sub(1001, &(tick as u32).to_le_bytes());
        b.extend_from_slice(&sub(2001, &sub(0, &bpm.to_le_bytes())));
        ev.push((tick, 0, sub(2008, &b)));
    }
    if c.sigs.is_empty() {
        c.sigs.push((0, 4, 2));
    }
    for &(tick, top, power) in &c.sigs {
        let mut b = sub(1001, &(tick as u32).to_le_bytes());
        b.extend_from_slice(&sub(2001, &[top]));
        b.extend_from_slice(&sub(2002, &[1u8.checked_shl(u32::from(power)).unwrap_or(4)]));
        ev.push((tick, 1, sub(2015, &b)));
    }
    for &(tick, sharps, minor) in &c.keys {
        let mut b = sub(1001, &(tick as u32).to_le_bytes());
        b.extend_from_slice(&sub(2001, &[key_code(sharps, minor)]));
        ev.push((tick, 2, sub(2016, &b)));
    }
    ev.sort_by_key(|e| (e.0, e.1));
    let cond_end = ev.iter().map(|e| e.0).max().unwrap_or(0);
    let mut cond = head(0, b"Conductor", true, false);
    for e in &ev {
        cond.extend_from_slice(&e.2);
    }
    cond.extend_from_slice(&track_tail(cond_end));
    let mut data = hex(super::domino_clip::song_start_hex());
    item(&mut data, 1002, &ppq.to_le_bytes());
    data.extend_from_slice(&hex(DMS_SONG_REST));
    item(&mut data, 1003, &cond);
    // One Domino track per track and channel with notes.
    for t in &mut c.tracks {
        for ch in 0..16u8 {
            let notes = &mut t.notes[usize::from(ch)];
            if notes.is_empty() {
                continue;
            }
            notes.sort_by_key(|n| (n.0, n.2));
            let mut body = head(ch, &t.name, false, ch == 9);
            let mut end = 0u64;
            for &(s, e, key, vel) in notes.iter() {
                if key > 127 {
                    report.dropped_keys += 1;
                    continue;
                }
                let gate = (e - s).max(1);
                report.long_gates += u64::from(gate > u64::from(GATE_MAX));
                let mut f = sub(1001, &(s as u32).to_le_bytes());
                f.extend_from_slice(&sub(2001, &[key]));
                f.extend_from_slice(&sub(2002, &[vel.clamp(1, 127)]));
                f.extend_from_slice(&sub(2003, &(gate.min(u64::from(u32::MAX)) as u32).to_le_bytes()));
                item(&mut body, 2001, &f);
                end = end.max(e);
                report.notes += 1;
            }
            body.extend_from_slice(&track_tail(end));
            item(&mut data, 1003, &body);
            report.tracks += 1;
        }
    }
    data.extend_from_slice(&hex(super::domino_clip::song_tail_hex()));
    let size = u32::try_from(data.len())
        .map_err(|_| "The project is larger than a Domino song can hold (4 GB unpacked).".to_string())?;
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&zlib_compress(&data));
    Ok((out, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempos_come_back_exact_in_domino() {
        for us in [500_000u32, 428_571, 600_000, 333_333, 1_000_000, 250_000, 461_538] {
            let (bpm, exact) = dms_bpm(us);
            assert!(exact, "{us}");
            assert_eq!((60_000_000.0 / f64::from(bpm)) as u32, us);
        }
    }

    /// An SMF imported, exported as .dms, imported back by the v1.1 Domino importer: the same notes (tick, length, key,
    /// velocity, channel), the same tempos (to the microsecond), the same time signature.
    #[test]
    fn a_project_round_trips_through_a_dms() {
        use crate::midi::test_smf::{EOT, chunk, smf};
        let conductor = chunk(
            b"MTrk",
            &[
                (0, &[0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20]),       // 500,000 µs
                (0, &[0xFF, 0x58, 0x04, 0x03, 0x02, 0x18, 0x08]), // 3/4
                (960, &[0xFF, 0x51, 0x03, 0x06, 0x8A, 0x1B]),     // 428,571 µs
                (0, EOT),
            ],
        );
        let lead = chunk(
            b"MTrk",
            &[
                (0, &[0xFF, 0x03, 0x04, b'L', b'e', b'a', b'd']),
                (0, &[0x90, 60, 100]),
                (120, &[0x80, 60, 0]),
                (0, &[0x99, 36, 90]),
                (70_000, &[0x89, 36, 0]),
                (0, &[0x90, 64, 1]),
                (5, &[0x80, 64, 0]),
                (0, EOT),
            ],
        );
        let file = smf(2, &[conductor, lead]);
        let (doc, _) = crate::midi::import_bytes(&file).unwrap();
        let (dms, report) = export_dms(&doc).unwrap();
        assert_eq!((report.notes, report.tracks), (3, 2), "channel 1 and channel 10");
        assert_eq!(report.inexact_tempos, 0);
        assert_eq!(report.long_gates, 1);
        let (back, _) = crate::interop::import::import_dms(
            std::io::Cursor::new(&dms[..]),
            &crate::interop::DecodeLimits::default(),
            crate::interop::import::ForeignControl { cancel: crate::interop::Cancel(None), progress: None },
        )
        .unwrap();
        let notes = |d: &PlumDocument| {
            let smf = crate::midi::export_to_bytes(d).unwrap();
            let sem = crate::midi::semantic::semantic_from_bytes(&smf).unwrap();
            let mut on: Vec<_> = sem.tracks.iter().flat_map(|t| t.note_ons.clone()).collect();
            on.sort_unstable();
            let mut off: Vec<_> = sem.tracks.iter().flat_map(|t| t.note_offs.iter().map(|o| (o.0, o.1, o.2))).collect();
            off.sort_unstable();
            let tempos: Vec<_> = sem
                .tracks
                .iter()
                .flat_map(|t| t.other.iter().filter(|e| e.1.starts_with(&[0xFF, 0x51])).cloned())
                .collect();
            (on, off, tempos, sem.division)
        };
        assert_eq!(notes(&back), notes(&doc));
    }

    #[test]
    fn key_codes_follow_domino() {
        assert_eq!(key_code(0, false), 0);
        assert_eq!(key_code(3, false), 3);
        assert_eq!(key_code(-2, false), 10);
        assert_eq!(key_code(-2, true), 26);
    }
}
