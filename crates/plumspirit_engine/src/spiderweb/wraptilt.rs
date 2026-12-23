//! v1.4 (parity S42): Spiderweb 1.8.3's tilted Wrapped slices (`wrap.py` `tilted`, `outline_edges`, `loop_edges`,
//! `knot_rows`, `inner_slices`, `no_slivers`; read as data). The notes' box is squeezed to a square (x = time, y =
//! keys, 0…1 each), the rows tilted by the angle: u along a row, v across. Each row's ends come from the smooth outline
//! through the key rows' ends (or a drawn custom shape's own outline), blended evenly between the outline's corners;
//! each note's centre line is cut there and at the slice cuts.

use super::after::Row;
use super::paths::P;

const SMOOTH: usize = 1;
const TIE: f64 = 0.3;
const SLIVER_PASSES: usize = 8;
const SLIVER_DRAWN: f64 = 0.005;
const SLIVER: f64 = 0.03;

fn r12(v: f64) -> f64 {
    (v * 1e12).round_ties_even() / 1e12
}

/// `np.searchsorted(a, v, "right")`.
fn ss_right(a: &[f64], v: f64) -> usize {
    a.partition_point(|x| *x <= v)
}

/// `np.searchsorted(a, v, "left")`.
fn ss_left(a: &[f64], v: f64) -> usize {
    a.partition_point(|x| *x < v)
}

/// Edges: (x1, y1, x2, y2, inside normal x, y) in the box (0…1).
type Edge = [f64; 6];

/// `rows_of` / `trim.runs`: each run's (key, first start, last end), by key
/// then time ("whole": one run per key; "each": touching notes).
fn runs(a: &[Row], each: bool) -> Vec<(i64, i64, i64)> {
    let mut order: Vec<usize> = (0..a.len()).collect();
    if each {
        order.sort_by_key(|&i| (a[i][2], a[i][0], a[i][1]));
    } else {
        order.sort_by_key(|&i| (a[i][2], a[i][0]));
    }
    let mut out: Vec<(i64, i64, i64)> = Vec::new();
    let mut reach = i64::MIN;
    for &i in &order {
        let x = a[i];
        let new = out.last().is_none_or(|l| l.0 != x[2]) || (each && x[0] > reach);
        if new {
            out.push((x[2], x[0], x[1]));
            reach = x[1];
        } else {
            reach = reach.max(x[1]);
            let l = out.last_mut().expect("a run");
            l.2 = l.2.max(x[1]);
        }
    }
    out
}

