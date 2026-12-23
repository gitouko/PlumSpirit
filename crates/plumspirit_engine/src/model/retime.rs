//! v1.4 shared retime map (P14-VBPM-01): moves song ticks from one tempo map to
//! another while keeping each timestamp's elapsed time.
//!
//! * `S0(t)` is the elapsed time of source tick `t` under the source tempo map (source PPQN `P0`); `S1(q)` the elapsed
//!   time of target tick `q` under the target map (target PPQN `P1`). Both maps are [`TempoMap`]s built at a 1 GHz
//!   "sample rate", so their fixed-point frames are nanoseconds × 2^32: step tempos are exact to 2^-32 ns, tick-linear
//!   BPM ramps to ~1e-15 relative (`log1p` / `expm1`, see `model::tempo`).
//! * A source tick maps to the integer target tick that minimises `|S1(q) − S0(t)|`: the exact inverse
//!   (`first_tick_at_or_after_fx`) and its predecessor are both evaluated and compared; a float is never rounded. Ties
//!   go to the earlier tick, so the mapping is monotone (non-decreasing) and deterministic.
//! * Every target is derived from the source tick's absolute elapsed time, never
//!   from the previous result, so rounding does not accumulate along the song.
//! * Note starts and ends are mapped independently (gate = `q_end − q_start`);
//!   scaling a gate by a local BPM ratio is wrong across tempo boundaries.
//!
//! This module plans and measures. It does not edit a document: Visual BPM Manipulation (whole project, all
//! tick-bearing data) and the Time Manipulator (selected notes, audible timing changes) build their transactions on it.
//! The measured error here is the planner's own; acceptance additionally reconstructs time from exported events with an
//! independent parser.

use super::conductor::{Interp, TempoPoint, tempo_bpm_f64};
use super::tempo::{FX_SHIFT, Speed, TempoCursor, TempoMap, TempoValue};

/// Retime maps measure time in nanoseconds (the TempoMap "sample rate").
pub const NS_RATE: u32 = 1_000_000_000;

/// One nanosecond in the maps' fixed point.
pub const NS_FX: u128 = 1u128 << FX_SHIFT;

/// One millisecond in the maps' fixed point (ns × 2^32): the strict Visual BPM
/// tolerance for every mapped onset/release and for note durations.
pub const ONE_MS_FX: u128 = 1_000_000u128 << FX_SHIFT;

/// Why a retime map cannot be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetimeError {
    /// A PPQN of zero (no metrical division).
    ZeroPpqn,
    /// No tempo points.
    EmptyTempo,
    /// The first tempo point is not at tick 0.
    FirstPointNotAtZero { tick: u64 },
    /// Tempo point ticks must strictly increase.
    Unsorted { index: usize },
    /// A tempo that is zero, negative or not finite.
    NonPositiveTempo { index: usize },
    /// A map not built at [`NS_RATE`].
    WrongRate { sample_rate: u32 },
}

impl std::fmt::Display for RetimeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RetimeError::ZeroPpqn => write!(f, "the PPQN must be at least 1"),
            RetimeError::EmptyTempo => write!(f, "the tempo curve has no points"),
            RetimeError::FirstPointNotAtZero { tick } => {
                write!(f, "the tempo curve must start at tick 0 (it starts at {tick})")
            }
            RetimeError::Unsorted { index } => {
                write!(f, "tempo point {index} is not after the point before it")
            }
            RetimeError::NonPositiveTempo { index } => {
                write!(f, "tempo point {index} is not a positive tempo")
            }
            RetimeError::WrongRate { sample_rate } => {
                write!(f, "internal: retime maps run at 1 GHz, not {sample_rate} Hz")
            }
        }
    }
}

impl std::error::Error for RetimeError {}

/// Checks a tempo curve: non-empty, first point at tick 0, strictly increasing ticks, every tempo positive and finite.
pub fn validate_points(points: &[TempoPoint]) -> Result<(), RetimeError> {
    let first = points.first().ok_or(RetimeError::EmptyTempo)?;
    if first.tick != 0 {
        return Err(RetimeError::FirstPointNotAtZero { tick: first.tick });
    }
    for (i, p) in points.iter().enumerate() {
        if i > 0 && p.tick <= points[i - 1].tick {
            return Err(RetimeError::Unsorted { index: i });
        }
        let ok = match p.value {
            TempoValue::Micros(us) => us > 0,
            TempoValue::Bpm(_) => {
                let b = tempo_bpm_f64(p.value);
                b.is_finite() && b > 0.0
            }
        };
        if !ok {
            return Err(RetimeError::NonPositiveTempo { index: i });
        }
    }
    Ok(())
}

