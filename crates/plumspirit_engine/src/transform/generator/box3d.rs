//! 3D Box / Shape (v1.2 contract §026, `gen.box3d`; the four shared functions only): genuinely new note art from 3D
//! geometry — a box (cuboid), pyramid, hexagonal prism, octahedron, sphere or your own outline extruded into depth —
//! rotated, seen through an orthographic or perspective camera and drawn on the generation box's grid (time = the
//! picture's x, keys = its y). Distinct from `tool3d`, which moves selected notes in 3D.
//!
//! * Geometry in model units: the shape fills [−½, ½]³ scaled by Width,
//!   Height and Depth (a negative size mirrors that axis; 0 flattens it).
//! * Rotation: yaw (around the vertical axis), then pitch, then roll.
//! * Camera: orthographic, or perspective from Distance (in shape sizes) on the +z axis; geometry closer than the near
//!   plane (0.05) is clipped (segments and polygons are cut at the plane, never drawn behind the camera).
//! * Sampling: vertices, edges (lines), surfaces (filled faces) or volume
//!   (a lattice of points inside the solid, Volume Points per side).
//! * Occlusion: none (everything drawn), back faces hidden (edges of faces turned away are left out), or a depth buffer
//!   (each cell shows the nearest surface; edges behind a surface are hidden).
//! * The projected picture is fitted into the box (stretched, or keeping its proportions) and rasterized: one column
//!   per grid step (a box finer than 16,384 steps draws each column over several steps), one row per key; each row's
//!   run of equal cells is one note. Velocity can fade with depth; Subchannels can follow depth bands or faces.

use super::super::param::*;
use super::super::registry::{BuildCtx, ToolDef, ToolSpec};
use super::super::{Kernel, TransformError};
use super::pen::{Brush, Draw};
use super::{Frame, Shapes};
use crate::midi::group_digits;
use std::sync::{Arc, OnceLock};

pub const BOX3D: ToolDef = ToolDef { id: "gen.box3d", spec: box3d_spec, build: box3d_build };

pub const COL_CAP: u64 = 16_384;
pub const CELL_CAP: u64 = 4_000_000;
const NEAR: f64 = 0.05;

const SHAPES: &[&str] = &["Box", "Pyramid", "Hexagonal prism", "Octahedron", "Sphere", "Custom outline (extruded)"];
const CAMERAS: &[&str] = &["Orthographic", "Perspective"];
const SAMPLING: &[&str] = &["Edges", "Surfaces", "Edges and surfaces", "Vertices", "Volume"];
const OCCLUSION: &[&str] = &["None (everything)", "Hide back faces", "Depth buffer (nearest surface)"];
const FITS: &[&str] = &["Stretch to the box", "Keep the proportions"];
const SUBS: &[&str] = &["One Subchannel", "Depth bands", "Faces"];

fn box3d_spec() -> ToolSpec {
    let own = vec![
        choice("shape", "Shape", SHAPES, 0),
        list(
            "outline",
            "Custom outline (‰ points)",
            -1000,
            1000,
            256,
            &[-500, -500, 500, -500, 500, 200, 0, 500, -500, 200],
        ),
        float("w", "Width", -400.0, 400.0, 100.0, "%"),
        float("h", "Height", -400.0, 400.0, 70.0, "%"),
        float("d", "Depth", -400.0, 400.0, 60.0, "%"),
        float("yaw", "Yaw (degrees)", -360.0, 360.0, 35.0, ""),
        float("pitch", "Pitch (degrees)", -360.0, 360.0, 25.0, ""),
        float("roll", "Roll (degrees)", -360.0, 360.0, 0.0, ""),
        choice("camera", "Camera", CAMERAS, 1),
        float("dist", "Camera distance (shape sizes)", 0.6, 100.0, 3.0, ""),
        choice("sampling", "Draw", SAMPLING, 0),
        choice("occlusion", "Hidden parts", OCCLUSION, 2),
        int("segments", "Sphere segments", 4, 64, 12),
        int("volume", "Volume points per side", 2, 64, 8),
        choice("fit", "Fit", FITS, 0),
        float("fade", "Velocity at the far side", 1.0, 100.0, 100.0, "%"),
        choice("subs", "Subchannels", SUBS, 0),
        int("bands", "Depth bands", 1, 64, 4),
    ];
    let mut own = own;
    with_help(&mut own, HELP);
    super::spec(
        "gen.box3d",
        "3D Box / Shape",
        "Draws a 3D shape — a box, pyramid, prism, octahedron, sphere or your own outline extruded — rotated and seen through a camera, as note art in the generation box (edges, surfaces, vertices or volume, with hidden parts removed).",
        own,
        &[],
    )
}

