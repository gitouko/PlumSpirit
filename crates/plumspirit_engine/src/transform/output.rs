//! The output sink of a kernel: validates every generated note against the boundary policy, enforces the user's output
//! limit (when one is on), stops when memory runs out or the run is cancelled, and counts what the policy did (shown in
//! the preflight line).

use super::boundary::{Boundary, LenPolicy, TickPolicy};
use super::{TNote, TransformError};
use crate::transform::shared::fast_hash::FastMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// What the boundary policy did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutStats {
    pub pitch_changed: u64,
    pub pitch_dropped: u64,
    pub tick_clamped: u64,
    pub tick_dropped: u64,
    pub len_fixed: u64,
    pub len_dropped: u64,
    /// Notes that would end beyond the largest tick (always dropped).
    pub overflow_dropped: u64,
    /// Shift applied by the "Shift all" tick policy.
    pub shifted_by: u64,
    /// Duplicates a shrinking Scale created (removed, v0.9 §086).
    pub collapsed: u64,
    /// Removed by Remove Note Overlaps (v0.9 §231).
    pub overlaps_removed: u64,
    /// Shortened by Remove Note Overlaps (v0.9 §231).
    pub overlaps_trimmed: u64,
}

impl OutStats {
    /// Adds the counts of another part of the run.
    pub(super) fn add(&mut self, o: &OutStats) {
        self.pitch_changed += o.pitch_changed;
        self.pitch_dropped += o.pitch_dropped;
        self.tick_clamped += o.tick_clamped;
        self.tick_dropped += o.tick_dropped;
        self.len_fixed += o.len_fixed;
        self.len_dropped += o.len_dropped;
        self.overflow_dropped += o.overflow_dropped;
        self.shifted_by += o.shifted_by;
        self.collapsed += o.collapsed;
        self.overlaps_removed += o.overlaps_removed;
        self.overlaps_trimmed += o.overlaps_trimmed;
    }

    pub fn dropped(&self) -> u64 {
        self.pitch_dropped
            + self.tick_dropped
            + self.len_dropped
            + self.overflow_dropped
            + self.collapsed
            + self.overlaps_removed
    }
}

/// A controller lane a kernel writes (v0.7 events output: Slide → pitch bend;
/// the controller lanes were written by LFO, removed in v0.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Lane {
    /// Control Change number 0–119.
    Cc(u8),
    PitchBend,
}

/// One controller point: value 0–127 (CC) or 0–16383 (pitch bend, 8192 centre).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TEvent {
    /// Track slot (as [`TNote::track`]).
    pub track: u16,
    pub lane: Lane,
    /// MIDI channel 0–15.
    pub ch: u8,
    pub tick: u64,
    pub value: u16,
}

/// Track slot meaning "a new subtrack" (see [`Output::new_subtrack_parent`]).
pub const NEW_SUBTRACK: u16 = u16::MAX;

/// A position in an [`Output`] ([`Output::mark`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark(usize, usize);

pub struct Output {
    pub notes: Vec<TNote>,
    /// Controller points (sorted and de-duplicated by the run).
    pub events: Vec<TEvent>,
    /// A new note-group table (tools that create / change groups).
    pub groups: Option<crate::model::GroupTable>,
    /// Notes emitted with `track == NEW_SUBTRACK` go to a new subtrack of
    /// this slot's track (Clipping Mask "result to a new subtrack").
    pub new_subtrack_parent: Option<u16>,
    /// A sentence the kernel wants shown with the summary (chord names, …).
    pub message: Option<String>,
    /// v0.9 V09-S39: notes outside the source the kernel removes — read from [`super::Source::context`] /
    /// [`super::Source::aux`], `track` = their slot (Draw "replace under the stroke"). The commit deletes them in the
    /// same undo step (`history::Operation::EraseRecords`).
    pub erase: Vec<TNote>,
    pub stats: OutStats,
    pub boundary: Boundary,
    limit: usize,
    cancel: Option<Arc<AtomicBool>>,
    /// The memory that was left before the run, bytes (`None`: unknown).
    available: Option<u64>,
    exceeded: bool,
    /// The buffer could not grow.
    no_memory: bool,
    cancelled: bool,
    /// Notes with a negative start, kept for the Shift policy.
    negative: Vec<(i128, TNote)>,
    tick_count: u32,
    /// V09-0143: the tool's driver dimension of each note in `notes` / `negative` (kept only while
    /// [`Output::enable_dims`] is on — an offset driver reads them; nothing else does).
    dims: Option<(Vec<u32>, Vec<u32>)>,
    /// The dimension of the notes emitted from now on ([`Output::set_dim`]).
    dim: u32,
}