/// `outline_edges`: the smooth outline through the runs' ends.
fn outline_edges(a: &[Row], each: bool, t0: f64, w_t: f64, k0: i64, h: f64) -> Vec<Edge> {
    let rs = runs(a, each);
    let m = rs.len();
    let rk: Vec<i64> = rs.iter().map(|r| r.0).collect();
    let mut xs: Vec<f64> = rs.iter().map(|r| (r.1 as f64 - t0) / w_t).collect();
    let mut xe: Vec<f64> = rs.iter().map(|r| (r.2 as f64 - t0) / w_t).collect();
    let y: Vec<f64> = rk.iter().map(|k| ((k - k0) as f64 + 0.5) / h).collect();
    let half = 0.5 / h;
    let lift: Vec<f64> = rk.iter().map(|k| (k - k0) as f64 * 4.0).collect();
    let ls: Vec<f64> = (0..m).map(|i| xs[i] + lift[i]).collect();
    let le: Vec<f64> = (0..m).map(|i| xe[i] + lift[i]).collect();
    let overlapping = |dk: i64| -> (Vec<i64>, Vec<i64>) {
        let mut f = vec![-1i64; m];
        let mut l = vec![-2i64; m];
        for i in 0..m {
            let jl = ss_right(&le, xs[i] + lift[i] + dk as f64 * 4.0) as i64;
            let jh = ss_left(&ls, xe[i] + lift[i] + dk as f64 * 4.0) as i64 - 1;
            let mut ok = jl <= jh && jl < m as i64 && jh >= 0;
            let (cl, ch) = (jl.clamp(0, m as i64 - 1) as usize, jh.clamp(0, m as i64 - 1) as usize);
            ok &= rk[cl] == rk[i] + dk && rk[ch] == rk[i] + dk;
            if ok {
                f[i] = cl as i64;
                l[i] = ch as i64;
            }
        }
        (f, l)
    };
    let (up_f, up_l) = overlapping(1);
    let (dn_f, dn_l) = overlapping(-1);
    let lmatch: Vec<bool> = (0..m).map(|i| up_f[i] >= 0 && dn_f[up_f[i] as usize] == i as i64).collect();
    let rmatch: Vec<bool> = (0..m).map(|i| up_l[i] >= 0 && dn_l[up_l[i] as usize] == i as i64).collect();
    let mut lmatched_dn = vec![false; m];
    let mut rmatched_dn = vec![false; m];
    for i in 0..m {
        if lmatch[i] {
            lmatched_dn[up_f[i] as usize] = true;
        }
        if rmatch[i] {
            rmatched_dn[up_l[i] as usize] = true;
        }
    }
    for (x_, mat, up) in [(&mut xs, &lmatch, &up_f), (&mut xe, &rmatch, &up_l)] {
        let above: Vec<i64> = (0..m).map(|i| if mat[i] { up[i] } else { -1 }).collect();
        let mut below = vec![-1i64; m];
        for i in 0..m {
            if mat[i] {
                below[up[i] as usize] = i as i64;
            }
        }
        for _ in 0..SMOOTH {
            let snap = x_.clone();
            for i in 0..m {
                if above[i] >= 0 && below[i] >= 0 {
                    x_[i] = (snap[below[i] as usize] + 2.0 * snap[i] + snap[above[i] as usize]) / 4.0;
                }
            }
        }
    }
    let mut out: Vec<Edge> = Vec::new();
    for i in 0..m {
        if lmatch[i] {
            let j = up_f[i] as usize;
            out.push([xs[i], y[i], xs[j], y[j], y[j] - y[i], -(xs[j] - xs[i])]);
        }
    }
    for i in 0..m {
        if rmatch[i] {
            let j = up_l[i] as usize;
            out.push([xe[i], y[i], xe[j], y[j], -(y[j] - y[i]), xe[j] - xe[i]]);
        }
    }
    let top: Vec<bool> = up_f.iter().map(|v| *v < 0).collect();
    let bot: Vec<bool> = dn_f.iter().map(|v| *v < 0).collect();
    for (left, nx) in [(true, 1.0), (false, -1.0)] {
        let x_ = if left { &xs } else { &xe };
        let mat = if left { &lmatch } else { &rmatch };
        let mdn = if left { &lmatched_dn } else { &rmatched_dn };
        for i in 0..m {
            if !mat[i] && !top[i] {
                out.push([x_[i], y[i], x_[i], y[i] + half, nx, 0.0]);
            }
        }
        for i in 0..m {
            if !mdn[i] && !bot[i] {
                out.push([x_[i], y[i] - half, x_[i], y[i], nx, 0.0]);
            }
        }
    }
    let mid: Vec<f64> = (0..m).map(|i| (xs[i] + xe[i]) / 2.0).collect();
    for (sel, dy) in [(&top, half), (&bot, -half)] {
        for x_ in [&xs, &xe] {
            for i in 0..m {
                if !sel[i] {
                    continue;
                }
                let ex = mid[i] - x_[i];
                let (nx, ny) = (dy, -ex);
                let flip = nx * (mid[i] - (x_[i] + mid[i]) / 2.0) + ny * (-dy / 2.0) < 0.0;
                let (nx, ny) = if flip { (-nx, -ny) } else { (nx, ny) };
                out.push([x_[i], y[i], mid[i], y[i] + dy, nx, ny]);
            }
        }
    }
    out
}

/// `drawn_box`: (first tick, ticks across, lowest key place, keys across)
/// of a drawn outline, or None when it isn't where the notes are.
fn drawn_box(outline: &[Vec<P>], t0: f64, w_t: f64, k0: i64, h: f64) -> Option<(f64, f64, f64, f64)> {
    let pts: Vec<&P> = outline.iter().flatten().collect();
    if pts.is_empty() {
        return None;
    }
    let lo_t = pts.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
    let hi_t = pts.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
    let lo_p = pts.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let hi_p = pts.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
    let room = 0.03 * w_t + 1.0;
    let k0 = k0 as f64;
    if hi_t - lo_t < 1.0
        || hi_p - lo_p < 0.5
        || (lo_t - t0).abs() > room
        || (hi_t - (t0 + w_t)).abs() > room
        || (lo_p - (k0 - 0.5)).abs() > 1.01
        || (hi_p - (k0 + h - 0.5)).abs() > 1.01
    {
        return None;
    }
    Some((lo_t, hi_t - lo_t, lo_p, hi_p - lo_p))
}