/// A tempo point for building target curves (no id, origin or implicit flag).
pub fn point(tick: u64, value: TempoValue, interp: Interp) -> TempoPoint {
    TempoPoint { id: 0, tick, value, interp, implicit: false, origin: None }
}

/// `a − b` as a signed value, clamped to the `i128` range.
fn signed_diff(a: u128, b: u128) -> i128 {
    if a >= b {
        i128::try_from(a - b).unwrap_or(i128::MAX)
    } else {
        i128::try_from(b - a).map(|v| -v).unwrap_or(i128::MIN + 1)
    }
}

/// Where one source tick lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapped {
    /// The target tick (`u64::MAX` when the time is beyond the target map).
    pub tick: u64,
    /// `S1(tick) − S0(source)` in ns × 2^32 (positive: the event sounds late).
    pub err_fx: i128,
}

impl Mapped {
    /// The signed timing error in nanoseconds.
    pub fn err_ns(&self) -> f64 {
        self.err_fx as f64 / NS_FX as f64
    }

    /// True when the time could not be placed on the target map.
    pub fn unrepresentable(&self) -> bool {
        self.tick == u64::MAX
    }
}

/// Source and target tempo maps of one retime operation.
#[derive(Clone, Debug)]
pub struct RetimeMap {
    src: TempoMap,
    dst: TempoMap,
    src_ppqn: u32,
    dst_ppqn: u32,
}

impl RetimeMap {
    /// Builds the map from the source Conductor tempo curve (`src_points` at `src_ppqn`) to a target curve
    /// (`dst_points` at `dst_ppqn`). Both curves use native semantics: step points hold, linear points ramp in BPM
    /// linearly in ticks to the next point.
    pub fn new(
        src_ppqn: u32, src_points: &[TempoPoint], dst_ppqn: u32, dst_points: &[TempoPoint],
    ) -> Result<RetimeMap, RetimeError> {
        if src_ppqn == 0 || dst_ppqn == 0 {
            return Err(RetimeError::ZeroPpqn);
        }
        validate_points(src_points)?;
        validate_points(dst_points)?;
        Ok(RetimeMap {
            src: TempoMap::from_points_at(NS_RATE, src_ppqn, src_points, Speed::NORMAL),
            dst: TempoMap::from_points_at(NS_RATE, dst_ppqn, dst_points, Speed::NORMAL),
            src_ppqn,
            dst_ppqn,
        })
    }

    pub fn source_ppqn(&self) -> u32 {
        self.src_ppqn
    }

    pub fn target_ppqn(&self) -> u32 {
        self.dst_ppqn
    }

    pub fn target_map(&self) -> &TempoMap {
        &self.dst
    }

    /// `S0(t)` in ns × 2^32.
    pub fn source_fx(&self, t: u64) -> u128 {
        self.src.fx_at_tick(t)
    }

    /// `S1(q)` in ns × 2^32.
    pub fn target_fx(&self, q: u64) -> u128 {
        self.dst.fx_at_tick(q)
    }

    /// The nearest target tick for source tick `t` (random access; use [`RetimeMap::cursor`] for sorted sweeps).
    pub fn map_tick(&self, t: u64) -> Mapped {
        self.cursor().map_tick(t)
    }

    /// A cursor for mapping many ticks; fastest when they come in ascending
    /// order (each answer is the same in any order).
    pub fn cursor(&self) -> RetimeCursor<'_> {
        RetimeCursor { src: TempoCursor::new(&self.src), dst: TempoCursor::new(&self.dst) }
    }
}

/// Sequential mapping over a [`RetimeMap`] with monotone tempo cursors.
pub struct RetimeCursor<'a> {
    src: TempoCursor<'a>,
    dst: TempoCursor<'a>,
}

