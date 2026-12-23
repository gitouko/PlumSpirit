//! Operation estimates and the user's optional operation limits.
//!
//! Before a kernel runs, its output size is bounded from the source statistics and the parameters. The bound words a
//! warning for costly work; it never refuses it. A run is refused only by a limit the user switched on (Settings →
//! Performance / Memory) or by memory that is really missing.

use super::SourceStats;
use crate::midi::group_digits;

/// How a kernel's output size relates to its input.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Growth {
    /// One output per input note (or none).
    Map,
    /// At most one output per input note.
    Thin,
    /// At most `k` outputs per input note.
    Expand(u64),
    /// At most `extra` notes plus the source notes (generators that keep the
    /// selection, e.g. adding chords or generated material).
    Add(u64),
    /// At most `n` notes regardless of the input.
    Generate(u64),
}

/// Estimated cost of one run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Estimate {
    /// Upper bound of output notes.
    pub notes: u64,
    /// Temporary memory (source + output + records), bytes.
    pub temp_bytes: u64,
    /// Undo memory (removed + inserted compact records), bytes.
    pub undo_bytes: u64,
    /// `notes` is where counting stopped, not a bound.
    pub open: bool,
}

/// Bytes per note while transforming: TNote source + TNote output + NoteRecord.
pub const TEMP_BYTES_PER_NOTE: u64 = 32 + 32 + 32;
/// Typical compact undo cost per note (varint start delta, length, attributes).
pub const UNDO_BYTES_PER_NOTE: u64 = 9;
/// The typical whole-run cost of one output note (kernel, rasterisation, the output's sort, the commit and its undo
/// record) on the reference 2-vCPU VM — V09-S43 / S44 measured 0.2 – 1.4 µs per note for geometry tools. The runtime
/// estimate (§135, V09-S45) is an order of magnitude, so a huge request is understood before it runs.
pub const RUNTIME_NS_PER_NOTE: u64 = 500;
/// Results above this many notes are announced before Apply.
pub const WARN_NOTES: u64 = 2_000_000;

impl Estimate {
    /// The estimated runtime (ms) of making [`Estimate::notes`] notes.
    pub fn runtime_ms(&self) -> u64 {
        self.notes.saturating_mul(RUNTIME_NS_PER_NOTE) / 1_000_000
    }

    pub fn from_growth(g: Growth, s: &SourceStats) -> Estimate {
        let n = s.count as u64;
        let notes = match g {
            Growth::Map | Growth::Thin => n,
            Growth::Expand(k) => n.saturating_mul(k),
            Growth::Add(extra) => n.saturating_add(extra),
            Growth::Generate(m) => m,
        };
        Estimate::for_notes(n, notes)
    }

    pub fn for_notes(source: u64, out: u64) -> Estimate {
        Estimate {
            notes: out,
            temp_bytes: source.saturating_mul(32).saturating_add(out.saturating_mul(TEMP_BYTES_PER_NOTE - 32)),
            undo_bytes: source.saturating_add(out).saturating_mul(UNDO_BYTES_PER_NOTE),
            open: false,
        }
    }
}

/// The user's safeguards for one operation. `None` = off: nothing is refused
/// for its size. They count the whole logical operation, never its parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most notes an operation may read (the notes in scope).
    pub max_source: Option<u64>,
    /// The most notes an operation may make.
    pub max_notes: Option<u64>,
    /// Above this the window warns (Apply still allowed).
    pub warn_notes: u64,
    /// Memory the system can still hand out, bytes (`None`: unknown).
    pub available: Option<u64>,
    /// Hold a run whose estimate is above `available`, or has no end, back ([`super::TransformError::Held`]) instead of
    /// trying it: for work nobody asked for yet (a preview after every settings change). An Apply tries.
    pub hold: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_source: None, max_notes: None, warn_notes: WARN_NOTES, available: None, hold: false }
    }
}

/// Where the user changes an operation limit (ends the limit sentences).
pub const LIMIT_SETTING: &str = "Settings → Performance / Memory";

impl Limits {
    /// Limits of a preview with `available` bytes of memory left.
    pub fn preview(available: Option<u64>) -> Limits {
        Limits { available, hold: true, ..Limits::default() }
    }