/// `loop_edges`: a drawn outline's edges, each loop closed, inside = the
/// filled side (a loop inside an odd number of others is a hole).
fn loop_edges(loops: &[Vec<P>], t0: f64, w_t: f64, p0: f64, ph: f64) -> Vec<Edge> {
    let polys: Vec<(Vec<f64>, Vec<f64>)> = loops
        .iter()
        .map(|lp| {
            let mut x: Vec<f64> = lp.iter().map(|p| (p[0] - t0) / w_t).collect();
            let mut y: Vec<f64> = lp.iter().map(|p| (p[1] - p0) / ph).collect();
            if (x[0] - x[x.len() - 1]).abs() > 1e-12 || (y[0] - y[y.len() - 1]).abs() > 1e-12 {
                x.push(x[0]);
                y.push(y[0]);
            }
            (x, y)
        })
        .collect();
    let inside_count = |px: f64, py: f64, skip: usize| -> usize {
        let mut n = 0;
        for (j, (x, y)) in polys.iter().enumerate() {
            if j == skip {
                continue;
            }
            let mut c = 0usize;
            for i in 0..x.len() - 1 {
                let (ya, yb, xa, xb) = (y[i], y[i + 1], x[i], x[i + 1]);
                if (ya > py) != (yb > py) {
                    let xs = xa + (py - ya) * (xb - xa) / (yb - ya);
                    if xs > px {
                        c += 1;
                    }
                }
            }
            n += c % 2;
        }
        n
    };
    let mut out = Vec::new();
    for (j, (x, y)) in polys.iter().enumerate() {
        let area: f64 = (0..x.len() - 1).map(|i| x[i] * y[i + 1] - x[i + 1] * y[i]).sum();
        let hole = inside_count(x[0], y[0], j) % 2 == 1;
        let left = (area > 0.0) != hole;
        for i in 0..x.len() - 1 {
            let (dx, dy) = (x[i + 1] - x[i], y[i + 1] - y[i]);
            let (nx, ny) = if left { (-dy, dx) } else { (dy, -dx) };
            out.push([x[i], y[i], x[i + 1], y[i + 1], nx, ny]);
        }
    }
    out
}

/// `knot_rows`: each knot line's rows (u from, u to, its knot), in knot order then along the line.
fn knot_rows(edges: &[Edge], each: bool, c: f64, s: f64, knots: &[f64]) -> Vec<(f64, f64, usize)> {
    // (q, u, enter)
    let mut x: Vec<(usize, f64, bool)> = Vec::new();
    for e in edges {
        let v1 = r12(e[0] * s + e[1] * c);
        let v2 = r12(e[2] * s + e[3] * c);
        let (lo_v, hi_v) = (v1.min(v2), v1.max(v2));
        if hi_v - lo_v < 1e-15 {
            continue;
        }
        let qa = ss_left(knots, lo_v);
        let qb = ss_left(knots, hi_v) as i64 - 1;
        let enter = c * e[4] - s * e[5] > 0.0;
        let mut q = qa as i64;
        while q <= qb {
            let t = (knots[q as usize] - v1) / (v2 - v1);
            let px = e[0] + (e[2] - e[0]) * t;
            let py = e[1] + (e[3] - e[1]) * t;
            x.push((q as usize, px * c - py * s, enter));
            q += 1;
        }
    }
    if x.is_empty() {
        return Vec::new();
    }
    x.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(b.2.cmp(&a.2)));
    let one_per_line = |x: &[(usize, f64, bool)]| -> Vec<(f64, f64, usize)> {
        let mut out: Vec<(f64, f64, usize)> = Vec::new();
        for &(q, u, _) in x {
            match out.last_mut() {
                Some(l) if l.2 == q => l.1 = l.1.max(u),
                _ => out.push((u, u, q)),
            }
        }
        out
    };
    if !each {
        return one_per_line(&x);
    }
    let (mut si, mut ei): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    let mut depth = 0i64;
    for (i, &(q, _, enter)) in x.iter().enumerate() {
        if i == 0 || x[i - 1].0 != q {
            depth = 0;
        }
        depth += if enter { 1 } else { -1 };
        if enter && depth == 1 {
            si.push(i);
        }
        if !enter && depth == 0 {
            ei.push(i);
        }
    }
    if si.len() != ei.len() || si.iter().zip(&ei).any(|(s, e)| e < s || x[*s].0 != x[*e].0) {
        return one_per_line(&x);
    }
    si.iter().zip(&ei).map(|(&s, &e)| (x[s].1, x[e].1, x[s].0)).collect()
}