impl Output {
    pub fn new(boundary: Boundary, limit: usize) -> Output {
        Output {
            dims: None,
            dim: 0,
            notes: Vec::new(),
            events: Vec::new(),
            groups: None,
            new_subtrack_parent: None,
            message: None,
            erase: Vec::new(),
            stats: OutStats::default(),
            boundary,
            limit,
            cancel: None,
            available: None,
            exceeded: false,
            no_memory: false,
            cancelled: false,
            negative: Vec::new(),
            tick_count: 0,
        }
    }

    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Output {
        self.cancel = Some(cancel);
        self
    }

    /// Tells the sink how much memory (bytes) is left.
    pub(super) fn with_memory(mut self, available: Option<u64>) -> Output {
        self.available = available;
        self
    }

    /// An empty sink with the same policy, limit and cancel flag (one part of a run on its own thread).
    pub(super) fn fork(&self) -> Output {
        let mut out = Output::new(self.boundary, self.limit);
        out.cancel.clone_from(&self.cancel);
        if self.dims.is_some() {
            out.enable_dims();
        }
        out.dim = self.dim;
        out
    }

    /// Takes what a rule sent out besides notes, if anything.
    pub(super) fn take_side(&mut self) -> Option<Output> {
        let any = !self.events.is_empty()
            || !self.erase.is_empty()
            || !self.negative.is_empty()
            || self.groups.is_some()
            || self.message.is_some()
            || self.new_subtrack_parent.is_some();
        any.then(|| {
            let mut side = self.fork();
            side.events = std::mem::take(&mut self.events);
            side.erase = std::mem::take(&mut self.erase);
            side.negative = std::mem::take(&mut self.negative);
            side.groups = self.groups.take();
            side.message = self.message.take();
            side.new_subtrack_parent = self.new_subtrack_parent.take();
            side
        })
    }

    /// Adds what [`Output::take_side`] took from the part after this one.
    pub(super) fn append_side(&mut self, side: Output) {
        self.events.extend(side.events);
        self.erase.extend(side.erase);
        self.negative.extend(side.negative);
        self.groups = side.groups.or(self.groups.take());
        self.message = side.message.or(self.message.take());
        self.new_subtrack_parent = side.new_subtrack_parent.or(self.new_subtrack_parent);
    }

    /// Room for `n` notes (fails gracefully instead of aborting).
    pub fn reserve(&mut self, n: usize) -> Result<(), TransformError> {
        let n = n.min(self.limit);
        self.notes.try_reserve(n).map_err(|_| {
            TransformError::TooLarge(format!("Not enough memory for {} notes.", crate::midi::group_digits(n as u64)))
        })
    }

    /// Makes the full note buffer larger, by `least` notes or more; false when memory is missing.
    /// Large buffers grow by half, so a run needs less memory at its peak.
    #[cold]
    fn grow(&mut self, least: usize) -> bool {
        let n = self.notes.len();
        let more = if n < 1 << 22 { n.max(1024) } else { n / 2 };
        self.no_memory = self.notes.try_reserve_exact(more.max(least)).is_err()
            && self.notes.try_reserve_exact(least.max(1 << 16)).is_err();
        !self.no_memory
    }

