//! v1.4 (parity S39): Change Visual Time Signature — Spiderweb 1.8.3's rebar (`notes/rebar.py`): a stretch of whole
//! bars gets a new time signature, each old bar becoming ONE new bar. Its notes stretch in ticks and its tempo scales
//! by the same factor, so it sounds exactly the same; the old signature and tempo come back after it and everything
//! after moves along. Only the bar lines change.
//!
//! Factor of a bar = new bar length / old bar length (4/4 at 100 BPM → 6/4 = ×1.5 = 150 BPM); with mixed signatures
//! inside, each old bar has its own factor. A tempo ramp across the stretch's edge or across a change of factor cannot
//! keep its sound: refused, as upstream refuses a catch-up or Keep timing part there.
//!
//! Built on Visual BPM ([`plan_visual_bpm`]): the target tempo is the scaled curve, every note, event, clip and lane
//! keeps its time through the same retime map; then the meter inside the stretch is replaced.

use crate::model::conductor::{Conductor, Interp, TempoPoint, TimeSignature};
use crate::model::document::PlumDocument;
use crate::model::project::Bpm;
use crate::model::tempo::TempoValue;
use crate::view::grid::MeterMap;

use super::ppqn::current_ppqn;
use super::visual_bpm::{VbpmPlan, plan_visual_bpm};

/// A prepared change: apply `plan` like a Visual BPM plan.
#[derive(Debug)]
pub struct RebarPlan {
    pub plan: VbpmPlan,
    /// The target tempo curve (for moving the views with the retime map).
    pub target: Vec<TempoPoint>,
    /// The stretch in old ticks and its end in new ticks.
    pub from_tick: u64,
    pub old_end: u64,
    pub new_end: u64,
    /// Bars changed and the smallest / largest factor.
    pub bars: u64,
    pub factors: (f64, f64),
}