/// `inner_slices`: pieces in order within each group; the ones outside take the slice of the nearest piece inside in
/// their group (the one before, else after) → (the slices, the ones left outside).
fn inner_slices(k: &[i64], out_: &[bool], group: &[i64]) -> (Vec<i64>, Vec<bool>) {
    let n = k.len();
    if !out_.iter().any(|o| *o) {
        return (k.to_vec(), out_.to_vec());
    }
    let mut before = vec![-1i64; n];
    let mut b = -1i64;
    for i in 0..n {
        if !out_[i] {
            b = i as i64;
        }
        before[i] = b;
    }
    let mut after = vec![n as i64; n];
    let mut a = n as i64;
    for i in (0..n).rev() {
        if !out_[i] {
            a = i as i64;
        }
        after[i] = a;
    }
    let mut res = k.to_vec();
    let mut left = vec![false; n];
    for i in 0..n {
        let ok_b = before[i] >= 0 && group[before[i] as usize] == group[i];
        let ok_a = after[i] < n as i64 && group[after[i] as usize] == group[i];
        let near_b = if ok_b { (i as i64 - before[i]) as f64 } else { f64::INFINITY };
        let near_a = if ok_a { (after[i] - i as i64) as f64 } else { f64::INFINITY };
        let src = if near_b <= near_a { before[i] } else { after[i] };
        if out_[i] && (ok_b || ok_a) {
            res[i] = k[src.clamp(0, n as i64 - 1) as usize];
        }
        left[i] = out_[i] && !(ok_b || ok_a);
    }
    (res, left)
}

/// `no_slivers`: a piece shorter than `most` ticks between two touching
/// pieces of one other slice on its key takes theirs.
fn no_slivers(note: &[usize], k: &[i64], ta: &[i64], tb: &[i64], key: &[i64], most: f64) -> Vec<i64> {
    let n = note.len();
    if n == 0 {
        return Vec::new();
    }
    let mut gid = vec![0usize; n];
    let mut firsts: Vec<usize> = Vec::new();
    for i in 0..n {
        if i == 0 || note[i] != note[i - 1] || k[i] != k[i - 1] {
            firsts.push(i);
        }
        gid[i] = firsts.len() - 1;
    }
    let g = firsts.len();
    let gs: Vec<i64> = firsts.iter().map(|&f| ta[f]).collect();
    let mut ge: Vec<i64> = vec![i64::MIN; g];
    for i in 0..n {
        ge[gid[i]] = ge[gid[i]].max(tb[i]);
    }
    let mut gk: Vec<i64> = firsts.iter().map(|&f| k[f]).collect();
    let gkey: Vec<i64> = firsts.iter().map(|&f| key[f]).collect();
    let mut o: Vec<usize> = (0..g).collect();
    o.sort_by_key(|&j| (gkey[j], gs[j]));
    let s_: Vec<i64> = o.iter().map(|&j| gs[j]).collect();
    let e_: Vec<i64> = o.iter().map(|&j| ge[j]).collect();
    let y_: Vec<i64> = o.iter().map(|&j| gkey[j]).collect();
    let mut k_: Vec<i64> = o.iter().map(|&j| gk[j]).collect();
    for _ in 0..SLIVER_PASSES {
        if k_.len() < 3 {
            break;
        }
        let mut run = vec![0usize; g];
        let mut f_: Vec<usize> = Vec::new();
        for i in 0..g {
            if i == 0 || y_[i] != y_[i - 1] || s_[i] != e_[i - 1] || k_[i] != k_[i - 1] {
                f_.push(i);
            }
            run[i] = f_.len() - 1;
        }
        let nr = f_.len();
        if nr < 3 {
            break;
        }
        let rs: Vec<i64> = f_.iter().map(|&f| s_[f]).collect();
        let rk: Vec<i64> = f_.iter().map(|&f| k_[f]).collect();
        let ry: Vec<i64> = f_.iter().map(|&f| y_[f]).collect();
        let mut re = vec![i64::MIN; nr];
        for i in 0..g {
            re[run[i]] = re[run[i]].max(e_[i]);
        }
        let ln: Vec<f64> = (0..nr).map(|j| (re[j] - rs[j]) as f64).collect();
        let mut inner = vec![false; nr];
        for j in 1..nr - 1 {
            inner[j] = ry[j - 1] == ry[j]
                && ry[j + 1] == ry[j]
                && re[j - 1] == rs[j]
                && re[j] == rs[j + 1]
                && rk[j - 1] == rk[j + 1]
                && rk[j] != rk[j - 1]
                && ln[j] < most;
        }
        if !inner.iter().any(|v| *v) {
            break;
        }
        let mut nk = rk.clone();
        for j in 0..nr {
            let left = j > 0 && inner[j - 1] && ln[j - 1] <= ln[j];
            let right = j + 1 < nr && inner[j + 1] && ln[j + 1] < ln[j];
            if inner[j] && !left && !right {
                nk[j] = rk[j - 1];
            }
        }
        k_ = run.iter().map(|&r| nk[r]).collect();
    }
    for (i, &j) in o.iter().enumerate() {
        gk[j] = k_[i];
    }
    gid.iter().map(|&j| gk[j]).collect()
}