const HELP: &[(&str, &str)] = &[
    ("shape", "The 3D shape to draw; Custom extrudes the outline below into depth."),
    ("outline", "The custom outline's points, x and y in ‰ of the shape's width and height (at least three points)."),
    ("w", "The shape's width as a share (negative mirrors it, 0 flattens it)."),
    ("h", "The shape's height as a share (negative mirrors it, 0 flattens it)."),
    ("d", "The shape's depth as a share (negative mirrors it, 0 flattens it)."),
    ("yaw", "Turns the shape around its vertical axis, in degrees."),
    ("pitch", "Tilts the shape toward or away from you, in degrees."),
    ("roll", "Turns the shape in the picture's plane, in degrees."),
    ("camera", "Orthographic keeps sizes; Perspective makes far parts smaller."),
    (
        "dist",
        "How far the perspective camera is from the shape's center, in shape sizes (closer: stronger perspective; parts nearer than the camera's near plane are cut off).",
    ),
    (
        "sampling",
        "What becomes notes: the edges, the filled surfaces, both, the corners only, or points filling the inside.",
    ),
    (
        "occlusion",
        "What happens to parts behind others: everything drawn, faces turned away left out, or only the nearest surface in each cell.",
    ),
    ("segments", "How many segments around a sphere has (more is rounder)."),
    ("volume", "How many points per side the volume lattice has."),
    ("fit", "Stretch the picture to the whole box, or keep its proportions."),
    ("fade", "The velocity of the farthest parts as a share (the nearest keep the set velocity)."),
    ("subs", "One Subchannel, a Subchannel per depth band, or one per face."),
    ("bands", "How many depth bands share out the Subchannels."),
];

type V3 = [f64; 3];

/// A mesh: vertices, edges (vertex pairs), faces (vertex loops).
struct Mesh {
    v: Vec<V3>,
    e: Vec<(usize, usize)>,
    f: Vec<Vec<usize>>,
    /// Inside test in model units (volume sampling).
    inside: Box<dyn Fn(V3) -> bool + Send + Sync>,
}

fn prism(outline: &[(f64, f64)]) -> (Vec<V3>, Vec<(usize, usize)>, Vec<Vec<usize>>) {
    let n = outline.len();
    let mut v = Vec::with_capacity(2 * n);
    for z in [-0.5, 0.5] {
        for &(x, y) in outline {
            v.push([x, y, z]);
        }
    }
    let mut e = Vec::new();
    let mut f = Vec::new();
    for i in 0..n {
        let j = (i + 1) % n;
        e.push((i, j));
        e.push((n + i, n + j));
        e.push((i, n + i));
        f.push(vec![i, j, n + j, n + i]);
    }
    f.push((0..n).rev().collect());
    f.push((n..2 * n).collect());
    (v, e, f)
}

fn point_in(poly: &[(f64, f64)], x: f64, y: f64) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + n - 1) % n]);
        if (a.1 > y) != (b.1 > y) && x < (b.0 - a.0) * (y - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
    }
    inside
}

