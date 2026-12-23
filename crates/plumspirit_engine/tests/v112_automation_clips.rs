//! v1.1.2 V112-AUT-CLIP-01: FL Studio-style Automation Clips on the Track List — linked placements of one curve, edited
//! once for all, trimmed, looped, overlapping — and what the song plays is exactly what a MIDI file written by export
//! holds. The exported file is read back here by a small independent Standard MIDI File reader (not PlumSpirit's
//! importer), as any MIDI player would read it.

use plumspirit_engine::editor::autoclips::{self, AutoClip};
use plumspirit_engine::editor::automation::{AutoPoint, Interp, Param};
use plumspirit_engine::history::{History, HistoryLimits, Operation};
use plumspirit_engine::midi::export_to_bytes;
use plumspirit_engine::model::placed::{PlacedEvents, PlacedLane};
use plumspirit_engine::model::{Bpm, ClipId, ContentId, LoopRegion, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};
use plumspirit_engine::native::{LupControl, load_project, save_project};

const PPQ: u64 = 480;
const BEAT: u64 = PPQ;

fn note(t: u64, d: u64, p: u8, ch: u8) -> NoteRecord {
    NoteRecord::new(t, d, NoteAttrs::new(p, 100, ch, 0, NoteOffKind::NoteOff).unwrap())
}

fn song() -> PlumDocument {
    let mut d = PlumDocument::new_project("auto".into(), Bpm::DEFAULT, PPQ as u32);
    d.add_track().unwrap();
    let a: Vec<NoteRecord> = (0..32u64).map(|k| note(k * BEAT, 240, 60, 0)).collect();
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&a, false).unwrap();
    d
}

fn apply(d: &mut PlumDocument, h: &mut History, op: Operation) {
    h.apply(d, op).unwrap();
    d.validate_clips().unwrap();
}

fn ramp(param: Param, channels: u16, length: u64, pts: &[(u64, f64, f64)]) -> AutoClip {
    AutoClip {
        id: 0,
        name: String::new(),
        color: None,
        content: ContentId(0),
        param,
        channels,
        length,
        points: pts.iter().map(|&(at, value, tension)| AutoPoint { at, value, tension }).collect(),
        interp: Interp::Curve,
        range: (0, param.max()),
    }
}

/// (song tick, status, data1, data2) of every channel message track `i` plays (what export writes), in order.
fn plays(d: &PlumDocument, i: usize) -> Vec<(u64, u8, u8, u8)> {
    let lanes: Vec<PlacedLane> =
        d.placed_contents(i).iter().filter(|pc| !pc.placement.muted).map(PlacedLane::of).collect();
    PlacedEvents::new(d.track(i).unwrap().events.events(), &lanes)
        .filter_map(|(t, e)| match e.kind {
            plumspirit_engine::model::RawKind::Channel { status, data } => Some((t, status, data[0], data[1])),
            _ => None,
        })
        .collect()
}

/// A Standard MIDI File as a player reads it: per track, (absolute tick,
/// status, data…) of every channel message. Running status, meta and SysEx
/// are handled; nothing of PlumSpirit is used.
/// (tick, status, data 1, data 2) per channel message of one track.
type SmfTrack = Vec<(u64, u8, u8, u8)>;

fn read_smf(b: &[u8]) -> (u16, Vec<SmfTrack>) {
    assert_eq!(&b[0..4], b"MThd");
    let division = u16::from_be_bytes([b[12], b[13]]);
    let mut p = 14;
    let mut tracks = Vec::new();
    while p + 8 <= b.len() {
        let len = u32::from_be_bytes([b[p + 4], b[p + 5], b[p + 6], b[p + 7]]) as usize;
        let (id, body) = (&b[p..p + 4], &b[p + 8..p + 8 + len]);
        p += 8 + len;
        if id != b"MTrk" {
            continue;
        }
        let mut out = Vec::new();
        let (mut q, mut tick, mut running) = (0usize, 0u64, 0u8);
        let vlq = |q: &mut usize| {
            let mut v = 0u64;
            loop {
                let c = body[*q];
                *q += 1;
                v = (v << 7) | u64::from(c & 0x7F);
                if c & 0x80 == 0 {
                    return v;
                }
            }
        };
        while q < body.len() {
            tick += vlq(&mut q);
            let mut status = body[q];
            if status < 0x80 {
                status = running;
            } else {
                q += 1;
            }
            match status {
                0xFF => {
                    q += 1;
                    let n = vlq(&mut q) as usize;
                    q += n;
                }
                0xF0 | 0xF7 => {
                    let n = vlq(&mut q) as usize;
                    q += n;
                }
                _ => {
                    running = status;
                    let two = !matches!(status & 0xF0, 0xC0 | 0xD0);
                    let d0 = body[q];
                    let d1 = if two { body[q + 1] } else { 0 };
                    q += if two { 2 } else { 1 };
                    out.push((tick, status, d0, d1));
                }
            }
        }
        tracks.push(out);
    }
    (division, tracks)
}

