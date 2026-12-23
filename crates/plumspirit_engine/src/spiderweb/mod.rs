//! Spiderweb (v0.8 built-in plugin): a port of the note engine of Spiderweb by Kanade Tachibana (MIT licence, pinned at
//! f7fd766; `docs/references/v0_8/SPIDERWEB_NOTES_SPEC.md`), expanded for PlumSpirit by ouko. Shapes drawn in `(beat,
//! pitch)` become notes exactly as Spiderweb makes them; the app pastes them through `transform::paste`.
//!
//! Shapes are kept as cleaned JSON objects (`json::Value`), the same schema Spiderweb saves and shares, so share codes
//! and project shapes read back unchanged and every rule ports one to one.

pub mod after;
pub mod areas;
pub mod copypath;
pub mod curves;
pub mod custom;
pub mod edit;
pub mod engine;
pub mod fit;
pub mod formula;
pub mod funnel;
pub mod gaterange;
pub mod gliss;
pub mod hzbass;
pub mod joined;
pub(crate) mod nested;
pub mod np;
pub mod output;
pub mod paths;
pub mod pattern;
pub mod pen;
pub mod polygon;
pub mod pyint;
pub mod rng;
pub mod share;
pub mod shrink;
pub mod smooth;
pub mod text;
pub mod tiles;
pub mod tumour;
pub mod turn;
pub mod wraptilt;

use crate::json::Value;
use curves::rne;
use engine::{Note4, unique_rows};
use paths::{P, Raw, dedupe, dot_segment_notes, path_notes};

pub const KINDS: [&str; 8] = ["line", "poly", "free", "curve", "arc", "custom", "funnel", "gliss"];
/// Kinds that can have tumours.
pub const LINE_KINDS: [&str; 5] = ["line", "poly", "free", "curve", "arc"];
/// Kinds that can have shape / pattern formulas.
pub const FORMULA_KINDS: [&str; 4] = ["curve", "line", "poly", "arc"];

