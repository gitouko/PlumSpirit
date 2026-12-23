//! v1.4 parity S26 / S27 (contract §014): Gate Shaper — Spiderweb 1.8.3's gate edits through the real tool pipeline
//! (selection → kernel → commit): identity by default, every function changes a fixture the way the upstream rule says,
//! the shared four are added, Wrapped slices route to Subchannels, "Each track on its own" separates rows, and the
//! count only changes where the rule says (trim, wrap, fill-gap duplicates).

mod v12_support;
use plumspirit_engine::model::{NoteRecord, SubchannelId};
use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::param::ParamValue;
use v12_support::*;

const ID: &str = "gate_shaper";

/// One key row: 0–60, 60–100, 100–170 touching; a hole; 400–420, 440–460.
fn row() -> Vec<NoteRecord> {
    vec![rec(0, 60, 60, 100), rec(60, 40, 60, 90), rec(100, 70, 60, 80), rec(400, 20, 60, 70), rec(440, 20, 60, 60)]
}

fn go(notes: &[NoteRecord], set: &[(&str, ParamValue)]) -> Notes {
    let mut v = run(&doc_subs(notes, 8), ID, &values(ID, set)).unwrap();
    v.sort_unstable();
    v
}

fn spans(n: &Notes) -> Vec<(u64, u64)> {
    n.iter().map(|x| (x.0, x.0 + x.1)).collect()
}

fn on(k: &str) -> (&str, ParamValue) {
    (k, ParamValue::Bool(true))
}

#[test]
fn twelve_functions_and_the_shared_four() {
    let def = definition::find(ID).unwrap();
    let own: Vec<_> = def.functions.iter().filter(|f| !f.mandatory).collect();
    assert_eq!(own.len(), 12);
    assert_eq!(def.functions.len(), 16);
    let names: Vec<&str> = own.iter().map(|f| f.name).collect();
    assert_eq!(
        names,
        [
            "Fill gaps", "Gate-aware flip", "Run trim", "Wrapped slices", "Sustain", "Gate extend", "Gate subtract",
            "Channel per strip", "Fold Subchannels", "Gate range", "Gate-sensitive merge", "Mould (cut by notes)"
        ]
    );
}

#[test]
fn the_defaults_change_nothing() {
    let mut src: Notes =
        row().iter().map(|r| (r.start_tick, r.duration_ticks, r.attrs.pitch(), r.attrs.velocity(), 0, 0)).collect();
    src.sort_unstable();
    assert_eq!(go(&row(), &[]), src);
}

#[test]
fn every_function_changes_the_row_as_spiderweb_does() {
    // Fill gaps (right): the 170–400 and 420–440 holes close.
    assert_eq!(spans(&go(&row(), &[on("n01")])), [(0, 60), (60, 100), (100, 400), (400, 440), (440, 460)]);
    // Gate-aware flip: the usual gap here is 0 → runs 0–170 (mirrored) and
    // the two short notes alone… 400 and 440 are 20 apart (> 1): runs of one.
    assert_eq!(spans(&go(&row(), &[on("n02")])), [(0, 70), (70, 110), (110, 170), (400, 420), (440, 460)]);
    // Run trim 50 % from the start: 170 → 85 (60 + 25); each short run 10.
    assert_eq!(spans(&go(&row(), &[on("n03")])), [(0, 60), (60, 85), (400, 410), (440, 450)]);
    // Wrapped slices (Even, 2): the whole row 0–460 cut at 230.
    let w = go(&row(), &[on("n04"), ("n04.slices", ParamValue::Int(2)), ("n04.round", ParamValue::Float(0.0))]);
    assert_eq!(spans(&w), [(0, 60), (60, 100), (100, 170), (400, 420), (440, 460)]);
    assert_eq!(w.iter().map(|x| x.4).collect::<Vec<_>>(), [0, 0, 0, 1, 1]);
    // Sustain: the usual gap (0) + 1 → the touching run is held to 170.
    assert_eq!(spans(&go(&row(), &[on("n05")])), [(0, 170), (60, 170), (100, 170), (400, 420), (440, 460)]);
    // Gate extend 50 %: never into the next note on the key.
    assert_eq!(spans(&go(&row(), &[on("n06")])), [(0, 60), (60, 100), (100, 205), (400, 430), (440, 470)]);
    // Gate subtract (ends, 10 ticks).
    assert_eq!(spans(&go(&row(), &[on("n07")])), [(0, 50), (60, 90), (100, 160), (400, 410), (440, 450)]);
}

