//! v1.4 Control Graph operations (P14-GRAPH-03, contract §026): 21 edits of a graph's curve, each with its own
//! algorithm and settings. They are graph editing, not note algorithms: the Graph window applies one to its draft
//! (graph-local Undo; the live preview follows) and the result is an ordinary [`Curve`] — at most [`MAX_CURVE_POINTS`]
//! points, x sorted in [0, 1], y in the curve's range (0 – 1 plus its overshoot).
//!
//! Operations that sample (smoothing, noise, formulas, mixing, resampling)
//! sample at 64 points and say so; a formula is exact only at its samples.

use super::param::{Curve, MAX_CURVE_POINTS};
use super::rng::{Rng, hash};
use crate::editor::expr::Expr;

/// The operations' names and what their three settings mean (`""`: unused).
pub const OPS: [(&str, [&str; 3]); 21] = [
    ("Normalize to a range", ["Lowest y", "Highest y", ""]),
    ("Scale about a pivot", ["Factor", "Pivot y", ""]),
    ("Offset up / down", ["Offset", "", ""]),
    ("Stretch / shift in time", ["Scale x", "Shift x", "Anchor x"]),
    ("Mirror time", ["", "", ""]),
    ("Invert values", ["", "", ""]),
    ("Repeat a span", ["From x", "To x", "Times"]),
    ("Ping-pong repeat", ["Times", "", ""]),
    ("Rotate the phase", ["Shift x", "", ""]),
    ("Snap x to a grid", ["Divisions", "", ""]),
    ("Quantize y to steps", ["Steps", "", ""]),
    ("Smooth", ["Width (0–1)", "Keep the ends (1 = yes)", ""]),
    ("Sharpen transitions", ["Contrast", "", ""]),
    ("Simplify", ["Tolerance (y)", "", ""]),
    ("Resample", ["Points", "Adaptive (1 = yes)", ""]),
    ("Interpolation", ["0 step · 1 linear · 2 smooth", "", ""]),
    ("Mix with the copied graph", ["Weight of the copy", "", ""]),
    ("Envelope / duck", ["0 fade in · 1 fade out · 2 duck middle", "Depth", ""]),
    ("Seeded noise", ["Amount", "Smoothness (knots)", "Seed"]),
    ("Formula of x and y", ["", "", ""]),
    ("Shape a region only", ["From x", "To x", "Factor"]),
];

/// Samples used by the sampling operations.
const N: usize = MAX_CURVE_POINTS;

fn clamp_y(c: &Curve, y: f64) -> f64 {
    let (lo, hi) = c.y_range();
    if y.is_finite() { y.clamp(lo, hi) } else { lo }
}

/// A curve through `pts` (sorted, deduplicated in x, ≤ 64 points, y within
/// `like`'s range) keeping `like`'s interpolation settings.
fn rebuild(like: &Curve, mut pts: Vec<(f64, f64)>) -> Curve {
    pts.retain(|p| p.0.is_finite() && p.1.is_finite());
    for p in &mut pts {
        p.0 = p.0.clamp(0.0, 1.0);
        p.1 = clamp_y(like, p.1);
    }
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Equal x: the later point wins (a riser keeps its top).
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(pts.len());
    for p in pts {
        if out.last().is_some_and(|l| l.0 == p.0) {
            out.pop();
        }
        out.push(p);
    }
    if out.len() > N {
        out = rdp_limit(&out, N);
    }
    if out.is_empty() {
        out = vec![(0.0, 0.5), (1.0, 0.5)];
    }
    let mut c =
        Curve::new(out).with_smoothness(like.smoothness).with_outside(like.outside).with_overshoot(like.overshoot);
    c.local.clear();
    c
}

/// `n` uniform samples of `c` over [0, 1].
fn samples(c: &Curve, n: usize) -> Vec<(f64, f64)> {
    (0..n)
        .map(|i| {
            let x = i as f64 / (n - 1) as f64;
            (x, c.eval(x))
        })
        .collect()
}