/// A number in a JSON value (Python `float(x)`: numbers, bools, numeric text).
pub fn fnum(v: &Value) -> Option<f64> {
    match v {
        Value::Num(n) => Some(*n),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::Str(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// Python `int(x)` (truncation; numeric text).
pub fn inum(v: &Value) -> Option<i64> {
    match v {
        Value::Num(n) if n.is_finite() => Some(n.trunc() as i64),
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Str(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// `sh.get(key, default)` as a float.
pub fn getf(sh: &Value, key: &str, default: f64) -> f64 {
    sh.get(key).and_then(fnum).unwrap_or(default)
}

pub fn gets<'a>(sh: &'a Value, key: &str) -> Option<&'a str> {
    sh.get(key).and_then(Value::as_str)
}

pub fn kind(sh: &Value) -> &str {
    gets(sh, "kind").unwrap_or("")
}

/// `[[x, y], ...]` → points (None when malformed).
pub fn pts_of(v: &Value) -> Option<Vec<P>> {
    let a = v.as_arr()?;
    let mut out = Vec::with_capacity(a.len());
    for p in a {
        let q = p.as_arr()?;
        if q.len() != 2 {
            return None;
        }
        out.push([fnum(&q[0])?, fnum(&q[1])?]);
    }
    Some(out)
}

pub fn pts_value(pts: &[P]) -> Value {
    Value::Arr(pts.iter().map(|p| Value::Arr(vec![Value::Num(p[0]), Value::Num(p[1])])).collect())
}

/// The shape's points (cleaned shapes always have them).
pub fn shape_pts(sh: &Value) -> Vec<P> {
    sh.get("pts").and_then(pts_of).unwrap_or_default()
}

/// Shape loaded from a file → valid shape, or None (unsupported / broken).
pub fn clean_shape(sh: &Value) -> Option<Value> {
    let k = kind(sh);
    if !KINDS.contains(&k) {
        return None;
    }
    let pts = pts_of(sh.get("pts")?)?;
    if pts.is_empty() {
        return None;
    }
    let mut out = Value::obj();
    out.set("vel0", sh.get("vel0").cloned().unwrap_or(Value::Num(127.0)));
    out.set("vel1", sh.get("vel1").cloned().unwrap_or(Value::Num(127.0)));
    out.set("end_dot", Value::Bool(sh.get("end_dot").is_some_and(Value::truthy)));
    out.set("kind", Value::Str(k.to_owned()));
    out.set("pts", pts_value(&pts));
    if let Some(env) = sh.get("vel_env").filter(|e| e.truthy()) {
        let mut e = Vec::new();
        for p in env.as_arr()? {
            let q = p.as_arr()?;
            if q.len() != 2 {
                return None;
            }
            e.push(Value::Arr(vec![Value::Num(fnum(&q[0])?), Value::Num(fnum(&q[1])?.clamp(1.0, 127.0))]));
        }
        out.set("vel_env", Value::Arr(e));
    }
    if let Some(c) = after::clean_claw(sh.get("claw")) {
        out.set("claw", c);
    }
    if let Some(c) = after::clean_strum(sh.get("strum")) {
        out.set("strum", c);
    }
    if let Some(c) = after::clean_cycle(sh.get("cycle")) {
        out.set("cycle", c);
    }
    // v1.4 (parity S42, Spiderweb 1.8.3): the note pages in their order
    // (`sh["fx"]`: {"tool", "cfg"}); Claw, Strum, Chop, Trim and Copy along a
    // path are made, the
    // other pages are counted ("fx_lost") and left out.
    if let Some(pages) = sh.get("fx").and_then(Value::as_arr) {
        let mut kept = Vec::new();
        let mut lost = 0usize;
        let mut remade = 0usize;
        for page in pages {
            // (a page switched off does nothing)
            if page.get("off").is_some_and(Value::truthy) {
                continue;
            }
            let tool = page.get("tool").and_then(Value::as_str).unwrap_or("");
            let cfg = page.get("cfg");
            let wrapped = cfg.and_then(|c| c.get("mode")).and_then(Value::as_str) == Some("wrap");
            let clean = match tool {
                "claw" => after::clean_claw(cfg),
                "strum" => after::clean_strum(cfg),
                "chop" => after::clean_chop(cfg),
                "trim" if !wrapped => after::clean_trim(cfg),
                // (Copy along a path: straight paths; bent stretches,
                // patterns, custom Speed, grown / turned copies are not ported)
                "path" => match copypath::clean_path(cfg) {
                    Some(c) if copypath::unported(&c).is_none() => {
                        // (grown / turned copies: made from the notes here;
                        // Spiderweb draws a drawn shape's again)
                        if c.size != [100.0, 100.0] || c.turn != [0.0, 0.0] {
                            remade += 1;
                        }
                        cfg.cloned()
                    }
                    Some(_) => {
                        lost += 1;
                        continue;
                    }
                    None => None,
                },
                // (Wrapped slices: upright and tilted)
                "trim" => after::clean_wrap(cfg),
                // (a flip, turn or velocity line before any page changes
                // nothing: `fx.clean_fx` drops it)
                "flip" | "turn" | "vel" | "glue" if kept.is_empty() => continue,
                // (the shape flipped after the pages before it: they run on its
                // drawing flipped back, their result flipped within its box)
                "flip" => match page.get("axis").and_then(Value::as_str) {
                    Some(a @ ("time" | "keys")) => {
                        let mut c = Value::obj();
                        c.set("axis", Value::Str(a.to_string()));
                        Some(c)
                    }
                    _ => continue,
                },
                // (the shape turned after the pages before it, `fx.clean_fx`:
                // deg clockwise on screen, r beats per key; old files' "cw")
                "turn" => {
                    let r = page.get("r").and_then(fnum).filter(|r| *r > 1e-9 && *r < 1e9);
                    let deg = page
                        .get("deg")
                        .and_then(fnum)
                        .or_else(|| page.get("cw").map(|cw| if cw.truthy() { 90.0 } else { -90.0 }));
                    match (r, deg.filter(|d| d.is_finite()).map(norm_deg)) {
                        (Some(r), Some(d)) if d.abs() > 1e-9 => {
                            let mut c = Value::obj();
                            c.set("deg", Value::Num(d));
                            c.set("r", Value::Num(r));
                            Some(c)
                        }
                        _ => continue,
                    }
                }
                // (velocities drawn after the pages before it, `fx.clean_pts`)
                "vel" => {
                    let pts = clean_vel_pts(page.get("pts"));
                    if pts.is_empty() {
                        continue;
                    }
                    let mut c = Value::obj();
                    c.set("pts", pts_value(&pts));
                    Some(c)
                }
                _ => {
                    lost += 1;
                    continue;
                }
            };
            if let Some(c) = clean {
                let mut o = Value::obj();
                o.set("tool", Value::Str(tool.to_string()));
                o.set("cfg", c);
                kept.push(o);
            }
        }
        out.set("fx", Value::Arr(kept));
        if lost > 0 {
            out.set("fx_lost", Value::Num(lost as f64));
        }
        if remade > 0 {
            out.set("fx_notes", Value::Num(remade as f64));
        }
    }
    // v1.4 (parity S01, Spiderweb 1.8.3 `pen.py`): a line's wide pen.
    if LINE_KINDS.contains(&k) && pen::clean_thick(sh.get("thick")) > pen::THICK_MIN {
        out.set("thick", Value::Num(pen::clean_thick(sh.get("thick"))));
        out.set("pk", Value::Num(pen::pen_k(sh)));
        if let Some(p) = pen::clean_pen(sh.get("pen")) {
            out.set("pen", p);
        }
        if let Some(ink) = sh.get("ink").filter(|i| i.truthy()) {
            out.set("ink", ink.clone());
        }
    }
    if LINE_KINDS.contains(&k)
        && let Some(t) = tumour::clean_tumour(sh.get("tumour"))
    {
        out.set("tumour", t);
    }
    if k == "custom" {
        custom::clean_custom(sh, &mut out)?;
    }
    // v1.4 (Spiderweb 1.8.3): a Glissando run keeps its settings.
    if k == "gliss" {
        if pts.len() < 2 {
            return None;
        }
        if let Some(g) = sh.get("gliss").filter(|g| matches!(g, Value::Obj(_))) {
            out.set("gliss", g.clone());
        }
    }
    if k == "funnel" {
        funnel::clean_shape_funnel(sh, &mut out)?;
    }
    if k == "arc" {
        if pts.len() != 3 {
            return None;
        }
        out.set("k", Value::Num(curves::arc_k(sh.get("k").and_then(fnum))));
    }
    if k == "free" && sh.has("smooth") {
        out.set("smooth", Value::Num(smooth::clean_level(sh.get("smooth").and_then(fnum))));
        out.set("k", Value::Num(curves::arc_k(sh.get("k").and_then(fnum))));
    }
    if k == "curve" {
        let n = pts.len();
        if n < 4 {
            return None;
        }
        let keep = n - (n - 1) % 3;
        out.set("pts", pts_value(&pts[..keep]));
        let last = (keep as i64 - 1) / 3;
        // all or nothing: one bad entry and Python keeps no corners
        let sharp: Vec<i64> = match sh.get("sharp") {
            None => Vec::new(),
            Some(v) => v.as_arr().and_then(|a| a.iter().map(inum).collect::<Option<Vec<i64>>>()).unwrap_or_default(),
        };
        let mut v: Vec<i64> = sharp.into_iter().filter(|a| 0 < *a && *a < last).collect();
        v.sort_unstable();
        v.dedup();
        if !v.is_empty() {
            out.set("sharp", Value::Arr(v.into_iter().map(|a| Value::Num(a as f64)).collect()));
        }
        if let Some(sym) = gets(sh, "sym")
            && matches!(sym, "mirror" | "turn")
            && last % 2 == 0
        {
            out.set("sym", Value::Str(sym.to_owned()));
        }
        set_formulas(sh, &mut out);
        joined::clean_joined(sh, &mut out);
        if joined::is_joined(&out)
            && let Value::Obj(o) = &mut out
        {
            o.retain(|(k, _)| k != "sym");
        }
    }
    if FORMULA_KINDS.contains(&k) {
        set_formulas(sh, &mut out);
    }
    // PlumSpirit's own settings (Spiderweb ignores them)
    if let Some(ps) = edit::clean_ps(sh.get(edit::PS)) {
        out.set(edit::PS, ps);
    }
    Some(out)
}

/// A shape's `pattern` / `shape` formulas, cleaned (pattern.py).
fn set_formulas(sh: &Value, out: &mut Value) {
    if let Some(p) = pattern::clean_pattern(sh.get("pattern")) {
        out.set("pattern", p);
    }
    if let Some(f) = pattern::clean_shape_formula(sh.get("shape")) {
        out.set("shape", f);
    }
}

/// The shape as one polyline (custom shapes: all strokes one after another).
pub fn shape_path(sh: &Value) -> Vec<P> {
    if matches!(kind(sh), "custom" | "funnel") {
        return shape_strokes(sh).concat();
    }
    let path = base_path(sh);
    match sh.get("tumour") {
        Some(tm) if tm.get("on") == Some(&Value::Bool(true)) => tumour::tumour_path(&path, tm),
        _ => path,
    }
}

/// The shape's path before its tumours (with its formulas).
fn base_path(sh: &Value) -> Vec<P> {
    let pts = shape_pts(sh);
    let pts = match kind(sh) {
        "curve" => curves::sample(&pts, 240),
        "arc" => curves::arc_points(&pts, getf(sh, "k", 1.0)),
        "free" if getf(sh, "smooth", 0.0) != 0.0 => {
            smooth::smooth_path(&pts, getf(sh, "smooth", 0.0), getf(sh, "k", 1.0))
        }
        _ => pts,
    };
    if pattern::has_formula(sh) {
        return pattern::formed_paths(vec![pts], sh).swap_remove(0);
    }
    pts
}

/// The shape as separate polylines (custom shapes: their strokes; a joined curve: one per piece).
pub fn shape_strokes(sh: &Value) -> Vec<Vec<P>> {
    if kind(sh) == "custom" {
        return custom::Custom::new(sh, 960).paths().clone();
    }
    if kind(sh) == "funnel" {
        return funnel::Funnel::new(sh).strokes();
    }
    if joined::is_joined(sh) {
        return joined::joined_paths(sh);
    }
    vec![shape_path(sh)]
}

/// The shape's velocity envelope (`vel_env`, or the vel0 → vel1 ramp).
pub fn velocity_env(sh: &Value) -> Vec<[f64; 2]> {
    if let Some(e) = sh.get("vel_env").filter(|e| e.truthy())
        && let Some(p) = pts_of(e)
    {
        return p;
    }
    vec![[0.0, getf(sh, "vel0", 127.0)], [1.0, getf(sh, "vel1", 127.0)]]
}

/// A shape's notes `(start, end, pitch, velocity)` and, for shapes made of
/// tracks / groups, the track of each note — before claw and strum.
fn raw_notes_tracks(sh: &Value, ppq: u32, keys: i64) -> (Vec<Note4>, Option<Vec<i64>>) {
    let end_dot = sh.get("end_dot").is_some_and(Value::truthy);
    let k = kind(sh);
    let cs = (k == "custom").then(|| custom::Custom::new(sh, ppq));
    let strokes = match &cs {
        Some(c) => c.paths().clone(),
        None => shape_strokes(sh),
    };
    let all: Vec<P> = strokes.iter().flatten().copied().collect();
    let mut path = dedupe(&all);
    if path.is_empty() {
        return (Vec::new(), None);
    }
    if path[path.len() - 1][0] < path[0][0] {
        path.reverse();
    }
    let ppqf = f64::from(ppq);
    let path: Vec<P> = path.iter().map(|p| [p[0] * ppqf, p[1]]).collect();
    // pasted notes' own (velocity, track); a custom shape's groups
    let mut own: Option<Vec<[i64; 2]>> = None;
    let mut groups: Option<Vec<i64>> = None;
    let raw: Vec<Raw> = if let Some(c) = &cs {
        if sh.has("notes") {
            let b = custom::block_notes(sh, ppq);
            own = Some(b.iter().map(|r| [r[3], r[4]]).collect());
            b.iter().map(|r| [r[0], r[1], r[2]]).collect()
        } else {
            let (n, g) = c.notes_groups();
            groups = g;
            n
        }
    } else if k == "gliss" {
        let g = gliss::clean_gliss(sh.get("gliss"));
        gliss::gliss_notes(&shape_pts(sh), end_dot, &g, ppq, keys - 1)
    } else if k == "funnel" {
        funnel::funnel_notes(sh, ppq)
    } else if pen::thick_of(sh).is_some() {
        // (a wide pen: its band in drawing order, pieces each a band)
        pen::shape_band(sh, &strokes, ppq)
    } else if LINE_KINDS.contains(&k) && strokes.len() > 1 {
        let mut v = Vec::new();
        for a in &strokes {
            let mut a = dedupe(a);
            if !a.is_empty() && a[a.len() - 1][0] < a[0][0] {
                a.reverse();
            }
            let a: Vec<P> = a.iter().map(|p| [p[0] * ppqf, p[1]]).collect();
            v.extend(path_notes(&a, end_dot));
        }
        v
    } else if end_dot
        && k == "poly"
        && path.len() > 2
        && !(sh.get("shape").is_some_and(Value::truthy) || sh.get("pattern").is_some_and(Value::truthy))
    {
        dot_segment_notes(&path)
    } else {
        path_notes(&path, end_dot)
    };
    let (t_lo, t_hi) = pen::band_reach(sh, &strokes, ppq).unwrap_or((
        path.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min),
        path.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max),
    ));
    let env = velocity_env(sh);
    let keep: Vec<bool> = raw.iter().map(|r| r[2] >= 0 && r[2] < keys && r[1] > 0).collect();
    let pick = |v: Vec<Raw>| -> Vec<Raw> {
        v.into_iter()
            .zip(&keep)
            .filter(|(_, k)| **k)
            .map(|(mut r, _)| {
                r[0] = r[0].max(0);
                r
            })
            .collect()
    };
    let raw = pick(raw);
    let mut tracks: Option<Vec<i64>> = None;
    let raw: Vec<Raw> = if let Some(own) = own {
        let own: Vec<[i64; 2]> = own.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(o, _)| o).collect();
        if sh.get("own_vel").is_some_and(Value::truthy) {
            let rows: Vec<[i64; 5]> = raw.iter().zip(&own).map(|(r, o)| [r[0], r[1], r[2], o[0], o[1]]).collect();
            let got = unique_rows(rows);
            return (got.iter().map(|r| [r[0], r[1], r[2], r[3]]).collect(), Some(got.iter().map(|r| r[4]).collect()));
        }
        let rows: Vec<[i64; 4]> = raw.iter().zip(&own).map(|(r, o)| [r[0], r[1], r[2], o[1]]).collect();
        let got = unique_rows(rows);
        tracks = Some(got.iter().map(|r| r[3]).collect());
        got.iter().map(|r| [r[0], r[1], r[2]]).collect()
    } else if let Some(g) = groups {
        let g: Vec<i64> = g.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(g, _)| g).collect();
        let rows: Vec<[i64; 4]> = raw.iter().zip(&g).map(|(r, g)| [r[0], r[1], r[2], *g]).collect();
        let got = unique_rows(rows);
        tracks = Some(got.iter().map(|r| r[3]).collect());
        got.iter().map(|r| [r[0], r[1], r[2]]).collect()
    } else {
        let raw = unique_rows(raw);
        if cycling(sh) && !raw.is_empty() {
            tracks = Some(after::cycle_turns(sh, &raw, ppq));
        }
        raw
    };
    let constant = env.iter().all(|p| p[1] == env[0][1]);
    let vel: Vec<i64> = if constant {
        let v = (rne(env[0][1]) as i64).clamp(1, 127);
        vec![v; raw.len()]
    } else {
        raw.iter()
            .map(|r| {
                let frac = if t_hi > t_lo { ((r[0] as f64 - t_lo) / (t_hi - t_lo)).clamp(0.0, 1.0) } else { 0.0 };
                (rne(curves::env_value(&env, frac)).clamp(1.0, 127.0)) as i64
            })
            .collect()
    };
    // Hz bass velocity effects
    let mut vel = vel;
    if k == "custom"
        && let Some(hz) = cs.as_ref().and_then(custom::Custom::hz)
        && !hz.tones.is_empty()
    {
        let starts: Vec<i64> = raw.iter().map(|r| r[0]).collect();
        let keys: Vec<i64> = raw.iter().map(|r| r[2]).collect();
        if let Some(f) = hzbass::velocity_factor(&hz, &shape_pts(sh), ppq, &starts, &keys) {
            for (v, f) in vel.iter_mut().zip(f) {
                *v = ((*v as f64 * f + 0.5).floor()).clamp(1.0, 127.0) as i64;
            }
        }
    }
    let notes = raw.iter().zip(&vel).map(|(r, v)| [r[0], r[1], r[2], *v]).collect();
    (notes, tracks)
}