/// Whether (x, y) is inside `poly` or on one of its edges (a face covers
/// the cells its outline passes through the centre of).
fn covers(poly: &[(f64, f64)], x: f64, y: f64) -> bool {
    if point_in(poly, x, y) {
        return true;
    }
    let n = poly.len();
    (0..n).any(|i| {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l2 = dx * dx + dy * dy;
        let t = if l2 > 0.0 { (((x - a.0) * dx + (y - a.1) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
        let (px, py) = (a.0 + dx * t - x, a.1 + dy * t - y);
        px * px + py * py < 1e-12
    })
}

fn mesh(shape: usize, segments: usize, outline: &[(f64, f64)]) -> Mesh {
    match shape {
        1 => {
            let v = vec![[-0.5, -0.5, -0.5], [0.5, -0.5, -0.5], [0.5, -0.5, 0.5], [-0.5, -0.5, 0.5], [0.0, 0.5, 0.0]];
            let e = vec![(0, 1), (1, 2), (2, 3), (3, 0), (0, 4), (1, 4), (2, 4), (3, 4)];
            let f = vec![vec![0, 1, 2, 3], vec![1, 0, 4], vec![2, 1, 4], vec![3, 2, 4], vec![0, 3, 4]];
            Mesh {
                v,
                e,
                f,
                inside: Box::new(|p: V3| {
                    let s = 0.5 - p[1];
                    p[1] >= -0.5 && p[1] <= 0.5 && p[0].abs() <= s / 2.0 && p[2].abs() <= s / 2.0
                }),
            }
        }
        2 => {
            let hex: Vec<(f64, f64)> = (0..6)
                .map(|k| {
                    let a = std::f64::consts::TAU * k as f64 / 6.0;
                    (0.5 * a.cos(), 0.5 * a.sin())
                })
                .collect();
            let (v, e, f) = prism(&hex);
            Mesh { v, e, f, inside: Box::new(move |p: V3| p[2].abs() <= 0.5 && point_in(&hex, p[0], p[1])) }
        }
        3 => {
            let v = vec![
                [0.5, 0.0, 0.0],
                [-0.5, 0.0, 0.0],
                [0.0, 0.5, 0.0],
                [0.0, -0.5, 0.0],
                [0.0, 0.0, 0.5],
                [0.0, 0.0, -0.5],
            ];
            let mut e = Vec::new();
            for a in 0..6 {
                for b in a + 1..6 {
                    if a / 2 != b / 2 {
                        e.push((a, b));
                    }
                }
            }
            let mut f = Vec::new();
            for &x in &[0usize, 1] {
                for &y in &[2usize, 3] {
                    for &z in &[4usize, 5] {
                        // Outward winding: flip when an odd number of axes
                        // point negative.
                        let neg = (x == 1) as u8 + (y == 3) as u8 + (z == 5) as u8;
                        f.push(if neg % 2 == 0 { vec![x, y, z] } else { vec![x, z, y] });
                    }
                }
            }
            Mesh { v, e, f, inside: Box::new(|p: V3| p[0].abs() + p[1].abs() + p[2].abs() <= 0.5) }
        }
        4 => {
            let seg = segments.clamp(4, 64);
            let rings = (seg / 2).max(2);
            let mut v = vec![[0.0, 0.5, 0.0]];
            for r in 1..rings {
                let th = std::f64::consts::PI * r as f64 / rings as f64;
                for s in 0..seg {
                    let ph = std::f64::consts::TAU * s as f64 / seg as f64;
                    v.push([0.5 * th.sin() * ph.cos(), 0.5 * th.cos(), 0.5 * th.sin() * ph.sin()]);
                }
            }
            v.push([0.0, -0.5, 0.0]);
            let last = v.len() - 1;
            let at = |r: usize, s: usize| 1 + (r - 1) * seg + s % seg;
            let mut e = Vec::new();
            let mut f = Vec::new();
            for s in 0..seg {
                e.push((0, at(1, s)));
                f.push(vec![0, at(1, s + 1), at(1, s)]);
                e.push((at(rings - 1, s), last));
                f.push(vec![last, at(rings - 1, s), at(rings - 1, s + 1)]);
            }
            for r in 1..rings {
                for s in 0..seg {
                    e.push((at(r, s), at(r, s + 1)));
                    if r + 1 < rings {
                        e.push((at(r, s), at(r + 1, s)));
                        f.push(vec![at(r, s), at(r, s + 1), at(r + 1, s + 1), at(r + 1, s)]);
                    }
                }
            }
            Mesh { v, e, f, inside: Box::new(|p: V3| p[0] * p[0] + p[1] * p[1] + p[2] * p[2] <= 0.25) }
        }
        5 => {
            let o: Vec<(f64, f64)> = outline.to_vec();
            let (v, e, f) = prism(&o);
            Mesh { v, e, f, inside: Box::new(move |p: V3| p[2].abs() <= 0.5 && point_in(&o, p[0], p[1])) }
        }
        _ => {
            let sq = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)];
            let (v, e, f) = prism(&sq);
            Mesh { v, e, f, inside: Box::new(|p: V3| p.iter().all(|c| c.abs() <= 0.5)) }
        }
    }
}

/// The settings, read once.
struct Cfg {
    shape: usize,
    outline: Vec<(f64, f64)>,
    size: V3,
    rot: V3,
    perspective: bool,
    dist: f64,
    sampling: usize,
    occlusion: usize,
    segments: usize,
    volume: usize,
    stretch: bool,
    fade: f64,
    subs: usize,
    bands: usize,
}

/// One drawn primitive in camera space (after rotation): its points with
/// depth (z toward the camera) and its face (for Subchannels).
enum Prim {
    Point(V3, usize),
    Seg(V3, V3, usize),
    Poly(Vec<V3>, usize),
}

/// The picture on the grid: per cell (depth, face + 1), 0 face = empty.
struct Raster {
    cols: usize,
    rows: usize,
    depth: Vec<f64>,
    face: Vec<u32>,
    zmin: f64,
    zmax: f64,
}

struct Box3d {
    cfg: Cfg,
    raster: OnceLock<Result<Arc<Raster>, TransformError>>,
}

fn rotate(p: V3, r: V3) -> V3 {
    let (sy, cy) = r[0].to_radians().sin_cos();
    let (sp, cp) = r[1].to_radians().sin_cos();
    let (sr, cr) = r[2].to_radians().sin_cos();
    // Yaw around y.
    let (x, y, z) = (p[0] * cy + p[2] * sy, p[1], -p[0] * sy + p[2] * cy);
    // Pitch around x.
    let (y, z) = (y * cp - z * sp, y * sp + z * cp);
    // Roll around z.
    [x * cr - y * sr, x * sr + y * cr, z]
}

/// The segment `a – b` cut to the near side of the plane z ≤ zc.
fn clip_seg(a: V3, b: V3, zc: f64) -> Option<(V3, V3)> {
    let (ia, ib) = (a[2] <= zc, b[2] <= zc);
    match (ia, ib) {
        (true, true) => Some((a, b)),
        (false, false) => None,
        _ => {
            let t = (zc - a[2]) / (b[2] - a[2]);
            let m = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, zc];
            Some(if ia { (a, m) } else { (m, b) })
        }
    }
}