#[test]
fn rows_are_keys_across_tracks_unless_each_track_is_on_its_own() {
    // Two Subchannels of one track behave as one row (keys, not colours).
    let mut a = rec(0, 10, 60, 100);
    let mut b = rec(50, 10, 60, 100);
    a.sub = SubchannelId(0);
    b.sub = SubchannelId(3);
    let v = go(&[a.clone(), b.clone()], &[on("n01")]);
    assert_eq!(spans(&v), [(0, 50), (50, 60)]);
    assert_eq!(v.iter().map(|x| x.4).collect::<Vec<_>>(), [0, 3], "Subchannels kept");
    // Different keys never meet.
    let c = rec(50, 10, 61, 100);
    assert_eq!(spans(&go(&[a, c], &[on("n01")])), [(0, 10), (50, 60)]);
}

#[test]
fn later_functions_see_the_earlier_ones() {
    // Fill gaps then Gate subtract: every former gap becomes a 10-tick gap.
    assert_eq!(spans(&go(&row(), &[on("n01"), on("n07")])), [(0, 50), (60, 90), (100, 390), (400, 430), (440, 450)]);
}

#[test]
fn fold_subchannels_moves_notes_to_the_first_ones() {
    // Four Subchannels of one track, In a row to two: 0, 1 → 0; 2, 3 → 1.
    let notes: Vec<NoteRecord> = (0..4u32)
        .map(|k| {
            let mut r = rec(u64::from(k) * 100, 50, 60 + k as u8, 100);
            r.sub = SubchannelId(k);
            r
        })
        .collect();
    let v = go(&notes, &[on("n09"), ("n09.count", ParamValue::Int(2))]);
    assert_eq!(v.iter().map(|x| x.4).collect::<Vec<_>>(), [0, 0, 1, 1]);
    let v = go(&notes, &[on("n09"), ("n09.count", ParamValue::Int(2)), ("n09.how", ParamValue::Int(1))]);
    assert_eq!(v.iter().map(|x| x.4).collect::<Vec<_>>(), [0, 1, 0, 1]);
}

/// v1.4 parity S07 (Spiderweb 1.8.3 `gaterange.py`): n10 Gate range — a two-beat note cut into back-to-back notes whose
/// gate goes from 1/8 to 1/4 beat in Steps: 120 ticks until y passes 50/121 (u = 0.413 of 1,920 = tick 793), the note
/// under way there runs out at 840, then 240; the last square's middle is past the note (dropped) unless Fit stretches
/// the last.
#[test]
fn gate_range_cuts_runs_into_growing_gates() {
    let n = vec![rec(0, 1920, 60, 100)];
    let set = [
        ("n10", ParamValue::Bool(true)),
        ("n10.gate", ParamValue::Float(0.125)),
        ("n10.to", ParamValue::Float(0.25)),
        ("n10.halves", ParamValue::Bool(true)),
    ];
    let v = go(&n, &set);
    let spans: Vec<(u64, u64)> = v.iter().map(|x| (x.0, x.0 + x.1)).collect();
    let mut want: Vec<(u64, u64)> = (0..7).map(|k| (k * 120, k * 120 + 120)).collect();
    want.extend((0..4).map(|k| (840 + k * 240, 1080 + k * 240)));
    assert_eq!(spans, want);
    let mut fit = set.to_vec();
    fit.push(("n10.fit", ParamValue::Bool(true)));
    let f = go(&n, &fit);
    assert_eq!(f.last().map(|x| x.0 + x.1), Some(1920));
}