/// `fx.mirrored` within `fx.notes_box`: rows flipped left–right (time) or upside down (keys) within their own box.
fn mirrored_rows(mut rows: Vec<after::Row>, time: bool) -> Vec<after::Row> {
    if rows.is_empty() {
        return rows;
    }
    let t = rows.iter().map(|r| r[0]).min().unwrap_or(0) + rows.iter().map(|r| r[1]).max().unwrap_or(0);
    let k = rows.iter().map(|r| r[2]).min().unwrap_or(0) + rows.iter().map(|r| r[2]).max().unwrap_or(0);
    for r in &mut rows {
        if time {
            let s = r[0];
            r[0] = t - r[1];
            r[1] = t - s;
        } else {
            r[2] = k - r[2];
        }
    }
    rows
}

/// `fx.norm_deg`: degrees as -180 < deg <= 180 (rounded a little, so turns adding up to a whole turn come out 0).
fn norm_deg(deg: f64) -> f64 {
    let d = ((deg * 1e9).round_ties_even() / 1e9).rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d + 0.0 }
}

/// `fx.reverse_velocity`: the velocity line run the other way.
fn reverse_velocity(out: &mut Value) {
    if let Some(env) = out.get("vel_env").and_then(pts_of)
        && !env.is_empty()
    {
        let rev: Vec<P> = env.iter().rev().map(|p| [1.0 - p[0], p[1]]).collect();
        out.set("vel_env", pts_value(&rev));
    }
    if let (Some(a), Some(b)) = (out.get("vel0").cloned(), out.get("vel1").cloned()) {
        out.set("vel0", b);
        out.set("vel1", a);
    }
}