impl RetimeCursor<'_> {
    /// The nearest target tick for source tick `t`.
    #[inline]
    pub fn map_tick(&mut self, t: u64) -> Mapped {
        let s = self.src.fx_at_tick(t);
        self.nearest(s)
    }

    /// The target tick whose time is nearest to `s` (ns × 2^32); ties go to the earlier tick.
    #[inline]
    pub fn nearest(&mut self, s: u128) -> Mapped {
        let hi = self.dst.first_tick_at_or_after_fx(s);
        if hi == u64::MAX {
            return Mapped { tick: u64::MAX, err_fx: i128::MAX };
        }
        let e_hi = signed_diff(self.dst.fx_at_tick(hi), s);
        if hi == 0 {
            return Mapped { tick: 0, err_fx: e_hi };
        }
        let e_lo = signed_diff(self.dst.fx_at_tick(hi - 1), s);
        if e_lo.unsigned_abs() <= e_hi.unsigned_abs() {
            Mapped { tick: hi - 1, err_fx: e_lo }
        } else {
            Mapped { tick: hi, err_fx: e_hi }
        }
    }
}

/// Number of histogram buckets: one for errors under 1 ns, then 8 per octave.
const BUCKETS: usize = 1 + 64 * 8;

fn bucket_of(ns: u64) -> usize {
    if ns == 0 {
        return 0;
    }
    let lz = ns.leading_zeros();
    let octave = 63 - lz as usize;
    // Three bits under the leading one.
    let frac = if octave >= 3 { ((ns >> (octave - 3)) & 7) as usize } else { ((ns << (3 - octave)) & 7) as usize };
    1 + octave * 8 + frac
}

/// Upper bound (ns) of a histogram bucket.
fn bucket_upper_ns(b: usize) -> f64 {
    if b == 0 {
        return 1.0;
    }
    let octave = (b - 1) / 8;
    let frac = (b - 1) % 8;
    2f64.powi(octave as i32) * (1.0 + (frac + 1) as f64 / 8.0)
}

/// What a retime would do to timing: worst errors, a distribution and the objects that cannot be placed faithfully.
#[derive(Clone, Debug)]
pub struct RetimeReport {
    /// Mapped timestamps (note onsets, note releases, other timed events).
    pub events: u64,
    /// Notes recorded with [`RetimeReport::record_note`].
    pub notes: u64,
    /// Largest |error| of any timestamp, ns × 2^32.
    pub max_abs_err_fx: u128,
    /// (source tick, target tick, signed error) of the worst timestamp.
    pub worst_event: Option<(u64, u64, i128)>,
    /// Largest |target duration − source duration| of any note, ns × 2^32.
    pub max_abs_gate_err_fx: u128,
    /// (source start, source end, signed duration error) of the worst note.
    pub worst_gate: Option<(u64, u64, i128)>,
    /// Notes with a positive source duration that collapse to zero ticks.
    pub collapsed_notes: u64,
    /// Timestamps beyond the target map's range.
    pub unrepresentable: u64,
    hist: Box<[u64; BUCKETS]>,
}

impl Default for RetimeReport {
    fn default() -> Self {
        RetimeReport {
            events: 0,
            notes: 0,
            max_abs_err_fx: 0,
            worst_event: None,
            max_abs_gate_err_fx: 0,
            worst_gate: None,
            collapsed_notes: 0,
            unrepresentable: 0,
            hist: Box::new([0; BUCKETS]),
        }
    }
}

impl RetimeReport {
    pub fn new() -> RetimeReport {
        RetimeReport::default()
    }

    /// Records one mapped timestamp.
    pub fn record_event(&mut self, src: u64, m: Mapped) {
        self.events += 1;
        if m.unrepresentable() {
            self.unrepresentable += 1;
            return;
        }
        let a = m.err_fx.unsigned_abs();
        let ns = u64::try_from(a.div_ceil(NS_FX)).unwrap_or(u64::MAX);
        self.hist[bucket_of(ns)] += 1;
        if self.worst_event.is_none() || a > self.max_abs_err_fx {
            self.max_abs_err_fx = a;
            self.worst_event = Some((src, m.tick, m.err_fx));
        }
    }

    /// Records a note: both endpoints as timestamps, and its duration error
    /// (target duration − source duration = end error − start error).
    pub fn record_note(&mut self, src_start: u64, src_end: u64, start: Mapped, end: Mapped) {
        self.notes += 1;
        self.record_event(src_start, start);
        self.record_event(src_end, end);
        if start.unrepresentable() || end.unrepresentable() {
            return;
        }
        if src_end > src_start && end.tick <= start.tick {
            self.collapsed_notes += 1;
        }
        let g = end.err_fx.saturating_sub(start.err_fx);
        let a = g.unsigned_abs();
        if self.worst_gate.is_none() || a > self.max_abs_gate_err_fx {
            self.max_abs_gate_err_fx = a;
            self.worst_gate = Some((src_start, src_end, g));
        }
    }