/// `tilted`: the notes cut into tilted slices → (the pieces, each one's slice). `f` = the cuts' shares (rising), `th` =
/// the angle in radians, `outline` = a drawn outline as loops of (tick, key) points.
pub fn tilted(a: &[Row], n: i64, f: &[f64], th: f64, each: bool, outline: Option<&[Vec<P>]>) -> (Vec<Row>, Vec<i64>) {
    if a.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let s0: Vec<i64> = a.iter().map(|r| r[0]).collect();
    let e0: Vec<i64> = a.iter().map(|r| r[1]).collect();
    let key: Vec<i64> = a.iter().map(|r| r[2]).collect();
    let t0i = *s0.iter().min().expect("notes");
    let w_ti = (*e0.iter().max().expect("notes") - t0i).max(1);
    let (t0, w_t) = (t0i as f64, w_ti as f64);
    let k0 = *key.iter().min().expect("notes");
    let h = (*key.iter().max().expect("notes") - k0 + 1) as f64;
    let (mut c, s) = (th.cos(), th.sin());
    if c.abs() < 1e-9 {
        c = 0.0;
    }
    let drawn = outline.and_then(|o| drawn_box(o, t0, w_t, k0, h));
    let (x0, x1, yc): (Vec<f64>, Vec<f64>, Vec<f64>) = match drawn {
        Some((t0f, w_tf, p0, ph)) => (
            s0.iter().map(|v| (*v as f64 - t0f) / w_tf).collect(),
            e0.iter().map(|v| (*v as f64 - t0f) / w_tf).collect(),
            key.iter().map(|k| (*k as f64 - p0) / ph).collect(),
        ),
        None => (
            s0.iter().map(|v| (*v as f64 - t0) / w_t).collect(),
            e0.iter().map(|v| (*v as f64 - t0) / w_t).collect(),
            key.iter().map(|k| ((k - k0) as f64 + 0.5) / h).collect(),
        ),
    };
    let edges = match (drawn, outline) {
        (Some((t0f, w_tf, p0, ph)), Some(o)) => loop_edges(o, t0f, w_tf, p0, ph),
        _ => outline_edges(a, each, t0, w_t, k0, h),
    };
    let mut knots: Vec<f64> = edges.iter().flat_map(|e| [r12(e[0] * s + e[1] * c), r12(e[2] * s + e[3] * c)]).collect();
    knots.sort_by(f64::total_cmp);
    knots.dedup();
    let nk = knots.len() as i64;
    if nk == 0 {
        return (a.to_vec(), vec![0; a.len()]);
    }
    let kn = |q: i64| knots[q.clamp(0, nk - 1) as usize];
    // pieces: (note, cell q, x from, x to)
    let step = if s > 0.0 { 1 } else { -1 };
    let mut idx: Vec<usize> = Vec::new();
    let mut qv: Vec<i64> = Vec::new();
    let mut xa: Vec<f64> = Vec::new();
    let mut xb: Vec<f64> = Vec::new();
    for i in 0..a.len() {
        let v0 = x0[i] * s + yc[i] * c;
        let v1 = x1[i] * s + yc[i] * c;
        let qa = ss_right(&knots, v0) as i64 - 1;
        let qb = ss_right(&knots, v1) as i64 - 1;
        let reps = (qb - qa).abs() + 1;
        for j in 0..reps {
            let q = qa + step * j;
            let y = yc[i];
            let ka = if q < 0 { -1e9 } else { kn(q) };
            let kb = if q + 1 >= nk { 1e9 } else { kn(q + 1) };
            let (pa, pb) = ((ka - y * c) / s, (kb - y * c) / s);
            idx.push(i);
            qv.push(q);
            xa.push(pa.min(pb).max(x0[i]).min(x1[i]));
            xb.push(pa.max(pb).max(x0[i]).min(x1[i]));
        }
    }
    let rows = knot_rows(&edges, each, c, s, &knots);
    let rlo: Vec<f64> = rows.iter().map(|r| r.0).collect();
    let rhi: Vec<f64> = rows.iter().map(|r| r.1).collect();
    let rstrip: Vec<f64> = rows.iter().map(|r| r.2 as f64).collect();
    let lifted: Vec<f64> = rows.iter().map(|r| r.0 + r.2 as f64 * 8.0).collect();
    let mut has: Vec<i64> = rows.iter().map(|r| r.2 as i64).collect();
    has.dedup();
    let ends_at = |q: i64, u: f64| -> (f64, f64) {
        let mut q = q;
        if !has.is_empty() {
            let i = has.partition_point(|v| *v < q).min(has.len() - 1);
            let j = i.saturating_sub(1);
            q = if (has[j] - q).abs() < (has[i] - q).abs() { has[j] } else { has[i] };
        }
        let qf = q as f64;
        let rs = ss_left(&rstrip, qf) as i64;
        let re = ss_right(&rstrip, qf) as i64;
        let pos = (ss_right(&lifted, u + qf * 8.0) as i64 - 1).clamp(rs, (re - 1).max(rs));
        let ok = re > rs && q >= 0 && q < nk;
        let pos = pos.clamp(0, (rlo.len() as i64 - 1).max(0)) as usize;
        if ok { (rlo[pos], rhi[pos]) } else { (f64::NAN, f64::NAN) }
    };
    let np_ = idx.len();
    let tie = if drawn.is_some() { 1e-9 } else { TIE / h };
    let (bt0, bw) = drawn.map_or((t0, w_t), |d| (d.0, d.1));
    let (mut a_lo, mut a_hi, mut b_lo, mut b_hi) = (vec![0.0; np_], vec![0.0; np_], vec![0.0; np_], vec![0.0; np_]);
    for p in 0..np_ {
        let (q, y) = (qv[p], yc[idx[p]]);
        let um = (xa[p] + xb[p]) / 2.0 * c - y * s;
        let (mut la, mut ha) = ends_at(q, um);
        let (mut lb, mut hb) = ends_at(q + 1, um);
        if la.is_nan() {
            la = lb;
        }
        if ha.is_nan() {
            ha = hb;
        }
        if lb.is_nan() {
            lb = la;
        }
        if hb.is_nan() {
            hb = ha;
        }
        for v in [&mut la, &mut ha, &mut lb, &mut hb] {
            if v.is_nan() {
                *v = um;
            }
        }
        let vq = kn(q);
        let mut w = if q >= 0 && q + 1 < nk { kn(q + 1) - vq } else { 1.0 };
        if !(w > 1e-15) {
            w = 1.0;
        }
        b_lo[p] = (lb - la) * s / w;
        b_hi[p] = (hb - ha) * s / w;
        a_lo[p] = la + (lb - la) * (c * y - vq) / w;
        a_hi[p] = ha + (hb - ha) * (c * y - vq) / w;
    }
    let share = |p: usize, x: f64| -> f64 {
        let y = yc[idx[p]];
        let lo = a_lo[p] + b_lo[p] * x;
        let hi = a_hi[p] + b_hi[p] * x;
        let span = hi - lo;
        if span > 1e-15 { (c * x - s * y + tie - lo) / span } else { 0.5 }
    };
    // the bits: (piece, slice, x from, x to)
    let mut bits: Vec<(usize, i64, f64, f64)> = Vec::new();
    for p in 0..np_ {
        let (fa, fb) = (share(p, xa[p]), share(p, xb[p]));
        let up = fb >= fa;
        let ka = ss_right(f, fa.min(fb)) as i64;
        let kb = (ss_left(f, fa.max(fb)) as i64).max(ka);
        let m = kb - ka;
        let y = yc[idx[p]];
        let cut_x = |j: i64| -> f64 {
            let fi = (if up { ka + j } else { kb - 1 - j }).clamp(0, (n - 2).max(0)) as usize;
            let fk = f[fi.min(f.len().saturating_sub(1))];
            let coef = c - b_lo[p] - fk * (b_hi[p] - b_lo[p]);
            let rest = -s * y + tie - a_lo[p] - fk * (a_hi[p] - a_lo[p]);
            let x = -rest / if coef.abs() > 1e-15 { coef } else { 1.0 };
            x.max(xa[p]).min(xb[p])
        };
        let mut prev = 0.0;
        for i in 0..=m {
            let right = if i == m { xb[p] } else { cut_x(i) };
            let left = if i == 0 { xa[p] } else { prev };
            prev = right;
            let k = if up { ka + i } else { kb - i };
            bits.push((p, k, left.min(right), right));
        }
    }
    let mut ks: Vec<i64> = bits.iter().map(|b| b.1).collect();
    let note: Vec<usize> = bits.iter().map(|b| idx[b.0]).collect();
    if drawn.is_some() {
        let out_: Vec<bool> = bits
            .iter()
            .map(|&(p, _, l, r)| {
                let xm = (l + r) / 2.0;
                let lo = a_lo[p] + b_lo[p] * xm;
                let hi = a_hi[p] + b_hi[p] * xm;
                let um = c * xm - s * yc[idx[p]];
                let q = qv[p];
                !(has.contains(&q) || has.contains(&(q + 1))) || um < lo - 1e-12 || um > hi + 1e-12
            })
            .collect();
        let group: Vec<i64> = note.iter().map(|&i| i as i64).collect();
        let (k2, left_out) = inner_slices(&ks, &out_, &group);
        ks = k2;
        if left_out.iter().any(|v| *v) {
            let mut lk: Vec<i64> = (0..bits.len()).filter(|&i| left_out[i]).map(|i| key[note[i]]).collect();
            lk.sort_unstable();
            lk.dedup();
            let mut o: Vec<usize> = (0..bits.len()).filter(|&i| lk.binary_search(&key[note[i]]).is_ok()).collect();
            o.sort_by(|&x, &y| key[note[x]].cmp(&key[note[y]]).then(bits[x].2.total_cmp(&bits[y].2)));
            let sub_k: Vec<i64> = o.iter().map(|&i| ks[i]).collect();
            let sub_out: Vec<bool> = o.iter().map(|&i| left_out[i]).collect();
            let sub_g: Vec<i64> = o.iter().map(|&i| key[note[i]]).collect();
            let (fixed, _) = inner_slices(&sub_k, &sub_out, &sub_g);
            for (j, &i) in o.iter().enumerate() {
                ks[i] = fixed[j];
            }
        }
    }
    let mut kn_: Vec<usize> = Vec::new();
    let mut kk: Vec<i64> = Vec::new();
    let mut ta: Vec<i64> = Vec::new();
    let mut tb: Vec<i64> = Vec::new();
    for (j, b) in bits.iter().enumerate() {
        let i = note[j];
        let s_ = ((bt0 + b.2 * bw + 0.5).floor() as i64).clamp(s0[i], e0[i]);
        let e_ = ((bt0 + b.3 * bw + 0.5).floor() as i64).clamp(s0[i], e0[i]);
        if e_ > s_ {
            kn_.push(i);
            kk.push(ks[j]);
            ta.push(s_);
            tb.push(e_);
        }
    }
    let keys_of: Vec<i64> = kn_.iter().map(|&i| key[i]).collect();
    let most = if drawn.is_some() { SLIVER_DRAWN } else { SLIVER } * w_t;
    let kk = no_slivers(&kn_, &kk, &ta, &tb, &keys_of, most);
    let mut out: Vec<Row> = Vec::new();
    let mut slices: Vec<i64> = Vec::new();
    for j in 0..kn_.len() {
        if j > 0 && kn_[j] == kn_[j - 1] && kk[j] == kk[j - 1] {
            let l = out.len() - 1;
            out[l][1] = tb[j];
            continue;
        }
        let mut r = a[kn_[j]];
        r[0] = ta[j];
        r[1] = tb[j];
        out.push(r);
        slices.push(kk[j]);
    }
    (out, slices)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Worked by hand from `wrap.py`: one long note (0…960 on key 60, its box one key tall) with 2 Even slices at 90
    /// degrees (rows run down the screen): the outline is a diamond through the note's ends; the share along each row
    /// is 0.5 + tie 0.3 = 0.8 for the whole note → slice 1.
    #[test]
    fn a_single_row_at_ninety_degrees_lies_in_one_slice() {
        let (v, k) = tilted(&[[0, 960, 60, 100, 0]], 2, &[0.5], std::f64::consts::FRAC_PI_2, false, None);
        assert_eq!(v, vec![[0, 960, 60, 100, 0]]);
        assert_eq!(k, vec![1]);
    }

    /// A 2-key-tall block (keys 60 and 61, 0…960 each) cut in 2 Even slices
    /// at 90 degrees: the rows run down the screen (u = -y, from the top),
    /// so the upper row (share 0.25 + tie 0.15 = 0.4 < 0.5) is slice 0 and
    /// the lower row (0.75 + 0.15) slice 1.
    #[test]
    fn rows_of_a_block_at_ninety_degrees_go_to_slices_by_height() {
        let a = [[0, 960, 60, 100, 0], [0, 960, 61, 100, 0]];
        let (v, k) = tilted(&a, 2, &[0.5], std::f64::consts::FRAC_PI_2, false, None);
        let mut got: Vec<(i64, i64)> = v.iter().zip(&k).map(|(r, k)| (r[2], *k)).collect();
        got.sort_unstable();
        assert_eq!(got, vec![(60, 1), (61, 0)]);
        assert!(v.iter().all(|r| r[0] == 0 && r[1] == 960));
    }

    /// A drawn outline (a box from tick 0 to 960 around keys 60…63) at 90 degrees, 2 Even slices: the drawing's own box
    /// is used (tie 1e-9), the share along each row is 1 - y (y = 0.125 … 0.875), so keys 62 and 63 are slice 0 and
    /// keys 60 and 61 slice 1.
    #[test]
    fn a_drawn_outline_sets_the_rows_ends() {
        let a: Vec<Row> = (60..64).map(|k| [0, 960, k, 100, 0]).collect();
        let outline = vec![vec![[0.0, 59.5], [960.0, 59.5], [960.0, 63.5], [0.0, 63.5]]];
        let (v, k) = tilted(&a, 2, &[0.5], std::f64::consts::FRAC_PI_2, false, Some(&outline));
        let mut got: Vec<(i64, i64)> = v.iter().zip(&k).map(|(r, k)| (r[2], *k)).collect();
        got.sort_unstable();
        assert_eq!(got, vec![(60, 1), (61, 1), (62, 0), (63, 0)]);
        assert!(v.iter().all(|r| r[0] == 0 && r[1] == 960));
    }

    /// A 12-key block at 30 degrees in 5 Round slices: every row's pieces tile its note, every slice is used and the
    /// cuts slant (rows are cut at different ticks). (A border bends where the outline's rows get shorter near its
    /// corners, so a row may cross one twice.)
    #[test]
    fn slanted_slices_tile_each_row_and_slant() {
        let a: Vec<Row> = (50..62).map(|k| [0, 1920, k, 100, 0]).collect();
        let n = 5;
        let f: Vec<f64> = (1..n).map(|k| (1.0 - (std::f64::consts::PI * k as f64 / n as f64).cos()) / 2.0).collect();
        let (v, k) = tilted(&a, n, &f, 30f64.to_radians(), false, None);
        let mut used = [false; 5];
        let mut first_cut = Vec::new();
        for key in 50..62 {
            let mut row: Vec<(i64, i64, i64)> =
                v.iter().zip(&k).filter(|(r, _)| r[2] == key).map(|(r, k)| (r[0], r[1], *k)).collect();
            row.sort_unstable();
            assert_eq!(row.first().unwrap().0, 0);
            assert_eq!(row.last().unwrap().1, 1920);
            assert!(row.windows(2).all(|w| w[0].1 == w[1].0), "{row:?}");
            for r in &row {
                used[r.2 as usize] = true;
            }
            if row.len() > 1 {
                first_cut.push(row[0].1);
            }
        }
        assert!(used.iter().all(|u| *u), "{used:?}");
        first_cut.dedup();
        assert!(first_cut.len() > 1, "{first_cut:?}");
    }
}
