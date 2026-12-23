//! The Tiles inside fill (Spiderweb 1.8.3 `scripts/notes/tiles.py`, MIT © Kanade Tachibana; v1.4 parity S09): another
//! drawing repeated like wallpaper inside a custom shape, cut at its outline, each tile a color of its own by where it
//! is. Its notes are made like areas colored by hand: `(start, end, key, color)` stretches the shape then fills or
//! spams.
//!
//! `sh["tiles"] = {"of": {"name", "strokes"}, "keys", "length", "gap_keys", "gap", "layout" ("grid" / "brick"), "flip"
//! ("none" / "h" / "v" / "hv"), "by" ("diag" / "cols" / "rows" / "checker" / "one"), "colours", "whole", "at"}`.

use super::custom::{Custom, N3, clean_strokes};
use super::{P, fnum, inum, shape_pts};
use crate::json::Value;

pub const LAYOUTS: [&str; 2] = ["grid", "brick"];
pub const FLIPS: [&str; 4] = ["none", "h", "v", "hv"];
pub const BY: [&str; 5] = ["diag", "cols", "rows", "checker", "one"];
pub const MOST_KEYS: i64 = 128;
pub const MOST_COLOURS: i64 = 16;
pub const MOST_BEATS: f64 = 1e4;

/// The default tile drawing: a circle filling its box.
pub fn circle() -> Value {
    let mut st = Value::obj();
    st.set("kind", Value::Str("ellipse".into()));
    st.set("box", Value::Arr(vec![Value::Num(0.0), Value::Num(0.0), Value::Num(1.0), Value::Num(1.0)]));
    st
}

/// The settings of a Tiles fill.
#[derive(Clone, Debug, PartialEq)]
pub struct Tiles {
    pub strokes: Vec<Value>,
    pub name: String,
    pub keys: i64,
    pub length: f64,
    pub gap_keys: i64,
    pub gap: f64,
    pub layout: &'static str,
    pub flip: &'static str,
    pub by: &'static str,
    pub colours: i64,
    pub whole: bool,
    pub at: Option<P>,
}

impl Default for Tiles {
    fn default() -> Tiles {
        Tiles {
            strokes: vec![circle()],
            name: "Circle".into(),
            keys: 12,
            length: 1.0,
            gap_keys: 2,
            gap: 0.25,
            layout: "grid",
            flip: "none",
            by: "diag",
            colours: 4,
            whole: false,
            at: None,
        }
    }
}