/// Sutherland–Hodgman against z ≤ zc.
fn clip_poly(p: &[V3], zc: f64) -> Vec<V3> {
    let mut out = Vec::new();
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        let (ia, ib) = (a[2] <= zc, b[2] <= zc);
        if ia {
            out.push(a);
        }
        if ia != ib {
            let t = (zc - a[2]) / (b[2] - a[2]);
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, zc]);
        }
    }
    out
}

impl Box3d {
    /// Camera-space primitives, and the projection of a point.
    fn prims(&self) -> Vec<Prim> {
        let c = &self.cfg;
        let m = mesh(c.shape, c.segments, &c.outline);
        let tf = |p: V3| rotate([p[0] * c.size[0], p[1] * c.size[1], p[2] * c.size[2]], c.rot);
        let cam: Vec<V3> = m.v.iter().map(|&p| tf(p)).collect();
        // A face looks at the camera when its normal points toward it.
        let facing = |f: &[usize]| -> bool {
            if f.len() < 3 {
                return true;
            }
            let (a, b, d) = (cam[f[0]], cam[f[1]], cam[f[2]]);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            // The view direction from the point toward the camera.
            let to_cam = if c.perspective { [-a[0], -a[1], c.dist - a[2]] } else { [0.0, 0.0, 1.0] };
            // Mirrored sizes flip the winding.
            let mirror = c.size.iter().filter(|s| **s < 0.0).count() % 2 == 1;
            let dot = n[0] * to_cam[0] + n[1] * to_cam[1] + n[2] * to_cam[2];
            if mirror { dot < 0.0 } else { dot > 0.0 }
        };
        let mut out = Vec::new();
        let hide_back = c.occlusion == 1;
        match c.sampling {
            3 => {
                for (i, &p) in cam.iter().enumerate() {
                    out.push(Prim::Point(p, i % 64));
                }
            }
            4 => {
                let n = c.volume.clamp(2, 64);
                for i in 0..n {
                    for j in 0..n {
                        for k in 0..n {
                            let q = [
                                -0.5 + (i as f64 + 0.5) / n as f64,
                                -0.5 + (j as f64 + 0.5) / n as f64,
                                -0.5 + (k as f64 + 0.5) / n as f64,
                            ];
                            if (m.inside)(q) {
                                out.push(Prim::Point(tf(q), 0));
                            }
                        }
                    }
                }
            }
            s => {
                if s == 1 || s == 2 {
                    for (fi, f) in m.f.iter().enumerate() {
                        if hide_back && !facing(f) {
                            continue;
                        }
                        out.push(Prim::Poly(f.iter().map(|&i| cam[i]).collect(), fi));
                    }
                }
                if s == 0 || s == 2 {
                    for &(a, b) in &m.e {
                        if hide_back {
                            // An edge shows when one of its faces does.
                            let shown = m.f.iter().any(|f| {
                                let has = |x: usize| f.contains(&x);
                                has(a) && has(b) && facing(f)
                            });
                            if !shown {
                                continue;
                            }
                        }
                        let fi = m.f.iter().position(|f| f.contains(&a) && f.contains(&b)).unwrap_or(0);
                        out.push(Prim::Seg(cam[a], cam[b], fi));
                    }
                }
                // Hidden edges need the surfaces in the depth buffer.
                if s == 0 && c.occlusion == 2 {
                    for (fi, f) in m.f.iter().enumerate() {
                        out.push(Prim::Poly(f.iter().map(|&i| cam[i]).collect(), usize::MAX - fi));
                    }
                }
            }
        }
        out
    }