    /// Adds another report (parallel planning).
    pub fn merge(&mut self, o: &RetimeReport) {
        self.events += o.events;
        self.notes += o.notes;
        self.collapsed_notes += o.collapsed_notes;
        self.unrepresentable += o.unrepresentable;
        if o.worst_event.is_some() && (self.worst_event.is_none() || o.max_abs_err_fx > self.max_abs_err_fx) {
            self.max_abs_err_fx = o.max_abs_err_fx;
            self.worst_event = o.worst_event;
        }
        if o.worst_gate.is_some() && (self.worst_gate.is_none() || o.max_abs_gate_err_fx > self.max_abs_gate_err_fx) {
            self.max_abs_gate_err_fx = o.max_abs_gate_err_fx;
            self.worst_gate = o.worst_gate;
        }
        for (a, b) in self.hist.iter_mut().zip(o.hist.iter()) {
            *a += b;
        }
    }

    /// Largest timestamp error in milliseconds.
    pub fn max_err_ms(&self) -> f64 {
        self.max_abs_err_fx as f64 / NS_FX as f64 / 1e6
    }

    /// Largest note-duration error in milliseconds.
    pub fn max_gate_err_ms(&self) -> f64 {
        self.max_abs_gate_err_fx as f64 / NS_FX as f64 / 1e6
    }

    /// An upper bound (ns, within 12.5 %) of the `q` quantile (0…1) of the
    /// timestamp |errors|; `None` without placed timestamps.
    pub fn quantile_ns(&self, q: f64) -> Option<f64> {
        let total: u64 = self.hist.iter().sum();
        if total == 0 {
            return None;
        }
        let rank = ((q.clamp(0.0, 1.0) * total as f64).ceil() as u64).clamp(1, total);
        let mut seen = 0u64;
        for (b, &c) in self.hist.iter().enumerate() {
            seen += c;
            if seen >= rank {
                return Some(bucket_upper_ns(b).min(self.max_abs_err_fx as f64 / NS_FX as f64 + 1.0));
            }
        }
        None
    }

    /// True when every timestamp and every note duration is within `tol_fx`,
    /// no note collapsed and nothing was out of range — the strict Apply gate.
    pub fn within(&self, tol_fx: u128) -> bool {
        self.unrepresentable == 0
            && self.collapsed_notes == 0
            && self.max_abs_err_fx <= tol_fx
            && self.max_abs_gate_err_fx <= tol_fx
    }
}

/// The smallest PPQN at which nearest-tick placement is guaranteed within `tol_ms` everywhere the tempo is at least
/// `min_bpm` (half a tick ≤ tol for timestamps; one tick ≤ tol when `durations` is true, since both ends of a note can
/// err in opposite directions). `None` for unusable inputs or when the answer exceeds the native PPQN limit. The
/// measured report stays authoritative: actual errors are usually smaller than this bound.
pub fn guaranteed_ppqn(min_bpm: f64, tol_ms: f64, durations: bool) -> Option<u32> {
    if !(min_bpm.is_finite() && min_bpm > 0.0 && tol_ms.is_finite() && tol_ms > 0.0) {
        return None;
    }
    // One tick lasts 60000 / (BPM · PPQN) ms.
    let tick_budget = if durations { tol_ms } else { 2.0 * tol_ms };
    let p = (60_000.0 / (min_bpm * tick_budget)).ceil().max(1.0);
    if p > f64::from(super::timing::MAX_NATIVE_PPQN) { None } else { Some(p as u32) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_monotone_and_bound_their_values() {
        let mut last = 0;
        for ns in [0u64, 1, 2, 3, 7, 8, 9, 15, 16, 1000, 999_999, 1_000_000, u64::MAX] {
            let b = bucket_of(ns);
            assert!(b >= last, "{ns}");
            last = b;
            assert!(bucket_upper_ns(b) >= ns as f64, "{ns} > {}", bucket_upper_ns(b));
        }
    }

    #[test]
    fn guaranteed_ppqn_matches_half_tick_rule() {
        // 120 BPM, 1 ms: half a tick ≤ 1 ms needs a tick ≤ 2 ms → PPQN ≥ 250.
        assert_eq!(guaranteed_ppqn(120.0, 1.0, false), Some(250));
        assert_eq!(guaranteed_ppqn(120.0, 1.0, true), Some(500));
        assert_eq!(guaranteed_ppqn(0.0, 1.0, false), None);
    }
}