/// `fx.flip_shape` within the drawing's own box, sideways (`time`) and / or upside down (`keys`): points, tumours' and
/// formulas' sides, a sideways flip's velocity line, a gate Range across that way, a Glissando run's copies above /
/// below.
fn flipped(sh: &Value, time: bool, keys: bool) -> Option<Value> {
    let mut out = sh.clone();
    for (on, sideways) in [(time, true), (keys, false)] {
        if !on {
            continue;
        }
        let k = usize::from(!sideways);
        let path: Vec<P> = shape_strokes(&out).into_iter().flatten().collect();
        if path.is_empty() {
            return None;
        }
        let lo = path.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min);
        let hi = path.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max);
        let mid2 = lo + hi;
        let pts: Vec<P> =
            shape_pts(&out).into_iter().map(|[b, q]| if sideways { [mid2 - b, q] } else { [b, mid2 - q] }).collect();
        out.set("pts", pts_value(&pts));
        for key in ["tumour", "pattern", "shape"] {
            if let Some(tm) = out.get(key).cloned()
                && matches!(tm, Value::Obj(_))
            {
                let mut tm = tm;
                let m = tm.get("mirror") == Some(&Value::Bool(true));
                tm.set("mirror", Value::Bool(!m));
                out.set(key, tm);
            }
        }
        if let Some(Value::Arr(tms)) = out.get("tumours").cloned() {
            let tms: Vec<Value> = tms
                .into_iter()
                .map(|mut t| {
                    if matches!(t, Value::Obj(_)) {
                        let m = t.get("mirror") == Some(&Value::Bool(true));
                        t.set("mirror", Value::Bool(!m));
                    }
                    t
                })
                .collect();
            out.set("tumours", Value::Arr(tms));
        }
        if sideways {
            reverse_velocity(&mut out);
        } else if kind(&out) == "gliss"
            && let Some(mut g) = out.get("gliss").cloned()
        {
            let (a, b) = (g.get("above").cloned(), g.get("below").cloned());
            if a.as_ref().is_some_and(Value::truthy) || b.as_ref().is_some_and(Value::truthy) {
                g.set("above", b.unwrap_or(Value::Num(0.0)));
                g.set("below", a.unwrap_or(Value::Num(0.0)));
                out.set("gliss", g);
            }
        }
        if let Some(r) = out.get("range").cloned()
            && let Some(g) = r.get("graph").and_then(pts_of)
        {
            let across_time = r.get("dir").and_then(Value::as_str).is_none_or(|d| d == "time");
            if across_time == sideways && kind(&out) != "funnel" {
                let mut r = r;
                let rev: Vec<P> = g.iter().rev().map(|p| [1.0 - p[0], p[1]]).collect();
                r.set("graph", pts_value(&rev));
                out.set("range", r);
            }
        }
    }
    Some(out)
}