    fn project(&self, p: V3) -> (f64, f64) {
        let c = &self.cfg;
        if c.perspective {
            let s = c.dist / (c.dist - p[2]).max(NEAR);
            (p[0] * s, p[1] * s)
        } else {
            (p[0], p[1])
        }
    }

    fn raster(&self, f: &Frame) -> Result<Arc<Raster>, TransformError> {
        self.raster.get_or_init(|| self.draw_raster(f).map(Arc::new)).clone()
    }

    fn draw_raster(&self, f: &Frame) -> Result<Raster, TransformError> {
        let c = &self.cfg;
        let zc = if c.perspective { c.dist - NEAR } else { f64::INFINITY };
        // Clip to the near plane first.
        let mut prims = Vec::new();
        for p in self.prims() {
            match p {
                Prim::Point(a, fi) => {
                    if a[2] <= zc {
                        prims.push(Prim::Point(a, fi));
                    }
                }
                Prim::Seg(a, b, fi) => {
                    if let Some((a, b)) = clip_seg(a, b, zc) {
                        prims.push(Prim::Seg(a, b, fi));
                    }
                }
                Prim::Poly(v, fi) => {
                    let v = if zc.is_finite() { clip_poly(&v, zc) } else { v };
                    if v.len() >= 3 {
                        prims.push(Prim::Poly(v, fi));
                    }
                }
            }
        }
        let k = f.steps().div_ceil(COL_CAP).max(1);
        let cols = f.steps().div_ceil(k) as usize;
        let rows = f.rows() as usize;
        if (cols as u64).saturating_mul(rows as u64) > CELL_CAP {
            return Err(TransformError::Invalid(format!(
                "The box is {} columns × {} rows: more than {} cells. Use a coarser resolution or a smaller box.",
                group_digits(cols as u64),
                group_digits(rows as u64),
                group_digits(CELL_CAP)
            )));
        }
        let n = cols * rows;
        let mut r = Raster {
            cols,
            rows,
            depth: vec![f64::NEG_INFINITY; n],
            face: vec![0; n],
            zmin: f64::INFINITY,
            zmax: f64::NEG_INFINITY,
        };
        // Bounds of the projected picture.
        let mut pts: Vec<(f64, f64)> = Vec::new();
        for p in &prims {
            match p {
                Prim::Point(a, _) => pts.push(self.project(*a)),
                Prim::Seg(a, b, _) => {
                    pts.push(self.project(*a));
                    pts.push(self.project(*b));
                }
                Prim::Poly(v, _) => pts.extend(v.iter().map(|&q| self.project(q))),
            }
        }
        if pts.is_empty() || cols == 0 || rows == 0 {
            return Ok(r);
        }
        let (x0, y0, x1, y1) = pts.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, p| {
            (b.0.min(p.0), b.1.min(p.1), b.2.max(p.0), b.3.max(p.1))
        });
        let (w, h) = ((x1 - x0).max(1e-9), (y1 - y0).max(1e-9));
        let (sx, sy) = ((cols - 1).max(1) as f64 / w, (rows - 1).max(1) as f64 / h);
        let (sx, sy) = if c.stretch {
            (if x1 - x0 < 1e-9 { 0.0 } else { sx }, if y1 - y0 < 1e-9 { 0.0 } else { sy })
        } else {
            let s = sx.min(sy);
            (s, s)
        };
        let (ox, oy) = (((cols - 1) as f64 - w * sx) / 2.0, ((rows - 1) as f64 - h * sy) / 2.0);
        let grid = |q: V3| -> (f64, f64, f64) {
            let (x, y) = self.project(q);
            (ox + (x - x0) * sx, oy + (y - y0) * sy, q[2])
        };
        let depth_on = c.occlusion == 2;
        let put = |r: &mut Raster, col: i64, row: i64, z: f64, face: usize| {
            if col < 0 || row < 0 || col as usize >= cols || row as usize >= rows {
                return;
            }
            let i = row as usize * cols + col as usize;
            if !depth_on || z >= r.depth[i] {
                r.depth[i] = if depth_on { z.max(r.depth[i]) } else { z };
                r.face[i] = (face % 4096) as u32 + 1;
                r.zmin = r.zmin.min(z);
                r.zmax = r.zmax.max(z);
            }
        };
        // Surfaces first (their depth hides the edges behind them).
        for p in &prims {
            if let Prim::Poly(v, fi) = p {
                let mask_only = *fi > usize::MAX / 2;
                let g: Vec<(f64, f64, f64)> = v.iter().map(|&q| grid(q)).collect();
                let zavg = g.iter().map(|q| q.2).sum::<f64>() / g.len() as f64;
                let (cmin, rmin, cmax, rmax) = g.iter().fold((f64::MAX, f64::MAX, f64::MIN, f64::MIN), |b, q| {
                    (b.0.min(q.0), b.1.min(q.1), b.2.max(q.0), b.3.max(q.1))
                });
                let poly: Vec<(f64, f64)> = g.iter().map(|q| (q.0, q.1)).collect();
                for row in rmin.floor().max(0.0) as i64..=(rmax.ceil() as i64).min(rows as i64 - 1) {
                    for col in cmin.floor().max(0.0) as i64..=(cmax.ceil() as i64).min(cols as i64 - 1) {
                        if covers(&poly, col as f64, row as f64) {
                            if mask_only {
                                let i = row as usize * cols + col as usize;
                                if zavg > r.depth[i] {
                                    r.depth[i] = zavg;
                                    r.face[i] = 0;
                                }
                            } else {
                                put(&mut r, col, row, zavg, *fi);
                            }
                        }
                    }
                }
            }
        }
        for p in &prims {
            match p {
                Prim::Point(a, fi) => {
                    let (x, y, z) = grid(*a);
                    put(&mut r, x.round() as i64, y.round() as i64, z + 1e-3, *fi);
                }
                Prim::Seg(a, b, fi) => {
                    let (ga, gb) = (grid(*a), grid(*b));
                    let len = (gb.0 - ga.0).abs().max((gb.1 - ga.1).abs());
                    let steps = (len.ceil() as usize).clamp(1, 1 << 20);
                    for s in 0..=steps {
                        let t = s as f64 / steps as f64;
                        let (x, y, z) = (ga.0 + (gb.0 - ga.0) * t, ga.1 + (gb.1 - ga.1) * t, ga.2 + (gb.2 - ga.2) * t);
                        // Edges sit on their surfaces: a small bias keeps
                        // the visible ones in front.
                        put(&mut r, x.round() as i64, y.round() as i64, z + 0.02, *fi);
                    }
                }
                Prim::Poly(..) => {}
            }
        }
        // The depth range of what is shown (hidden surfaces do not stretch the velocity fade or the depth bands).
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for (i, &f) in r.face.iter().enumerate() {
            if f != 0 {
                lo = lo.min(r.depth[i]);
                hi = hi.max(r.depth[i]);
            }
        }
        r.zmin = lo;
        r.zmax = hi;
        Ok(r)
    }
}

