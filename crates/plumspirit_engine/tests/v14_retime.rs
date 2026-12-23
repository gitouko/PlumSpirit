//! v1.4 P14-VBPM-01: the shared retime map against an independent clock.
//!
//! The oracle here does not use `TempoMap`: step tempos are integrated in exact
//! rational arithmetic, tick-linear ramps with the closed form
//! `60 / (P·a) · ln((b0 + a·x) / b0)` in f64 (the engine uses `ln_1p` / series
//! instead). The nearest target tick is searched independently on the oracle
//! clock and compared with the planner's choice.

use plumspirit_engine::model::retime::{
    self, Mapped, ONE_MS_FX, RetimeError, RetimeMap, RetimeReport, guaranteed_ppqn,
};
use plumspirit_engine::model::{Bpm, Interp, TempoPoint, TempoValue};

// ------------------------------------------------------------------ oracle

#[derive(Clone, Copy, Debug)]
enum Seg {
    /// Seconds per tick = num / den.
    Exact { num: u128, den: u128 },
    /// BPM b0 → b1 linearly over `len` ticks.
    Ramp { b0: f64, b1: f64, len: u64 },
}

struct Clock {
    ppqn: u64,
    starts: Vec<u64>,
    segs: Vec<Seg>,
}

fn bpm_ratio(v: TempoValue) -> (u128, u128) {
    match v {
        TempoValue::Micros(us) => (60_000_000, u128::from(us)),
        TempoValue::Bpm(b) => b.as_ratio(),
    }
}

fn bpm_f(v: TempoValue) -> f64 {
    let (n, d) = bpm_ratio(v);
    n as f64 / d as f64
}

impl Clock {
    fn new(ppqn: u32, pts: &[TempoPoint]) -> Clock {
        let p = u64::from(ppqn);
        let mut starts = vec![];
        let mut segs = vec![];
        for (i, pt) in pts.iter().enumerate() {
            starts.push(pt.tick);
            let next = pts.get(i + 1);
            let seg = match (pt.interp, next) {
                (Interp::Linear, Some(n)) if bpm_f(pt.value) != bpm_f(n.value) => {
                    Seg::Ramp { b0: bpm_f(pt.value), b1: bpm_f(n.value), len: n.tick - pt.tick }
                }
                _ => {
                    // seconds/tick = 60 / (BPM · P) = 60·d / (n·P)
                    let (n, d) = bpm_ratio(pt.value);
                    Seg::Exact { num: 60 * d, den: n * u128::from(p) }
                }
            };
            segs.push(seg);
        }
        Clock { ppqn: p, starts, segs }
    }

    fn all_exact(&self) -> bool {
        self.segs.iter().all(|s| matches!(s, Seg::Exact { .. }))
    }

    /// Exact seconds at tick `t` as a reduced fraction (step tempos only).
    fn exact_at(&self, t: u64) -> Frac {
        let mut acc = Frac::zero();
        for (i, s) in self.segs.iter().enumerate() {
            let a = self.starts[i];
            if t <= a {
                break;
            }
            let b = self.starts.get(i + 1).copied().unwrap_or(u64::MAX).min(t);
            let Seg::Exact { num, den } = *s else { panic!("exact clock with a ramp") };
            acc = acc.add(Frac::new(num * u128::from(b - a), den));
        }
        acc
    }

    /// Seconds at tick `t` in f64 (ramps by the closed-form logarithm).
    fn f64_at(&self, t: u64) -> f64 {
        let mut acc = 0.0;
        for (i, s) in self.segs.iter().enumerate() {
            let a = self.starts[i];
            if t <= a {
                break;
            }
            let b = self.starts.get(i + 1).copied().unwrap_or(u64::MAX).min(t);
            let x = (b - a) as f64;
            acc += match *s {
                Seg::Exact { num, den } => x * num as f64 / den as f64,
                Seg::Ramp { b0, b1, len } => {
                    let slope = (b1 - b0) / len as f64;
                    60.0 / (self.ppqn as f64 * slope) * ((b0 + slope * x) / b0).ln()
                }
            };
        }
        acc
    }
}

