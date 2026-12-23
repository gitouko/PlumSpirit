//! Asking for memory before it is needed.
//!
//! Editing has no fixed note ceiling, so work whose size is known up front asks the system for the room first and ends
//! with a sentence when it cannot have it: a failed ordinary allocation would end the process.

use std::cell::Cell;

/// Whether the system can hand out room for `n` values of `T` now (taken and given back at once).
pub fn room_for<T>(n: u64) -> bool {
    usize::try_from(n).is_ok_and(|n| Vec::<T>::new().try_reserve_exact(n).is_ok())
}

/// An empty vector with room for exactly `n` values, `None` without memory.
pub fn try_vec<T>(n: usize) -> Option<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).ok()?;
    Some(v)
}

/// Adds `x`; `false` when there is no memory for it (then `v` is unchanged).
#[inline]
pub fn try_push<T>(v: &mut Vec<T>, x: T) -> bool {
    if v.len() == v.capacity() && v.try_reserve(1).is_err() {
        return false;
    }
    v.push(x);
    true
}

thread_local! {
    static SHORT: Cell<u64> = const { Cell::new(0) };
}

/// The Spiderweb note makers return plain note lists. One whose notes do not fit in memory returns early and says so
/// here (`notes` = how many it would have made); whoever asked for the notes on this thread must turn it into an error
/// with [`take_shortage`] before using them.
pub(crate) fn note_shortage(notes: u64) {
    SHORT.set(SHORT.get().max(notes.max(1)));
}

/// Whether a shortage waits for [`take_shortage`].
pub(crate) fn is_short() -> bool {
    SHORT.get() > 0
}

/// The shortage noted on this thread since the last call, as a sentence.
pub fn take_shortage() -> Option<String> {
    let n = SHORT.take();
    (n > 0).then(|| {
        format!(
            "There is not enough memory for the {} notes these settings make. Nothing was changed. Use fewer pieces, tiles or copies.",
            crate::midi::group_digits(n)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impossible_requests_are_refused_and_shortages_are_reported_once() {
        assert!(room_for::<u64>(1000));
        assert!(!room_for::<u64>(u64::MAX));
        assert!(try_vec::<u64>(usize::MAX / 8).is_none());
        assert_eq!(take_shortage(), None);
        note_shortage(5);
        note_shortage(20_000_001);
        note_shortage(7);
        assert!(take_shortage().unwrap().contains("20,000,001 notes"));
        assert_eq!(take_shortage(), None);
    }
}