impl Shapes for Box3d {
    fn draw(&self, f: &Frame, pen: &mut dyn Draw) -> bool {
        let Ok(r) = self.raster(f) else {
            return true;
        };
        let c = &self.cfg;
        let k = f.steps().div_ceil(COL_CAP).max(1);
        let span = f.step.saturating_mul(k);
        let zr = (r.zmax - r.zmin).max(1e-9);
        let brush = |i: usize| -> Brush {
            let z = r.depth[i];
            let near = ((z - r.zmin) / zr).clamp(0.0, 1.0);
            let vel = f64::from(f.brush.vel) * (c.fade + (1.0 - c.fade) * near);
            let sub = match c.subs {
                1 => ((1.0 - near) * c.bands as f64).floor().min(c.bands as f64 - 1.0) as u32,
                2 => r.face[i] - 1,
                _ => 0,
            };
            Brush { vel: vel.round().clamp(1.0, 127.0) as u8, gate: f.brush.gate, sub: f.brush.sub + sub }
        };
        for row in 0..r.rows {
            let mut col = 0;
            while col < r.cols {
                let i = row * r.cols + col;
                if r.face[i] == 0 {
                    col += 1;
                    continue;
                }
                let b = brush(i);
                let start = col;
                while col < r.cols && r.face[row * r.cols + col] != 0 && brush(row * r.cols + col) == b {
                    col += 1;
                }
                let x0 = f.t0.saturating_add((start as u64).saturating_mul(span)).min(f.t1) as f64;
                let x1 = f.t0.saturating_add((col as u64).saturating_mul(span)).min(f.t1) as f64;
                if x1 > x0 && !pen.note(x0, x1, i64::from(f.lo) + row as i64, b) {
                    return false;
                }
            }
        }
        true
    }