    pub fn len(&self) -> usize {
        self.notes.len() + self.negative.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// True once the run must stop (the limit was reached, memory is missing
    /// or it was cancelled); further notes are ignored.
    pub fn full(&self) -> bool {
        self.exceeded || self.no_memory || self.cancelled
    }

    /// Marks the user's limit as passed (a caller that counts by itself).
    pub(super) fn exceed(&mut self) {
        self.exceeded = true;
    }

    /// Reads the cancel flag now (kernels that iterate long without emitting — Paint V2's automaton and
    /// reaction-diffusion — call it per generation or step) and returns the cancel / cap error once set.
    pub fn poll(&mut self) -> Result<(), TransformError> {
        if let Some(c) = &self.cancel
            && c.load(Ordering::Relaxed)
        {
            self.cancelled = true;
        }
        self.check()
    }

    /// Calls `f` with every note and its position, in order, until it returns false or fails. Many notes are divided
    /// among the processor's threads, each with a sink of its own; the notes, statistics and errors are those of the
    /// plain loop. `f` sees only what it emits itself.
    pub fn each_note(
        &mut self, notes: &[TNote], f: impl Fn(usize, &TNote, &mut Output) -> Result<bool, TransformError> + Sync,
    ) -> Result<(), TransformError> {
        self.each_note_on(crate::par::threads(notes.len()), notes, f)
    }

    fn each_note_on(
        &mut self, threads: usize, notes: &[TNote],
        f: impl Fn(usize, &TNote, &mut Output) -> Result<bool, TransformError> + Sync,
    ) -> Result<(), TransformError> {
        /// Notes per part: a tool may make thousands of each.
        const PART: usize = 1 << 11;
        let run = |first: usize, part: &[TNote], out: &mut Output| {
            for (i, n) in part.iter().enumerate() {
                let go_on = f(first + i, n, out)?;
                out.check()?;
                if !go_on {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        if threads < 2 {
            return run(0, notes, self).map(drop);
        }
        self.check()?;
        // Some parts at a time: their buffers are small and used again.
        let had = self.notes.len();
        for (w, window) in notes.chunks(PART * 32 * threads).enumerate() {
            let before = w * PART * 32 * threads;
            let ended = AtomicBool::new(false);
            let parts = crate::par::map(window.len().div_ceil(PART), threads, |p| {
                // Parts are handed out in order: every one before the part that ends the loop is finished.
                if ended.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let first = p * PART;
                let mut sink = self.fork();
                let r = run(before + first, &window[first..window.len().min(first + PART)], &mut sink);
                ended.fetch_or(!matches!(r, Ok(true)), Ordering::Relaxed);
                r.map(|go_on| Some((sink, go_on)))
            });
            for part in parts {
                if let Some((part, go_on)) = part? {
                    self.append_part(part)?;
                    if !go_on {
                        return self.check();
                    }
                }
            }
            if w == 0 && window.len() < notes.len() {
                // The rest will be about as much for each note: one growth instead of many.
                let each = (self.notes.len() - had) as f64 / window.len() as f64;
                let rest = each * 1.05 * (notes.len() - window.len()) as f64;
                let _ = self.notes.try_reserve_exact(rest as usize);
            }
        }
        self.check()
    }

    /// Adds what a part of the run after this one made.
    fn append_part(&mut self, mut part: Output) -> Result<(), TransformError> {
        self.stats.add(&part.stats);
        self.exceeded |= self.len() + part.len() > self.limit;
        self.check()?;
        let more = part.notes.len();
        if self.notes.capacity() - self.notes.len() < more && !self.grow(more) {
            return self.check();
        }
        self.notes.append(&mut part.notes);
        if let (Some((pos, neg)), Some(more)) = (&mut self.dims, part.dims.take()) {
            pos.extend(more.0);
            neg.extend(more.1);
        }
        self.dim = part.dim;
        self.append_side(part);
        Ok(())
    }

    /// Where the notes emitted from now on begin (for [`Output::adjust_since`]).
    pub fn mark(&self) -> Mark {
        Mark(self.notes.len(), self.negative.len())
    }

    /// Calls `f` on every note emitted since `mark` with its number (0 = the first emitted since), the boundary policy
    /// and the statistics; a note `f` returns false for is removed. Notes still waiting for the Shift policy (negative
    /// starts) are visited with `start` 0. The platform's post-steps (offset drivers) adjust a kernel's output this
    /// way.
    pub fn adjust_since(&mut self, mark: Mark, mut f: impl FnMut(usize, &mut TNote, &Boundary, &mut OutStats) -> bool) {
        let Mark(a, b) = mark;
        let boundary = self.boundary;
        let stats = &mut self.stats;
        let mut i = 0;
        // In place: no allocation (this runs once per note in a lazy preview).
        // The kept dimensions move with their notes (V09-0143).
        let mut dims = self.dims.as_mut();
        let from = a.min(self.notes.len());
        let mut w = from;
        for r in from..self.notes.len() {
            let mut n = self.notes[r];
            if f(i, &mut n, &boundary, stats) {
                self.notes[w] = n;
                if let Some((pos, _)) = dims.as_deref_mut()
                    && let Some(&d) = pos.get(r)
                    && w < pos.len()
                {
                    pos[w] = d;
                }
                w += 1;
            }
            i += 1;
        }
        self.notes.truncate(w);
        let from = b.min(self.negative.len());
        let mut w2 = from;
        for r in from..self.negative.len() {
            let (s, mut n) = self.negative[r];
            let start = n.start;
            n.start = 0;
            let keep = f(i, &mut n, &boundary, stats);
            n.start = start;
            if keep {
                self.negative[w2] = (s, n);
                if let Some((_, neg)) = dims.as_deref_mut()
                    && let Some(&d) = neg.get(r)
                    && w2 < neg.len()
                {
                    neg[w2] = d;
                }
                w2 += 1;
            }
            i += 1;
        }
        self.negative.truncate(w2);
        if let Some((pos, neg)) = dims {
            pos.truncate(w);
            neg.truncate(w2);
        }
    }

    /// v1.0-beta2 B2-F01: Remove Note Overlaps on the notes emitted since `mark`, in the middle of a run (the user
    /// ordered it before an offset driver): the decisions [`super::overlap::apply`] takes on the finished result — on
    /// the starts the finish will give the notes (the Shift policy's move included), in canonical order — applied in
    /// place (removed notes go, trimmed ones keep their place), counted in the statistics.
    pub fn overlaps_since(
        &mut self, mark: Mark, source: &[TNote], protected: &[TNote], policy: super::overlap::Policy,
    ) {
        let Mark(a, b) = mark;
        let (a, b) = (a.min(self.notes.len()), b.min(self.negative.len()));
        let shift =
            self.negative.iter().map(|(s, _)| *s).min().map_or(0, |m| (-m).clamp(0, i128::from(u64::MAX)) as u64);
        let mut tmp: Vec<(TNote, usize)> = Vec::with_capacity(self.notes.len() - a + self.negative.len() - b);
        for (i, n) in self.notes[a..].iter().enumerate() {
            let mut m = *n;
            m.start = n.start.saturating_add(shift);
            tmp.push((m, i));
        }
        let base = self.notes.len() - a;
        for (k, (s, n)) in self.negative[b..].iter().enumerate() {
            let mut m = *n;
            m.start = (s + i128::from(shift)).clamp(0, i128::from(u64::MAX)) as u64;
            tmp.push((m, base + k));
        }
        // Ties broken by emission order: deterministic without a stable sort.
        tmp.sort_unstable_by(|x, y| super::overlap::canonical_order(&x.0, &y.0).then(x.1.cmp(&y.1)));
        let mut sorted: Vec<TNote> = tmp.iter().map(|t| t.0).collect();
        let (keep, report) = super::overlap::decide(&mut sorted, source, protected, policy);
        let mut verdict = vec![(true, 0u64); tmp.len()];
        for (k, (_, i)) in tmp.iter().enumerate() {
            verdict[*i] = (keep[k], sorted[k].dur);
        }
        self.adjust_since(mark, |i, n, _, _| {
            let (k, dur) = verdict[i];
            if k {
                n.dur = dur;
            }
            k
        });
        self.stats.overlaps_removed += report.removed;
        self.stats.overlaps_trimmed += report.trimmed;
    }

    /// For the notes emitted since `mark` (in [`Output::adjust_since`]'s order): each note's place in start order on
    /// its track slot (ties by pitch, then emission order) and the number of notes per slot.
    pub fn places_since(&self, mark: Mark) -> (Vec<usize>, FastMap<u16, usize>) {
        let Mark(a, b) = mark;
        let mut keyed: Vec<(u16, i128, u8, usize)> = self.notes[a.min(self.notes.len())..]
            .iter()
            .map(|n| (n.track, i128::from(n.start), n.pitch))
            .chain(self.negative[b.min(self.negative.len())..].iter().map(|(s, n)| (n.track, *s, n.pitch)))
            .enumerate()
            .map(|(i, (t, s, p))| (t, s, p, i))
            .collect();
        keyed.sort_unstable();
        let mut place = vec![0; keyed.len()];
        let mut counts = FastMap::default();
        for (t, _, _, i) in keyed {
            let c = counts.entry(t).or_insert(0usize);
            place[i] = *c;
            *c += 1;
        }
        (place, counts)
    }

    /// Emits a controller point (values clamped to the lane's range). Returns false once the output is full.
    pub fn emit_event(&mut self, track: u16, lane: Lane, ch: u8, tick: i128, value: i64) -> bool {
        if self.full() {
            return false;
        }
        if self.events.len() == self.events.capacity() && self.events.try_reserve(self.events.len().max(1024)).is_err()
        {
            self.no_memory = true;
            return false;
        }
        if tick < 0 || tick > i128::from(crate::model::MAX_DELTA_TICKS) * 1024 {
            self.stats.tick_dropped += 1;
            return true;
        }
        let max = match lane {
            Lane::Cc(_) => 127,
            Lane::PitchBend => 16_383,
        };
        self.events.push(TEvent { track, lane, ch: ch.min(15), tick: tick as u64, value: value.clamp(0, max) as u16 });
        true
    }

    /// Emits a note computed in wide integers; `tpl` supplies every other field (subchannel, channel, release, group,
    /// track, flags). Returns false once the output is full or cancelled.
    #[inline]
    pub fn emit(&mut self, start: i128, dur: i128, pitch: i64, vel: i64, tpl: &TNote) -> bool {
        if self.full() {
            return false;
        }
        self.tick_count = self.tick_count.wrapping_add(1);
        if self.tick_count & 0xFFFF == 0
            && let Some(c) = &self.cancel
            && c.load(Ordering::Relaxed)
        {
            self.cancelled = true;
            return false;
        }
        let (p, changed) = self.boundary.pitch(pitch);
        let Some(p) = p else {
            self.stats.pitch_dropped += 1;
            return true;
        };
        if changed {
            self.stats.pitch_changed += 1;
        }
        let mut dur = dur;
        if dur <= 0 {
            match self.boundary.len {
                LenPolicy::MinOne => {
                    self.stats.len_fixed += 1;
                    dur = 1;
                }
                LenPolicy::Discard => {
                    self.stats.len_dropped += 1;
                    return true;
                }
            }
        }
        let mut n = *tpl;
        n.pitch = p;
        n.vel = vel.clamp(1, 127) as u8;
        n.rel = n.rel.min(127);
        n.ch = n.ch.min(15);
        if start < 0 {
            match self.boundary.tick {
                TickPolicy::Clamp => {
                    self.stats.tick_clamped += 1;
                    return self.push_checked(0, dur, n);
                }
                TickPolicy::Discard => {
                    self.stats.tick_dropped += 1;
                    return true;
                }
                TickPolicy::Shift => {
                    if dur > u64::MAX as i128 {
                        self.stats.overflow_dropped += 1;
                        return true;
                    }
                    n.dur = dur as u64;
                    if self.negative.len() == self.negative.capacity()
                        && self.negative.try_reserve(self.negative.len().max(1024)).is_err()
                    {
                        self.no_memory = true;
                        return false;
                    }
                    self.negative.push((start, n));
                    if let Some((_, neg)) = &mut self.dims {
                        neg.push(self.dim);
                    }
                    if self.len() > self.limit {
                        self.exceeded = true;
                        return false;
                    }
                    return true;
                }
            }
        }
        self.push_checked(start, dur, n)
    }

    fn push_checked(&mut self, start: i128, dur: i128, mut n: TNote) -> bool {
        let end = start + dur;
        if start > u64::MAX as i128 || end > u64::MAX as i128 {
            self.stats.overflow_dropped += 1;
            return true;
        }
        n.start = start as u64;
        n.dur = dur as u64;
        if self.len() >= self.limit {
            self.exceeded = true;
            return false;
        }
        if self.notes.len() == self.notes.capacity() && !self.grow(1) {
            return false;
        }
        self.notes.push(n);
        if let Some((pos, _)) = &mut self.dims {
            pos.push(self.dim);
        }
        true
    }

    /// Keeps the notes from index `from` on (not those waiting for the Shift policy) for which `keep` holds — it may
    /// change them — in order, with their driver dimensions (a kernel's own thinning or cutting pass).
    pub fn retain_notes_from(&mut self, from: usize, mut keep: impl FnMut(&mut TNote) -> bool) {
        let from = from.min(self.notes.len());
        let mut w = from;
        for r in from..self.notes.len() {
            let mut n = self.notes[r];
            if keep(&mut n) {
                self.notes[w] = n;
                if let Some((pos, _)) = &mut self.dims
                    && let Some(&d) = pos.get(r)
                    && w < pos.len()
                {
                    pos[w] = d;
                }
                w += 1;
            }
        }
        self.notes.truncate(w);
        if let Some((pos, _)) = &mut self.dims {
            pos.truncate(w);
        }
    }

    /// V09-0143: the tool-specific driver dimension of the notes emitted from now on — the ordinal the kernel gives
    /// them (copy, repeat, step, generation, ring …; [`super::definition::driver_dimension`] names it). Cheap; recorded
    /// only while an offset driver reads it.
    #[inline]
    pub fn set_dim(&mut self, d: u32) {
        self.dim = d;
    }

    /// Starts keeping each emitted note's dimension (the notes already emitted get 0). The platform's offset drivers
    /// turn it on before the kernel runs when one is driven by the tool's dimension.
    pub fn enable_dims(&mut self) {
        let (pos, neg) = self.dims.get_or_insert_with(Default::default);
        pos.resize(self.notes.len(), 0);
        neg.resize(self.negative.len(), 0);
        self.dim = 0;
    }

    /// The dimensions of the notes emitted since `mark`, in [`Output::adjust_since`]'s order (0 where none was kept; a
    /// kernel that rewrote `notes` in place keeps its notes' values only if it kept the order).
    pub fn dims_since(&self, mark: Mark) -> Vec<u32> {
        let Mark(a, b) = mark;
        let n = self.notes.len().saturating_sub(a) + self.negative.len().saturating_sub(b);
        let Some((pos, neg)) = &self.dims else {
            return vec![0; n];
        };
        let at = |v: &[u32], i: usize| v.get(i).copied().unwrap_or(0);
        (a..self.notes.len()).map(|i| at(pos, i)).chain((b..self.negative.len()).map(|i| at(neg, i))).collect()
    }

    /// Emits a note that is already valid (identity / copies).
    #[inline]
    pub fn push(&mut self, n: TNote) -> bool {
        self.emit(i128::from(n.start), i128::from(n.dur), i64::from(n.pitch), i64::from(n.vel), &n)
    }

    /// Error to propagate when the cap was hit or the run cancelled.
    pub fn check(&self) -> Result<(), TransformError> {
        if self.boundary.pitch == super::PitchPolicy::Refuse && self.stats.pitch_dropped > 0 {
            return Err(TransformError::Invalid(format!(
                "{} note(s) would leave the pitch range {}–{}, so nothing was changed. Choose another boundary policy to clamp, wrap or remove them.",
                crate::midi::group_digits(self.stats.pitch_dropped),
                self.boundary.lo,
                self.boundary.hi.max(self.boundary.lo)
            )));
        }
        if self.cancelled {
            return Err(TransformError::Cancelled);
        }
        if self.no_memory {
            return Err(TransformError::out_of_memory(self.len()));
        }
        if self.exceeded {
            return Err(TransformError::TooLarge(format!(
                "The result would have more than {} notes, the most notes made at once ({}). Raise or switch off that limit, reduce the settings or select fewer notes.",
                crate::midi::group_digits(self.limit as u64),
                super::preflight::LIMIT_SETTING
            )));
        }
        Ok(())
    }

    /// Finishes: applies the Shift policy, sorts by (track, start, pitch, …).
    pub fn finish(self) -> Result<(Vec<TNote>, OutStats), TransformError> {
        self.finish_with_message().map(|(n, s, _)| (n, s))
    }

    /// Like [`Output::finish`], also returning the kernel's message.
    pub fn finish_with_message(mut self) -> Result<(Vec<TNote>, OutStats, Option<String>), TransformError> {
        self.check()?;
        if !self.negative.is_empty() {
            let min = self.negative.iter().map(|(s, _)| *s).min().unwrap_or(0);
            let shift = (-min) as u128;
            if shift > u64::MAX as u128 {
                return Err(TransformError::Invalid("The result starts too far before tick 0 to be shifted.".into()));
            }
            let shift = shift as u64;
            self.stats.shifted_by = shift;
            let total = self.len();
            let mut moved = Vec::new();
            moved.try_reserve_exact(total).map_err(|_| TransformError::out_of_memory(total))?;
            for (s, mut n) in std::mem::take(&mut self.negative) {
                n.start = (s + shift as i128) as u64;
                if n.start.checked_add(n.dur).is_some() {
                    moved.push(n);
                } else {
                    self.stats.overflow_dropped += 1;
                }
            }
            for mut n in std::mem::take(&mut self.notes) {
                match n.start.checked_add(shift).and_then(|s| s.checked_add(n.dur).map(|_| s)) {
                    Some(s) => {
                        n.start = s;
                        moved.push(n);
                    }
                    None => self.stats.overflow_dropped += 1,
                }
            }
            self.notes = moved;
        }
        // The notes themselves came out of what was left before the run.
        let room = self.available.map_or(roomy(&self.notes), |a| size_of_val(&*self.notes) as u64 / 4 * 9 <= a);
        super::bulk::sort(&mut self.notes, room, |n| (n.track, n.start), canonical);
        Ok((self.notes, self.stats, self.message))
    }
}

/// Canonical order: track slot, start, pitch, then everything else (stable and
/// deterministic regardless of the order kernels emitted notes in).
pub fn sort_notes(v: &mut [TNote]) {
    super::bulk::sort(v, roomy(v), |n| (n.track, n.start), canonical);
}

/// Whether a second list of this size is taken without knowing what is left: up to 1 GB.
fn roomy(v: &[TNote]) -> bool {
    size_of_val(v) <= 1 << 30
}

/// The order [`sort_notes`] sorts by.
#[inline]
pub(super) fn canonical(a: &TNote, b: &TNote) -> std::cmp::Ordering {
    // Most comparisons end here, on one wide number.
    let place = |n: &TNote| (u128::from(n.track) << 64) | u128::from(n.start);
    place(a).cmp(&place(b)).then_with(|| {
        (a.pitch, a.dur, a.sub, a.vel, a.ch, a.rel, a.group, a.flags)
            .cmp(&(b.pitch, b.dur, b.sub, b.vel, b.ch, b.rel, b.group, b.flags))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::boundary::{PitchPolicy, TickPolicy};

    fn note() -> TNote {
        TNote { start: 10, dur: 5, pitch: 60, vel: 100, ..TNote::default() }
    }

    #[test]
    fn the_sink_applies_policies_and_the_cap() {
        let mut o = Output::new(Boundary::default(), 3);
        assert!(o.emit(-5, 10, 60, 300, &note()));
        assert!(o.emit(0, 0, 60, 0, &note()));
        assert!(o.emit(0, 1, 200, 1, &note()));
        assert!(o.emit(1, 1, 60, 1, &note()));
        assert!(!o.emit(2, 1, 60, 1, &note()));
        assert!(o.check().is_err());
        assert_eq!(o.stats.tick_clamped, 1);
        assert_eq!(o.stats.len_fixed, 1);
        assert_eq!(o.stats.pitch_dropped, 1);
        assert_eq!(o.notes[0].vel, 127);
        assert_eq!(o.notes[1].vel, 1);
    }

    /// Any number of notes from any note, an end or a failure in the middle, and a limit: the same on several threads.
    #[test]
    fn a_loop_over_notes_gives_the_same_on_any_number_of_threads() {
        let notes: Vec<TNote> = (0..150_000u64).map(|i| TNote { start: i * 3, ..note() }).collect();
        // (the note that ends the loop, the note that fails, the output's limit)
        for (end, fails, limit) in [
            (usize::MAX, usize::MAX, usize::MAX),
            (90_001, usize::MAX, usize::MAX),
            (usize::MAX, 90_001, usize::MAX),
            (usize::MAX, usize::MAX, 120_000),
        ] {
            let run = |threads: usize| {
                let mut out = Output::new(Boundary::default(), limit);
                // Nothing for a long while, then more from each note than the buffer has.
                let made = out.each_note_on(threads, &notes, |i, n, out| {
                    if i == fails {
                        return Err(TransformError::Invalid("here".into()));
                    }
                    let many = if i < 80_000 { 0 } else { i % 23 };
                    for k in 0..many {
                        out.emit(i128::from(n.start) + k as i128, 4, 40 + k as i64, 90, n);
                    }
                    Ok(i != end)
                });
                (made.map(|()| (out.notes.clone(), out.stats)), limit)
            };
            let plain = run(1);
            assert_eq!(plain.0.is_err(), fails < notes.len() || limit < usize::MAX);
            for threads in [2, 5] {
                assert_eq!(run(threads), plain, "{threads} threads, {end} {fails} {limit}");
            }
        }
    }

    #[test]
    fn shift_moves_everything_and_overflow_is_dropped() {
        let b = Boundary { tick: TickPolicy::Shift, pitch: PitchPolicy::Clamp, ..Boundary::default() };
        let mut o = Output::new(b, 100);
        o.emit(-10, 5, 60, 100, &note());
        o.emit(0, 5, 61, 100, &note());
        o.emit(i128::from(u64::MAX) - 2, 5, 61, 100, &note());
        let (v, s) = o.finish().unwrap();
        assert_eq!(s.shifted_by, 10);
        assert_eq!(v.iter().map(|n| n.start).collect::<Vec<_>>(), vec![0, 10]);
        assert_eq!(s.overflow_dropped, 1);
    }

    /// V09-0143: the driver dimension is kept per note only while enabled, in `adjust_since`'s order (the notes, then
    /// the ones waiting for the Shift policy), and moves with the notes `adjust_since` keeps.
    #[test]
    fn dimensions_follow_their_notes_through_adjustments() {
        let b = Boundary { tick: TickPolicy::Shift, pitch: PitchPolicy::Clamp, ..Boundary::default() };
        let mut o = Output::new(b, 100);
        o.set_dim(9);
        o.push(note()); // before enabling: 0
        let mark = o.mark();
        o.enable_dims();
        for (k, start) in [(1u32, 20i128), (2, -5), (3, 30), (4, 40), (5, -7)] {
            o.set_dim(k);
            o.emit(start, 5, 60 + k as i64, 100, &note());
        }
        assert_eq!(o.dims_since(Mark(0, 0)), vec![0, 1, 3, 4, 2, 5]);
        assert_eq!(o.dims_since(mark), vec![1, 3, 4, 2, 5]);
        // Drop the notes of dimension 3 and 2; the rest keep theirs.
        let dims = o.dims_since(mark);
        o.adjust_since(mark, |i, _, _, _| dims[i] != 3 && dims[i] != 2);
        assert_eq!(o.dims_since(mark), vec![1, 4, 5]);
        let pitches: Vec<u8> = o.notes[1..].iter().map(|n| n.pitch).collect();
        assert_eq!(pitches, vec![61, 64]);
        // Not enabled: zeros, never stale values.
        let mut q = Output::new(Boundary::default(), 10);
        q.set_dim(7);
        q.push(note());
        assert_eq!(q.dims_since(Mark(0, 0)), vec![0]);
    }
}