fn pick(v: Option<&Value>, ok: &[&'static str]) -> Option<&'static str> {
    let s = v?.as_str()?;
    ok.iter().copied().find(|o| *o == s)
}

/// A saved `sh["tiles"]` → valid settings, or None (off) (`clean_tiles`).
pub fn clean_tiles(c: Option<&Value>) -> Option<Tiles> {
    let c = c?;
    if !matches!(c, Value::Obj(_)) {
        return None;
    }
    let mut out = Tiles::default();
    let int = |k: &str, d: i64| -> Option<i64> {
        match c.get(k) {
            None => Some(d),
            Some(v) => inum(v),
        }
    };
    out.keys = int("keys", out.keys)?.clamp(1, MOST_KEYS);
    out.gap_keys = int("gap_keys", out.gap_keys)?.clamp(0, MOST_KEYS);
    for (k, lo) in [("length", 1e-6), ("gap", 0.0)] {
        let d = if k == "length" { out.length } else { out.gap };
        let x = match c.get(k) {
            None => d,
            Some(v) => fnum(v)?,
        };
        let x = if x.is_finite() { x.clamp(lo, MOST_BEATS) } else { d };
        if k == "length" {
            out.length = x;
        } else {
            out.gap = x;
        }
    }
    out.colours = int("colours", out.colours)?.clamp(1, MOST_COLOURS);
    if let Some(s) = pick(c.get("layout"), &LAYOUTS) {
        out.layout = s;
    }
    if let Some(s) = pick(c.get("flip"), &FLIPS) {
        out.flip = s;
    }
    if let Some(s) = pick(c.get("by"), &BY) {
        out.by = s;
    }
    out.whole = c.get("whole") == Some(&Value::Bool(true));
    // clean_of_at
    if let Some(of) = c.get("of").filter(|o| matches!(o, Value::Obj(_))) {
        let strokes = clean_strokes(of.get("strokes"));
        if !strokes.is_empty() {
            out.strokes = strokes;
            out.name = of.get("name").map(super::pattern::py_str).unwrap_or_default().chars().take(100).collect();
        }
    }
    if let Some(at) = c.get("at").and_then(Value::as_arr)
        && at.len() == 2
        && let (Some(u), Some(v)) = (fnum(&at[0]), fnum(&at[1]))
        && u.is_finite()
        && v.is_finite()
    {
        out.at = Some([u, v]);
    }
    Some(out)
}

impl Tiles {
    /// The settings as saved.
    pub fn to_value(&self) -> Value {
        let mut of = Value::obj();
        of.set("name", Value::Str(self.name.clone()));
        of.set("strokes", Value::Arr(self.strokes.clone()));
        let mut v = Value::obj();
        v.set("of", of);
        v.set("keys", Value::Num(self.keys as f64));
        v.set("length", Value::Num(self.length));
        v.set("gap_keys", Value::Num(self.gap_keys as f64));
        v.set("gap", Value::Num(self.gap));
        v.set("layout", Value::Str(self.layout.into()));
        v.set("flip", Value::Str(self.flip.into()));
        v.set("by", Value::Str(self.by.into()));
        v.set("colours", Value::Num(self.colours as f64));
        v.set("whole", Value::Bool(self.whole));
        if let Some([u, w]) = self.at {
            v.set("at", Value::Arr(vec![Value::Num(u), Value::Num(w)]));
        }
        v
    }
}

/// The centre point in beats / pitch (`nested.centre_bp`): the one set
/// (u, v in the box), else the middle of the filled part.
pub fn centre_bp(sh: &Value, at: Option<P>, rows: &[N3], ppq: u32) -> P {
    let p = shape_pts(sh);
    let (b0, p0, b1, p1, b2, p2) = if p.len() == 3 {
        (p[0][0], p[0][1], p[1][0], p[1][1], p[2][0], p[2][1])
    } else {
        (0.0, 0.0, 1.0, 0.0, 0.0, 1.0)
    };
    if let Some([u, v]) = at {
        return [b0 + u * (b1 - b0) + v * (b2 - b0), p0 + u * (p1 - p0) + v * (p2 - p0)];
    }
    if rows.is_empty() {
        return [(b1 + b2) / 2.0, (p1 + p2) / 2.0];
    }
    let mut total = 0.0;
    let mut tx = 0.0;
    let mut ky = 0.0;
    for r in rows {
        let w = (r[1] - r[0]) as f64;
        total += w;
        tx += w * (r[0] + r[1]) as f64 / 2.0;
        ky += w * r[2] as f64;
    }
    if total == 0.0 {
        total = 1.0;
    }
    [tx / total / f64::from(ppq), ky / total]
}

/// One tile's `(start, end, key)` notes with its box's left edge at tick 0 and bottom row at key 0 (`tile_pattern`).
fn tile_pattern(sh: &Value, cfg: &Tiles, ppq: u32, flip_h: bool, flip_v: bool) -> Vec<N3> {
    let (w, h) = (cfg.length, cfg.keys);
    let mut tile = Value::obj();
    if let Value::Obj(o) = sh {
        for (k, v) in o {
            if !matches!(k.as_str(), "tiles" | "nested" | "areas" | "text" | "notes" | "hz" | "round") {
                tile.set(k, v.clone());
            }
        }
    }
    tile.set("strokes", Value::Arr(cfg.strokes.clone()));
    // box_frame(0, 63.5, w, 63.5 + h): rows 64 .. 64 + h - 1
    tile.set("pts", super::pts_value(&[[0.0, 63.5], [w, 63.5], [0.0, 63.5 + h as f64]]));
    let c = Custom::new(&tile, ppq);
    let mut got: Vec<N3> = c.inside_spans().iter().map(|r| [r[0], r[1], r[2] - 64]).collect();
    if flip_h {
        let wt = (w * f64::from(ppq) + 0.5).floor() as i64;
        for r in &mut got {
            let (s, e) = (r[0], r[1]);
            r[0] = wt - e;
            r[1] = wt - s;
        }
    }
    if flip_v {
        for r in &mut got {
            r[2] = h - 1 - r[2];
        }
    }
    got
}

/// Every tile that could touch the inside's key rows (`tile_grid`).
struct Grid {
    ii: Vec<i64>,
    jj: Vec<i64>,
    spans: Vec<N3>,
    tids: Vec<usize>,
}

fn tile_grid(sh: &Value, cfg: &Tiles, ppq: u32, base: &[N3], centre: P) -> Option<Grid> {
    let ppqf = f64::from(ppq);
    let (tw, th) = (cfg.length * ppqf, cfg.keys);
    let (sx, sy) = (tw + cfg.gap * ppqf, th + cfg.gap_keys);
    let x0 = centre[0] * ppqf - tw / 2.0;
    let y0 = (centre[1] - th as f64 / 2.0 + 0.5).floor() as i64;
    let lo_k = base.iter().map(|r| r[2]).min()?;
    let hi_k = base.iter().map(|r| r[2]).max()?;
    let n = (hi_k - lo_k + 1) as usize;
    let mut first = vec![f64::INFINITY; n];
    let mut last = vec![f64::NEG_INFINITY; n];
    for r in base {
        let i = (r[2] - lo_k) as usize;
        first[i] = first[i].min(r[0] as f64);
        last[i] = last[i].max(r[1] as f64);
    }
    let brick = cfg.layout == "brick";
    let (mut ii, mut jj) = (Vec::new(), Vec::new());
    let mut total: i64 = 0;
    let j0 = ((lo_k - y0 - th) as f64 / sy as f64).floor() as i64;
    let j1 = ((hi_k - y0) as f64 / sy as f64).ceil() as i64;
    for j in j0..=j1 {
        let (k0, k1) = (lo_k.max(y0 + j * sy), hi_k.min(y0 + j * sy + th - 1));
        if k0 > k1 {
            continue;
        }
        let r = (k0 - lo_k) as usize..=(k1 - lo_k) as usize;
        let a = first[r.clone()].iter().copied().fold(f64::INFINITY, f64::min);
        let b = last[r].iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if !(a < b) {
            continue;
        }
        let shift = if brick && j.rem_euclid(2) == 1 { sx / 2.0 } else { 0.0 };
        let i0 = ((a - x0 - shift - tw) / sx).floor() as i64;
        let i1 = ((b - x0 - shift) / sx).ceil() as i64;
        let row = usize::try_from(i1 - i0 + 1).unwrap_or(0);
        total = total.saturating_add(row as i64);
        if ii.try_reserve(row).is_err() || jj.try_reserve(row).is_err() {
            crate::memory::note_shortage(total as u64);
            return None;
        }
        for i in i0..=i1 {
            ii.push(i);
            jj.push(j);
        }
    }
    let mut g = Grid { ii, jj, spans: Vec::new(), tids: Vec::new() };
    if g.ii.is_empty() {
        return Some(g);
    }
    let fl = cfg.flip;
    let dt: Vec<i64> =
        g.ii.iter()
            .zip(&g.jj)
            .map(|(&i, &j)| {
                let shift = if brick && j.rem_euclid(2) == 1 { sx / 2.0 } else { 0.0 };
                (x0 + shift + i as f64 * sx + 0.5).floor() as i64
            })
            .collect();
    let dk: Vec<i64> = g.jj.iter().map(|&j| y0 + j * sy).collect();
    let fh: Vec<bool> = g.ii.iter().map(|&i| i.rem_euclid(2) == 1 && matches!(fl, "h" | "hv")).collect();
    let fv: Vec<bool> =
        g.ii.iter()
            .zip(&g.jj)
            .map(|(&i, &j)| (i.rem_euclid(2) == 1 && fl == "v") || (j.rem_euclid(2) == 1 && fl == "hv"))
            .collect();
    let mut notes: u64 = 0;
    for h in [false, true] {
        for v in [false, true] {
            let at: Vec<usize> = (0..g.ii.len()).filter(|&t| fh[t] == h && fv[t] == v).collect();
            if at.is_empty() {
                continue;
            }
            let pat = tile_pattern(sh, cfg, ppq, h, v);
            let more = pat.len().saturating_mul(at.len());
            notes = notes.saturating_add(more as u64);
            if g.spans.try_reserve(more).is_err() || g.tids.try_reserve(more).is_err() {
                crate::memory::note_shortage(notes);
                return None;
            }
            for &t in &at {
                for p in &pat {
                    g.spans.push([dt[t] + p[0], dt[t] + p[1], dk[t] + p[2]]);
                    g.tids.push(t);
                }
            }
        }
    }
    Some(g)
}

/// The tiles' stretches cut to the shape's inside (whose stretches never overlap on a key): (pieces, each piece's tile,
/// cut[tile] = some of that tile lay outside the shape) (`clip`).
fn clip(spans: &[N3], tid: &[usize], base: &[N3], count: usize) -> (Vec<N3>, Vec<usize>, Vec<bool>) {
    let mut b: Vec<N3> = base.to_vec();
    b.sort_by_key(|r| (r[2], r[0]));
    let (mut pieces, mut gid) = (Vec::new(), Vec::new());
    let mut cut = vec![false; count];
    // (the keyed searches of numpy: stretches sorted by key, then start;
    // their ends are sorted too as they never overlap on a key)
    let key_end: Vec<(i64, i64)> = b.iter().map(|r| (r[2], r[1])).collect();
    let key_start: Vec<(i64, i64)> = b.iter().map(|r| (r[2], r[0])).collect();
    for (w, s) in spans.iter().enumerate() {
        // first: how many stretches end at or before s's start (same key, or a lower key)
        let first = key_end.partition_point(|&e| e <= (s[2], s[0]));
        let upto = key_start.partition_point(|&e| e < (s[2], s[1]));
        let mut inside = 0i64;
        for r in b.iter().take(upto.max(first)).skip(first) {
            let (a, e) = (s[0].max(r[0]), s[1].min(r[1]));
            if e > a {
                pieces.push([a, e, s[2]]);
                gid.push(tid[w]);
                inside += e - a;
            }
        }
        if inside < s[1] - s[0] {
            cut[tid[w]] = true;
        }
    }
    (pieces, gid, cut)
}

/// `(start, end, key, colour)` ticks of every stretch the Tiles fill fills,
/// sorted by key then start (`find_tiles`); `base` = the shape's inside rows.
pub fn tiles_spans(sh: &Value, cfg: &Tiles, ppq: u32, base: &[N3]) -> Vec<[i64; 4]> {
    if base.is_empty() {
        return Vec::new();
    }
    let centre = centre_bp(sh, cfg.at, base, ppq);
    let Some(g) = tile_grid(sh, cfg, ppq, base, centre) else {
        return Vec::new();
    };
    if g.spans.is_empty() {
        return Vec::new();
    }
    let (got, gid, cut) = clip(&g.spans, &g.tids, base, g.ii.len());
    let mut out: Vec<[i64; 4]> = Vec::with_capacity(got.len());
    for (p, &t) in got.iter().zip(&gid) {
        if cfg.whole && cut[t] {
            continue;
        }
        let (i, j) = (g.ii[t], g.jj[t]);
        let turn = match cfg.by {
            "diag" => i + j,
            "cols" => i,
            "rows" => j,
            "checker" => (i + j) & 1,
            _ => 0,
        };
        out.push([p[0], p[1], p[2], turn.rem_euclid(cfg.colours.max(1))]);
    }
    out.sort_by_key(|r| (r[2], r[0]));
    out
}

/// The cleaned tile settings of a shape (None: no Tiles fill).
pub fn of_shape(sh: &Value) -> Option<Tiles> {
    clean_tiles(sh.get("tiles"))
}

/// A frame's three points as a box from its corners (`custom.box_frame`).
pub fn box_frame(b0: f64, p0: f64, b1: f64, p1: f64) -> [P; 3] {
    let (bl, bh, pl, ph) = (b0.min(b1), b0.max(b1), p0.min(p1), p0.max(p1));
    [[bl, pl], [bh, pl], [bl, ph]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    fn square_shape(extra: &str) -> Value {
        // A 4-beat x 24-key square (keys 40 ..= 63), Fill, with Tiles.
        parse(&format!(
            r#"{{"kind": "custom", "pts": [[0, 39.5], [4, 39.5], [0, 63.5]],
            "strokes": [{{"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]}}],
            "fill": "fill"{extra}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn clean_keeps_valid_settings_and_drops_bad_ones() {
        let t = clean_tiles(Some(
            &parse(r#"{"keys": 300, "gap": -1, "layout": "brick", "flip": "x", "colours": 0, "whole": 1}"#).unwrap(),
        ))
        .unwrap();
        assert_eq!((t.keys, t.gap, t.layout, t.flip, t.colours, t.whole), (128, 0.0, "brick", "none", 1, false));
        assert!(clean_tiles(Some(&parse(r#"{"keys": "x"}"#).unwrap())).is_none());
        assert!(clean_tiles(Some(&Value::Num(1.0))).is_none());
        assert_eq!(clean_tiles(Some(&Value::obj())).unwrap(), Tiles::default());
    }

    /// Square tiles 1 beat x 4 keys with no gaps fill the square exactly,
    /// colored by diagonal (i + j) mod colours; worked by hand.
    #[test]
    fn square_tiles_without_gaps_cover_the_inside() {
        let sh = square_shape("");
        let cfg = Tiles {
            strokes: vec![parse(r#"{"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]}"#).unwrap()],
            keys: 4,
            length: 1.0,
            gap_keys: 0,
            gap: 0.0,
            colours: 3,
            ..Tiles::default()
        };
        let c = Custom::new(&sh, 960);
        let base = c.inside_spans().clone();
        assert_eq!(base.len(), 24);
        assert!(base.iter().all(|r| r[0] == 0 && r[1] == 3840));
        let got = tiles_spans(&sh, &cfg, 960, &base);
        // The centre: (2 beats, key 51.5) -> x0 = 1920 - 480 = 1440, y0 =
        // floor(51.5 - 2 + 0.5) = 50; tiles start at 1440 - 960i and keys
        // 50 + 4j: the four tiles of a row cut at 0 and 3840 into pieces
        // [0, 480), [480, 1440), [1440, 2400), [2400, 3360), [3360, 3840).
        let row40: Vec<[i64; 4]> = got.iter().filter(|r| r[2] == 40).copied().collect();
        let starts: Vec<(i64, i64)> = row40.iter().map(|r| (r[0], r[1])).collect();
        assert_eq!(starts, vec![(0, 480), (480, 1440), (1440, 2400), (2400, 3360), (3360, 3840)]);
        // Keys 38..41 are row j = -3 (50 - 12 = 38); the piece at 1440 is i = 0:
        // colour (0 - 3) mod 3 = 0; the one before (i = -1) is 2.
        assert_eq!(row40[2][3], 0);
        assert_eq!(row40[1][3], 2);
        // Every key of the inside is covered exactly once.
        for k in 40..=63 {
            let total: i64 = got.iter().filter(|r| r[2] == k).map(|r| r[1] - r[0]).sum();
            assert_eq!(total, 3840, "key {k}");
        }
        // Whole tiles only: the cut ones at both ends go.
        let whole = Tiles { whole: true, ..cfg.clone() };
        let got = tiles_spans(&sh, &whole, 960, &base);
        assert!(got.iter().all(|r| r[0] >= 480 && r[1] <= 3360));
        // Keys 38, 39 and 62..65 lie in cut tiles (the shape is 40..=63): rows j = -3 (38..41) and j = 3 (62..65) go.
        assert!(got.iter().all(|r| (42..=61).contains(&r[2])));
    }

    #[test]
    fn gaps_and_brick_layout() {
        let sh = square_shape("");
        let cfg = Tiles {
            strokes: vec![parse(r#"{"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]}"#).unwrap()],
            keys: 4,
            length: 1.0,
            gap_keys: 2,
            gap: 0.5,
            layout: "brick",
            colours: 16,
            by: "rows",
            ..Tiles::default()
        };
        let c = Custom::new(&sh, 960);
        let base = c.inside_spans().clone();
        let got = tiles_spans(&sh, &cfg, 960, &base);
        // y0 = 50, sy = 6: rows of tiles on keys 50..53, 56..59, 44..47, 38..41 (cut), 62..65 (cut)
        let keys: std::collections::BTreeSet<i64> = got.iter().map(|r| r[2]).collect();
        let want: std::collections::BTreeSet<i64> =
            [40, 41, 44, 45, 46, 47, 50, 51, 52, 53, 56, 57, 58, 59, 62, 63].into_iter().collect();
        assert_eq!(keys, want);
        // Row j = 0 (key 50): x0 = 1440, sx = 1440: tiles at 0 (cut to the left edge is 1440 - 1440 = 0), 1440, 2880.
        let r50: Vec<(i64, i64)> = got.iter().filter(|r| r[2] == 50).map(|r| (r[0], r[1])).collect();
        assert_eq!(r50, vec![(0, 960), (1440, 2400), (2880, 3840)]);
        // Row j = 1 (key 56) is shifted half a step (720).
        let r56: Vec<(i64, i64)> = got.iter().filter(|r| r[2] == 56).map(|r| (r[0], r[1])).collect();
        assert_eq!(r56, vec![(0, 240), (720, 1680), (2160, 3120), (3600, 3840)]);
        // Colours by rows: j mod 16.
        assert!(got.iter().filter(|r| r[2] == 56).all(|r| r[3] == 1));
        assert!(got.iter().filter(|r| r[2] == 44).all(|r| r[3] == 15));
    }
}
