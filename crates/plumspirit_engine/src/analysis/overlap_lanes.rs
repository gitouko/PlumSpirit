//! v1.1 V11-MIC-02 — the Automatic Overlap View (contract §007B).
//!
//! Notes that sound at the same time on the same key hide each other in the Piano Roll. This module derives
//! presentation **lanes** for them without storing anything: lane 0 is the note that is visible anyway, lanes 1, 2, …
//! are the notes stacked on top of it.
//!
//! # Definition
//!
//! A note sounds over the half-open interval `[start, start + gate)`. Two notes **overlap** when their intervals
//! intersect for a positive duration and they are in the same group of the chosen [`OverlapScope`] (by default the same
//! key; optionally the same key and channel, or all pitches).
//!
//! * A note ending exactly where another starts does **not** overlap it.
//! * A zero-gate note sounds over an empty interval: it never overlaps
//!   anything, is always in lane 0 and does not count towards a stack.
//! * Equal starts are ordered by the stored order (the store's sort order), so the result is deterministic.
//!
//! # Allocation
//!
//! A sweep in stored (start) order keeps, per group, the sounding notes in a min-heap by end and the free lanes in a
//! min-heap: a note takes the lowest free lane, so nested intervals, equal starts and long sustained notes all get
//! distinct lanes while they sound together. `O(n log n)`, no pairwise comparison.
//!
//! * **Stack** at a tick = notes of one group sounding there. `max_stack` is the largest stack seen (the polyphony of
//!   the worst key), never the number of pairs.
//! * **Pairs** = unordered pairs of overlapping notes (`k` notes sounding
//!   together are `k (k − 1) / 2` pairs), counted when the later note starts.
//!
//! Lanes are derived data: they may change after an edit and never alter a note's identity, layer or anything saved.
//! The Piano Roll assigns them for the notes in view (a viewport query), so their cost follows the view.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

/// Which notes can hide each other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverlapScope {
    /// Same key (any channel): what would visually obscure another note.
    #[default]
    SameKey,
    /// Same key and the same MIDI channel.
    SameKeyAndChannel,
    /// Any key: notes sounding at the same time anywhere in the group.
    AllPitches,
}

impl OverlapScope {
    pub const ALL: [OverlapScope; 3] =
        [OverlapScope::SameKey, OverlapScope::SameKeyAndChannel, OverlapScope::AllPitches];

    pub fn label(self) -> &'static str {
        match self {
            OverlapScope::SameKey => "Same Key",
            OverlapScope::SameKeyAndChannel => "Same Key and Channel",
            OverlapScope::AllPitches => "All Pitches",
        }
    }

    /// Settings key.
    pub fn key(self) -> &'static str {
        match self {
            OverlapScope::SameKey => "same_key",
            OverlapScope::SameKeyAndChannel => "same_key_channel",
            OverlapScope::AllPitches => "all_pitches",
        }
    }

    pub fn from_key(k: &str) -> Option<OverlapScope> {
        OverlapScope::ALL.into_iter().find(|s| s.key() == k)
    }

    fn group(self, key: u8, channel: u8) -> u16 {
        match self {
            OverlapScope::SameKey => u16::from(key),
            OverlapScope::SameKeyAndChannel => u16::from(key) << 4 | u16::from(channel & 0x0F),
            OverlapScope::AllPitches => 0,
        }
    }
}

/// One note for the sweep, in stored order (by start).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneNote {
    pub start: u64,
    pub gate: u64,
    pub key: u8,
    pub channel: u8,
}

/// The lanes of a sweep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverlapLanes {
    /// Lane of each input note (0 = not stacked on another).
    pub lanes: Vec<u32>,
    /// Largest number of notes of one group sounding together (0 for no sounding note, 1 when nothing overlaps).
    pub max_stack: u32,
    /// Unordered overlapping pairs.
    pub pairs: u64,
    /// Notes in a lane above 0.
    pub stacked: usize,
}

#[derive(Default)]
struct Group {
    /// Sounding notes: (end, lane).
    active: BinaryHeap<Reverse<(u64, u32)>>,
    /// Lanes given back (lowest first).
    free: BinaryHeap<Reverse<u32>>,
    /// Lanes ever used (the next new lane).
    used: u32,
}

/// Assigns lanes to `notes` (they must be in start order; equal starts keep
/// their order). Panics in debug builds when they are not.
pub fn assign_lanes(notes: &[LaneNote], scope: OverlapScope) -> OverlapLanes {
    let mut out = OverlapLanes { lanes: Vec::with_capacity(notes.len()), ..OverlapLanes::default() };
    let mut groups: HashMap<u16, Group> = HashMap::new();
    let mut last = 0u64;
    for n in notes {
        debug_assert!(n.start >= last, "notes must be in start order");
        last = n.start;
        if n.gate == 0 {
            out.lanes.push(0);
            continue;
        }
        let g = groups.entry(scope.group(n.key, n.channel)).or_default();
        // Notes ended at or before this start no longer sound (touching is not an overlap): their lanes are free again.
        while let Some(&Reverse((end, lane))) = g.active.peek() {
            if end > n.start {
                break;
            }
            g.active.pop();
            g.free.push(Reverse(lane));
        }
        out.pairs += g.active.len() as u64;
        let lane = match g.free.pop() {
            Some(Reverse(l)) => l,
            None => {
                g.used += 1;
                g.used - 1
            }
        };
        g.active.push(Reverse((n.start.saturating_add(n.gate), lane)));
        out.max_stack = out.max_stack.max(g.active.len() as u32);
        if lane > 0 {
            out.stacked += 1;
        }
        out.lanes.push(lane);
    }
    out
}

