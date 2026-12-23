//! Scaling steps of the pinned Spiderweb 1.8.3 Nested fill (`nested.py`).
//! Imported drawings use the existing custom fill raster and color routing.

use super::custom::{Custom, N3, clean_strokes, cut_out, fill_poly_rows, merged_rows};
use super::paths::P;
use super::{fnum, gets, pts_value, shape_pts, tiles::centre_bp};
use crate::json::Value;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

struct Scaling {
    steps: usize,
    last: f64,
    spacing: f64,
    turn: f64,
    angle: f64,
    colours: usize,
    skip: bool,
    shortest: i64,
    centre: Option<P>,
    drawing: Vec<Value>,
}

impl Scaling {
    fn read(value: &Value) -> Option<Self> {
        if !matches!(value, Value::Obj(_)) {
            return None;
        }
        let number = |key, default| match value.get(key) {
            Some(v) => fnum(v).filter(|n| n.is_finite()),
            None => Some(default),
        };
        let drawing = clean_strokes(value.get("of").and_then(|v| v.get("strokes")));
        let morph = value.get("morph").and_then(Value::as_bool) == Some(true);
        if matches!(gets(value, "way"), Some("band" | "blend")) || (morph && !drawing.is_empty()) {
            return None;
        }
        let centre = value.get("at").and_then(Value::as_arr).and_then(|v| {
            let [x, y] = v else { return None };
            let at = [fnum(x)?, fnum(y)?];
            at.iter().all(|n| n.is_finite()).then_some(at)
        });
        Some(Self {
            steps: number("steps", 8.0)?.clamp(2.0, 480.0) as usize,
            last: number("last", 0.0)?.clamp(0.0, 1.0),
            spacing: number("spacing", 0.0)?.round_ties_even().clamp(-100.0, 100.0),
            turn: number("turn", 0.0)?.clamp(-180.0, 180.0),
            angle: number("angle", 0.0)?.clamp(-180.0, 180.0),
            colours: number("colours", 4.0)?.clamp(1.0, 16.0) as usize,
            skip: value.get("skip").and_then(Value::as_bool) == Some(true),
            shortest: number("shortest", 0.0)?.clamp(0.0, 1_000_000_000.0) as i64,
            centre,
            drawing,
        })
    }
}

pub(super) fn supported(shape: &Value) -> bool {
    shape.get("nested").and_then(Scaling::read).is_some()
}

// The native c26 generator and the importer use the same size and turn law.
pub(crate) fn step_sizes(steps: usize, last: f64, spacing: f64, turn: f64) -> impl Iterator<Item = (f64, f64)> {
    let exponent = 2f64.powf(-spacing / 50.0);
    let slots = steps.saturating_sub(1).max(1) as f64;
    (0..steps).map(move |i| {
        let share = (i as f64 / slots).powf(exponent);
        (1.0 + (last - 1.0) * share, turn * i as f64)
    })
}

fn drawn_view(shape: &Value, u: P, v: P, det: f64) -> Option<P> {
    let ratio =
        shape.get("round").or_else(|| shape.get("strokes")?.as_arr()?.iter().find_map(|stroke| stroke.get("k")))?;
    let (m, n) = match ratio.as_arr() {
        Some([m, n]) => (fnum(m)?, fnum(n)?),
        _ => (0.0, fnum(ratio)?),
    };
    if det.abs() < 1e-12 || n <= 0.0 {
        return None;
    }
    let e = [(v[1] - m * u[1]) / det, -n * u[1] / det];
    let f = [(m * u[0] - v[0]) / det, n * u[0] / det];
    let scale = e[0] * e[0] + e[1] * e[1];
    let a = (e[0] * f[0] + e[1] * f[1]) / scale;
    let c = (e[0] * f[1] - e[1] * f[0]).abs() / scale;
    (a.is_finite() && c.is_finite() && c > 1e-15).then_some([a, c])
}

