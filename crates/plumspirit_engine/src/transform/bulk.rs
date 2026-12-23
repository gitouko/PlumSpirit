//! Passes over all the notes of a large run on several threads: sorting, and a per-note rule applied to every note.
//! Small runs stay on the calling thread; the results never depend on the number of threads.

use super::{Output, PointKernel, TNote, TransformError};
use crate::par;
use std::cmp::Ordering;
use std::sync::atomic::{AtomicBool, Ordering as Memory};

/// Notes per job: they fit the processor's own cache with their results.
const PART: usize = 1 << 13;
/// Notes per separately sorted block and per merged range.
const BLOCK: usize = 1 << 15;

/// Sorts by `full` (a total order), whose first key is `major`. Notes mostly arrive in `major` order (the store's own
/// order, which most tools keep): then only the notes sharing a `major` key are sorted. The fastest way for any other
/// order needs a second list of the same size for a moment; without `room` for it, `v` is sorted in place.
pub(super) fn sort<T: Copy + Send + Sync, K: PartialOrd>(
    v: &mut [T], room: bool, major: impl Fn(&T) -> K + Sync, full: impl Fn(&T, &T) -> Ordering + Sync,
) {
    let threads = par::threads(v.len());
    let unsorted = AtomicBool::new(false);
    par::each(v.chunks_mut(BLOCK), threads, |block| {
        if !unsorted.load(Memory::Relaxed) && !sort_ties(block, &major, &full) {
            unsorted.store(true, Memory::Relaxed);
        }
    });
    if !unsorted.into_inner() && join_blocks(v, BLOCK, &major, &full) {
        return;
    }
    if v.len() <= BLOCK || !room || !sort_blocks(v, threads, &major, &full) {
        sort_in_place(v, threads, &full);
    }
}

/// Splits `v` at its middle value and sorts the halves, each on threads of its own.
fn sort_in_place<T: Send>(v: &mut [T], threads: usize, full: &(impl Fn(&T, &T) -> Ordering + Sync)) {
    if threads < 2 || v.len() <= BLOCK {
        return v.sort_unstable_by(full);
    }
    let (low, _, high) = v.select_nth_unstable_by(v.len() / 2, full);
    std::thread::scope(|scope| {
        scope.spawn(|| sort_in_place(low, threads / 2, full));
        sort_in_place(high, threads - threads / 2, full);
    });
}

/// [`join`] at every block's end; `false` when one starts before the block in front of it ends.
fn join_blocks<T: Copy + Send + Sync, K: PartialOrd>(
    v: &mut [T], block: usize, major: impl Fn(&T) -> K + Sync, full: impl Fn(&T, &T) -> Ordering + Sync,
) -> bool {
    let mut at = block;
    while at < v.len() {
        let Some(done) = join(v, at, &major, &full) else {
            return false;
        };
        at = (at + block).max(done.next_multiple_of(block));
    }
    true
}

/// Sorts what shares a `major` key across place `at` of a list whose parts are sorted, and returns where that ends;
/// `None` when the parts at `at` overlap.
pub(super) fn join<T: Copy + Send + Sync, K: PartialOrd>(
    v: &mut [T], at: usize, major: impl Fn(&T) -> K + Sync, full: impl Fn(&T, &T) -> Ordering + Sync,
) -> Option<usize> {
    let key = major(&v[at]);
    let before = major(&v[at - 1]);
    if before != key {
        return (before < key).then_some(at);
    }
    let same = |x: &&T| major(x) == key;
    let from = at - v[..at].iter().rev().take_while(same).count();
    let to = at + v[at..].iter().take_while(same).count();
    let run = &mut v[from..to];
    if run.len() <= BLOCK || !sort_blocks(run, par::threads(run.len()), &major, &full) {
        run.sort_unstable_by(&full);
    }
    Some(to)
}

/// Sorts the notes that share a `major` key in a list sorted by it; `false` when the list turns out not to be.
pub(super) fn sort_ties<T, K: PartialOrd>(
    v: &mut [T], major: impl Fn(&T) -> K, full: impl Fn(&T, &T) -> Ordering,
) -> bool {
    let mut from = 0;
    let Some(mut key) = v.first().map(&major) else {
        return true;
    };
    for to in 1..=v.len() {
        let next = v.get(to).map(&major);
        if next.as_ref() == Some(&key) {
            continue;
        }
        if to - from > 1 {
            v[from..to].sort_unstable_by(&full);
        }
        if let Some(next) = next {
            if next < key {
                return false;
            }
            key = next;
            from = to;
        }
    }
    true
}