#[derive(Clone, Copy, Debug)]
struct Frac {
    num: u128,
    den: u128,
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

impl Frac {
    fn zero() -> Frac {
        Frac { num: 0, den: 1 }
    }
    fn new(num: u128, den: u128) -> Frac {
        let g = gcd(num, den).max(1);
        Frac { num: num / g, den: den / g }
    }
    fn add(self, o: Frac) -> Frac {
        let g = gcd(self.den, o.den);
        let l = self.den / g * o.den;
        let n = self.num * (l / self.den) + o.num * (l / o.den);
        Frac::new(n, l)
    }
    /// |self − o| compared with |self − p|: Ordering of the two distances.
    fn cmp(self, o: Frac) -> std::cmp::Ordering {
        (self.num * o.den).cmp(&(o.num * self.den))
    }
    fn sub_abs(self, o: Frac) -> Frac {
        let (a, b) = if self.cmp(o).is_ge() { (self, o) } else { (o, self) };
        let g = gcd(a.den, b.den);
        let l = a.den / g * b.den;
        Frac::new(a.num * (l / a.den) - b.num * (l / b.den), l)
    }
    fn to_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }
}

/// The oracle's nearest target tick (exact clocks): smallest q with
/// S1(q) ≥ s by bisection, then the closer of q and q − 1 (ties: earlier).
fn oracle_nearest_exact(dst: &Clock, s: Frac, hi_bound: u64) -> (u64, Frac) {
    let (mut lo, mut hi) = (0u64, hi_bound);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if dst.exact_at(mid).cmp(s).is_ge() {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let q = lo;
    let d_hi = dst.exact_at(q).sub_abs(s);
    if q == 0 {
        return (0, d_hi);
    }
    let d_lo = dst.exact_at(q - 1).sub_abs(s);
    if d_lo.cmp(d_hi).is_le() { (q - 1, d_lo) } else { (q, d_hi) }
}

// ------------------------------------------------------------------ helpers

fn micros(tick: u64, us: u32) -> TempoPoint {
    retime::point(tick, TempoValue::Micros(us), Interp::Step)
}

fn bpm(tick: u64, v: u64, interp: Interp) -> TempoPoint {
    retime::point(tick, TempoValue::Bpm(Bpm::from_integer(v).unwrap()), interp)
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
}

fn random_step_curve(r: &mut Rng, n: usize, span: u64) -> Vec<TempoPoint> {
    let mut ticks: Vec<u64> = (0..n).map(|_| r.range(1, span)).collect();
    ticks.sort_unstable();
    ticks.dedup();
    let mut pts = vec![micros(0, r.range(150_000, 2_000_000) as u32)];
    for t in ticks {
        pts.push(micros(t, r.range(60_000, 3_000_000) as u32));
    }
    pts
}

const NS: f64 = 1e9;

// ------------------------------------------------------------------ tests

#[test]
fn golden_120_to_240_doubles_ticks_and_keeps_time() {
    let m = RetimeMap::new(960, &[micros(0, 500_000)], 960, &[micros(0, 250_000)]).unwrap();
    let s = m.map_tick(960);
    let e = m.map_tick(1440);
    assert_eq!((s.tick, s.err_fx), (1920, 0));
    assert_eq!((e.tick, e.err_fx), (2880, 0));
    // Independent clock: 0.5 s onset and 0.25 s duration on both sides.
    let c0 = Clock::new(960, &[micros(0, 500_000)]);
    let c1 = Clock::new(960, &[micros(0, 250_000)]);
    assert_eq!(c0.exact_at(960).to_f64(), 0.5);
    assert_eq!(c1.exact_at(1920).to_f64(), 0.5);
    assert_eq!(c1.exact_at(2880).sub_abs(c1.exact_at(1920)).to_f64(), 0.25);
    let mut rep = RetimeReport::new();
    rep.record_note(960, 1440, s, e);
    assert!(rep.within(ONE_MS_FX));
    assert_eq!(rep.max_abs_gate_err_fx, 0);
}

#[test]
fn golden_inverse_240_to_120_halves_ticks_with_ties_to_the_earlier_tick() {
    let m = RetimeMap::new(960, &[micros(0, 250_000)], 960, &[micros(0, 500_000)]).unwrap();
    assert_eq!(m.map_tick(1920).tick, 960);
    assert_eq!(m.map_tick(2880).tick, 1440);
    // An odd source tick sits exactly between two target ticks.
    let odd = m.map_tick(1921);
    assert_eq!(odd.tick, 960);
    assert!((odd.err_ns().abs() - 260_416.666).abs() < 1.0, "{}", odd.err_ns());
}

#[test]
fn identity_curve_is_exact_identity_including_ramps() {
    let curve = vec![
        bpm(0, 90, Interp::Linear),
        bpm(7_680, 240, Interp::Step),
        micros(9_000, 700_000),
        bpm(20_000, 30, Interp::Linear),
        bpm(40_000, 600, Interp::Step),
    ];
    let m = RetimeMap::new(960, &curve, 960, &curve).unwrap();
    let mut c = m.cursor();
    for t in (0..60_000).step_by(7) {
        let r = c.map_tick(t);
        assert_eq!((r.tick, r.err_fx), (t, 0), "tick {t}");
    }
}

#[test]
fn step_curves_match_the_exact_rational_oracle() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    for case in 0..40 {
        let p0 = [96u32, 480, 960, 1000, 3840][case % 5];
        let p1 = [960u32, 192, 7680, 441, 960][(case / 5) % 5];
        let src = random_step_curve(&mut r, 6, 200_000);
        let dst = random_step_curve(&mut r, 6, 200_000);
        let m = RetimeMap::new(p0, &src, p1, &dst).unwrap();
        let (c0, c1) = (Clock::new(p0, &src), Clock::new(p1, &dst));
        assert!(c0.all_exact() && c1.all_exact());
        let mut ticks: Vec<u64> = (0..300).map(|_| r.range(0, 400_000)).collect();
        ticks.push(0);
        ticks.sort_unstable();
        let mut cur = m.cursor();
        let mut last_q = 0;
        for &t in &ticks {
            let got = cur.map_tick(t);
            assert!(got.tick >= last_q, "case {case}: not monotone at {t}");
            last_q = got.tick;
            let s = c0.exact_at(t);
            let (q, d) = oracle_nearest_exact(&c1, s, 1 << 40);
            let got_d = c1.exact_at(got.tick).sub_abs(s);
            if got.tick != q {
                // Only a sub-femtosecond near-tie may pick the other neighbour.
                let gap = (got_d.to_f64() - d.to_f64()).abs() * NS;
                assert!(gap < 1e-6, "case {case} t {t}: got {} oracle {q}", got.tick);
            }
            // The planner's own error agrees with the oracle's clock.
            assert!(
                (got.err_ns().abs() - got_d.to_f64() * NS).abs() < 1e-3,
                "case {case} t {t}: planner {} ns, oracle {} ns",
                got.err_ns(),
                got_d.to_f64() * NS
            );
            // Nearest-tick placement never errs by more than half a target tick.
            let half = c1.exact_at(got.tick + 1).sub_abs(c1.exact_at(got.tick)).to_f64() / 2.0;
            let half_prev = if got.tick > 0 {
                c1.exact_at(got.tick).sub_abs(c1.exact_at(got.tick - 1)).to_f64() / 2.0
            } else {
                half
            };
            assert!(got_d.to_f64() <= half.max(half_prev) + 1e-15);
        }
    }
}