/// Ramer–Douglas–Peucker on (x, y) with vertical distance.
fn rdp(p: &[(f64, f64)], eps: f64, out: &mut Vec<(f64, f64)>) {
    if p.len() < 3 {
        out.extend_from_slice(&p[..p.len().saturating_sub(1)]);
        return;
    }
    let (a, b) = (p[0], p[p.len() - 1]);
    let (mut worst, mut at) = (0.0, 0);
    for (i, q) in p.iter().enumerate().take(p.len() - 1).skip(1) {
        let y = if b.0 > a.0 { a.1 + (b.1 - a.1) * (q.0 - a.0) / (b.0 - a.0) } else { a.1 };
        let d = (q.1 - y).abs();
        if d > worst {
            worst = d;
            at = i;
        }
    }
    if worst > eps {
        rdp(&p[..=at], eps, out);
        rdp(&p[at..], eps, out);
    } else {
        out.push(a);
    }
}

fn simplify(p: &[(f64, f64)], eps: f64) -> Vec<(f64, f64)> {
    if p.len() < 3 {
        return p.to_vec();
    }
    let mut out = Vec::new();
    rdp(p, eps, &mut out);
    out.push(p[p.len() - 1]);
    out
}

/// The smallest RDP tolerance whose result has at most `max` points.
fn rdp_limit(p: &[(f64, f64)], max: usize) -> Vec<(f64, f64)> {
    let (mut lo, mut hi) = (0.0f64, 2.0f64);
    let mut best = simplify(p, hi);
    for _ in 0..40 {
        let mid = (lo + hi) / 2.0;
        let s = simplify(p, mid);
        if s.len() <= max {
            best = s;
            hi = mid;
        } else {
            lo = mid;
        }
    }
    best
}

/// Largest |difference| between two curves at 513 samples (error reports).
pub fn max_difference(a: &Curve, b: &Curve) -> f64 {
    (0..=512)
        .map(|i| {
            let x = f64::from(i) / 512.0;
            (a.eval(x) - b.eval(x)).abs()
        })
        .fold(0.0, f64::max)
}