/// The middle a turn step turns the drawing around (`engine.turned_back`: a custom shape's box, else the drawing's).
fn turn_middle(sh: &Value) -> Option<P> {
    let pts = shape_pts(sh);
    if kind(sh) == "custom" && pts.len() >= 3 {
        return Some([(pts[1][0] + pts[2][0]) / 2.0, (pts[1][1] + pts[2][1]) / 2.0]);
    }
    let path: Vec<P> = shape_strokes(sh).into_iter().flatten().collect();
    if path.is_empty() {
        return None;
    }
    let lo = |k: usize| path.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min);
    let hi = |k: usize| path.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max);
    Some([(lo(0) + hi(0)) / 2.0, (lo(1) + hi(1)) / 2.0])
}

/// The shape's drawing as its notes are made: walked back through its flip and turn steps from the last one
/// (`engine.before_step` / `turned_back` / `unflipped`: flips are kept as marks, a quarter turn turns everything back
/// and swaps the marks' axes, a slanted one flips the drawing back first and turns its points), or None without such
/// steps.
fn flipped_back(sh: &Value) -> Option<Value> {
    let steps = sh.get("fx").and_then(Value::as_arr)?;
    let tool = |st: &Value| st.get("tool").and_then(Value::as_str).map(str::to_string);
    if !steps.iter().any(|st| matches!(tool(st).as_deref(), Some("flip" | "turn"))) {
        return None;
    }
    let (mut time, mut keys) = (false, false);
    let mut out = sh.clone();
    for st in steps.iter().rev() {
        let cfg = st.get("cfg");
        match tool(st).as_deref() {
            Some("flip") => match cfg.and_then(|c| c.get("axis")).and_then(Value::as_str) {
                Some("time") => time = !time,
                Some("keys") => keys = !keys,
                _ => {}
            },
            Some("turn") => {
                let (Some(deg), Some(r)) =
                    (cfg.and_then(|c| c.get("deg")).and_then(fnum), cfg.and_then(|c| c.get("r")).and_then(fnum))
                else {
                    continue;
                };
                let [cb, cp] = turn_middle(&out)?;
                let q = (deg / 90.0).round();
                if (deg - q * 90.0).abs() < 1e-9 {
                    for _ in 0..(q.abs() as i64) {
                        turn::turn_shape(&mut out, q < 0.0, r, cb, cp);
                    }
                    if (q as i64) % 2 != 0 && (time || keys) {
                        if time != keys {
                            reverse_velocity(&mut out);
                        }
                        std::mem::swap(&mut time, &mut keys);
                    }
                } else {
                    if time || keys {
                        out = flipped(&out, time, keys)?;
                        time = false;
                        keys = false;
                    }
                    let pts = turn::turn_pts(&shape_pts(&out), -deg, r, cb, cp);
                    out.set("pts", pts_value(&pts));
                }
            }
            _ => {}
        }
    }
    if time || keys {
        out = flipped(&out, time, keys)?;
    }
    Some(out)
}