#[test]
fn ramps_match_the_closed_form_logarithm_oracle() {
    let src = vec![
        bpm(0, 120, Interp::Linear),
        bpm(3_840, 60, Interp::Step),
        bpm(7_680, 140, Interp::Linear),
        bpm(30_000, 141, Interp::Step),
    ];
    let dst = vec![
        bpm(0, 70, Interp::Linear),
        bpm(19_200, 300, Interp::Linear),
        bpm(57_600, 45, Interp::Step),
        micros(70_000, 432_101),
    ];
    for (p0, p1) in [(960u32, 960u32), (480, 3840), (960, 125)] {
        let m = RetimeMap::new(p0, &src, p1, &dst).unwrap();
        let (c0, c1) = (Clock::new(p0, &src), Clock::new(p1, &dst));
        let mut cur = m.cursor();
        let mut last = 0;
        for t in (0..120_000u64).step_by(13) {
            let got = cur.map_tick(t);
            assert!(got.tick >= last);
            last = got.tick;
            let s = c0.f64_at(t);
            let e = c1.f64_at(got.tick) - s;
            // Planner error vs oracle error (the two clocks agree to ~1e-9 s·rel).
            assert!(
                (got.err_ns() - e * NS).abs() < 1e-3 + s * 1e-6,
                "p{p0}->{p1} t {t}: {} vs {}",
                got.err_ns(),
                e * NS
            );
            // Neither neighbour is closer on the oracle clock.
            for q in [got.tick.saturating_sub(1), got.tick + 1] {
                let alt = (c1.f64_at(q) - s).abs();
                assert!(alt + 1e-9 >= e.abs(), "p{p0}->{p1} t {t}: {q} is closer");
            }
        }
    }
}