    /// Whether `e` is held back.
    pub fn holds(&self, e: &Estimate) -> bool {
        self.hold && (e.open || self.available.is_some_and(|a| e.temp_bytes > a))
    }

    /// The most output notes the sink accepts.
    pub fn cap(&self) -> usize {
        cap(self.max_notes)
    }

    /// The most source notes a collection accepts.
    pub fn source_cap(&self) -> usize {
        cap(self.max_source)
    }
}

fn cap(limit: Option<u64>) -> usize {
    limit.map_or(usize::MAX, |n| usize::try_from(n).unwrap_or(usize::MAX))
}

/// Verdict of a preflight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// Allowed, with a warning sentence.
    Warn(String),
}

/// A runtime for a sentence ("about 3 s", "about 2 min").
pub fn runtime_words(ms: u64) -> String {
    match ms {
        0..=999 => "under a second".into(),
        1_000..=119_999 => format!("about {} s", group_digits(ms.div_ceil(1_000))),
        120_000..=7_199_999 => format!("about {} min", group_digits(ms.div_ceil(60_000))),
        _ => format!("about {} h", group_digits(ms.div_ceil(3_600_000))),
    }
}

/// Words an estimate that deserves a warning. The estimate is an upper bound, so a user's output limit is checked while
/// the notes are made ([`super::Output`]), never against the bound.
pub fn check(e: &Estimate, l: &Limits) -> Verdict {
    let short = l.available.is_some_and(|a| e.temp_bytes > a);
    if e.notes <= l.warn_notes && !short {
        return Verdict::Ok;
    }
    let mut s = if e.notes >= u64::MAX / 4 {
        "This may create a very large number of notes; the settings give no useful estimate.".to_owned()
    } else {
        format!(
            "{} {} notes will be created (about {} MB while applying, {} MB of undo, {} of work).",
            if e.open { "More than" } else { "Up to" },
            group_digits(e.notes),
            group_digits((e.temp_bytes >> 20).max(1)),
            group_digits((e.undo_bytes >> 20).max(1)),
            runtime_words(e.runtime_ms())
        )
    };
    if let Some(a) = l.available.filter(|_| short) {
        s.push_str(&format!(
            " That may be more than the {} MB of memory left; the operation stops without changing anything if it runs out.",
            group_digits(a >> 20)
        ));
    }
    Verdict::Warn(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(n: usize) -> SourceStats {
        SourceStats { count: n, ..SourceStats::default() }
    }

    #[test]
    fn nothing_is_limited_until_the_user_asks() {
        let l = Limits::default();
        assert_eq!((l.cap(), l.source_cap()), (usize::MAX, usize::MAX));
        assert_eq!(check(&Estimate::from_growth(Growth::Map, &stats(1_000_000)), &l), Verdict::Ok);
        // Far past the former 50,000,000-note and 1 GB ceilings: a warning.
        let e = Estimate::from_growth(Growth::Expand(100), &stats(5_000_000));
        match check(&e, &l) {
            Verdict::Warn(m) => {
                assert!(m.contains("500,000,000 notes") && m.contains("about 5 min of work"), "{m}");
                assert!(!m.contains("memory left"), "{m}");
            }
            v => panic!("{v:?}"),
        }
        let e = Estimate::from_growth(Growth::Expand(u64::MAX), &stats(1_000_000));
        assert_eq!(e.notes, u64::MAX);
        assert!(matches!(check(&e, &l), Verdict::Warn(_)));
    }

    #[test]
    fn a_warning_names_missing_memory() {
        let l = Limits { available: Some(100 << 20), ..Limits::default() };
        match check(&Estimate::from_growth(Growth::Map, &stats(1_500_000)), &l) {
            Verdict::Warn(m) => assert!(m.contains("the 100 MB of memory left"), "{m}"),
            v => panic!("{v:?}"),
        }
    }

    #[test]
    fn sentences_carry_the_runtime_estimate() {
        let e = Estimate::from_growth(Growth::Expand(4), &stats(1_000_000));
        match check(&e, &Limits::default()) {
            Verdict::Warn(m) => assert!(m.ends_with("about 2 s of work)."), "{m}"),
            v => panic!("{v:?}"),
        }
        assert_eq!(runtime_words(400), "under a second");
        assert_eq!(runtime_words(150_000), "about 3 min");
        assert_eq!(runtime_words(9_000_000), "about 3 h");
    }
}