/// `engine.wrap_outline`: a drawn custom shape's outline (loops of (tick, key) points) for the Wrapped slices page at
/// `j`, or None (then the slices follow the notes' own outline): only while no step before it moves or cuts notes, not
/// pasted notes or text; "each" only with a filled shape.
fn wrap_outline(drawing: &Value, pages: &[Value], j: usize, cfg: &Value, ppq: u32) -> Option<Vec<Vec<P>>> {
    if kind(drawing) != "custom" || drawing.has("notes") || drawing.get("text").is_some_and(Value::truthy) {
        return None;
    }
    if cfg.get("gaps").and_then(Value::as_str) == Some("each")
        && !matches!(gets(drawing, "fill"), Some("fill" | "spam"))
    {
        return None;
    }
    for st in &pages[..j] {
        let tool = st.get("tool").and_then(Value::as_str).unwrap_or("");
        let wrap = tool == "trim" && st.get("cfg").and_then(|c| c.get("mode")).and_then(Value::as_str) == Some("wrap");
        if !(tool == "vel" || wrap) {
            return None;
        }
    }
    let q = f64::from(ppq);
    let loops: Vec<Vec<P>> = custom::Custom::new(drawing, ppq)
        .paths()
        .iter()
        .filter(|p| p.len() >= 3)
        .map(|p| p.iter().map(|&[b, k]| [b * q, k]).collect())
        .collect();
    (!loops.is_empty()).then_some(loops)
}

