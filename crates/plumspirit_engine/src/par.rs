//! Splitting work over the processor's threads (standard library only).
//!
//! Passes over every note of a large edit are memory-bound and independent per chunk, so they run on scoped threads:
//! nothing outlives the call, results keep their order, and a panic in a worker is the caller's panic. Small work stays
//! on the calling thread, where it is faster.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Threads for a pass over `notes` notes (1: stay on this thread). The count and its override
/// (`PLUMSPIRIT_MIDI_THREADS`) are the MIDI pipeline's; every thread gets enough notes to be worth starting.
pub(crate) fn threads(notes: usize) -> usize {
    const LEAST: usize = 1 << 16;
    let most = crate::midi::workers::threads_for(Some((notes as u64).saturating_mul(20)));
    let enough = if std::env::var_os("PLUMSPIRIT_MIDI_THREADS").is_some() { most } else { notes.div_ceil(LEAST) };
    most.min(enough).max(1)
}

fn run_workers<R: Send>(threads: usize, work: impl Fn() -> R + Sync) -> Vec<R> {
    std::thread::scope(|scope| {
        // The calling thread is one of the workers.
        let others: Vec<_> = (1..threads).map(|_| scope.spawn(&work)).collect();
        let mut out = vec![work()];
        for w in others {
            out.push(w.join().unwrap_or_else(|p| std::panic::resume_unwind(p)));
        }
        out
    })
}

/// `f(0), …, f(n - 1)` on up to `threads` threads, in order.
pub(crate) fn map<R: Send>(n: usize, threads: usize, f: impl Fn(usize) -> R + Sync) -> Vec<R> {
    let threads = threads.min(n);
    if threads < 2 {
        return (0..n).map(f).collect();
    }
    let next = AtomicUsize::new(0);
    let parts = run_workers(threads, || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= n {
                return done;
            }
            done.push((i, f(i)));
        }
    });
    let mut out: Vec<Option<R>> = (0..n).map(|_| None).collect();
    for (i, r) in parts.into_iter().flatten() {
        out[i] = Some(r);
    }
    out.into_iter().flatten().collect()
}

/// `f` on every piece the iterator gives (disjoint `&mut` parts), on up to
/// `threads` threads; the pieces are taken in order.
pub(crate) fn each<T: Send>(pieces: impl Iterator<Item = T> + Send, threads: usize, f: impl Fn(T) + Sync) {
    each_with(pieces, threads, || (), |(), piece| f(piece));
}

/// [`each`] with a value of its own for every thread (buffers, counts); they are returned.
pub(crate) fn each_with<T: Send, S: Send>(
    pieces: impl Iterator<Item = T> + Send, threads: usize, state: impl Fn() -> S + Sync, f: impl Fn(&mut S, T) + Sync,
) -> Vec<S> {
    if threads < 2 {
        let mut s = state();
        pieces.for_each(|p| f(&mut s, p));
        return vec![s];
    }
    let queue = Mutex::new(pieces);
    run_workers(threads, || {
        let mut s = state();
        loop {
            let piece = queue.lock().unwrap_or_else(|p| p.into_inner()).next();
            match piece {
                Some(p) => f(&mut s, p),
                None => return s,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_keep_their_order_and_every_piece_is_visited_once() {
        for threads in [1, 2, 5] {
            let squares = map(1000, threads, |i| i * i);
            assert!(squares.iter().enumerate().all(|(i, &s)| s == i * i));
            assert!(map(0, threads, |i| i).is_empty());
            let mut v = vec![0u32; 1001];
            each(v.chunks_mut(10).enumerate(), threads, |(i, part)| {
                part.iter_mut().for_each(|x| *x += i as u32 + 1);
            });
            assert!(v.iter().enumerate().all(|(i, &x)| x == i as u32 / 10 + 1));
        }
    }

    #[test]
    fn a_worker_panic_reaches_the_caller() {
        let r = std::panic::catch_unwind(|| map(8, 2, |i| assert_ne!(i, 5)));
        assert!(r.is_err());
    }
}