/// `b` BPM as an exact-decimal tempo (6 decimals).
fn bpm_value(b: f64) -> Result<TempoValue, String> {
    let s = format!("{b:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    Bpm::parse(s).map(TempoValue::Bpm).map_err(|e| format!("{s} BPM cannot be stored ({e:?}). Nothing was changed."))
}

/// The BPM of `v` × `f` (unchanged when `f` is 1).
fn scaled(v: TempoValue, f: f64) -> Result<TempoValue, String> {
    if f == 1.0 {
        return Ok(v);
    }
    bpm_value(crate::model::conductor::tempo_bpm_f64(v) * f)
}

/// The tempo at old tick `t` (the point at or before it; a ramp interpolated linearly in ticks).
fn bpm_at(points: &[TempoPoint], t: u64) -> Option<(usize, f64)> {
    let i = points.partition_point(|p| p.tick <= t).checked_sub(1)?;
    let p = &points[i];
    let v = p.bpm_f64();
    if p.interp == Interp::Linear
        && let Some(q) = points.get(i + 1)
        && q.tick > p.tick
    {
        let w = (t - p.tick) as f64 / (q.tick - p.tick) as f64;
        return Some((i, v + (q.bpm_f64() - v) * w));
    }
    Some((i, v))
}

/// Plans the change of bars `first..=last` (1-based measures) to `numerator`/2^`denom_pow`.
pub fn plan_rebar(
    doc: &PlumDocument, first: u64, last: u64, numerator: u8, denom_pow: u8,
) -> Result<RebarPlan, String> {
    let ppq = current_ppqn(doc).map_err(|e| e.replace("Change PPQN", "Change Visual Time Signature"))?;
    if numerator == 0 || denom_pow > 7 {
        return Err("Pick a time signature from 1/1 to 255/128.".into());
    }
    if first == 0 || last < first {
        return Err("Pick the first and the last bar (from 1).".into());
    }
    if !doc.conductor().timing_editable() {
        return Err(
            "Change Visual Time Signature needs one tempo map; a Format 2 project keeps a tempo per sequence.".into()
        );
    }
    let meter = MeterMap::new(doc.division(), &doc.meter_events(0));
    if !meter.is_musical() {
        return Err("Change Visual Time Signature needs musical (PPQN) timing.".into());
    }
    let whole = 4 * u64::from(ppq) * u64::from(numerator);
    let den = 1u64 << denom_pow;
    if whole % den != 0 {
        return Err(format!(
            "A {numerator}/{den} bar is not a whole number of ticks at {ppq} PPQN; change the PPQN first."
        ));
    }
    let new_len = whole / den;
    // The old bars: (start, length).
    let mut bars: Vec<(u64, u64)> = Vec::new();
    for m in first..=last {
        let (Some(s), Some(e)) = (meter.measure_start(m), meter.measure_start(m + 1)) else {
            return Err(format!("Bar {m} is beyond the song's last tick."));
        };
        if e <= s {
            return Err(format!("Bar {m} is empty."));
        }
        bars.push((s, e - s));
    }
    let a = bars[0].0;
    let b = bars.last().map(|&(s, l)| s + l).expect("one bar or more");
    // New starts of the old bars.
    let mut starts = Vec::with_capacity(bars.len());
    let mut at = a;
    for _ in &bars {
        starts.push(at);
        at = at.checked_add(new_len).ok_or("The changed bars reach beyond what PlumSpirit can store.")?;
    }
    let new_b = at;
    let factor = |k: usize| new_len as f64 / bars[k].1 as f64;
    // Old tick -> new tick.
    let map = |t: u64| -> u64 {
        if t < a {
            t
        } else if t >= b {
            t - b + new_b
        } else {
            let k = bars.partition_point(|&(s, _)| s <= t) - 1;
            let (s, l) = bars[k];
            starts[k] + ((u128::from(t - s) * u128::from(new_len) + u128::from(l / 2)) / u128::from(l)) as u64
        }
    };
    let factor_at =
        |t: u64| -> f64 { if t < a || t >= b { 1.0 } else { factor(bars.partition_point(|&(s, _)| s <= t) - 1) } };
    let pts = doc.conductor().tempo_points();
    // A ramp may not cross a line where the factor changes.
    let mut lines: Vec<(u64, u64)> = vec![(a, first)];
    for (k, &(s, _)) in bars.iter().enumerate().skip(1) {
        if factor(k) != factor(k - 1) {
            lines.push((s, first + k as u64));
        }
    }
    lines.push((b, last + 1));
    for w in pts.windows(2) {
        if w[0].interp == Interp::Linear
            && let Some(&(_, bar)) = lines.iter().find(|&&(t, _)| w[0].tick < t && t < w[1].tick)
        {
            return Err(format!(
                "A tempo ramp crosses the line of bar {bar}, where the bars' stretch changes; its sound can't be kept (Spiderweb refuses this too). Pick other bars or end the ramp there. Nothing was changed."
            ));
        }
    }
    // The target curve: every old point moved and scaled, plus a point on
    // each line where the factor changes (the tempo there, scaled).
    let mut target: Vec<TempoPoint> = Vec::with_capacity(pts.len() + lines.len());
    for p in pts {
        let mut q = p.clone();
        q.tick = map(p.tick);
        q.value = scaled(p.value, factor_at(p.tick))?;
        target.push(q);
    }
    for &(t, _) in &lines {
        if pts.iter().any(|p| p.tick == t) {
            continue;
        }
        let Some((i, v)) = bpm_at(pts, t) else {
            continue;
        };
        let mut q = pts[i].clone();
        q.tick = map(t);
        q.value = bpm_value(v * factor_at(t))?;
        // A held tempo at the old point's value comes back unchanged.
        if factor_at(t) == 1.0 && pts[i].interp == Interp::Step {
            q.value = pts[i].value;
        }
        q.implicit = false;
        q.origin = None;
        target.push(q);
    }
    target.sort_by_key(|p| p.tick);
    target.dedup_by_key(|p| p.tick);
    let plan = plan_visual_bpm(doc, &target, ppq)?;
    let mut plan = plan;
    // The meter: the new signature on the stretch, the old one back after.
    let cond = &plan.timebase.conductor;
    let old_after = meter.signature_at(b);
    let old_sig = doc.conductor().time_signatures().iter().rfind(|s| s.tick <= b).cloned();
    let mut sigs: Vec<TimeSignature> =
        cond.time_signatures().iter().filter(|s| s.tick < a || s.tick >= new_b).cloned().collect();
    let mut next = cond.next_id();
    let template = old_sig.clone().unwrap_or(TimeSignature {
        id: 0,
        tick: 0,
        numerator: 4,
        denom_pow: 2,
        clocks: 24,
        thirty_seconds: 8,
        implicit: false,
        origin: None,
    });
    sigs.push(TimeSignature {
        id: next,
        tick: a,
        numerator,
        denom_pow,
        clocks: 24,
        thirty_seconds: 8,
        implicit: false,
        origin: None,
    });
    next += 1;
    if !sigs.iter().any(|s| s.tick == new_b) && old_after.is_some() {
        sigs.push(TimeSignature { id: next, tick: new_b, implicit: false, origin: None, ..template });
        next += 1;
    }
    sigs.sort_by_key(|s| s.tick);
    let rebuilt = Conductor::from_parts_with_master(
        cond.scope(),
        cond.tempo_points().to_vec(),
        sigs,
        cond.markers().to_vec(),
        cond.master_volume().to_vec(),
        next,
    )
    .map_err(|m| format!("The new meter is not valid ({m}). Nothing was changed."))?;
    plan.timebase.conductor = rebuilt;
    let fs: Vec<f64> = (0..bars.len()).map(factor).collect();
    Ok(RebarPlan {
        plan,
        target,
        from_tick: a,
        old_end: b,
        new_end: new_b,
        bars: bars.len() as u64,
        factors: (fs.iter().copied().fold(f64::INFINITY, f64::min), fs.iter().copied().fold(0.0, f64::max)),
    })
}