/// Sorts `v` block by block and merges the blocks. Tools emit the copies of a note close together or whole copies of
/// the selection one after another, so only a few blocks overlap anywhere. `false` (`v` holds the same values) when
/// there is no memory for the merged list.
fn sort_blocks<T: Copy + Send + Sync, K: PartialOrd>(
    v: &mut [T], threads: usize, major: &(impl Fn(&T) -> K + Sync), full: &(impl Fn(&T, &T) -> Ordering + Sync),
) -> bool {
    // A bound on the blocks keeps finding the ranges cheap.
    let block = BLOCK.max(v.len().div_ceil(4096));
    par::each_with(v.chunks_mut(block), threads, Piles::default, |piles, b| {
        if !piles.sort(b, major, full) {
            b.sort_unstable_by(full);
        }
    });
    let blocks: Vec<&[T]> = v.chunks(block).collect();
    let ranges = ranges_of(&blocks, full);
    let merged = par::map(ranges.len(), threads, |r| {
        let mut out = crate::memory::try_vec(size_of_range(&ranges[r]))?;
        merge_into(&ranges[r], full, |x| out.push(x));
        Some(out)
    });
    let Some(merged) = merged.into_iter().collect::<Option<Vec<Vec<T>>>>() else {
        return false;
    };
    let mut rest = &mut v[..];
    let copies: Vec<(&mut [T], Vec<T>)> = merged
        .into_iter()
        .map(|r| {
            let (to, more) = std::mem::take(&mut rest).split_at_mut(r.len());
            rest = more;
            (to, r)
        })
        .collect();
    par::each(copies.into_iter(), threads, |(to, from)| {
        to.copy_from_slice(&from);
    });
    true
}

/// Sorted lists a block is dealt into. A tool that makes `k` copies of each note emits `k` interleaved lists that are
/// in order already: finding them takes one look at most values, where sorting takes about fifteen.
struct Piles<T>(Vec<Vec<T>>);

impl<T> Default for Piles<T> {
    fn default() -> Self {
        Piles(Vec::new())
    }
}

impl<T: Copy> Piles<T> {
    /// More piles than this and sorting is as good.
    const MOST: usize = 12;

    /// Sorts `block`; `false` (nothing done) when it is no mix of a few sorted lists.
    fn sort<K: PartialOrd>(
        &mut self, block: &mut [T], major: impl Fn(&T) -> K, full: impl Fn(&T, &T) -> Ordering,
    ) -> bool {
        let piles = &mut self.0;
        piles.iter_mut().for_each(Vec::clear);
        // The key at the end of each pile in use.
        let mut tails: Vec<K> = Vec::with_capacity(Self::MOST);
        let mut last = 0;
        for x in block.iter() {
            let key = major(x);
            // The next copy of the same note, or the first of the next one.
            let next = if last + 1 < tails.len() { last + 1 } else { 0 };
            last = if tails.get(next).is_some_and(|t| *t <= key) {
                next
            } else if let Some(p) = tails.iter().position(|t| *t <= key) {
                p
            } else {
                let p = tails.len();
                if p == Self::MOST {
                    return false;
                }
                if piles.len() == p {
                    piles.push(Vec::new());
                }
                tails.push(key);
                piles[p].push(*x);
                last = p;
                continue;
            };
            piles[last].push(*x);
            tails[last] = key;
        }
        let used = &mut piles[..tails.len()];
        for pile in &mut *used {
            sort_ties(pile, &major, &full);
        }
        let lists: Vec<&[T]> = used.iter().map(|p| &p[..]).collect();
        let mut to = block.iter_mut();
        merge_into(&lists, full, |x| {
            if let Some(place) = to.next() {
                *place = x;
            }
        });
        true
    }
}

/// The parts of sorted `lists` that go together, in order: every value of a range comes before the next range's.
fn ranges_of<'a, T: Copy>(lists: &[&'a [T]], full: impl Fn(&T, &T) -> Ordering) -> Vec<Vec<&'a [T]>> {
    let total: usize = lists.iter().map(|l| l.len()).sum();
    // Values that split the result into about equal ranges.
    let step = BLOCK / 8;
    let mut samples: Vec<T> = lists.iter().flat_map(|l| l.iter().skip(step / 2).step_by(step).copied()).collect();
    samples.sort_unstable_by(&full);
    let ranges = total.div_ceil(BLOCK).min(samples.len() + 1).max(1);
    let splits: Vec<T> = (1..ranges).map(|r| samples[r * samples.len() / ranges]).collect();
    let mut pieces: Vec<Vec<&[T]>> = (0..ranges).map(|_| Vec::new()).collect();
    for list in lists {
        let mut rest = *list;
        while let Some(first) = rest.first() {
            let r = splits.partition_point(|s| full(s, first).is_le());
            let at = match splits.get(r) {
                Some(s) => rest.partition_point(|x| full(x, s).is_lt()),
                None => rest.len(),
            };
            let (now, more) = rest.split_at(at);
            pieces[r].push(now);
            rest = more;
        }
    }
    pieces
}