#[test]
fn random_access_equals_cursor_and_far_ticks_do_not_drift() {
    let src = vec![micros(0, 500_000), micros(1_000_000, 476_191)];
    let dst = vec![micros(0, 450_000), micros(5_000, 333_333)];
    let m = RetimeMap::new(960, &src, 960, &dst).unwrap();
    let (c0, c1) = (Clock::new(960, &src), Clock::new(960, &dst));
    for t in [0u64, 1, 959, 1_000_000, 123_456_789_012, 1_000_000_000_000] {
        let a = m.map_tick(t);
        let mut c = m.cursor();
        assert_eq!(a, c.map_tick(t));
        let s = c0.exact_at(t);
        let (q, _) = oracle_nearest_exact(&c1, s, 1 << 50);
        assert_eq!(a.tick, q, "tick {t}");
        // Never more than half the local target tick, however far the tick is:
        // 234.375 µs at 450,000 µs/quarter, 173.6 µs at 333,333 µs/quarter.
        let half = if a.tick < 5_000 { 234_375.0 } else { 173_612.0 };
        assert!(a.err_ns().abs() <= half, "tick {t}: {} ns", a.err_ns());
    }
}

#[test]
fn coarse_low_tempo_targets_are_reported_not_passed() {
    // Native 1 BPM at 960 PPQN: a tick is 62.5 ms, half a tick 31.25 ms.
    let m = RetimeMap::new(960, &[micros(0, 500_000)], 960, &[bpm(0, 1, Interp::Step)]).unwrap();
    let mut rep = RetimeReport::new();
    let mut c = m.cursor();
    for k in 0..200u64 {
        let (a, b) = (k * 97, k * 97 + 40);
        let (s, e) = (c.map_tick(a), c.map_tick(b));
        rep.record_note(a, b, s, e);
    }
    assert!(!rep.within(ONE_MS_FX));
    assert!(rep.max_err_ms() > 1.0 && rep.max_err_ms() <= 31.25 + 1e-9, "{}", rep.max_err_ms());
    assert!(rep.collapsed_notes > 0, "40-tick notes at 120 BPM are 20.8 ms < one 62.5 ms tick");
    assert!(rep.worst_event.is_some() && rep.worst_gate.is_some());
    // The bound says which PPQN would be needed for 1 ms everywhere at 1 BPM.
    assert_eq!(guaranteed_ppqn(1.0, 1.0, false), Some(30_000));
}