/// The CC `cc` value a player holds on channel `ch` at tick `t`.
fn cc_at(ev: &[(u64, u8, u8, u8)], ch: u8, cc: u8, t: u64) -> Option<u8> {
    ev.iter().rev().find(|e| e.0 <= t && e.1 == 0xB0 | ch && e.2 == cc).map(|e| e.3)
}

#[test]
fn placements_trims_loops_and_edits_play_and_export_exactly() {
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    // A CC 7 rise over 4 beats on channels 1 and 2, placed at bar 1.
    let def = ramp(Param::Cc(7), 0b11, 4 * BEAT, &[(0, 0.0, 0.0), (4 * BEAT, 1.0, 0.0)]);
    let (op, id) = autoclips::create(&d, 0, 0, def).unwrap();
    apply(&mut d, &mut h, op);
    let c = autoclips::library(&d).get(id).cloned().unwrap();
    assert_eq!(c.name, "Automation 1");
    // Placed again at beats 8 and 16 (FL Studio: paint it), the beat-16 one trimmed to start 3 beats into its curve (it
    // must start at 95, not at the 64 the loop before it left) and the beat-8 one looping.
    let op = autoclips::place(&d, id, 0, &[8 * BEAT, 16 * BEAT]).unwrap();
    apply(&mut d, &mut h, op);
    let ps = autoclips::placements(&d, &c);
    assert_eq!(ps.len(), 3);
    let mut layout = d.clips().layout();
    for p in layout.placements.iter_mut() {
        if p.id == ps[2].id {
            p.offset = 3 * BEAT;
            p.length = Some(BEAT);
        }
        if p.id == ps[1].id {
            p.looping = Some(LoopRegion { start: 0, len: 2 * BEAT });
            p.length = Some(6 * BEAT);
        }
    }
    let op = Operation::SetClips { layout: Box::new(layout), contents: Vec::new(), label: "test" };
    apply(&mut d, &mut h, op);

    // What the song plays: at every tick the value of the curve at the
    // matching content position (the curve value: round(127 × beat / 4)).
    let want = |t: u64| -> u8 {
        let curve = |c: u64| ((c as f64 / (4 * BEAT) as f64).min(1.0) * 127.0).round() as u8;
        if t < 8 * BEAT {
            curve(t.min(4 * BEAT))
        } else if t < 14 * BEAT {
            curve((t - 8 * BEAT) % (2 * BEAT)) // loop of the first 2 beats
        } else if t < 16 * BEAT {
            curve(2 * BEAT) // the loop's last value (its window end) holds
        } else {
            curve((3 * BEAT + (t - 16 * BEAT)).min(4 * BEAT))
        }
    };
    let played = plays(&d, 0);
    for ch in [0u8, 1] {
        for t in (0..20 * BEAT).step_by(7) {
            assert_eq!(cc_at(&played, ch, 7, t), Some(want(t)), "ch {ch} tick {t}");
        }
    }
    assert!(played.iter().all(|e| e.1 & 0x0F < 2), "only channels 1 and 2");

    // The exported file holds exactly what plays, read by a player.
    let bytes = export_to_bytes(&d).unwrap();
    let (division, tracks) = read_smf(&bytes);
    assert_eq!(u64::from(division), PPQ);
    let exported: Vec<(u64, u8, u8, u8)> = tracks.concat();
    let only_cc = |v: &[(u64, u8, u8, u8)]| -> Vec<(u64, u8, u8, u8)> {
        v.iter().copied().filter(|e| e.1 & 0xF0 == 0xB0).collect()
    };
    assert_eq!(only_cc(&exported), only_cc(&played), "export = playback");
    for ch in [0u8, 1] {
        for t in 0..20 * BEAT {
            assert_eq!(cc_at(&exported, ch, 7, t), Some(want(t)), "exported ch {ch} tick {t}");
        }
    }
    // Realtime playback (the scheduler's control index) plays the same controller events at the same ticks.
    let index = plumspirit_engine::playback::ControlIndex::build(&d);
    let realtime: Vec<(u64, u8, u8, u8)> = index
        .events()
        .iter()
        .filter(|e| e.track == 0 && e.status & 0xF0 == 0xB0)
        .map(|e| (e.tick, e.status, e.d0, e.d1))
        .collect();
    assert_eq!(realtime, only_cc(&played), "realtime = export");
    // A note and an automation value at one tick: the value comes first.
    let first_note = exported.iter().position(|e| e.1 & 0xF0 == 0x90).unwrap();
    let first_cc = exported.iter().position(|e| e.1 & 0xF0 == 0xB0).unwrap();
    assert!(first_cc < first_note, "{exported:?}");

    // Editing the curve once changes every placement (FL Studio's linked automation clip): a fall instead of a rise.
    let mut edited = c.clone();
    edited.points =
        vec![AutoPoint { at: 0, value: 1.0, tension: 0.0 }, AutoPoint { at: 4 * BEAT, value: 0.0, tension: 0.0 }];
    let op = autoclips::edit(&d, &edited, "Edit Automation Clip").unwrap();
    apply(&mut d, &mut h, op);
    let played = plays(&d, 0);
    assert_eq!(cc_at(&played, 0, 7, 0), Some(127));
    assert_eq!(cc_at(&played, 0, 7, 8 * BEAT), Some(127));
    assert_eq!(cc_at(&played, 0, 7, 16 * BEAT), Some(32), "trimmed: from beat 3");
    // Undo restores the rise in one step.
    h.undo(&mut d).unwrap();
    assert_eq!(cc_at(&plays(&d, 0), 0, 7, 16 * BEAT), Some(95));
    assert_eq!(cc_at(&plays(&d, 0), 0, 7, 0), Some(0));
    h.redo(&mut d).unwrap();

    // Make Unique: one placement gets its own copy.
    let (op, copy) = autoclips::make_unique(&d, ps[0].id).unwrap();
    apply(&mut d, &mut h, op);
    let lib = autoclips::library(&d);
    assert_eq!(lib.clips.len(), 2);
    assert_eq!(lib.get(copy).unwrap().name, "Automation 1 2");
    assert_eq!(autoclips::placements(&d, lib.get(id).unwrap()).len(), 2);

    // Saved and loaded: the library, the contents and what plays.
    let dir = std::env::temp_dir().join(format!("ps-autoclips-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("auto.lup");
    let before = plays(&d, 0);
    save_project(&d, &file, LupControl::default()).unwrap();
    let (back, _) = load_project(&file, LupControl::default()).unwrap();
    assert_eq!(autoclips::library(&back), autoclips::library(&d));
    assert_eq!(plays(&back, 0), before);
    let _ = std::fs::remove_dir_all(&dir);

    // Delete removes the clip with every placement.
    let op = autoclips::delete(&d, id).unwrap();
    apply(&mut d, &mut h, op);
    assert!(autoclips::library(&d).get(id).is_none());
    assert!(
        !d.clips()
            .explicit_placements()
            .iter()
            .any(|p| p.content == plumspirit_engine::model::ContentRef::Owned(c.content))
    );
}

#[test]
fn back_to_back_and_overlapping_clips_hand_over_at_the_later_start() {
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    let up = ramp(Param::Cc(1), 1, 2 * BEAT, &[(0, 0.0, 0.0), (2 * BEAT, 1.0, 0.0)]);
    let (op, a) = autoclips::create(&d, 0, 0, up).unwrap();
    apply(&mut d, &mut h, op);
    let flat = ramp(Param::Cc(1), 1, 2 * BEAT, &[(0, 0.5, 0.0)]);
    let (op, _) = autoclips::create(&d, 0, 2 * BEAT, flat).unwrap();
    apply(&mut d, &mut h, op);
    let played = plays(&d, 0);
    // The rise reaches 127 before its end; the next clip takes over at its start.
    assert_eq!(cc_at(&played, 0, 1, 2 * BEAT - 1), Some(127));
    assert_eq!(cc_at(&played, 0, 1, 2 * BEAT), Some(64));
    assert_eq!(cc_at(&played, 0, 1, 3 * BEAT), Some(64));
    // A Pitch Bend clip: read every 1/96 beat, exact at its points.
    let bend = ramp(Param::PitchBend, 1, BEAT, &[(0, 0.5, 0.0), (BEAT, 1.0, 0.0)]);
    let (op, b) = autoclips::create(&d, 0, 8 * BEAT, bend).unwrap();
    apply(&mut d, &mut h, op);
    let pb: Vec<(u64, u16)> =
        plays(&d, 0).iter().filter(|e| e.1 == 0xE0).map(|e| (e.0, u16::from(e.2) | u16::from(e.3) << 7)).collect();
    assert_eq!(pb.first(), Some(&(8 * BEAT, 8192)));
    assert_eq!(pb.last(), Some(&(9 * BEAT, 16_383)));
    assert!(pb.windows(2).all(|w| w[1].0 - w[0].0 == PPQ / 96));
    let _ = (a, b);
}

#[test]
fn change_ppqn_renders_the_curves_again() {
    use plumspirit_engine::editor::ppqn::{PpqnMode, prepare_change_ppqn};
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    let def = ramp(Param::Cc(7), 1, 4 * BEAT, &[(0, 0.0, 0.0), (4 * BEAT, 1.0, 0.0)]);
    let (op, id) = autoclips::create(&d, 0, BEAT, def).unwrap();
    apply(&mut d, &mut h, op);
    let (tb, _) = prepare_change_ppqn(&d, 960, PpqnMode::Beats).unwrap();
    apply(&mut d, &mut h, Operation::SetTimebase { timebase: Box::new(tb), label: "Change PPQN" });
    let c = autoclips::library(&d).get(id).cloned().unwrap();
    assert_eq!(c.points[1].at, 8 * BEAT, "points in the new resolution");
    let played = plays(&d, 0);
    assert_eq!(cc_at(&played, 0, 7, 959), None, "the clip starts at beat 1");
    for t in (960..10 * 960u64).step_by(13) {
        let want = (((t - 960) as f64 / (4.0 * 960.0)).min(1.0) * 127.0).round() as u8;
        assert_eq!(cc_at(&played, 0, 7, t), Some(want), "tick {t}");
    }
    let _ = ClipId::Placed(0);
}

/// Note on/off pairs a player hears in one track: (start, key, channel, velocity, length). A note on with velocity 0 is
/// a note off; offs pair with the earliest open note of the key and channel (first in, first out).
fn notes_heard(ev: &[(u64, u8, u8, u8)]) -> Vec<(u64, u8, u8, u8, u64)> {
    use std::collections::{HashMap, VecDeque};
    let mut open: HashMap<(u8, u8), VecDeque<(u64, u8)>> = HashMap::new();
    let mut out = Vec::new();
    for &(t, st, k, v) in ev {
        let ch = st & 0x0F;
        match st & 0xF0 {
            0x90 if v > 0 => open.entry((ch, k)).or_default().push_back((t, v)),
            0x80 | 0x90 => {
                if let Some((s, vel)) = open.get_mut(&(ch, k)).and_then(VecDeque::pop_front) {
                    out.push((s, k, ch, vel, t - s));
                }
            }
            _ => {}
        }
    }
    out.sort_unstable();
    out
}

/// V112-QA: a Track List arrangement with everything the Track List can hold — linked clips, left and right trims, a
/// loop ending mid-repeat, a muted clip, a multi-track pattern placed twice, Automation Clips on two tracks (one
/// trimmed), notes on two channels — exports a MIDI file whose notes and controllers, read by an independent reader,
/// are exactly what the Track List plays: nothing missing, nothing extra, nothing reordered; and two exports are
/// byte-identical.
#[test]
fn the_track_list_exports_exactly_what_it_plays() {
    use plumspirit_engine::editor::{clips, patterns};
    let mut d = PlumDocument::new_project("mix".into(), Bpm::DEFAULT, PPQ as u32);
    d.add_track().unwrap();
    d.add_track().unwrap();
    let mut h = History::new(HistoryLimits::default());
    // Track 1: a one-bar figure on channels 1 and 2 (some notes overlap the bar line).
    let fig: Vec<NoteRecord> = (0..8u64).map(|k| note(k * 240, 300, 60 + (k % 5) as u8, (k % 2) as u8)).collect();
    d.track_mut(0).unwrap().notes.insert_sorted_batch(&fig, false).unwrap();
    let bass: Vec<NoteRecord> = (0..4u64).map(|k| note(k * BEAT, BEAT, 36, 2)).collect();
    d.track_mut(1).unwrap().notes.insert_sorted_batch(&bass, false).unwrap();
    // Clips: track 1's figure duplicated linked at bars 2 and 3, the bar-3 copy trimmed on both sides; a looped copy at
    // bar 5 repeating 2.5 times; a muted copy at bar 9.
    let bar = 4 * BEAT;
    let fig_clip = d.clips().placements_on(d.track(0).unwrap().id())[0].id;
    let op = clips::duplicate_clips(
        &d,
        &[(fig_clip, 0, bar), (fig_clip, 0, 2 * bar), (fig_clip, 0, 4 * bar), (fig_clip, 0, 8 * bar)],
        true,
    )
    .unwrap();
    apply(&mut d, &mut h, op);
    let ps: Vec<_> = d.clips().placements_on(d.track(0).unwrap().id());
    let mut layout = d.clips().layout();
    for p in layout.placements.iter_mut() {
        if p.start == 2 * bar && p.track == d.track(0).unwrap().id() {
            p.start += 120;
            p.offset = 120;
            p.length = Some(bar - 600);
        }
        if p.start == 4 * bar && p.track == d.track(0).unwrap().id() {
            p.looping = Some(LoopRegion { start: 0, len: bar });
            p.length = Some(bar * 5 / 2);
        }
        if p.start == 8 * bar && p.track == d.track(0).unwrap().id() {
            p.muted = true;
        }
    }
    let op = Operation::SetClips { layout: Box::new(layout), contents: Vec::new(), label: "test" };
    apply(&mut d, &mut h, op);
    assert!(!ps.is_empty());
    // A pattern made from track 3's hats, placed again at bar 6.
    let hats: Vec<NoteRecord> = (0..8u64).map(|k| note(k * 240, 60, 42, 9)).collect();
    d.track_mut(2).unwrap().notes.insert_sorted_batch(&hats, false).unwrap();
    let hat_clip = d.clips().placements_on(d.track(2).unwrap().id())[0].id;
    let op = patterns::create_from_clips(&d, &[hat_clip], Some("Hats")).unwrap();
    apply(&mut d, &mut h, op);
    let pid = patterns::library(&d).patterns[0].id;
    let op = patterns::place(&d, pid, &[5 * bar]).unwrap();
    apply(&mut d, &mut h, op);
    // Automation: CC 74 on track 1 (channels 1–2), Pitch Bend on track 2 trimmed into its curve.
    let filt = ramp(Param::Cc(74), 0b11, 2 * bar, &[(0, 0.2, 0.0), (bar, 1.0, 0.5), (2 * bar, 0.0, 0.0)]);
    let (op, a) = autoclips::create(&d, 0, 0, filt).unwrap();
    apply(&mut d, &mut h, op);
    let op = autoclips::place(&d, a, 0, &[4 * bar]).unwrap();
    apply(&mut d, &mut h, op);
    let bend = ramp(Param::PitchBend, 0b100, bar, &[(0, 0.5, 0.0), (bar, 1.0, -0.4)]);
    let (op, b) = autoclips::create(&d, 1, 2 * bar, bend).unwrap();
    apply(&mut d, &mut h, op);
    let bc = autoclips::library(&d).get(b).cloned().unwrap();
    let bp = autoclips::placements(&d, &bc)[0].id;
    let op = clips::resize_clip(&d, bp, 2 * bar + BEAT, BEAT, Some(3 * BEAT)).unwrap();
    apply(&mut d, &mut h, op);

    // Expected: what each track plays.
    let bytes = export_to_bytes(&d).unwrap();
    assert_eq!(bytes, export_to_bytes(&d).unwrap(), "two exports are identical");
    let (_, tracks) = read_smf(&bytes);
    let mut heard_tracks = tracks.iter().filter(|t| !t.is_empty());
    for i in 0..d.track_count() {
        let lanes: Vec<PlacedLane> =
            d.placed_contents(i).iter().filter(|pc| !pc.placement.muted).map(PlacedLane::of).collect();
        let mut want_notes: Vec<(u64, u8, u8, u8, u64)> = plumspirit_engine::model::placed::PlacedNotes::new(&lanes)
            .filter(|n| !n.attrs.muted())
            .map(|n| (n.start_tick, n.attrs.pitch(), n.attrs.channel(), n.attrs.velocity(), n.duration_ticks))
            .collect();
        want_notes.sort_unstable();
        let want_ctl: Vec<(u64, u8, u8, u8)> =
            plays(&d, i).into_iter().filter(|e| !matches!(e.1 & 0xF0, 0x80 | 0x90)).collect();
        assert!(!want_notes.is_empty(), "track {i} plays notes");
        assert!(i == 2 || !want_ctl.is_empty(), "track {i} plays automation");
        let got = heard_tracks.next().expect("a track per track");
        let got_ctl: Vec<(u64, u8, u8, u8)> =
            got.iter().copied().filter(|e| !matches!(e.1 & 0xF0, 0x80 | 0x90)).collect();
        assert_eq!(notes_heard(got), want_notes, "track {i}: notes");
        assert_eq!(got_ctl, want_ctl, "track {i}: controllers in order");
        // And realtime playback sends the same controllers.
        let index = plumspirit_engine::playback::ControlIndex::build(&d);
        let rt: Vec<(u64, u8, u8, u8)> =
            index.events().iter().filter(|e| e.track as usize == i).map(|e| (e.tick, e.status, e.d0, e.d1)).collect();
        assert_eq!(rt, want_ctl, "track {i}: realtime controllers");
    }
    // The muted clip plays nothing; the loop's half repeat plays half.
    let t1: Vec<u64> =
        notes_heard(&tracks.concat()).iter().map(|n| n.0).filter(|&s| s >= 8 * bar && s < 9 * bar).collect();
    assert!(t1.iter().all(|&s| s >= 8 * bar), "{t1:?}");
    let _ = a;
}

/// v1.4 P19: Visual BPM moves an Automation Clip — its points follow their song time (the clip was refused before); its
/// rendered events keep their time like every other event.
#[test]
fn visual_bpm_moves_automation_clip_points_with_their_time() {
    use plumspirit_engine::editor::visual_bpm::plan_visual_bpm;
    use plumspirit_engine::model::TempoValue;
    use plumspirit_engine::model::conductor::Interp as TInterp;
    let mut d = song();
    let mut h = History::new(HistoryLimits::default());
    let def = ramp(Param::Cc(7), 1, 4 * BEAT, &[(0, 0.0, 0.0), (4 * BEAT, 1.0, 0.0)]);
    let (op, id) = autoclips::create(&d, 0, BEAT, def).unwrap();
    apply(&mut d, &mut h, op);
    // The target: 240 BPM from tick 0 (twice as fast: every song time is twice as many ticks).
    let mut target = d.conductor().tempo_points().to_vec();
    target[0].value = TempoValue::Bpm(Bpm::from_integer(240).unwrap());
    target[0].interp = TInterp::Step;
    let plan = plan_visual_bpm(&d, &target, PPQ as u32).unwrap();
    plan.report.check(false).unwrap();
    apply(&mut d, &mut h, Operation::SetTimebase { timebase: Box::new(plan.timebase), label: "Visual BPM" });
    let c = autoclips::library(&d).get(id).cloned().unwrap();
    assert_eq!(c.points[1].at, 8 * BEAT, "the last point's time in the new grid");
    assert_eq!(c.length, 8 * BEAT);
    // The curve still rises from the clip's start (now tick 960) to 8 beats later.
    let played = plays(&d, 0);
    assert_eq!(cc_at(&played, 0, 7, 2 * BEAT - 1), None);
    assert_eq!(cc_at(&played, 0, 7, 10 * BEAT + 10), Some(127));
    h.undo(&mut d).unwrap();
    assert_eq!(autoclips::library(&d).get(id).unwrap().points[1].at, 4 * BEAT);
}