/// v1.4 parity S07 (Spiderweb 1.8.3 `gaterange.py`, `custom_chop.chop_rows`, `exact_squares`): Each run by itself runs
/// the whole graph over each run (a run on key 60 at 0 … 960 and one on key 62 at 960 … 1,920 get the same gates, 1/8 →
/// 1/4 beat with no Steps: 120, 135, 152, 171, 192, 217, the last sticking out to 987); Exact ends share the 27 ticks
/// too many off as evenly as can be (0, 5, 6, 5, 6, 5) so each run ends exactly.
#[test]
fn gate_range_each_run_by_itself_and_exact_ends() {
    let n = vec![rec(0, 960, 60, 100), rec(960, 960, 62, 100)];
    let set = [
        ("n10", ParamValue::Bool(true)),
        ("n10.gate", ParamValue::Float(0.125)),
        ("n10.to", ParamValue::Float(0.25)),
        ("n10.rows", ParamValue::Bool(true)),
    ];
    let by_key = |v: &Notes, k: u8| -> Vec<(u64, u64)> {
        let mut s: Vec<(u64, u64)> = v.iter().filter(|x| x.2 == k).map(|x| (x.0, x.0 + x.1)).collect();
        s.sort_unstable();
        s
    };
    let plain = [(0, 120), (120, 255), (255, 407), (407, 578), (578, 770), (770, 987)];
    let v = go(&n, &set);
    assert_eq!(by_key(&v, 60), plain);
    let moved: Vec<(u64, u64)> = plain.iter().map(|(a, b)| (a + 960, b + 960)).collect();
    assert_eq!(by_key(&v, 62), moved);
    let mut exact = set.to_vec();
    exact.push(("n10.exact", ParamValue::Bool(true)));
    let e = go(&n, &exact);
    let want = [(0, 120), (120, 250), (250, 396), (396, 562), (562, 748), (748, 960)];
    assert_eq!(by_key(&e, 60), want);
    let moved: Vec<(u64, u64)> = want.iter().map(|(a, b)| (a + 960, b + 960)).collect();
    assert_eq!(by_key(&e, 62), moved);
}

/// v1.4 P45 parity S30 (Spiderweb 1.8.3 `merge.up_down_plan`): Merge Up — Subchannel 1 (the lowest note: keys 60–61
/// over 0 … 960) is cut where Subchannel 0's notes change (480) and each piece slides up until its top is right under
/// them: under key 70 (+8) then under key 66 (+4). Down: Subchannel 0 (the highest) comes down onto key 62 both times.
#[test]
fn gate_sensitive_merge_up_and_down_cuts_and_slides_the_pieces() {
    let on = |sub: u32, r: NoteRecord| NoteRecord { sub: SubchannelId(sub), ..r };
    let n = vec![
        on(0, rec(0, 480, 70, 100)),
        on(0, rec(480, 480, 66, 100)),
        on(1, rec(0, 960, 60, 100)),
        on(1, rec(0, 960, 61, 100)),
    ];
    let spans = |v: Notes| -> Vec<(u64, u64, u8, u32)> {
        let mut s: Vec<_> = v.iter().map(|x| (x.0, x.0 + x.1, x.2, x.4)).collect();
        s.sort_unstable();
        s
    };
    let set = |way: u32| {
        [("n11", ParamValue::Bool(true)), ("n11.by", ParamValue::Int(1)), ("n11.way", ParamValue::Choice(way))]
    };
    assert_eq!(
        spans(go(&n, &set(2))),
        vec![
            (0, 480, 68, 1),
            (0, 480, 69, 1),
            (0, 480, 70, 0),
            (480, 960, 64, 1),
            (480, 960, 65, 1),
            (480, 960, 66, 0),
        ]
    );
    assert_eq!(spans(go(&n, &set(3))), vec![(0, 480, 62, 0), (0, 960, 60, 1), (0, 960, 61, 1), (480, 960, 62, 0),]);
}