fn size_of_range<T>(pieces: &[&[T]]) -> usize {
    pieces.iter().map(|p| p.len()).sum()
}

/// Gives the values of sorted `lists` to `out` in order.
fn merge_into<T: Copy>(lists: &[&[T]], full: impl Fn(&T, &T) -> Ordering, mut out: impl FnMut(T)) {
    match lists {
        [] => {}
        [a] => a.iter().for_each(|x| out(*x)),
        [a, b] => {
            let (mut a, mut b) = (*a, *b);
            while let ([x, more_a @ ..], [y, more_b @ ..]) = (a, b) {
                if full(y, x).is_lt() {
                    out(*y);
                    b = more_b;
                } else {
                    out(*x);
                    a = more_a;
                }
            }
            a.iter().chain(b).for_each(|x| out(*x));
        }
        _ => {
            // A tree of matches: its root is the list with the smallest head,
            // and after taking it only the matches on its way up are replayed.
            let width = lists.len().next_power_of_two();
            let mut rest: Vec<&[T]> = lists.to_vec();
            rest.resize(width, &[]);
            let better = |rest: &[&[T]], a: usize, b: usize| match (rest[a], rest[b]) {
                ([x, ..], [y, ..]) => {
                    if full(y, x).is_lt() {
                        b
                    } else {
                        a
                    }
                }
                ([], _) => b,
                (_, []) => a,
            };
            let mut tree: Vec<usize> = vec![0; width];
            tree.extend(0..width);
            for i in (1..width).rev() {
                tree[i] = better(&rest, tree[2 * i], tree[2 * i + 1]);
            }
            while let [x, more @ ..] = rest[tree[1]] {
                out(*x);
                let taken = tree[1];
                rest[taken] = more;
                let mut i = (width + taken) / 2;
                while i > 0 {
                    tree[i] = better(&rest, tree[2 * i], tree[2 * i + 1]);
                    i /= 2;
                }
            }
        }
    }
}

/// What a rule did with one part of the notes.
#[derive(Default)]
struct Made {
    /// How many results stand at the start of the part.
    kept: usize,
    /// All the part's results, sorted, when they do not fit in it.
    more: Option<Vec<TNote>>,
    /// Anything else the rule sent out.
    side: Option<Box<Output>>,
}

/// What `rule` makes of `notes`; statistics and other results go to `out`. The results are in no particular order, the
/// rest is in the notes' order. The first note's error in order is returned.
pub(super) fn apply_rule(
    rule: &dyn PointKernel, mut notes: Vec<TNote>, out: &mut Output,
) -> Result<Vec<TNote>, TransformError> {
    let threads = par::threads(notes.len());
    let mut made: Vec<Result<Made, TransformError>> = Vec::new();
    made.resize_with(notes.len().div_ceil(PART), || Ok(Made::default()));
    let failed = AtomicBool::new(false);
    let sinks = par::each_with(
        notes.chunks_mut(PART).zip(&mut made),
        threads,
        || (out.fork(), Piles::default()),
        |(sink, piles), (part, made)| {
            // Parts are handed out in order, so every earlier one is being worked on or done.
            if !failed.load(Memory::Relaxed) {
                *made = rule_on_part(rule, part, sink, piles);
                failed.fetch_or(made.is_err(), Memory::Relaxed);
            }
        },
    );
    for (sink, _) in sinks {
        out.stats.add(&sink.stats);
    }
    let mut made = made.into_iter().collect::<Result<Vec<Made>, _>>()?;
    for side in made.iter_mut().filter_map(|m| m.side.take()) {
        out.append_side(*side);
    }
    let count = |m: &Made| m.more.as_ref().map_or(m.kept, Vec::len);
    let total: usize = made.iter().map(count).sum();
    // `out` itself holds at most notes that wait for the Shift policy.
    if total + out.len() > out.limit() {
        out.exceed();
        out.check()?;
    }
    if made.iter().any(|m| m.more.is_some()) {
        // The parts' results are merged at once: the run sorts them anyway.
        for (part, m) in notes.chunks(PART).zip(&mut made) {
            if m.more.is_none() {
                let mut few = part[..m.kept].to_vec();
                few.sort_unstable_by(super::output::canonical);
                m.more = Some(few);
            }
        }
        drop(notes);
        let lists: Vec<&[TNote]> = made.iter().filter_map(|m| m.more.as_deref()).collect();
        let ranges = ranges_of(&lists, super::output::canonical);
        let mut all = crate::memory::try_vec(total).ok_or_else(|| TransformError::out_of_memory(total))?;
        all.resize(total, TNote::default());
        let mut rest = &mut all[..];
        let jobs = ranges.iter().map(|range| {
            let (to, more) = std::mem::take(&mut rest).split_at_mut(size_of_range(range));
            rest = more;
            (range, to)
        });
        par::each(jobs, threads, |(range, to)| merge_slices(range, to));
        return Ok(all);
    }
    let mut at = 0;
    for (p, m) in made.iter().enumerate() {
        let from = p * PART;
        if at != from {
            notes.copy_within(from..from + m.kept, at);
        }
        at += m.kept;
    }
    notes.truncate(at);
    Ok(notes)
}