/// `fx.clean_pts`: a drawn velocity line's points (u, velocity 1 … 127), sorted by u.
fn clean_vel_pts(v: Option<&Value>) -> Vec<P> {
    let mut out: Vec<P> = v
        .and_then(Value::as_arr)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let q = p.as_arr()?;
                    let (u, v) = (fnum(q.first()?)?, fnum(q.get(1)?)?);
                    (u.is_finite() && v.is_finite()).then_some([u, v.clamp(1.0, 127.0)])
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a[0].total_cmp(&b[0]));
    out
}

/// The ticks a shape's velocity line runs over (`engine.line_span` on its
/// drawing; a wide pen's band past the line's ends).
fn vel_span(sh: &Value, ppq: u32) -> (f64, f64) {
    let strokes = if kind(sh) == "custom" { custom::Custom::new(sh, ppq).paths().clone() } else { shape_strokes(sh) };
    let q = f64::from(ppq);
    let ts = strokes.iter().flatten().map(|p| p[0] * q);
    let lo = ts.clone().fold(f64::INFINITY, f64::min);
    let hi = ts.fold(f64::NEG_INFINITY, f64::max);
    pen::band_reach(sh, &strokes, ppq).unwrap_or((lo, hi))
}

/// `fx.velocities`: the drawn line (u 0 … 1 from `t_lo` to `t_hi`) put on
/// the notes starting between its first and last u.
fn drawn_velocities(mut rows: Vec<after::Row>, pts: &[P], t_lo: f64, t_hi: f64) -> Vec<after::Row> {
    if rows.is_empty() || pts.is_empty() {
        return rows;
    }
    for r in &mut rows {
        let frac = if t_hi > t_lo { (r[0] as f64 - t_lo) / (t_hi - t_lo) } else { 0.0 };
        if frac >= pts[0][0] - 1e-9 && frac <= pts[pts.len() - 1][0] + 1e-9 {
            let v = curves::env_value(pts, frac);
            let v = rne((v * 1e6).round_ties_even() / 1e6);
            r[3] = (v as i64).clamp(1, 127);
        }
    }
    rows
}