/// The notes of one group sounding at `tick` (`[start, end)` holds `tick`).
pub fn stack_at(notes: &[LaneNote], scope: OverlapScope, key: u8, channel: u8, tick: u64) -> usize {
    let want = scope.group(key, channel);
    notes
        .iter()
        .filter(|n| scope.group(n.key, n.channel) == want && n.start <= tick && tick < n.start.saturating_add(n.gate))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(start: u64, gate: u64, key: u8, channel: u8) -> LaneNote {
        LaneNote { start, gate, key, channel }
    }

    /// Brute force: lanes are valid when no two overlapping notes share one, and each note's lane is the lowest not
    /// used by an earlier overlapping note still sounding; pairs counted pairwise.
    fn check(notes: &[LaneNote], scope: OverlapScope) -> OverlapLanes {
        let r = assign_lanes(notes, scope);
        let mut pairs = 0u64;
        for (i, a) in notes.iter().enumerate() {
            for (j, b) in notes.iter().enumerate().skip(i + 1) {
                let same = scope.group(a.key, a.channel) == scope.group(b.key, b.channel);
                let meet = a.gate > 0 && b.gate > 0 && a.start < b.start + b.gate && b.start < a.start + a.gate;
                if same && meet {
                    pairs += 1;
                    assert_ne!(r.lanes[i], r.lanes[j], "notes {i} and {j} overlap: {notes:?}");
                }
            }
        }
        assert_eq!(r.pairs, pairs);
        r
    }

    #[test]
    fn touching_is_not_an_overlap_and_zero_gates_never_stack() {
        let v = [n(0, 10, 60, 0), n(10, 10, 60, 0), n(10, 0, 60, 0), n(15, 0, 60, 0)];
        let r = check(&v, OverlapScope::SameKey);
        assert_eq!(r.lanes, vec![0, 0, 0, 0]);
        assert_eq!((r.max_stack, r.pairs, r.stacked), (1, 0, 0));
    }

    #[test]
    fn nested_equal_starts_long_notes_and_duplicates() {
        // A long note, two nested ones, an exact duplicate and an equal start.
        let v = [
            n(0, 1000, 60, 0),
            n(0, 1000, 60, 0), // duplicate
            n(0, 10, 60, 0),   // equal start
            n(100, 50, 60, 0), // nested
            n(120, 10, 60, 0), // nested twice
            n(500, 10, 60, 0), // after the nested ones: lane 2 is free again
        ];
        let r = check(&v, OverlapScope::SameKey);
        assert_eq!(r.lanes, vec![0, 1, 2, 2, 3, 2]);
        assert_eq!(r.max_stack, 4, "0, 0 (dup), 100 and 120 sound at 125");
        assert_eq!(stack_at(&v, OverlapScope::SameKey, 60, 0, 125), 4);
        assert_eq!(r.stacked, 5);
        // Pairs: the long two with everything (2·4 + 1), 100–120: 1.
        assert_eq!(r.pairs, 9 + 1);
    }

    #[test]
    fn same_key_on_different_channels_follows_the_scope() {
        let v = [n(0, 100, 60, 0), n(0, 100, 60, 1), n(50, 100, 61, 0)];
        let key = check(&v, OverlapScope::SameKey);
        assert_eq!(key.lanes, vec![0, 1, 0]);
        let chan = check(&v, OverlapScope::SameKeyAndChannel);
        assert_eq!(chan.lanes, vec![0, 0, 0]);
        assert_eq!(chan.pairs, 0);
        let all = check(&v, OverlapScope::AllPitches);
        assert_eq!(all.lanes, vec![0, 1, 2]);
        assert_eq!((all.max_stack, all.pairs), (3, 3));
    }

    #[test]
    fn billion_tick_positions_and_saturating_ends() {
        let b = 4_000_000_000_000u64;
        let v = [
            n(b, 10, 60, 0),
            n(b + 5, 10, 60, 0),
            n(b + 10, 10, 60, 0),
            n(u64::MAX - 5, 100, 60, 0), // end saturates at u64::MAX
            n(u64::MAX - 1, 1, 60, 0),
        ];
        let r = assign_lanes(&v, OverlapScope::SameKey);
        assert_eq!(r.lanes, vec![0, 1, 0, 0, 1]);
        assert_eq!(r.pairs, 3);
    }

    /// Many random notes against the brute-force check (lanes valid and
    /// lowest-free, pairs exact), and a black-MIDI-sized stack in n log n.
    #[test]
    fn random_sweeps_match_brute_force_and_scale() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = |m: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % m
        };
        for _ in 0..40 {
            let mut v: Vec<LaneNote> =
                (0..300).map(|_| n(rnd(2_000), rnd(300), 60 + rnd(3) as u8, rnd(2) as u8)).collect();
            v.sort_by_key(|a| a.start);
            for s in OverlapScope::ALL {
                check(&v, s);
            }
        }
        // 1,000,000 notes stacked 1,000 deep on one key.
        let big: Vec<LaneNote> = (0..1_000_000u64).map(|i| n(i, 1_000, 60, 0)).collect();
        let t = std::time::Instant::now();
        let r = assign_lanes(&big, OverlapScope::SameKey);
        assert_eq!(r.max_stack, 1_000);
        assert_eq!(*r.lanes.iter().max().unwrap(), 999);
        assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
    }
}