fn merge_slices(lists: &[&[TNote]], to: &mut [TNote]) {
    let mut to = to.iter_mut();
    merge_into(lists, super::output::canonical, |x| {
        if let Some(place) = to.next() {
            *place = x;
        }
    });
}

fn rule_on_part(
    rule: &dyn PointKernel, part: &mut [TNote], sink: &mut Output, piles: &mut Piles<TNote>,
) -> Result<Made, TransformError> {
    sink.poll()?;
    sink.notes.clear();
    sink.reserve(part.len())?;
    for n in part.iter() {
        rule.map(n, sink);
        sink.check()?;
    }
    let kept = sink.notes.len();
    let more = if kept <= part.len() {
        part[..kept].copy_from_slice(&sink.notes);
        None
    } else {
        if !piles.sort(&mut sink.notes, |n| (n.track, n.start), super::output::canonical) {
            sink.notes.sort_unstable_by(super::output::canonical);
        }
        let mut own = crate::memory::try_vec(kept).ok_or_else(|| TransformError::out_of_memory(kept))?;
        own.extend_from_slice(&sink.notes);
        Some(own)
    };
    let side = sink.take_side().map(Box::new);
    Ok(Made { kept, more, side })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(start: u64, pitch: u8) -> TNote {
        TNote { start, dur: 1, pitch, vel: 1, ..TNote::default() }
    }

    /// The parallel sort against the standard one: for the orders tools emit and for no order at all.
    #[test]
    fn every_input_order_sorts_like_the_standard_sort() {
        let mut x = 7u64;
        let mut rand = move |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        let n = 3 * BLOCK as u64 + 77;
        let plain: Vec<TNote> = (0..n).map(|i| note(i / 3, (i * 7 % 5) as u8)).collect();
        let copies = |k: u64, near: bool| -> Vec<TNote> {
            let of = |i: u64, c: u64| note(i / 2 + c * 1000, (i % 128) as u8);
            if near {
                (0..n / k).flat_map(|i| (0..k).map(move |c| of(i, c))).collect()
            } else {
                (0..k).flat_map(|c| (0..n / k).map(move |i| of(i, c))).collect()
            }
        };
        let mut lists = vec![
            plain.clone(),
            plain.iter().rev().copied().collect(),
            vec![note(5, 5); n as usize],
            (0..n).map(|_| note(rand(1 << 40), rand(128) as u8)).collect(),
            (0..n).map(|_| note(rand(40), rand(128) as u8)).collect(),
        ];
        for k in [2, 3, 9] {
            lists.push(copies(k, true));
            lists.push(copies(k, false));
        }
        for (i, mut list) in lists.into_iter().enumerate() {
            let mut want = list.clone();
            want.sort();
            let mut whole = list.clone();
            for threads in [1, 2, 5] {
                let mut v = list.clone();
                v.sort_unstable_by_key(|n| (n.start / 9000, n.pitch % 3));
                assert!(sort_blocks(&mut v, threads, &|n| n.start, &TNote::cmp));
                assert!(v == want, "list {i}, {threads} threads");
                assert!(sort_blocks(&mut list, threads, &|n| n.start, &TNote::cmp));
                assert!(list == want, "list {i}, {threads} threads");
            }
            let mut in_place = whole.clone();
            sort(&mut whole, true, |n| n.start, TNote::cmp);
            assert!(whole == want, "list {i}");
            sort_in_place(&mut in_place, 5, &TNote::cmp);
            assert!(in_place == want, "list {i} in place");
        }
    }
}