    fn bound(&self, f: &Frame) -> u64 {
        self.raster(f).map_or(0, |r| (r.cols as u64).saturating_mul(r.rows as u64))
    }
}

fn box3d_build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let outline: Vec<(f64, f64)> =
        p.list("outline").chunks_exact(2).map(|q| (q[0] as f64 / 1000.0, q[1] as f64 / 1000.0)).collect();
    let shape = p.choice("shape").min(SHAPES.len() - 1);
    if shape == 5 && outline.len() < 3 {
        return Err(TransformError::Invalid("The custom outline needs at least three points.".into()));
    }
    let g = Box3d {
        cfg: Cfg {
            shape,
            outline,
            size: [p.float("w") / 100.0, p.float("h") / 100.0, p.float("d") / 100.0],
            rot: [p.float("yaw"), p.float("pitch"), p.float("roll")],
            perspective: p.choice("camera") == 1,
            dist: p.float("dist").max(0.6),
            sampling: p.choice("sampling").min(SAMPLING.len() - 1),
            occlusion: p.choice("occlusion").min(2),
            segments: p.int("segments").clamp(4, 64) as usize,
            volume: p.int("volume").clamp(2, 64) as usize,
            stretch: p.choice("fit") == 0,
            fade: p.float("fade").clamp(1.0, 100.0) / 100.0,
            subs: p.choice("subs").min(2),
            bands: p.int("bands").clamp(1, 64) as usize,
        },
        raster: OnceLock::new(),
    };
    let f = Frame::of(p, b.ctx, b.stats);
    g.raster(&f)?;
    super::kernel(p, b, g)
}