/// The shape's notes after its note pages: Spiderweb 1.8.3's `fx` list in its order (Claw, Strum, Chop), else the older
/// claw, then strum (`shape_notes_tracks`).
pub fn notes_tracks(sh: &Value, ppq: u32, keys: i64) -> (Vec<Note4>, Option<Vec<i64>>) {
    // v1.4 (Spiderweb 1.8.3 `engine.before_step` / `unflipped`): with flip steps after pages, the notes are made from
    // the drawing flipped back along every flip's axis (each within its own box).
    let back = flipped_back(sh);
    let (notes, tracks) = raw_notes_tracks(back.as_ref().unwrap_or(sh), ppq, keys);
    if let Some(pages) = sh.get("fx").and_then(Value::as_arr) {
        if pages.is_empty() {
            return (notes, tracks);
        }
        let has_tracks = tracks.is_some();
        // (Wrapped slices colour the notes: the shape's tracks then exist)
        let mut coloured = false;
        let mut rows: Vec<after::Row> = notes
            .iter()
            .enumerate()
            .map(|(i, r)| [r[0], r[1], r[2], r[3], tracks.as_ref().map_or(0, |t| t[i])])
            .collect();
        // (a Fill shape's touching notes on a key follow one rhythm: `with_chop`)
        let fill = kind(sh) == "custom" && gets(sh, "fill") == Some("fill") && !sh.has("notes");
        for (j, page) in pages.iter().enumerate() {
            let Some(cfg) = page.get("cfg") else {
                continue;
            };
            rows = match page.get("tool").and_then(Value::as_str) {
                Some("claw") => after::apply_claw(rows, cfg, ppq),
                Some("strum") => after::apply_strum(rows, cfg, ppq),
                Some("chop") if fill => {
                    let mut c = cfg.clone();
                    c.set("runs", Value::Bool(true));
                    after::apply_chop(rows, &c, ppq)
                }
                Some("chop") => after::apply_chop(rows, cfg, ppq),
                Some("trim") if cfg.get("mode").and_then(Value::as_str) == Some("wrap") => {
                    coloured = true;
                    let loops = wrap_outline(back.as_ref().unwrap_or(sh), pages, j, cfg, ppq);
                    after::apply_wrap_outline(rows, cfg, loops.as_deref())
                }
                Some("trim") => after::apply_trim(rows, cfg, ppq),
                Some("flip") => {
                    let time = cfg.get("axis").and_then(Value::as_str) == Some("time");
                    mirrored_rows(rows, time)
                }
                // (turned within their own box, `fx.turn_notes`)
                Some("turn") => {
                    let deg = cfg.get("deg").and_then(fnum).unwrap_or(0.0);
                    let r = cfg.get("r").and_then(fnum).unwrap_or(1.0);
                    turn::turn_rows(rows, deg, r * f64::from(ppq), keys)
                }
                Some("vel") => {
                    let pts = cfg.get("pts").and_then(pts_of).unwrap_or_default();
                    let (t_lo, t_hi) = vel_span(sh, ppq);
                    drawn_velocities(rows, &pts, t_lo, t_hi)
                }
                Some("path") => match copypath::clean_path(Some(cfg)) {
                    Some(c) => {
                        coloured |= c.colours != copypath::Colours::Keep;
                        copypath::apply_path(rows, &c, ppq, keys)
                    }
                    None => rows,
                },
                _ => rows,
            };
        }
        let notes = rows.iter().map(|r| [r[0], r[1], r[2], r[3]]).collect();
        let tracks = (has_tracks || coloured).then(|| rows.iter().map(|r| r[4]).collect());
        return (notes, tracks);
    }
    let claw = sh.get("claw").filter(|c| c.truthy());
    let strum = sh.get("strum").filter(|c| c.truthy());
    if claw.is_none() && strum.is_none() {
        return (notes, tracks);
    }
    let has_tracks = tracks.is_some();
    let mut rows: Vec<after::Row> =
        notes.iter().enumerate().map(|(i, r)| [r[0], r[1], r[2], r[3], tracks.as_ref().map_or(0, |t| t[i])]).collect();
    if let Some(c) = claw {
        rows = after::apply_claw(rows, c, ppq);
    }
    if let Some(s) = strum {
        rows = after::apply_strum(rows, s, ppq);
    }
    let notes = rows.iter().map(|r| [r[0], r[1], r[2], r[3]]).collect();
    let tracks = has_tracks.then(|| rows.iter().map(|r| r[4]).collect());
    (notes, tracks)
}

/// All notes of one shape.
pub fn shape_notes(sh: &Value, ppq: u32, keys: i64) -> Vec<Note4> {
    notes_tracks(sh, ppq, keys).0
}

/// Most colours (tracks) one shape keeps (a MIDI player's 15 note colours).
pub const COLOURS: usize = 15;

/// "Colours" are on (the notes take turns over channels).
pub fn cycling(sh: &Value) -> bool {
    sh.get("cycle").is_some_and(Value::truthy) && !sh.has("notes")
}

/// Whether the shape's tracks must get channels of their own (Multi channel).
pub fn tracks_apart(sh: &Value) -> bool {
    if kind(sh) != "custom" {
        return cycling(sh);
    }
    custom::Custom::new(sh, 960).tracks_apart()
}

/// A shape's groups kept to [`COLOURS`] colours: groups past the 15th are merged into the 15th.
pub fn capped_colours(groups: &[i64]) -> Vec<i64> {
    let mut ids: Vec<i64> = groups.to_vec();
    ids.sort_unstable();
    ids.dedup();
    if ids.len() <= COLOURS {
        return groups.to_vec();
    }
    let cap = ids[COLOURS - 1];
    groups.iter().map(|g| (*g).min(cap)).collect()
}