fn beats_per_key(polys: &[Vec<P>]) -> f64 {
    let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut bottom, mut top) = (f64::INFINITY, f64::NEG_INFINITY);
    for &[x, y] in polys.iter().flatten() {
        left = left.min(x);
        right = right.max(x);
        bottom = bottom.min(y);
        top = top.max(y);
    }
    if right > left && top > bottom { (right - left) / (top - bottom) } else { 1.0 }
}

pub(super) fn scaled_spans(custom: &Custom<'_>) -> Vec<[i64; 4]> {
    let Some(config) = custom.sh.get("nested").and_then(Scaling::read) else {
        return Vec::new();
    };
    let base = custom.inside_spans();
    let frame = shape_pts(custom.sh);
    let (false, [origin, right, top]) = (base.is_empty(), frame.as_slice()) else {
        return Vec::new();
    };
    let u = [right[0] - origin[0], right[1] - origin[1]];
    let v = [top[0] - origin[0], top[1] - origin[1]];
    let det = u[0] * v[1] - u[1] * v[0];
    let orientation = if det < 0.0 { -1.0 } else { 1.0 };
    let centre = centre_bp(custom.sh, config.centre, base, custom.ppq);
    let base_polys = &custom.plan().polys;
    let [skew, proportion] = drawn_view(custom.sh, u, v, det).unwrap_or_else(|| [0.0, beats_per_key(base_polys)]);
    let mut drawing = Value::obj();
    drawing.set("strokes", Value::Arr(config.drawing));
    drawing.set("pts", pts_value(&frame));
    let drawn = Custom::new(&drawing, custom.ppq);
    let copy_polys = if drawing.get("strokes").is_some_and(Value::truthy) { &drawn.plan().polys } else { base_polys };
    let union = custom.sh.get("union").is_some_and(Value::truthy);
    let count = if config.skip { 2 } else { 1 };
    let sizes: Vec<_> = step_sizes(config.steps, config.last, config.spacing, config.turn).collect();
    let mut out = Vec::new();
    let mut covered = Vec::<N3>::new();

    // Each smaller step covers the steps below it, including an empty step.
    // Intersect every copy with the original frame before joining its coverage.
    for (index, (size, turn)) in sizes.into_iter().enumerate().rev() {
        if size < 1e-4 {
            continue;
        }
        let copy;
        let layer = if index == 0 {
            base
        } else {
            let (sine, cosine) = ((turn + config.angle) * orientation).to_radians().sin_cos();
            let polys = copy_polys
                .iter()
                .map(|poly| {
                    poly.iter()
                        .map(|point| {
                            let dy = point[1] - centre[1];
                            let x = point[0] - centre[0] + skew * dy;
                            let y = proportion * dy;
                            let p = (x * sine + y * cosine) * size / proportion;
                            [centre[0] + (x * cosine - y * sine) * size - skew * p, centre[1] + p]
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>();
            let raw = fill_poly_rows(&polys, union, None, custom.ppq);
            copy = cut_out(&raw, &cut_out(&raw, base));
            &copy
        };
        let visible = cut_out(layer, &covered);
        if config.shortest > 1 || index % count == 0 {
            out.extend(visible.into_iter().map(|[start, end, key]| [start, end, key, index as i64]));
        }
        covered.extend(layer);
        covered = merged_rows(&covered);
    }
    out.sort_unstable_by_key(|row| (row[2], row[0]));
    if config.shortest > 1 {
        out = merge_shortest(out, config.shortest);
        out.retain(|row| row[3] % count as i64 == 0);
    }
    for row in &mut out {
        row[3] = row[3] / count as i64 % config.colours as i64;
    }
    out
}

struct Piece {
    row: [i64; 4],
    left: Option<usize>,
    right: Option<usize>,
}

impl Piece {
    fn len(&self) -> i64 {
        self.row[1].saturating_sub(self.row[0])
    }
}

/// Merge short runs before hiding or assigning colours to any steps. Each sorted, disjoint input run is `[start, end,
/// key, depth]`. The latest covering layer has already been chosen by the raster. As in `nested.py` `shortest_numpy`, a
/// gap in the original shape breaks neighbor links, equal-length pieces are handled leftmost first, and a tie between
/// different neighbors goes to the left one.
fn merge_shortest(rows: Vec<[i64; 4]>, least: i64) -> Vec<[i64; 4]> {
    let mut pieces: Vec<Piece> = Vec::new();
    for row in rows {
        let previous = pieces.len().checked_sub(1);
        if let Some(index) = previous
            && pieces[index].row[1] == row[0]
            && pieces[index].row[2] == row[2]
        {
            if pieces[index].row[3] == row[3] {
                pieces[index].row[1] = row[1];
                continue;
            }
            pieces[index].right = Some(pieces.len());
            pieces.push(Piece { row, left: previous, right: None });
        } else {
            pieces.push(Piece { row, left: None, right: None });
        }
    }
    let mut shortest: BinaryHeap<_> = pieces
        .iter()
        .enumerate()
        .filter_map(|(i, piece)| {
            (piece.len() < least && (piece.left.is_some() || piece.right.is_some()))
                .then_some(Reverse((piece.len(), i)))
        })
        .collect();
    while let Some(Reverse((length, index))) = shortest.pop() {
        let piece = &pieces[index];
        if piece.len() != length {
            continue;
        }
        let neighbor = match (piece.left, piece.right) {
            (Some(l), Some(r)) if pieces[r].len() > pieces[l].len() => r,
            (Some(l), _) => l,
            (None, Some(r)) => r,
            (None, None) => continue,
        };
        let depth = pieces[neighbor].row[3];
        let first = piece.left.filter(|&l| pieces[l].row[3] == depth).unwrap_or(index);
        let last = piece.right.filter(|&r| pieces[r].row[3] == depth).unwrap_or(index);
        let right = pieces[last].right;
        pieces[first].row[1] = pieces[last].row[1];
        pieces[first].row[3] = depth;
        pieces[first].right = right;
        if let Some(right) = right {
            pieces[right].left = Some(first);
        }
        for removed in [index, last].into_iter().filter(|&i| i != first) {
            pieces[removed].row[1] = pieces[removed].row[0];
        }
        let length = pieces[first].len();
        if length < least {
            shortest.push(Reverse((length, first)));
        }
    }
    pieces.into_iter().filter(|p| p.len() > 0).map(|p| p.row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_pieces_keep_gaps_keys_and_left_tie_breaks() {
        let before = vec![
            [0, 5, 60, 0],
            [5, 6, 60, 1],
            [6, 11, 60, 2],
            [11, 12, 60, 0],
            [12, 14, 60, 2],
            [20, 21, 60, 1],
            [21, 22, 61, 2],
        ];
        assert_eq!(merge_shortest(before, 3), [[0, 6, 60, 0], [6, 14, 60, 2], [20, 21, 60, 1], [21, 22, 61, 2],]);
        assert_eq!(merge_shortest(vec![[0, 1, 60, 1], [1, 3, 60, 0], [3, 4, 60, 2]], 3), [[0, 4, 60, 0],]);
    }

    #[test]
    fn imported_scaling_merges_short_visible_pieces_before_skipping_steps() {
        let source = crate::json::parse(
            r#"{
            "kind":"custom", "pts":[[0,59.5],[4,59.5],[0,63.5]], "fill":"fill",
            "strokes":[{"kind":"poly","pts":[[0,0],[1,0],[1,1],[0,1],[0,0]]}],
            "nested":{"way":"scale","steps":2,"last":0.5,"colours":2,"shortest":481}
        }"#,
        )
        .unwrap();
        let rows = |value: &Value| {
            let clean = super::super::clean_shape(value).unwrap();
            assert!(clean.has("nested"));
            scaled_spans(&Custom::new(&clean, 480))
        };
        assert_eq!(rows(&source), [[0, 1920, 60, 0], [0, 1920, 61, 1], [0, 1920, 62, 1], [0, 1920, 63, 0],]);
        let mut skip = source;
        let mut cfg = skip.get("nested").unwrap().clone();
        cfg.set("skip", Value::Bool(true));
        skip.set("nested", cfg);
        assert_eq!(rows(&skip), [[0, 1920, 60, 0], [0, 1920, 63, 0]]);
    }
}