/// v1.4 parity S30 (Spiderweb 1.8.3 `merge.py`): n11 Gate-sensitive merge — Subchannel 1 (earliest) slides right: its
/// key-60 row's end meets Subchannel 0's first start there (720 later); key 62 has nothing to meet and slides by that
/// smallest slide too (or stays). To the left the latest group (Subchannel 0) slides back onto Subchannel 1's last end.
#[test]
fn gate_sensitive_merge_slides_each_key_row_until_it_meets() {
    let on = |sub: u32, r: NoteRecord| NoteRecord { sub: SubchannelId(sub), ..r };
    let n = vec![on(0, rec(960, 240, 60, 100)), on(1, rec(0, 240, 60, 100)), on(1, rec(0, 240, 62, 100))];
    let base = [("n11", ParamValue::Bool(true)), ("n11.by", ParamValue::Int(1))];
    let spans = |v: Notes| -> Vec<(u64, u64, u8, u32)> {
        let mut s: Vec<_> = v.iter().map(|x| (x.0, x.0 + x.1, x.2, x.4)).collect();
        s.sort_unstable();
        s
    };
    assert_eq!(spans(go(&n, &base)), vec![(720, 960, 60, 1), (720, 960, 62, 1), (960, 1200, 60, 0)]);
    let mut stay = base.to_vec();
    stay.push(("n11.rest", ParamValue::Bool(false)));
    assert_eq!(spans(go(&n, &stay)), vec![(0, 240, 62, 1), (720, 960, 60, 1), (960, 1200, 60, 0)]);
    let mut left = base.to_vec();
    left.push(("n11.way", ParamValue::Int(1)));
    assert_eq!(spans(go(&n, &left)), vec![(0, 240, 60, 1), (0, 240, 62, 1), (240, 480, 60, 0)]);
}

/// v1.4 parity S31 (Spiderweb 1.8.3 `mould.py`): n12 Mould — Subchannel 0's notes on key 60 at 0–100 and 400–500 are
/// walls (inside: 100–400); a Subchannel-1 note 0–600 keeps 100–400 inside, or what lies outside the gap; a part under
/// a quarter of its note is dropped; key 62 has no walls: all outside.
#[test]
fn mould_cuts_notes_at_the_walls() {
    let on = |sub: u32, r: NoteRecord| NoteRecord { sub: SubchannelId(sub), ..r };
    let n = vec![
        on(0, rec(0, 100, 60, 100)),
        on(0, rec(400, 100, 60, 100)),
        on(1, rec(0, 600, 60, 100)),
        on(1, rec(0, 600, 62, 100)),
    ];
    let base = [("n12", ParamValue::Bool(true)), ("n12.by", ParamValue::Int(1))];
    let spans = |v: Notes| -> Vec<(u64, u64, u8, u32)> {
        let mut s: Vec<_> = v.iter().map(|x| (x.0, x.0 + x.1, x.2, x.4)).collect();
        s.sort_unstable();
        s
    };
    assert_eq!(spans(go(&n, &base)), vec![(0, 100, 60, 0), (100, 400, 60, 1), (400, 500, 60, 0)]);
    let mut out = base.to_vec();
    out.push(("n12.keep", ParamValue::Int(1)));
    out.push(("n12.cutter", ParamValue::Bool(false)));
    // Outside = everything but the gap (the walls' own stretch too, as Spiderweb's mould_cut): 0–100 is a sixth of the
    // note (under a quarter: dropped), 400–600 a third (kept).
    assert_eq!(spans(go(&n, &out)), vec![(0, 600, 62, 1), (400, 600, 60, 1)]);
}