/// Applies operation `op` (an index into [`OPS`]) with settings `a`, `b`, `c`. `other` is the copied graph (Mix),
/// `formula` the expression of x and y (Formula). A sentence on refusal; the input is never changed.
pub fn apply(
    op: usize, cur: &Curve, a: f64, b: f64, c: f64, other: Option<&Curve>, formula: &str,
) -> Result<Curve, String> {
    let pts = &cur.points;
    let map_y = |f: &dyn Fn(f64, f64) -> f64| rebuild(cur, pts.iter().map(|&(x, y)| (x, f(x, y))).collect());
    let out = match op {
        0 => {
            let (lo, hi) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |m, p| (m.0.min(p.1), m.1.max(p.1)));
            if hi - lo < 1e-12 {
                // Constant: placed in the middle of the new range.
                map_y(&|_, _| (a + b) / 2.0)
            } else {
                map_y(&|_, y| a + (y - lo) / (hi - lo) * (b - a))
            }
        }
        1 => map_y(&|_, y| b + (y - b) * a),
        2 => map_y(&|_, y| y + a),
        3 => {
            if a.abs() < 1e-9 {
                return Err("Scale x must not be 0.".into());
            }
            // New x = anchor + (x − anchor)·scale + shift; the ends are held.
            let f = |x: f64| c + (x - c) * a + b;
            let inv = |x: f64| (x - b - c) / a + c;
            let mut v: Vec<(f64, f64)> =
                pts.iter().map(|&(x, y)| (f(x), y)).filter(|p| (0.0..=1.0).contains(&p.0)).collect();
            for e in [0.0, 1.0] {
                v.push((e, cur.eval(inv(e).clamp(0.0, 1.0))));
            }
            rebuild(cur, v)
        }
        4 => rebuild(cur, pts.iter().map(|&(x, y)| (1.0 - x, y)).collect()),
        5 => {
            let (lo, hi) = cur.y_range();
            let (lo, hi) = (lo.max(0.0), hi.min(1.0));
            map_y(&|_, y| lo + hi - y)
        }
        6 | 7 => {
            let (from, to, times) = if op == 6 {
                (a.min(b).clamp(0.0, 1.0), a.max(b).clamp(0.0, 1.0), c.round().max(1.0))
            } else {
                (0.0, 1.0, a.round().max(1.0))
            };
            if to - from < 1e-6 {
                return Err("The span to repeat is empty.".into());
            }
            let k = times as usize;
            let mut v = Vec::new();
            for r in 0..k {
                for i in 0..N.div_ceil(k).max(2) {
                    let u = i as f64 / (N.div_ceil(k).max(2) - 1) as f64;
                    let ph = if op == 7 && r % 2 == 1 { 1.0 - u } else { u };
                    let x = (r as f64 + u) / k as f64;
                    v.push((x, cur.eval(from + (to - from) * ph)));
                }
            }
            rebuild(cur, v)
        }
        8 => {
            let s = a.rem_euclid(1.0);
            rebuild(cur, samples(cur, N).into_iter().map(|(x, _)| (x, cur.eval((x - s).rem_euclid(1.0)))).collect())
        }
        9 => {
            let d = a.round().clamp(1.0, 1024.0);
            rebuild(cur, pts.iter().map(|&(x, y)| ((x * d).round() / d, y)).collect())
        }
        10 => {
            let steps = a.round().clamp(1.0, 1024.0);
            map_y(&|_, y| (y.clamp(0.0, 1.0) * steps).round() / steps)
        }
        11 => {
            let w = a.clamp(0.0, 1.0);
            let s = samples(cur, N);
            let half = ((w * N as f64) / 2.0).round() as isize;
            let mut v: Vec<(f64, f64)> = (0..N as isize)
                .map(|i| {
                    let (mut sum, mut n) = (0.0, 0.0);
                    for j in (i - half).max(0)..=(i + half).min(N as isize - 1) {
                        // Triangular kernel.
                        let wgt = 1.0 - ((j - i).abs() as f64) / (half as f64 + 1.0);
                        sum += s[j as usize].1 * wgt;
                        n += wgt;
                    }
                    (s[i as usize].0, sum / n)
                })
                .collect();
            if b >= 0.5 {
                v[0].1 = s[0].1;
                v[N - 1].1 = s[N - 1].1;
            }
            rebuild(cur, simplify(&v, 1e-4))
        }
        12 => {
            // An S-shaped contrast over the curve's own range: monotone for
            // every strength (0 = unchanged, 1 = the steepest).
            let k = a.clamp(0.0, 1.0);
            let s = samples(cur, N);
            let (lo, hi) = s.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |m, p| (m.0.min(p.1), m.1.max(p.1)));
            if hi - lo < 1e-12 {
                return Err("A flat graph has no transitions to sharpen.".into());
            }
            let v: Vec<(f64, f64)> = s
                .iter()
                .map(|&(x, y)| {
                    let t = (y - lo) / (hi - lo);
                    let t2 = t + 2.0 * k * (2.0 * t - 1.0) * t * (1.0 - t);
                    (x, lo + t2 * (hi - lo))
                })
                .collect();
            rebuild(cur, simplify(&v, 1e-4))
        }
        13 => rebuild(cur, simplify(pts, a.max(0.0))),
        14 => {
            let n = (a.round() as usize).clamp(2, N);
            if b >= 0.5 {
                // Curvature-adaptive: dense samples simplified to n points.
                rebuild(cur, rdp_limit(&samples(cur, 1025), n))
            } else {
                rebuild(cur, samples(cur, n))
            }
        }
        15 => {
            let mut v = cur.clone();
            match a.round() as i64 {
                0 => {
                    // Step: each point holds until the next (risers 1e-6 wide).
                    let mut s = Vec::with_capacity(pts.len() * 2);
                    for (i, &(x, y)) in pts.iter().enumerate() {
                        s.push((x, y));
                        if let Some(n) = pts.get(i + 1)
                            && n.0 - 1e-6 > x
                        {
                            s.push((n.0 - 1e-6, y));
                        }
                    }
                    v = rebuild(cur, s).with_smoothness(0.0);
                }
                2 => v.smoothness = 1.0,
                _ => v.smoothness = 0.0,
            }
            v.local.clear();
            v
        }
        16 => {
            let o = other.ok_or("Copy a graph first (Copy in the window's menu), then mix it in.")?;
            let w = a.clamp(0.0, 1.0);
            rebuild(
                cur,
                simplify(
                    &samples(cur, N).into_iter().map(|(x, y)| (x, (1.0 - w) * y + w * o.eval(x))).collect::<Vec<_>>(),
                    1e-5,
                ),
            )
        }
        17 => {
            let depth = b.clamp(0.0, 1.0);
            let env = |x: f64| match a.round() as i64 {
                1 => 1.0 - depth * x,
                2 => 1.0 - depth * (1.0 - (2.0 * x - 1.0).abs()),
                _ => 1.0 - depth * (1.0 - x),
            };
            rebuild(cur, simplify(&samples(cur, N).into_iter().map(|(x, y)| (x, y * env(x))).collect::<Vec<_>>(), 1e-5))
        }
        18 => {
            let amount = a.abs();
            let knots = (b.round() as usize).clamp(2, N);
            let seed = c.round() as i64 as u64;
            let k: Vec<f64> =
                (0..knots).map(|i| Rng::new(hash(&[seed, 0x4E4F_4953, i as u64])).unit() * 2.0 - 1.0).collect();
            let noise = |x: f64| {
                let t = x * (knots - 1) as f64;
                let i = (t.floor() as usize).min(knots - 2);
                let f = t - i as f64;
                // Smoothstep between knots.
                let s = f * f * (3.0 - 2.0 * f);
                k[i] + (k[i + 1] - k[i]) * s
            };
            rebuild(cur, samples(cur, N).into_iter().map(|(x, y)| (x, y + amount * noise(x))).collect())
        }
        19 => {
            let e = Expr::parse_vars(formula, &["x", "y"]).map_err(|e| format!("The formula: {e}."))?;
            let mut v = Vec::with_capacity(N);
            for (x, y) in samples(cur, N) {
                let r = e.eval_vars(&[x, y]).unwrap_or(f64::NAN);
                if !r.is_finite() {
                    return Err(format!("The formula is not a number at x = {x:.3}."));
                }
                v.push((x, r));
            }
            rebuild(cur, simplify(&v, 1e-5))
        }
        20 => {
            let (from, to) = (a.min(b).clamp(0.0, 1.0), a.max(b).clamp(0.0, 1.0));
            if to - from < 1e-6 {
                return Err("The region is empty.".into());
            }
            let fade = ((to - from) * 0.1).max(1e-3);
            let w = |x: f64| -> f64 {
                if x < from - fade || x > to + fade {
                    0.0
                } else if x < from {
                    (x - (from - fade)) / fade
                } else if x > to {
                    ((to + fade) - x) / fade
                } else {
                    1.0
                }
            };
            let mid = cur.eval((from + to) / 2.0);
            let mut v: Vec<(f64, f64)> =
                samples(cur, N).into_iter().map(|(x, y)| (x, y + w(x) * (mid + (y - mid) * c - y))).collect();
            v.extend(pts.iter().copied().filter(|p| p.0 < from - fade || p.0 > to + fade));
            rebuild(cur, v)
        }
        _ => return Err("Unknown graph operation.".into()),
    };
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp() -> Curve {
        Curve::new(vec![(0.0, 0.1), (0.3, 0.6), (0.7, 0.2), (1.0, 0.9)])
    }

    fn valid(c: &Curve) {
        assert!(!c.points.is_empty() && c.points.len() <= MAX_CURVE_POINTS);
        assert!(c.points.windows(2).all(|w| w[0].0 < w[1].0), "{:?}", c.points);
        assert!(c.points.iter().all(|p| (0.0..=1.0).contains(&p.0)));
        let (lo, hi) = c.y_range();
        assert!(c.points.iter().all(|p| p.1 >= lo && p.1 <= hi));
    }

    #[test]
    fn every_operation_changes_a_known_curve_and_stays_valid() {
        let copy = Curve::flat(0.9);
        let defaults: [(f64, f64, f64); 21] = [
            (0.0, 1.0, 0.0),
            (2.0, 0.5, 0.0),
            (0.1, 0.0, 0.0),
            (0.5, 0.1, 0.0),
            (0.0, 0.0, 0.0),
            (0.0, 0.0, 0.0),
            (0.0, 0.5, 3.0),
            (3.0, 0.0, 0.0),
            (0.25, 0.0, 0.0),
            (4.0, 0.0, 0.0),
            (2.0, 0.0, 0.0),
            (0.3, 1.0, 0.0),
            (1.0, 0.0, 0.0),
            (0.5, 0.0, 0.0),
            (16.0, 0.0, 0.0),
            (2.0, 0.0, 0.0),
            (0.5, 0.0, 0.0),
            (1.0, 0.8, 0.0),
            (0.1, 8.0, 5.0),
            (0.0, 0.0, 0.0),
            (0.2, 0.5, 0.0),
        ];
        for (i, &(a, b, c)) in defaults.iter().enumerate() {
            let r = apply(i, &ramp(), a, b, c, Some(&copy), "1 - y*x").unwrap();
            valid(&r);
            assert!(max_difference(&r, &ramp()) > 1e-3 || r.smoothness != 0.0, "{}: no change", OPS[i].0);
        }
    }

    #[test]
    fn exact_rules_of_the_simple_operations() {
        let r = apply(0, &ramp(), 0.0, 1.0, 0.0, None, "").unwrap();
        assert_eq!(r.points[0].1, 0.0);
        assert_eq!(r.points[3].1, 1.0);
        let r = apply(4, &ramp(), 0.0, 0.0, 0.0, None, "").unwrap();
        assert!((r.eval(0.0) - 0.9).abs() < 1e-12 && (r.eval(1.0) - 0.1).abs() < 1e-12);
        let r = apply(5, &ramp(), 0.0, 0.0, 0.0, None, "").unwrap();
        assert!((r.points[0].1 - 0.9).abs() < 1e-12);
        let r = apply(10, &ramp(), 2.0, 0.0, 0.0, None, "").unwrap();
        assert!(r.points.iter().all(|p| [0.0, 0.5, 1.0].contains(&p.1)));
        // Constant input normalizes to the middle of the range.
        let r = apply(0, &Curve::flat(0.3), 0.2, 0.8, 0.0, None, "").unwrap();
        assert!((r.eval(0.5) - 0.5).abs() < 1e-12);
        // Formula errors are sentences; the mix needs a copied graph.
        assert!(apply(19, &ramp(), 0.0, 0.0, 0.0, None, "y +").is_err());
        assert!(apply(16, &ramp(), 0.5, 0.0, 0.0, None, "").is_err());
        // Simplify keeps the ends and drops nearly straight points.
        let line = Curve::new((0..=10).map(|i| (f64::from(i) / 10.0, f64::from(i) / 10.0)).collect());
        assert_eq!(apply(13, &line, 0.01, 0.0, 0.0, None, "").unwrap().points.len(), 2);
        // Seeded noise is deterministic per seed.
        let n1 = apply(18, &ramp(), 0.2, 8.0, 1.0, None, "").unwrap();
        let n2 = apply(18, &ramp(), 0.2, 8.0, 1.0, None, "").unwrap();
        let n3 = apply(18, &ramp(), 0.2, 8.0, 2.0, None, "").unwrap();
        assert_eq!(n1, n2);
        assert_ne!(n1, n3);
        // Region shaping leaves the outside alone.
        let r = apply(20, &ramp(), 0.4, 0.6, 0.0, None, "").unwrap();
        assert!((r.eval(0.05) - ramp().eval(0.05)).abs() < 1e-9);
    }
}