#[test]
fn sufficient_target_ppqn_meets_one_millisecond_on_wild_curves() {
    // A wildly varying target (stairs and ramps between 20 and 900 BPM).
    let mut dst = vec![bpm(0, 20, Interp::Linear)];
    let mut t = 0;
    for (i, v) in [900u64, 35, 400, 60, 777, 20, 300].iter().enumerate() {
        t += 50_000 + 10_000 * i as u64;
        dst.push(bpm(t, *v, if i % 2 == 0 { Interp::Step } else { Interp::Linear }));
    }
    let p1 = guaranteed_ppqn(20.0, 1.0, true).unwrap();
    assert_eq!(p1, 3000);
    let src = vec![micros(0, 500_000), bpm(9_600, 175, Interp::Step)];
    let m = RetimeMap::new(960, &src, p1, &dst).unwrap();
    let (c0, c1) = (Clock::new(960, &src), Clock::new(p1, &dst));
    let mut rep = RetimeReport::new();
    let mut c = m.cursor();
    let mut worst_oracle = 0f64;
    for k in 0..3_000u64 {
        let a = k * 113 + (k % 7);
        let b = a + 1 + (k % 480);
        let (s, e) = (c.map_tick(a), c.map_tick(b));
        rep.record_note(a, b, s, e);
        // Independent check of both ends and the duration.
        let es = c1.f64_at(s.tick) - c0.f64_at(a);
        let ee = c1.f64_at(e.tick) - c0.f64_at(b);
        worst_oracle = worst_oracle.max(es.abs()).max(ee.abs()).max((ee - es).abs());
    }
    assert!(rep.within(ONE_MS_FX), "{} ms / gate {} ms", rep.max_err_ms(), rep.max_gate_err_ms());
    assert!(worst_oracle <= 1e-3, "oracle worst {worst_oracle} s");
    let p99 = rep.quantile_ns(0.99).unwrap();
    assert!(p99 <= 1e6 + 1.0 && rep.quantile_ns(0.5).unwrap() <= p99);
    assert_eq!(rep.notes, 3_000);
    assert_eq!(rep.events, 6_000);
}

#[test]
fn one_tick_source_notes_collapse_when_the_target_is_coarser() {
    let m = RetimeMap::new(96_000, &[micros(0, 500_000)], 96, &[micros(0, 500_000)]).unwrap();
    let mut rep = RetimeReport::new();
    let (s, e) = (m.map_tick(96_000), m.map_tick(96_001));
    rep.record_note(96_000, 96_001, s, e);
    assert_eq!(rep.collapsed_notes, 1);
    assert!(!rep.within(ONE_MS_FX));
}

#[test]
fn notes_across_tempo_ramps_measure_duration_from_both_ends() {
    let src = vec![bpm(0, 100, Interp::Linear), bpm(9_600, 200, Interp::Step)];
    let dst = vec![bpm(0, 180, Interp::Linear), bpm(4_000, 90, Interp::Linear), bpm(20_000, 160, Interp::Step)];
    let m = RetimeMap::new(960, &src, 1920, &dst).unwrap();
    let (c0, c1) = (Clock::new(960, &src), Clock::new(1920, &dst));
    // A long note that starts in one ramp and ends after both.
    let (a, b) = (1_234u64, 15_678u64);
    let (s, e) = (m.map_tick(a), m.map_tick(b));
    let mut rep = RetimeReport::new();
    rep.record_note(a, b, s, e);
    let src_len = c0.f64_at(b) - c0.f64_at(a);
    let dst_len = c1.f64_at(e.tick) - c1.f64_at(s.tick);
    let gate_err = rep.worst_gate.unwrap().2 as f64 / (1u128 << 32) as f64 / NS;
    assert!(((dst_len - src_len) - gate_err).abs() < 1e-9, "{dst_len} {src_len} {gate_err}");
    // Scaling the gate by the start's BPM ratio would be far off here.
    let naive = (b - a) as f64 * 1920.0 / 960.0 * (180.0 / 100.0);
    assert!((naive - (e.tick - s.tick) as f64).abs() > 1000.0);
}

#[test]
fn invalid_curves_are_refused() {
    let ok = [micros(0, 500_000)];
    assert_eq!(RetimeMap::new(0, &ok, 960, &ok).unwrap_err(), RetimeError::ZeroPpqn);
    assert_eq!(RetimeMap::new(960, &[], 960, &ok).unwrap_err(), RetimeError::EmptyTempo);
    assert_eq!(
        RetimeMap::new(960, &ok, 960, &[micros(5, 500_000)]).unwrap_err(),
        RetimeError::FirstPointNotAtZero { tick: 5 }
    );
    assert_eq!(
        RetimeMap::new(960, &ok, 960, &[micros(0, 1), micros(0, 2)]).unwrap_err(),
        RetimeError::Unsorted { index: 1 }
    );
    assert_eq!(RetimeMap::new(960, &ok, 960, &[micros(0, 0)]).unwrap_err(), RetimeError::NonPositiveTempo { index: 0 });
    let _: Mapped = RetimeMap::new(960, &ok, 960, &ok).unwrap().map_tick(0);
}
