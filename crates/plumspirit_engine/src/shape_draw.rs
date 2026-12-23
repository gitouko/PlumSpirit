//! v1.4 P14-DRAW (contract §011): the Custom Shape Drawer's model — strokes drawn in a normalized board (0 … 1000 per
//! mille both ways, y up), the operations its tools perform, its saved-drawing format and the line it writes into the
//! Custom Shape generator's library (`gen.custom` c25: `Name: x,y …`, `|` between contours, `~` = open stroke). Pure
//! data and geometry: the window (`app/shape_drawer.rs`) only draws and routes input.
//!
//! Behaviour follows Spiderweb 1.8.3's drawer (© 2026 Kanade Tachibana, MIT; help pages `drawer*.txt`): Line, Polyline,
//! Freehand, Curve, Arc, Square, Circle; Select, Slice, Lasso, Eraser; Grid snapping and snapping to points; Mirror
//! (Horizontal / Vertical / Both) copies of new strokes; strokes that meet end to end count as one outline; hidden
//! strokes are left out of the shape; Deform (Turn, Twist, Bulge, Ripple). Placement stretches the shape to the box
//! dragged on the piano roll (the generator's box).

use std::f64::consts::{PI, TAU};

/// A point on the board (per mille, y up).
pub type P = (f64, f64);

/// The board's size.
pub const BOARD: f64 = 1000.0;
/// Most strokes in one drawing.
pub const MAX_STROKES: usize = 4096;
/// Most points in one drawing (all strokes' points together).
pub const MAX_POINTS: usize = 200_000;
/// Most saved area marks in a single drawing.
pub const MAX_AREA_MARKS: usize = 4096;
/// Two points closer than this (per mille) are the same point (outlines that meet end to end join there).
pub const JOIN: f64 = 0.5;
/// Segments of a Bézier piece, of an arc, of a circle when flattened.
const CURVE_STEPS: usize = 24;
const ARC_STEPS: usize = 48;
const CIRCLE_STEPS: usize = 64;

/// What a stroke is (its points mean different things).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Two points.
    Line,
    /// Corners (closed or open).
    Poly,
    /// Points along the drawn path (already simplified).
    Free,
    /// A Bézier chain: anchor, handle, handle, anchor, … (3k + 1 points).
    Curve,
    /// Start, a point it passes through, end.
    Arc,
    /// Two opposite corners.
    Square,
    /// Two opposite corners of its box.
    Circle,
}

impl Kind {
    pub const ALL: [Kind; 7] = [Kind::Line, Kind::Poly, Kind::Free, Kind::Curve, Kind::Arc, Kind::Square, Kind::Circle];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Line => "Line",
            Kind::Poly => "Polyline",
            Kind::Free => "Freehand",
            Kind::Curve => "Curve",
            Kind::Arc => "Arc",
            Kind::Square => "Square",
            Kind::Circle => "Circle",
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Kind::Line => "line",
            Kind::Poly => "poly",
            Kind::Free => "free",
            Kind::Curve => "curve",
            Kind::Arc => "arc",
            Kind::Square => "square",
            Kind::Circle => "circle",
        }
    }

    fn from_tag(t: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.tag() == t)
    }
}

/// How a stroke participates in the shape's outline and fill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StrokeRole {
    #[default]
    OutlineAndFill,
    OutlineOnly,
    FillBoundary,
}

impl StrokeRole {
    fn tag(self) -> &'static str {
        match self {
            Self::OutlineAndFill => "both",
            Self::OutlineOnly => "edge",
            Self::FillBoundary => "cut",
        }
    }

    fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "both" => Some(Self::OutlineAndFill),
            "edge" => Some(Self::OutlineOnly),
            "cut" => Some(Self::FillBoundary),
            _ => None,
        }
    }
}

/// One stroke (a layer row).
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub kind: Kind,
    pub pts: Vec<P>,
    /// Polylines and freehand strokes may be closed; squares and circles always are.
    pub closed: bool,
    /// Empty: the kind's name with its number.
    pub name: String,
    /// Empty: this stroke is outside any layer group.
    pub group: String,
    pub mirror: Option<MirrorLink>,
    pub visible: bool,
    pub locked: bool,
    /// Freehand only: "made perfect" at this sensitivity (0 = as drawn; the
    /// drawn points are kept, so it can always go back).
    pub smooth: u8,
    pub role: StrokeRole,
    /// Zero uses the shape's color; 1 through 15 are outline color slots.
    pub outline_color: u8,
}

impl Stroke {
    pub fn new(kind: Kind, pts: Vec<P>, closed: bool) -> Stroke {
        Stroke {
            kind,
            pts,
            closed,
            name: String::new(),
            group: String::new(),
            mirror: None,
            visible: true,
            locked: false,
            smooth: 0,
            role: StrokeRole::default(),
            outline_color: 0,
        }
    }

    /// Is the outline closed (as drawn)?
    pub fn is_closed(&self) -> bool {
        match self.kind {
            Kind::Square | Kind::Circle => true,
            Kind::Line => false,
            Kind::Arc => self.pts.len() == 3 && dist(self.pts[0], self.pts[2]) <= JOIN,
            Kind::Free if self.smooth > 0 => self.closed || smooth(&self.pts, f64::from(self.smooth)).1,
            _ => self.closed,
        }
    }

    /// The stroke as a polyline (closed: the first point is not repeated).
    pub fn flatten(&self) -> Vec<P> {
        let p = &self.pts;
        match self.kind {
            Kind::Free if self.smooth > 0 => smooth(p, f64::from(self.smooth)).0,
            Kind::Line | Kind::Poly | Kind::Free => p.clone(),
            Kind::Square if p.len() >= 2 => {
                let (a, b) = (p[0], p[1]);
                vec![a, (b.0, a.1), b, (a.0, b.1)]
            }
            Kind::Circle if p.len() >= 2 => {
                let (c, r) = (
                    ((p[0].0 + p[1].0) / 2.0, (p[0].1 + p[1].1) / 2.0),
                    ((p[1].0 - p[0].0).abs() / 2.0, (p[1].1 - p[0].1).abs() / 2.0),
                );
                (0..CIRCLE_STEPS)
                    .map(|i| {
                        let a = TAU * i as f64 / CIRCLE_STEPS as f64;
                        (c.0 + r.0 * a.cos(), c.1 + r.1 * a.sin())
                    })
                    .collect()
            }
            Kind::Curve if p.len() >= 4 => {
                let mut out = vec![p[0]];
                for k in (0..p.len() - 3).step_by(3) {
                    let (a, b, c, d) = (p[k], p[k + 1], p[k + 2], p[k + 3]);
                    for i in 1..=CURVE_STEPS {
                        out.push(bezier(a, b, c, d, i as f64 / CURVE_STEPS as f64));
                    }
                }
                if self.closed && out.len() > 2 && dist(out[0], *out.last().unwrap()) <= JOIN {
                    out.pop();
                }
                out
            }
            Kind::Arc if p.len() == 3 => arc_points(p[0], p[1], p[2]),
            _ => p.clone(),
        }
    }

    /// A short label for the layer list.
    pub fn label(&self, n: usize) -> String {
        if self.name.trim().is_empty() { format!("{} {n}", self.kind.name()) } else { self.name.clone() }
    }
}

fn bezier(a: P, b: P, c: P, d: P, t: f64) -> P {
    let u = 1.0 - t;
    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    (w0 * a.0 + w1 * b.0 + w2 * c.0 + w3 * d.0, w0 * a.1 + w1 * b.1 + w2 * c.1 + w3 * d.1)
}

pub fn dist(a: P, b: P) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The circle through three points, or `None` when they are on one line.
fn circumcircle(a: P, b: P, c: P) -> Option<(P, f64)> {
    let d = 2.0 * (a.0 * (b.1 - c.1) + b.0 * (c.1 - a.1) + c.0 * (a.1 - b.1));
    if d.abs() < 1e-9 {
        return None;
    }
    let sq = |p: P| p.0 * p.0 + p.1 * p.1;
    let ux = (sq(a) * (b.1 - c.1) + sq(b) * (c.1 - a.1) + sq(c) * (a.1 - b.1)) / d;
    let uy = (sq(a) * (c.0 - b.0) + sq(b) * (a.0 - c.0) + sq(c) * (b.0 - a.0)) / d;
    Some(((ux, uy), dist((ux, uy), a)))
}

/// An arc from `a` through `m` to `c` (a whole circle when `c` is `a`; a straight line when the three are on one line).
pub fn arc_points(a: P, m: P, c: P) -> Vec<P> {
    if dist(a, c) <= JOIN {
        // A whole circle with `a` and `m` opposite.
        let ctr = ((a.0 + m.0) / 2.0, (a.1 + m.1) / 2.0);
        let r = dist(a, m) / 2.0;
        let a0 = (a.1 - ctr.1).atan2(a.0 - ctr.0);
        return (0..CIRCLE_STEPS)
            .map(|i| {
                let t = a0 + TAU * i as f64 / CIRCLE_STEPS as f64;
                (ctr.0 + r * t.cos(), ctr.1 + r * t.sin())
            })
            .collect();
    }
    let Some((o, r)) = circumcircle(a, m, c) else {
        return vec![a, c];
    };
    let ang = |p: P| (p.1 - o.1).atan2(p.0 - o.0);
    let (t0, tm, t1) = (ang(a), ang(m), ang(c));
    // Counter-clockwise from t0 to t1; if m is not on that way, go clockwise.
    let ccw = |x: f64| (x - t0).rem_euclid(TAU);
    let mut sweep = ccw(t1);
    if ccw(tm) > sweep {
        sweep -= TAU;
    }
    (0..=ARC_STEPS)
        .map(|i| {
            let t = t0 + sweep * i as f64 / ARC_STEPS as f64;
            (o.0 + r * t.cos(), o.1 + r * t.sin())
        })
        .collect()
}

/// Mirror modes for new strokes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mirror {
    #[default]
    Off,
    /// Left ↔ right.
    Horizontal,
    /// Top ↔ bottom.
    Vertical,
    /// Into all four corners.
    Both,
}

impl Mirror {
    pub const ALL: [Mirror; 4] = [Mirror::Off, Mirror::Horizontal, Mirror::Vertical, Mirror::Both];
    pub fn name(self) -> &'static str {
        match self {
            Mirror::Off => "Off",
            Mirror::Horizontal => "Horizontal",
            Mirror::Vertical => "Vertical",
            Mirror::Both => "Both",
        }
    }

    fn ways(self) -> &'static [Mirror] {
        match self {
            Self::Off => &[],
            Self::Horizontal => &[Self::Horizontal],
            Self::Vertical => &[Self::Vertical],
            Self::Both => &[Self::Horizontal, Self::Vertical, Self::Both],
        }
    }

    fn reflect(self, (x, y): P, (cx, cy): P) -> P {
        (
            if matches!(self, Self::Horizontal | Self::Both) { 2.0 * cx - x } else { x },
            if matches!(self, Self::Vertical | Self::Both) { 2.0 * cy - y } else { y },
        )
    }

    fn way_tag(self) -> &'static str {
        match self {
            Self::Off => "",
            Self::Horizontal => "h",
            Self::Vertical => "v",
            Self::Both => "hv",
        }
    }

    fn from_way(tag: &str) -> Option<Self> {
        match tag {
            "" => Some(Self::Off),
            "h" => Some(Self::Horizontal),
            "v" => Some(Self::Vertical),
            "hv" => Some(Self::Both),
            _ => None,
        }
    }

    /// The maps a new stroke is copied with (not the identity).
    pub fn maps(self) -> Vec<fn(P) -> P> {
        let h: fn(P) -> P = |p| (BOARD - p.0, p.1);
        let v: fn(P) -> P = |p| (p.0, BOARD - p.1);
        let hv: fn(P) -> P = |p| (BOARD - p.0, BOARD - p.1);
        match self {
            Mirror::Off => vec![],
            Mirror::Horizontal => vec![h],
            Mirror::Vertical => vec![v],
            Mirror::Both => vec![h, v, hv],
        }
    }
}

/// Mirror metadata travels with a stroke as layer data. A stroke with no
/// individual way may be its own reflection (as in a joined drawing).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MirrorLink {
    pub id: i64,
    mode: Mirror,
    at: P,
    way: Option<Mirror>,
}

impl MirrorLink {
    pub(crate) fn from_spiderweb(value: &crate::json::Value) -> Option<Self> {
        use crate::json::Value;
        let id = value.get("id")?.as_f64()?;
        if id.abs() > (1u64 << 53) as f64 || id.fract() != 0.0 {
            return None;
        }
        let mode = match value.get("ways")?.as_str()? {
            "h" => Mirror::Horizontal,
            "v" => Mirror::Vertical,
            "both" => Mirror::Both,
            _ => return None,
        };
        let [x, y, ..] = value.get("at")?.as_arr()? else {
            return None;
        };
        let (x, y) = (x.as_f64()?, y.as_f64()?);
        if !(x.abs() < 1e6 && y.abs() < 1e6) {
            return None;
        }
        Some(Self {
            id: id as i64,
            mode,
            at: (100.0 + x * 800.0, 100.0 + y * 800.0),
            way: value.get("way").and_then(Value::as_str).and_then(Mirror::from_way),
        })
    }

    pub(crate) fn spiderweb_value(self) -> crate::json::Value {
        use crate::json::Value;
        let mut value = Value::obj();
        value.set("id", Value::Num(self.id as f64));
        let ways = if self.mode == Mirror::Both { "both" } else { self.mode.way_tag() };
        value.set("ways", Value::Str(ways.into()));
        value.set(
            "at",
            Value::Arr(
                [(self.at.0 - 100.0) / 800.0, (self.at.1 - 100.0) / 800.0].into_iter().map(Value::Num).collect(),
            ),
        );
        if let Some(way) = self.way {
            value.set("way", Value::Str(way.way_tag().into()));
        }
        value
    }
}

/// A spot identifies a region through geometry edits. Color 0 leaves it empty.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AreaMark {
    pub at: P,
    pub color: u8,
}

/// A drawing: strokes, the last on top, and its marked fill areas.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Drawing {
    pub strokes: Vec<Stroke>,
    pub areas: Vec<AreaMark>,
}

impl Drawing {
    pub fn has_fill_details(&self) -> bool {
        !self.areas.is_empty() || self.strokes.iter().any(|s| s.role != StrokeRole::default() || s.outline_color != 0)
    }

    /// Prepares new strokes before the Drawer takes its local Undo snapshot. Reflection-identical paths are written
    /// once and can still be linked to another orientation that has a distinct position.
    pub fn mirrored_strokes(&self, mut stroke: Stroke, mode: Mirror) -> Result<Vec<Stroke>, String> {
        stroke.mirror = None;
        let at = (BOARD / 2.0, BOARD / 2.0);
        let mut copies = vec![stroke];
        let mut ways = vec![Mirror::Off];
        for &way in mode.ways() {
            let mut reflected = copies[0].clone();
            for point in &mut reflected.pts {
                *point = way.reflect(*point, at);
            }
            if !copies.iter().any(|s| same_mirror_geometry(s, &reflected)) {
                copies.push(reflected);
                ways.push(way);
            }
        }
        if mode != Mirror::Off {
            let occupied: std::collections::BTreeSet<_> =
                self.strokes.iter().filter_map(|s| s.mirror.map(|link| link.id)).collect();
            let id = (0..).find(|id| !occupied.contains(id)).expect("bounded stroke count");
            let distinct = copies.len() > 1;
            for (s, way) in copies.iter_mut().zip(ways) {
                s.mirror = Some(MirrorLink { id, mode, at, way: distinct.then_some(way) });
            }
        }
        let points = self.strokes.iter().chain(&copies).map(|s| s.pts.len()).sum::<usize>();
        if self.strokes.len() + copies.len() > MAX_STROKES || points > MAX_POINTS {
            return Err("The drawing has as many strokes or points as it can hold.".into());
        }
        Ok(copies)
    }

    /// Moves a control point and the corresponding point on unlocked linked
    /// strokes. Each link retains its own axes from when it was created.
    pub fn move_point(&mut self, index: usize, point: usize, to: P, mirror_on: bool) {
        let Some(stroke) = self.strokes.get_mut(index).filter(|s| !s.locked) else {
            return;
        };
        let Some(control) = stroke.pts.get_mut(point) else {
            return;
        };
        let previous = *control;
        *control = to;
        if !mirror_on {
            return;
        }
        let Some(link) = stroke.mirror else { return };
        let kind = stroke.kind;
        let from_way = link.way.unwrap_or_default();
        let pin = |value: f64, before: f64, axis: f64, active: bool| {
            if active && (before - axis).abs() <= JOIN { axis } else { value }
        };
        let can_h = matches!(link.mode, Mirror::Horizontal | Mirror::Both);
        let can_v = matches!(link.mode, Mirror::Vertical | Mirror::Both);
        let to = (pin(to.0, previous.0, link.at.0, can_h), pin(to.1, previous.1, link.at.1, can_v));
        *control = to;
        if link.way.is_none() {
            if matches!(kind, Kind::Circle | Kind::Square) && stroke.pts.len() == 2 {
                let other = &mut stroke.pts[1 - point];
                if can_h && (other.0 - (2.0 * link.at.0 - previous.0)).abs() <= JOIN {
                    other.0 = 2.0 * link.at.0 - to.0;
                }
                if can_v && (other.1 - (2.0 * link.at.1 - previous.1)).abs() <= JOIN {
                    other.1 = 2.0 * link.at.1 - to.1;
                }
                return;
            }
            for &way in link.mode.ways() {
                let before = way.reflect(previous, link.at);
                if let Some((_, control)) =
                    stroke.pts.iter_mut().enumerate().find(|(i, p)| *i != point && dist(**p, before) <= JOIN)
                {
                    *control = way.reflect(to, link.at);
                }
            }
            return;
        }
        for (i, other) in self.strokes.iter_mut().enumerate() {
            if i == index || other.locked || other.kind != kind {
                continue;
            }
            let Some(way) = other.mirror.filter(|m| m.id == link.id).and_then(|m| m.way) else {
                continue;
            };
            let reflected = |p| way.reflect(from_way.reflect(p, link.at), link.at);
            let expected = reflected(previous);
            // A file may store a reversed path. Find the corresponding old
            // point before writing it to keep that path order.
            let target = other
                .pts
                .get(point)
                .filter(|&&p| dist(p, expected) <= JOIN)
                .map(|_| point)
                .or_else(|| other.pts.iter().position(|&p| dist(p, expected) <= JOIN));
            if let Some(point) = target {
                other.pts[point] = reflected(to);
            } else if matches!(kind, Kind::Square | Kind::Circle) && other.pts.len() == 2 {
                // An ellipse's saved box is normalized and can swap just
                // one axis of its diagonal when reflected.
                for p in &mut other.pts {
                    let dest = reflected(to);
                    if (p.0 - expected.0).abs() <= JOIN {
                        p.0 = dest.0;
                    }
                    if (p.1 - expected.1).abs() <= JOIN {
                        p.1 = dest.1;
                    }
                }
            }
        }
    }
}

fn same_mirror_geometry(a: &Stroke, b: &Stroke) -> bool {
    if matches!(a.kind, Kind::Circle | Kind::Square) && a.pts.len() == 2 {
        let corners = |s: &Stroke| {
            let (a, b) = (s.pts[0], s.pts[1]);
            (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1))
        };
        return corners(a) == corners(b);
    }
    a.pts == b.pts || a.pts.iter().eq(b.pts.iter().rev())
}

/// Find the painted regions in board coordinates. Use Spiderweb's Drawer
/// frame so open ends land with the same board-relative tolerance.
pub fn board_area_map(d: &Drawing) -> Option<crate::spiderweb::areas::AreaMap> {
    board_area_map_of(d.strokes.iter())
}

fn board_area_map_of<'a>(strokes: impl Iterator<Item = &'a Stroke>) -> Option<crate::spiderweb::areas::AreaMap> {
    use crate::json::Value;
    let strokes = spiderweb_strokes_at(strokes, |(x, y)| (x / BOARD, y / BOARD), false);
    if strokes.is_empty() {
        return None;
    }
    let p = |x, y| Value::Arr(vec![Value::Num(x), Value::Num(y)]);
    let mut shape = Value::obj();
    shape.set("kind", Value::Str("custom".into()));
    shape.set("fill", Value::Str("fill".into()));
    shape.set("strokes", Value::Arr(strokes));
    shape.set("pts", Value::Arr(vec![p(0.0, 0.0), p(156.25, 0.0), p(0.0, 10_000.0)]));
    crate::spiderweb::custom::Custom::new(&shape, 960).into_shape_areas()
}

/// The enclosed area at a board point, if any.
pub fn board_area_at(map: &crate::spiderweb::areas::AreaMap, at: P) -> Option<i32> {
    if !(0.0..=BOARD).contains(&at.0) || !(0.0..=BOARD).contains(&at.1) {
        return None;
    }
    let area = map.at(at.0 / BOARD, at.1 / BOARD);
    (area >= 0 && area != map.outside()).then_some(area)
}

/// Marks that travel with strokes during a move, flip, turn or deformation.
/// Compute from the original drawing once, then reuse during the gesture.
#[derive(Default)]
pub struct AreaCarry(Vec<usize>);

impl AreaCarry {
    pub fn all(d: &Drawing) -> Self {
        Self((0..d.areas.len()).collect())
    }

    pub fn for_strokes(d: &Drawing, selected: &[usize]) -> Self {
        if d.areas.is_empty() || selected.is_empty() {
            return Self::default();
        }
        let mut picked = vec![false; d.strokes.len()];
        for &i in selected {
            if let Some(flag) = picked.get_mut(i) {
                *flag = true;
            }
        }
        let mut moving = Vec::new();
        let mut fixed = Vec::new();
        for (stroke, picked) in d.strokes.iter().zip(picked).filter(|(stroke, _)| stroke.visible) {
            if picked {
                moving.push(stroke);
            } else {
                fixed.push(stroke);
            }
        }
        if moving.is_empty() {
            return Self::default();
        }
        if fixed.is_empty() {
            return Self::all(d);
        }

        // Pinned custom.py carried_spots: an area goes with the strokes that
        // enclose its mark more tightly. A mark outside either map has infinite area.
        let sizes = |part: Vec<&Stroke>| {
            let map = board_area_map_of(part.into_iter());
            let region_sizes = map.as_ref().map(|map| map.region_sizes()).unwrap_or_default();
            d.areas
                .iter()
                .map(|mark| {
                    map.as_ref()
                        .and_then(|map| board_area_at(map, mark.at))
                        .map_or(f64::INFINITY, |area| region_sizes[area as usize])
                })
                .collect::<Vec<_>>()
        };
        let ours = sizes(moving);
        let theirs = sizes(fixed);
        Self(
            ours.iter()
                .zip(&theirs)
                .enumerate()
                .filter_map(|(i, (ours, theirs))| (ours < theirs).then_some(i))
                .collect(),
        )
    }

    fn apply(&self, d: &mut Drawing, map: &dyn Fn(P) -> P) {
        for &i in &self.0 {
            if let Some(mark) = d.areas.get_mut(i) {
                mark.at = map(mark.at);
            }
        }
    }
}

/// A whole-stroke drag from one immutable drawing. Each bucket shares a
/// reflection of the pointer delta and one set of carried area marks.
pub struct StrokeMove {
    buckets: Vec<(Mirror, Vec<usize>, AreaCarry)>,
    shift_axes: Vec<usize>,
}

impl StrokeMove {
    pub fn new(d: &Drawing, picked: &[usize], mirror_on: bool) -> Self {
        let selected: std::collections::BTreeSet<_> =
            picked.iter().copied().filter(|&i| d.strokes.get(i).is_some_and(|s| !s.locked)).collect();
        let mut buckets = [const { Vec::new() }; 4];
        let mut shift_axes = Vec::new();
        let mut links = std::collections::BTreeMap::<i64, Vec<usize>>::new();
        let mut leaders = std::collections::BTreeMap::new();
        if mirror_on {
            for (i, s) in d.strokes.iter().enumerate() {
                if let Some(link) = s.mirror {
                    links.entry(link.id).or_default().push(i);
                }
            }
            for &i in picked.iter().filter(|i| selected.contains(i)) {
                if let Some(link) = d.strokes[i].mirror {
                    leaders.entry(link.id).or_insert(i);
                }
            }
        }
        for &i in &selected {
            if !mirror_on || d.strokes[i].mirror.is_none() {
                buckets[0].push(i);
            }
        }
        let axes = |way| match way {
            Mirror::Off => 0,
            Mirror::Horizontal => 1,
            Mirror::Vertical => 2,
            Mirror::Both => 3,
        };
        for (id, members) in links {
            let Some(&leader) = leaders.get(&id) else {
                continue;
            };
            if members.iter().all(|i| selected.contains(i)) {
                buckets[0].extend(members.iter().copied());
                shift_axes.extend(members);
                continue;
            }
            let lead_way = d.strokes[leader].mirror.and_then(|link| link.way);
            for i in members {
                if d.strokes[i].locked {
                    continue;
                }
                let way = d.strokes[i].mirror.and_then(|link| link.way);
                if let (Some(lead), Some(copy)) = (lead_way, way) {
                    buckets[axes(lead) ^ axes(copy)].push(i);
                } else if selected.contains(&i) {
                    buckets[0].push(i);
                }
            }
        }
        let mut claimed = vec![false; d.areas.len()];
        let buckets = Mirror::ALL
            .into_iter()
            .zip(buckets)
            .filter(|(_, group)| !group.is_empty())
            .map(|(direction, group)| {
                let mut carry = AreaCarry::for_strokes(d, &group);
                carry.0.retain(|&i| !std::mem::replace(&mut claimed[i], true));
                (direction, group, carry)
            })
            .collect();
        Self { buckets, shift_axes }
    }

    pub fn apply(&self, d: &mut Drawing, (dx, dy): P) {
        for (direction, group, carry) in &self.buckets {
            let (x, y) = direction.reflect((dx, dy), (0.0, 0.0));
            map_strokes(d, group, carry, &|(u, v)| (u + x, v + y), true);
        }
        for &i in &self.shift_axes {
            if let Some(link) = &mut d.strokes[i].mirror {
                link.at.0 += dx;
                link.at.1 += dy;
            }
        }
    }
}

/// Paint the regions crossed by a gesture. An absent color restores the
/// default, whereas zero leaves the region empty. Preserve marks elsewhere.
pub fn paint_board_areas(
    map: &crate::spiderweb::areas::AreaMap, marks: &[AreaMark], spots: impl IntoIterator<Item = P>, color: Option<u8>,
) -> Result<Option<Vec<AreaMark>>, String> {
    use std::collections::BTreeMap;
    if color.is_some_and(|c| c > 15) {
        return Err("An area color must be between 0 and 15.".into());
    }
    let current: BTreeMap<_, _> =
        marks.iter().filter_map(|mark| Some((board_area_at(map, mark.at)?, mark.color))).collect();
    let mut changed = BTreeMap::new();
    for at in spots {
        if let Some(area) = board_area_at(map, at)
            && current.get(&area).copied() != color
        {
            changed.insert(area, at);
        }
    }
    if changed.is_empty() {
        return Ok(None);
    }
    let mut result: Vec<AreaMark> = marks
        .iter()
        .copied()
        .filter(|mark| board_area_at(map, mark.at).is_none_or(|area| !changed.contains_key(&area)))
        .collect();
    if let Some(color) = color {
        result.extend(changed.into_values().map(|at| AreaMark { at, color }));
    }
    if result.len() > MAX_AREA_MARKS {
        return Err("The drawing has as many area marks as it can hold.".into());
    }
    Ok(Some(result))
}

/// Snap `p` like Spiderweb's drawer: to the nearest point of a visible stroke within `reach`; else to where two of
/// their lines cross; else to where a line crosses a grid line; else onto a line (the nearest spot on it); away from
/// lines, to the grid (`grid` squares across; 0: none).
pub fn snap(d: &Drawing, p: P, grid: u32, reach: f64, skip: Option<usize>) -> P {
    snap_kind(d, p, grid, reach, skip).0
}

/// What [`snap`] stuck to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stuck {
    Point,
    Crossing,
    GridOnLine,
    Line,
    Grid,
    Free,
}

pub fn snap_kind(d: &Drawing, p: P, grid: u32, reach: f64, skip: Option<usize>) -> (P, Stuck) {
    let nearest = |cands: &mut dyn Iterator<Item = P>| -> Option<P> {
        let mut best: Option<(f64, P)> = None;
        for q in cands {
            let e = dist(p, q);
            if e <= reach && best.is_none_or(|(b, _)| e < b) {
                best = Some((e, q));
            }
        }
        best.map(|b| b.1)
    };
    let mut pts = Vec::new();
    let mut near: Vec<(P, P)> = Vec::new();
    for (i, s) in d.strokes.iter().enumerate() {
        if !s.visible || Some(i) == skip {
            continue;
        }
        let f = s.flatten();
        match s.kind {
            Kind::Square | Kind::Circle | Kind::Arc => pts.extend(f.iter().copied()),
            _ => pts.extend(s.pts.iter().copied()),
        }
        // The segments within reach (crossings and lines are looked for among these only).
        for seg in segments(&f, s.is_closed()) {
            if seg_dist(p, seg.0, seg.1) <= reach {
                near.push(seg);
            }
        }
    }
    if let Some(q) = nearest(&mut pts.into_iter()) {
        return (q, Stuck::Point);
    }
    let mut crosses = Vec::new();
    for a in 0..near.len() {
        for b in a + 1..near.len() {
            if let Some((t, _)) = cross_at(near[a].0, near[a].1, near[b].0, near[b].1) {
                crosses.push(lerp(near[a].0, near[a].1, t));
            }
        }
    }
    if let Some(q) = nearest(&mut crosses.into_iter()) {
        return (q, Stuck::Crossing);
    }
    if grid > 0 {
        let step = BOARD / f64::from(grid);
        let mut on_grid = Vec::new();
        for &(a, b) in &near {
            for k in 0..=grid {
                let g = step * f64::from(k);
                for (c, e) in [((g, 0.0), (g, BOARD)), ((0.0, g), (BOARD, g))] {
                    if let Some((t, _)) = cross_at(a, b, c, e) {
                        on_grid.push(lerp(a, b, t));
                    }
                }
            }
        }
        if let Some(q) = nearest(&mut on_grid.into_iter()) {
            return (q, Stuck::GridOnLine);
        }
    }
    let on_line = near.iter().map(|&(a, b)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l2 = dx * dx + dy * dy;
        let t = if l2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0) };
        lerp(a, b, t)
    });
    if let Some(q) = nearest(&mut on_line.collect::<Vec<_>>().into_iter()) {
        return (q, Stuck::Line);
    }
    if grid == 0 {
        return (clamp(p), Stuck::Free);
    }
    let step = BOARD / f64::from(grid);
    (clamp(((p.0 / step).round() * step, (p.1 / step).round() * step)), Stuck::Grid)
}

pub fn clamp(p: P) -> P {
    (p.0.clamp(0.0, BOARD), p.1.clamp(0.0, BOARD))
}

/// Distance from `p` to segment `a`–`b`.
pub fn seg_dist(p: P, a: P, b: P) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = dx * dx + dy * dy;
    if l2 == 0.0 {
        return dist(p, a);
    }
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0);
    dist(p, (a.0 + t * dx, a.1 + t * dy))
}

fn segments(pts: &[P], closed: bool) -> Vec<(P, P)> {
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    let m = if closed { n } else { n - 1 };
    (0..m).map(|i| (pts[i], pts[(i + 1) % n])).collect()
}

/// The topmost visible, unlocked stroke within `reach` of `p`.
pub fn hit(d: &Drawing, p: P, reach: f64) -> Option<usize> {
    (0..d.strokes.len()).rev().find(|&i| {
        let s = &d.strokes[i];
        s.visible && !s.locked && segments(&s.flatten(), s.is_closed()).iter().any(|&(a, b)| seg_dist(p, a, b) <= reach)
    })
}

/// Visible, unlocked strokes touching the box `a`–`b`.
pub fn in_box(d: &Drawing, a: P, b: P) -> Vec<usize> {
    let (x0, x1, y0, y1) = (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
    let inside = |p: P| p.0 >= x0 && p.0 <= x1 && p.1 >= y0 && p.1 <= y1;
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    (0..d.strokes.len())
        .filter(|&i| {
            let s = &d.strokes[i];
            if !s.visible || s.locked {
                return false;
            }
            let f = s.flatten();
            f.iter().any(|&p| inside(p))
                || segments(&f, s.is_closed())
                    .iter()
                    .any(|&(p, q)| (0..4).any(|k| cross_at(p, q, corners[k], corners[(k + 1) % 4]).is_some()))
        })
        .collect()
}

/// Where segments `a`–`b` and `c`–`d` cross: (t along a–b, u along c–d).
pub fn cross_at(a: P, b: P, c: P, d: P) -> Option<(f64, f64)> {
    let r = (b.0 - a.0, b.1 - a.1);
    let s = (d.0 - c.0, d.1 - c.1);
    let den = r.0 * s.1 - r.1 * s.0;
    if den.abs() < 1e-12 {
        return None;
    }
    let q = (c.0 - a.0, c.1 - a.1);
    let t = (q.0 * s.1 - q.1 * s.0) / den;
    let u = (q.0 * r.1 - q.1 * r.0) / den;
    ((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some((t, u))
}

pub fn lerp(a: P, b: P, t: f64) -> P {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// Points where the polyline (closed or not) crosses the cut line: (segment
/// index, the point), in order along the polyline.
fn crossings(pts: &[P], closed: bool, cut: &[(P, P)]) -> Vec<(usize, f64, P)> {
    let mut out = Vec::new();
    for (i, (a, b)) in segments(pts, closed).into_iter().enumerate() {
        for &(c, d) in cut {
            if let Some((t, _)) = cross_at(a, b, c, d) {
                out.push((i, t, lerp(a, b, t)));
            }
        }
    }
    out.sort_by(|x, y| (x.0, x.1).partial_cmp(&(y.0, y.1)).unwrap());
    out.dedup_by(|x, y| dist(x.2, y.2) <= 1e-9);
    out
}

/// A polyline cut at its crossings with `cut` (a polyline of segments) into open pieces. A closed stroke is cut only
/// where the cut goes in and out of it (two or more crossings): its pieces are the outline between them. `None` when
/// nothing is cut.
pub fn cut_polyline(pts: &[P], closed: bool, cut: &[(P, P)]) -> Option<Vec<(Vec<P>, bool)>> {
    let xs = crossings(pts, closed, cut);
    let n = pts.len();
    if n < 2 || xs.is_empty() || (closed && xs.len() < 2) {
        return None;
    }
    let length = |p: &[P]| p.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>();
    let mut pieces: Vec<Vec<P>> = Vec::new();
    if !closed {
        let mut cur = vec![pts[0]];
        let mut k = 0;
        for i in 0..n - 1 {
            while k < xs.len() && xs[k].0 == i {
                let x = xs[k].2;
                cur.push(x);
                pieces.push(std::mem::replace(&mut cur, vec![x]));
                k += 1;
            }
            cur.push(pts[i + 1]);
        }
        pieces.push(cur);
    } else {
        let m = xs.len();
        for j in 0..m {
            let (i0, _, p0) = xs[j];
            let (i1, _, p1) = xs[(j + 1) % m];
            // Outline vertices between the two crossings, going round.
            let count = if j + 1 < m { i1 - i0 } else { i1 + n - i0 };
            let mut arc = vec![p0];
            arc.extend((1..=count).map(|k| pts[(i0 + k) % n]));
            arc.push(p1);
            pieces.push(arc);
        }
    }
    pieces.retain(|p| p.len() >= 2 && length(p) > 1e-9);
    for p in pieces.iter_mut() {
        p.dedup_by(|a, b| dist(*a, *b) <= 1e-9);
    }
    (pieces.len() > 1).then(|| pieces.into_iter().map(|p| (p, false)).collect())
}

/// Slice (the Slice tool): every visible, unlocked stroke the line crosses (only `only` when given) is cut there;
/// pieces become polylines. Returns how many strokes were cut.
pub fn slice(d: &mut Drawing, a: P, b: P, only: Option<&[usize]>) -> usize {
    cut_by(d, &[(a, b)], only)
}

fn cut_by(d: &mut Drawing, cut: &[(P, P)], only: Option<&[usize]>) -> usize {
    let mut out = Vec::with_capacity(d.strokes.len());
    let mut n = 0;
    for (i, s) in d.strokes.drain(..).enumerate() {
        let allowed = s.visible && !s.locked && only.is_none_or(|o| o.contains(&i));
        if allowed && let Some(pieces) = cut_polyline(&s.flatten(), s.is_closed(), cut) {
            n += 1;
            for (pts, closed) in pieces {
                let mut t = Stroke::new(Kind::Poly, pts, closed);
                t.role = s.role;
                t.outline_color = s.outline_color;
                t.name = s.name.clone();
                out.push(t);
            }
            continue;
        }
        out.push(s);
    }
    d.strokes = out;
    n
}

/// Is `p` inside the polygon (even–odd)?
pub fn inside(poly: &[P], p: P) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + n - 1) % n]);
        if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
            c = !c;
        }
    }
    c
}

/// Lasso: strokes the loop crosses are cut along it, and every stroke whose
/// points are all inside the loop afterwards is returned (picked).
pub fn lasso(d: &mut Drawing, ring: &[P], only: Option<&[usize]>) -> Vec<usize> {
    if ring.len() < 3 {
        return Vec::new();
    }
    let cut: Vec<(P, P)> = segments(ring, true);
    cut_by(d, &cut, only);
    (0..d.strokes.len())
        .filter(|&i| {
            let s = &d.strokes[i];
            s.visible && !s.locked && {
                let f = s.flatten();
                // A piece cut on the loop has its ends on it: test the middle
                // of its segments.
                segments(&f, s.is_closed()).iter().all(|&(a, b)| inside(ring, lerp(a, b, 0.5)))
            }
        })
        .collect()
}

/// Every point of the strokes `which` mapped by `f` (circles, squares and
/// arcs become polylines when the map is not a move or a flip).
pub fn map_strokes(d: &mut Drawing, which: &[usize], carried: &AreaCarry, f: &dyn Fn(P) -> P, rigid: bool) {
    for &i in which {
        let Some(s) = d.strokes.get_mut(i) else {
            continue;
        };
        if !rigid && matches!(s.kind, Kind::Square | Kind::Circle | Kind::Arc) {
            let closed = s.is_closed();
            s.pts = s.flatten();
            s.kind = Kind::Poly;
            s.closed = closed;
        }
        for p in s.pts.iter_mut() {
            *p = f(*p);
        }
    }
    carried.apply(d, f);
}

/// The bounding box of `which` (all visible strokes when empty).
pub fn bounds(d: &Drawing, which: &[usize]) -> Option<(P, P)> {
    let mut lo = (f64::INFINITY, f64::INFINITY);
    let mut hi = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    let all: Vec<usize> = if which.is_empty() {
        (0..d.strokes.len()).filter(|&i| d.strokes[i].visible).collect()
    } else {
        which.to_vec()
    };
    for i in all {
        for p in d.strokes[i].flatten() {
            lo = (lo.0.min(p.0), lo.1.min(p.1));
            hi = (hi.0.max(p.0), hi.1.max(p.1));
        }
    }
    lo.0.is_finite().then_some((lo, hi))
}

/// Deform (Spiderweb's Turn, Twist, Bulge, Ripple) about the centre of
/// `which` (everything visible when empty). `amount` −100 … 100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deform {
    /// Turn by `amount` × 1.8 degrees.
    Turn,
    /// Turn more the further out (the rim by `amount` × 1.8 degrees).
    Twist,
    /// Push out (+) or pull in (−) the middle.
    Bulge,
    /// Waves round the centre (`amount` = their depth, 6 waves).
    Ripple,
}

impl Deform {
    pub const ALL: [Deform; 4] = [Deform::Turn, Deform::Twist, Deform::Bulge, Deform::Ripple];
    pub fn name(self) -> &'static str {
        match self {
            Deform::Turn => "Turn",
            Deform::Twist => "Twist",
            Deform::Bulge => "Bulge",
            Deform::Ripple => "Ripple",
        }
    }
}

pub fn deform(d: &mut Drawing, which: &[usize], carried: &AreaCarry, how: Deform, amount: f64) {
    if amount == 0.0 {
        return;
    }
    let Some((lo, hi)) = bounds(d, which) else {
        return;
    };
    let c = ((lo.0 + hi.0) / 2.0, (lo.1 + hi.1) / 2.0);
    let rmax = (dist(lo, hi) / 2.0).max(1e-9);
    let a = amount.clamp(-100.0, 100.0) / 100.0;
    let f = move |p: P| -> P {
        let (dx, dy) = (p.0 - c.0, p.1 - c.1);
        let r = dx.hypot(dy);
        let t = dy.atan2(dx);
        let (r2, t2) = match how {
            Deform::Turn => (r, t + a * PI),
            Deform::Twist => (r, t + a * PI * r / rmax),
            Deform::Bulge => {
                let k = r / rmax;
                (r * (1.0 + a * (1.0 - k * k)), t)
            }
            Deform::Ripple => (r * (1.0 + 0.25 * a * (6.0 * t).sin()), t),
        };
        clamp((c.0 + r2 * t2.cos(), c.1 + r2 * t2.sin()))
    };
    let all: Vec<usize> = if which.is_empty() {
        (0..d.strokes.len()).filter(|&i| d.strokes[i].visible).collect()
    } else {
        which.to_vec()
    };
    for &i in &all {
        let Some(s) = d.strokes.get_mut(i) else {
            continue;
        };
        // Squares, circles and arcs bend as polylines; a curve bends through
        // its handles. Straight pieces get points every 10 ‰ so they bend
        // (a turn keeps them straight and needs none).
        if s.kind != Kind::Curve {
            let closed = s.is_closed();
            let mut pts = s.flatten();
            if how != Deform::Turn {
                pts = densify(&pts, closed, 10.0);
            }
            s.pts = pts;
            s.kind = if s.kind == Kind::Free { Kind::Free } else { Kind::Poly };
            s.closed = closed;
        }
        for p in s.pts.iter_mut() {
            *p = f(*p);
        }
    }
    carried.apply(d, &f);
}

/// Points every `step` along a polyline (its own points kept).
pub fn densify(pts: &[P], closed: bool, step: f64) -> Vec<P> {
    let mut out = Vec::with_capacity(pts.len());
    for (a, b) in segments(pts, closed) {
        out.push(a);
        let k = (dist(a, b) / step).floor() as usize;
        for i in 1..k.min(10_000) {
            out.push(lerp(a, b, i as f64 / k as f64));
        }
    }
    if !closed && let Some(&l) = pts.last() {
        out.push(l);
    }
    if out.is_empty() { pts.to_vec() } else { out }
}

/// Outlines of the drawing: visible strokes flattened; open strokes that
/// meet end to end are joined (a chain whose ends meet is closed).
pub fn outlines(d: &Drawing) -> Vec<(Vec<P>, bool)> {
    let mut closed = Vec::new();
    let mut open: Vec<Vec<P>> = Vec::new();
    for s in d.strokes.iter().filter(|s| s.visible) {
        let f = s.flatten();
        if f.len() < 2 {
            continue;
        }
        if s.is_closed() && f.len() >= 3 {
            closed.push(f);
        } else {
            open.push(f);
        }
    }
    // Join open pieces end to end (either direction).
    let mut out: Vec<(Vec<P>, bool)> = closed.into_iter().map(|c| (c, true)).collect();
    while let Some(mut chain) = open.pop() {
        loop {
            let (head, tail) = (chain[0], *chain.last().unwrap());
            let found = open.iter().position(|q| {
                let (a, b) = (q[0], *q.last().unwrap());
                dist(tail, a) <= JOIN || dist(tail, b) <= JOIN || dist(head, a) <= JOIN || dist(head, b) <= JOIN
            });
            let Some(k) = found else { break };
            let mut q = open.swap_remove(k);
            let (a, b) = (q[0], *q.last().unwrap());
            if dist(tail, a) <= JOIN {
                chain.extend(q.drain(1..));
            } else if dist(tail, b) <= JOIN {
                q.reverse();
                chain.extend(q.drain(1..));
            } else if dist(head, b) <= JOIN {
                q.pop();
                q.extend(chain);
                chain = q;
            } else {
                q.reverse();
                q.pop();
                q.extend(chain);
                chain = q;
            }
        }
        if chain.len() >= 4 && dist(chain[0], *chain.last().unwrap()) <= JOIN {
            chain.pop();
            out.push((chain, true));
        } else {
            out.push((chain, false));
        }
    }
    out
}

/// Simplify a polyline to at most `most` points keeping its shape (Ramer–Douglas–Peucker with a growing tolerance).
pub fn simplify(pts: &[P], closed: bool, most: usize) -> Vec<P> {
    if pts.len() <= most.max(3) {
        return pts.to_vec();
    }
    let mut eps = 0.25;
    loop {
        let mut keep = vec![false; pts.len()];
        keep[0] = true;
        *keep.last_mut().unwrap() = true;
        rdp(pts, 0, pts.len() - 1, eps, &mut keep);
        let out: Vec<P> = pts.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p).collect();
        if out.len() <= most || eps > BOARD {
            let min = if closed { 3 } else { 2 };
            return if out.len() >= min { out } else { pts[..min.min(pts.len())].to_vec() };
        }
        eps *= 1.5;
    }
}

fn rdp(p: &[P], a: usize, b: usize, eps: f64, keep: &mut [bool]) {
    if b <= a + 1 {
        return;
    }
    let (mut far, mut at) = (0.0, a);
    for i in a + 1..b {
        let e = seg_dist(p[i], p[a], p[b]);
        if e > far {
            far = e;
            at = i;
        }
    }
    if far > eps {
        keep[at] = true;
        rdp(p, a, at, eps, keep);
        rdp(p, at, b, eps, keep);
    }
}

/// The drawing as one library entry for the Custom Shape generator: `Name: x,y …` with the visible outlines stretched
/// to the shape's box (in per mille, y up), `~` before open ones; at most `most` points in all.
pub fn library_entry(d: &Drawing, name: &str, most: usize) -> Result<String, String> {
    let name = clean_name(name)?;
    let lines = outlines(d);
    if lines.is_empty() {
        return Err("The drawing is empty (or every stroke is hidden).".into());
    }
    let (mut lo, mut hi) = ((f64::INFINITY, f64::INFINITY), (f64::NEG_INFINITY, f64::NEG_INFINITY));
    for (pts, _) in &lines {
        for p in pts {
            lo = (lo.0.min(p.0), lo.1.min(p.1));
            hi = (hi.0.max(p.0), hi.1.max(p.1));
        }
    }
    let (w, h) = ((hi.0 - lo.0).max(1e-9), (hi.1 - lo.1).max(1e-9));
    let total: usize = lines.iter().map(|(p, _)| p.len()).sum();
    let mut out = format!("{name}:");
    let mut first = true;
    for (pts, closed) in &lines {
        // Each outline keeps a share of the point budget.
        let budget =
            ((most as f64 * pts.len() as f64 / total as f64).floor() as usize).max(if *closed { 3 } else { 2 });
        let pts = simplify(pts, *closed, budget);
        let mut q: Vec<(i64, i64)> = pts
            .iter()
            .map(|p| {
                (
                    (((p.0 - lo.0) / w) * 1000.0).round().clamp(0.0, 1000.0) as i64,
                    (((p.1 - lo.1) / h) * 1000.0).round().clamp(0.0, 1000.0) as i64,
                )
            })
            .collect();
        q.dedup();
        if *closed && q.len() > 1 && q.first() == q.last() {
            q.pop();
        }
        if q.len() < if *closed { 3 } else { 2 } {
            continue;
        }
        out.push_str(if first { " " } else { " | " });
        first = false;
        if !closed {
            out.push('~');
        }
        let body: Vec<String> = q.iter().map(|(x, y)| format!("{x},{y}")).collect();
        out.push_str(&body.join(" "));
    }
    if first {
        return Err("The drawing is too small to make a shape.".into());
    }
    Ok(out)
}

/// A shape name as the library keeps it: one line, no `:` `;` `|`, at most 64 characters, not empty.
pub fn clean_name(name: &str) -> Result<String, String> {
    let n: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, ':' | ';' | '|'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let n: String = n.chars().take(64).collect();
    if n.is_empty() { Err("Type a name for the shape.".into()) } else { Ok(n) }
}

/// A file name for a shape name: characters Windows refuses (and control characters) become `_`; no dots or spaces at
/// the end; reserved device names get a `_` in front.
pub fn file_stem(name: &str) -> String {
    let mut s: String =
        name.chars()
            .map(|c| {
                if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    let upper = s.to_ascii_uppercase();
    let base = upper.split('.').next().unwrap_or("");
    let reserved = matches!(base, "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.insert(0, '_');
    }
    if s.is_empty() { "_".into() } else { s }
}

/// The plain drawing header. Versions 3 and 4 add fill and layer details.
pub const HEADER: &str = "PlumSpirit drawing 2";
const HEADER_1: &str = "PlumSpirit drawing 1";
pub const HEADER_3: &str = "PlumSpirit drawing 3";
pub const HEADER_4: &str = "PlumSpirit drawing 4";
pub const HEADER_5: &str = "PlumSpirit drawing 5";

/// A drawing as text: the header, `name <shape name>`, then per stroke a line `<kind> <closed> <visible> <locked>
/// <smooth> <name>` and a line of points. Version 4 may follow a stroke's points with its group name.
pub fn write(d: &Drawing, name: &str) -> String {
    let groups = d.strokes.iter().any(|s| !s.group.is_empty());
    let mirrors = d.strokes.iter().any(|s| s.mirror.is_some());
    let details = mirrors || groups || d.has_fill_details();
    let header = if mirrors {
        HEADER_5
    } else if groups {
        HEADER_4
    } else if details {
        HEADER_3
    } else {
        HEADER
    };
    let mut out = format!("{header}\nname {}\n", one_line(name));
    for a in &d.areas {
        out.push_str(&format!("area {} {} {}\n", num(a.at.0), num(a.at.1), a.color));
    }
    for s in &d.strokes {
        out.push_str(&format!(
            "{} {} {} {} {} ",
            s.kind.tag(),
            u8::from(s.closed),
            u8::from(s.visible),
            u8::from(s.locked),
            s.smooth,
        ));
        if details {
            out.push_str(&format!("{} {} ", s.role.tag(), s.outline_color));
        }
        out.push_str(&one_line(&s.name));
        out.push('\n');
        let pts: Vec<String> = s.pts.iter().map(|p| format!("{},{}", num(p.0), num(p.1))).collect();
        out.push_str(&pts.join(" "));
        out.push('\n');
        if !s.group.is_empty() {
            out.push_str(&format!("group {}\n", one_line(&s.group)));
        }
        if let Some(link) = s.mirror {
            out.push_str(&format!("mirror {}\n", link.spiderweb_value().to_text()));
        }
    }
    out
}

fn one_line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string()
}

fn num(x: f64) -> String {
    let r = (x * 1000.0).round() / 1000.0;
    let s = format!("{r}");
    if s == "-0" { "0".into() } else { s }
}

/// v1.4 (parity S13, opening Spiderweb files directly): a Spiderweb 1.8.3 drawer shape file (`window/drawer_library.py`
/// `shape_file`: a JSON object starting with "name" or "strokes", strokes in the 0 … 1 box, keys up) as a drawing on
/// the board (inset like a library line). `None`: not a shape file (a project or anything else); `Some(Err)`: a shape
/// file whose drawing cannot be read. The last value counts invalid or over-limit area marks.
pub fn from_spiderweb_shape(text: &str) -> Option<Result<(String, Drawing, usize), String>> {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    let body = t.strip_prefix('{')?.trim_start();
    if !(body.starts_with("\"name\"") || body.starts_with("\"strokes\"")) {
        return None;
    }
    let v = crate::json::parse(t).ok()?;
    if ["shapes", "version", "app_version"].iter().any(|k| v.has(k)) {
        return None;
    }
    let strokes = v.get("strokes")?.as_arr()?;
    let name = v
        .get("name")
        .and_then(crate::json::Value::as_str)
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Spiderweb shape".into());
    let to = |p: &crate::json::Value| -> Option<P> {
        let a = p.as_arr()?;
        let (u, v) = (a.first()?.as_f64()?, a.get(1)?.as_f64()?);
        (u.is_finite() && v.is_finite()).then(|| (100.0 + u * 800.0, 100.0 + v * 800.0))
    };
    let mut out = Vec::new();
    for st in strokes {
        let mut add = |mut stroke: Stroke| {
            stroke.role =
                st.get("role").and_then(crate::json::Value::as_str).and_then(StrokeRole::from_tag).unwrap_or_default();
            stroke.outline_color = st
                .get("colour")
                .and_then(crate::spiderweb::custom::py_int)
                .and_then(|n| u8::try_from(n).ok())
                .filter(|c| *c <= 15)
                .unwrap_or(0);
            if let Some(layer) = st.get("layer").and_then(crate::spiderweb::custom::clean_drawer_layer) {
                use crate::json::Value;
                stroke.name = layer.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
                stroke.group = layer.get("group").and_then(Value::as_str).unwrap_or("").to_owned();
                stroke.visible = !layer.has("hidden");
                stroke.locked = layer.has("lock");
                stroke.mirror = layer.get("mirror").and_then(MirrorLink::from_spiderweb);
            }
            out.push(stroke);
        };
        let kind = st.get("kind").and_then(crate::json::Value::as_str).unwrap_or("poly");
        if kind == "ellipse" {
            let Some(b) = st.get("box").and_then(crate::json::Value::as_arr) else {
                continue;
            };
            let n: Vec<f64> = b.iter().filter_map(crate::json::Value::as_f64).collect();
            if n.len() == 4 && n.iter().all(|x| x.is_finite()) {
                add(Stroke::new(
                    Kind::Circle,
                    vec![(100.0 + n[0] * 800.0, 100.0 + n[1] * 800.0), (100.0 + n[2] * 800.0, 100.0 + n[3] * 800.0)],
                    true,
                ));
            }
            continue;
        }
        let Some(pts) = st
            .get("pts")
            .and_then(crate::json::Value::as_arr)
            .and_then(|a| a.iter().map(to).collect::<Option<Vec<P>>>())
        else {
            continue;
        };
        let closed = pts.len() > 2 && dist(pts[0], pts[pts.len() - 1]) <= 1e-6;
        match kind {
            "curve" if pts.len() >= 4 => {
                let n = pts.len() - (pts.len() - 1) % 3;
                add(Stroke::new(Kind::Curve, pts[..n].to_vec(), closed));
            }
            "arc" if pts.len() == 3 => add(Stroke::new(Kind::Arc, pts, false)),
            "curve" | "arc" => {}
            _ if pts.len() >= 2 => {
                let mut pts = pts;
                if closed {
                    pts.pop();
                }
                let free = st.get("free").is_some_and(crate::json::Value::truthy);
                let k = if free {
                    Kind::Free
                } else if pts.len() == 2 && !closed {
                    Kind::Line
                } else {
                    Kind::Poly
                };
                add(Stroke::new(k, pts, closed));
            }
            _ => {}
        }
    }
    if out.is_empty() {
        return Some(Err(format!("“{name}” is a Spiderweb shape file, but its drawing cannot be read.")));
    }
    if out.len() > MAX_STROKES || out.iter().map(|s| s.pts.len()).sum::<usize>() > MAX_POINTS {
        return Some(Err("The drawing is too large.".into()));
    }
    let supplied = v.get("areas").and_then(crate::json::Value::as_arr).map_or(0, <[crate::json::Value]>::len);
    let areas = crate::spiderweb::areas::clean_areas(v.get("areas"))
        .into_iter()
        .filter_map(|(u, v, color)| {
            let at = (100.0 + u * 800.0, 100.0 + v * 800.0);
            (at.0.is_finite() && at.1.is_finite()).then_some(AreaMark { at, color: color as u8 })
        })
        .take(MAX_AREA_MARKS)
        .collect::<Vec<_>>();
    let omitted = supplied.saturating_sub(areas.len());
    Some(Ok((name, Drawing { strokes: out, areas }, omitted)))
}

/// v1.4 (parity S43, Spiderweb `files/share.py` `drawing_line`): the Drawing strokes to use as geometry, in the 0 … 1
/// box. Hidden layers are omitted, and editor-only layer properties stay in the drawing.
pub fn to_spiderweb_strokes(d: &Drawing) -> Vec<crate::json::Value> {
    spiderweb_strokes_at(d.strokes.iter(), |p| ((p.0 - 100.0) / 800.0, (p.1 - 100.0) / 800.0), false)
}

fn spiderweb_strokes_at<'a>(
    strokes: impl Iterator<Item = &'a Stroke>, normalize: impl Fn(P) -> P, with_layers: bool,
) -> Vec<crate::json::Value> {
    use crate::json::Value;
    let u = |p: P| -> Value {
        let (x, y) = normalize(p);
        Value::Arr(vec![Value::Num((x * 1e6).round() / 1e6), Value::Num((y * 1e6).round() / 1e6)])
    };
    let mut out = Vec::new();
    for s in strokes.filter(|s| with_layers || s.visible) {
        let mut o = Value::obj();
        match s.kind {
            Kind::Circle if s.pts.len() >= 2 => {
                let (a, b) = (normalize(s.pts[0]), normalize(s.pts[1]));
                o.set("kind", Value::Str("ellipse".into()));
                let bx = [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)];
                o.set("box", Value::Arr(bx.iter().map(|v| Value::Num((v * 1e6).round() / 1e6)).collect()));
            }
            Kind::Curve if s.pts.len() >= 4 => {
                o.set("kind", Value::Str("curve".into()));
                o.set("pts", Value::Arr(s.pts.iter().map(|p| u(*p)).collect()));
            }
            Kind::Arc if s.pts.len() == 3 => {
                o.set("kind", Value::Str("arc".into()));
                o.set("pts", Value::Arr(s.pts.iter().map(|p| u(*p)).collect()));
            }
            Kind::Square if s.pts.len() >= 2 => {
                let (a, b) = (s.pts[0], s.pts[1]);
                let ring = [a, (b.0, a.1), b, (a.0, b.1), a];
                o.set("kind", Value::Str("poly".into()));
                o.set("pts", Value::Arr(ring.iter().map(|p| u(*p)).collect()));
            }
            Kind::Line | Kind::Poly | Kind::Free if s.pts.len() >= 2 => {
                let mut pts: Vec<P> = s.pts.clone();
                if s.closed && pts.len() > 2 {
                    pts.push(pts[0]);
                }
                o.set("kind", Value::Str("poly".into()));
                o.set("pts", Value::Arr(pts.iter().map(|p| u(*p)).collect()));
                if s.kind == Kind::Free {
                    o.set("free", Value::Bool(true));
                }
            }
            _ => continue,
        }
        if s.role != StrokeRole::default() {
            o.set("role", Value::Str(s.role.tag().into()));
        }
        if s.outline_color != 0 {
            o.set("colour", Value::Num(f64::from(s.outline_color)));
        }
        if with_layers {
            let mut layer = Value::obj();
            for (key, text) in [("name", &s.name), ("group", &s.group)] {
                if !text.is_empty() {
                    layer.set(key, Value::Str(text.clone()));
                }
            }
            if !s.visible {
                layer.set("hidden", Value::Bool(true));
            }
            if s.locked {
                layer.set("lock", Value::Bool(true));
            }
            if let Some(link) = s.mirror {
                layer.set("mirror", link.spiderweb_value());
            }
            if let Some(layer) = crate::spiderweb::custom::clean_drawer_layer(&layer) {
                o.set("layer", layer);
            }
        }
        out.push(o);
    }
    out
}

fn spiderweb_areas(d: &Drawing) -> Vec<(f64, f64, i64)> {
    let unit = |x: f64| ((x - 100.0) / 800.0 * 1e6).round() / 1e6;
    d.areas.iter().map(|a| (unit(a.at.0), unit(a.at.1), i64::from(a.color))).collect()
}

/// Fit the visible drawing and its area marks to the generator's own box.
pub fn fitted_spiderweb_drawing(d: &Drawing, name: &str) -> Result<crate::json::Value, String> {
    use crate::json::Value;
    let (lo, hi) = bounds(d, &[]).ok_or("Show at least one stroke first.")?;
    let scale = ((hi.0 - lo.0).max(1e-9), (hi.1 - lo.1).max(1e-9));
    let normalize = |(x, y): P| ((x - lo.0) / scale.0, (y - lo.1) / scale.1);
    let marks: Vec<_> = d
        .areas
        .iter()
        .map(|mark| {
            let (u, v) = normalize(mark.at);
            (u, v, i64::from(mark.color))
        })
        .collect();
    let mut shape = Value::obj();
    shape.set("name", Value::Str(name.to_string()));
    shape.set("strokes", Value::Arr(spiderweb_strokes_at(d.strokes.iter(), normalize, false)));
    if !marks.is_empty() {
        shape.set("areas", crate::spiderweb::areas::areas_value(&marks));
    }
    Ok(shape)
}

/// v1.4 (parity S43): the drawing as a Spiderweb share code
/// (`SPIDERWEB1:` …, a "drawing"), pasting into Spiderweb's drawer.
pub fn drawing_share_code(d: &Drawing, name: &str) -> Result<String, String> {
    let strokes = spiderweb_strokes_at(d.strokes.iter(), |p| ((p.0 - 100.0) / 800.0, (p.1 - 100.0) / 800.0), true);
    if strokes.is_empty() {
        return Err("The drawing is empty.".into());
    }
    Ok(crate::spiderweb::share::drawing_line(name, &strokes, &spiderweb_areas(d)))
}

/// v1.4 (parity S43): a Spiderweb drawing share code in `text` as a drawing (name, drawing, invalid or over-limit area
/// marks omitted). `None`: no share code of a drawing in the text.
pub fn drawing_from_share_code(text: &str) -> Option<Result<(String, Drawing, usize), String>> {
    use crate::json::Value;
    let got = crate::spiderweb::share::unpack(text).ok()?;
    if got.get("kind").and_then(Value::as_str) != Some("drawing") {
        return None;
    }
    let (name, strokes, areas) = match crate::spiderweb::share::read_drawing(&got) {
        Ok(d) => d,
        Err(e) => return Some(Err(e.to_string())),
    };
    let mut body = Value::obj();
    body.set("name", Value::Str(if name.trim().is_empty() { "Spiderweb shape".into() } else { name }));
    body.set("strokes", Value::Arr(strokes));
    body.set("areas", crate::spiderweb::areas::areas_value(&areas));
    from_spiderweb_shape(&body.to_text())
}

/// Reads a saved drawing (its shape name and strokes), bounded; a damaged file is refused with the line that is wrong.
pub fn read(text: &str) -> Result<(String, Drawing), String> {
    let mut lines = text.lines();
    let version = match lines.next().map(str::trim) {
        Some(HEADER_5) => 5,
        Some(HEADER_4) => 4,
        Some(HEADER_3) => 3,
        Some(HEADER) => 2,
        Some(HEADER_1) => 1,
        _ => {
            return Err("This is not a PlumSpirit drawing (or it is from a newer version).".into());
        }
    };
    let name = lines
        .next()
        .and_then(|l| l.strip_prefix("name"))
        .map(|n| n.trim().to_string())
        .ok_or("The drawing has no name line.")?;
    let mut d = Drawing::default();
    let mut points = 0usize;
    let mut no = 2;
    while let Some(head) = lines.next() {
        no += 1;
        if head.trim().is_empty() {
            continue;
        }
        if version >= 3
            && let Some(mark) = head.strip_prefix("area ")
        {
            let parse = || -> Option<AreaMark> {
                let mut parts = mark.split_whitespace();
                let x: f64 = parts.next()?.parse().ok()?;
                let y: f64 = parts.next()?.parse().ok()?;
                let color: u8 = parts.next()?.parse().ok()?;
                (parts.next().is_none() && x.is_finite() && y.is_finite() && color <= 15)
                    .then_some(AreaMark { at: (x, y), color })
            };
            if d.areas.len() >= MAX_AREA_MARKS {
                return Err("The drawing has too many area marks.".into());
            }
            d.areas.push(parse().ok_or(format!("Line {no}: invalid area mark."))?);
            continue;
        }
        if version >= 4
            && let Some(group) = head.strip_prefix("group ")
        {
            let group = one_line(group);
            let last = d
                .strokes
                .last_mut()
                .filter(|s| s.group.is_empty())
                .filter(|_| (1..=100).contains(&group.chars().count()))
                .ok_or(format!("Line {no}: invalid stroke group."))?;
            last.group = group;
            continue;
        }
        if version == 5
            && let Some(mirror) = head.strip_prefix("mirror ")
        {
            let invalid = || format!("Line {no}: invalid stroke mirror.");
            let value = crate::json::parse(mirror).map_err(|_| invalid())?;
            let link = MirrorLink::from_spiderweb(&value).ok_or_else(invalid)?;
            let last = d.strokes.last_mut().filter(|s| s.mirror.is_none()).ok_or_else(invalid)?;
            last.mirror = Some(link);
            continue;
        }
        let mut f = head.splitn(
            match version {
                3..=5 => 8,
                2 => 6,
                _ => 5,
            },
            ' ',
        );
        let kind = f.next().and_then(Kind::from_tag).ok_or(format!("Line {no}: unknown stroke kind."))?;
        let mut bit = || f.next().map(|b| b == "1").ok_or(format!("Line {no}: the stroke line is cut short."));
        let (closed, visible, locked) = (bit()?, bit()?, bit()?);
        let smooth = if version >= 2 {
            f.next()
                .and_then(|t| t.parse::<u8>().ok())
                .filter(|v| *v <= 100)
                .ok_or(format!("Line {no}: the smoothing is not 0 … 100."))?
        } else {
            0
        };
        let (role, outline_color) = if version >= 3 {
            let role = f.next().and_then(StrokeRole::from_tag).ok_or(format!("Line {no}: invalid stroke role."))?;
            let color = f
                .next()
                .and_then(|c| c.parse::<u8>().ok())
                .filter(|c| *c <= 15)
                .ok_or(format!("Line {no}: invalid outline color."))?;
            (role, color)
        } else {
            (StrokeRole::default(), 0)
        };
        let sname = f.next().unwrap_or("").trim().to_string();
        let body = lines.next().ok_or(format!("Line {}: the stroke has no points.", no + 1))?;
        no += 1;
        let mut pts = Vec::new();
        for tok in body.split_whitespace() {
            let (x, y) = tok.split_once(',').ok_or(format!("Line {no}: “{tok}” is not x,y."))?;
            let (x, y): (f64, f64) = (
                x.parse().map_err(|_| format!("Line {no}: “{tok}” is not x,y."))?,
                y.parse().map_err(|_| format!("Line {no}: “{tok}” is not x,y."))?,
            );
            if !x.is_finite() || !y.is_finite() {
                return Err(format!("Line {no}: a point is not a number."));
            }
            pts.push(clamp((x, y)));
        }
        let need = match kind {
            Kind::Arc => 3,
            Kind::Curve => 4,
            _ => 2,
        };
        if pts.len() < need {
            return Err(format!("Line {no}: a {} needs {need} or more points.", kind.name()));
        }
        points += pts.len();
        if points > MAX_POINTS || d.strokes.len() >= MAX_STROKES {
            return Err("The drawing is too large.".into());
        }
        d.strokes.push(Stroke {
            kind,
            pts,
            closed,
            name: sname,
            group: String::new(),
            mirror: None,
            visible,
            locked,
            smooth,
            role,
            outline_color,
        });
    }
    Ok((name, d))
}

/// Freehand "made perfect" (Spiderweb 1.8.3 `notes/smooth.py`): at sensitivity `level` (0 … 100; 0 = as drawn) a stroke
/// may stray up to 0.2 × its size × (level / 100)^2.5 from the drawing. A loop (its ends within a tenth of its size)
/// becomes the simplest shape of its kind that stays that close — round: circle, then ellipse; four corners: square,
/// rectangle, quadrilateral; else the best polygon of 3 … 6 corners — and otherwise the stroke becomes straight lines
/// through its corners (upstream also fits curves to the bends: not ported). Tilt is kept.
pub fn smooth(pts: &[P], level: f64) -> (Vec<P>, bool) {
    let closed_as_drawn = pts.len() >= 4 && dist(pts[0], *pts.last().unwrap()) <= JOIN;
    if level <= 0.0 || pts.len() < 3 {
        return (pts.to_vec(), closed_as_drawn);
    }
    let mut q: Vec<P> = pts.to_vec();
    q.dedup_by(|a, b| dist(*a, *b) <= 1e-9);
    if q.len() < 3 {
        return (pts.to_vec(), closed_as_drawn);
    }
    let (lo, hi) =
        q.iter().fold(((f64::INFINITY, f64::INFINITY), (f64::NEG_INFINITY, f64::NEG_INFINITY)), |(lo, hi), p| {
            ((lo.0.min(p.0), lo.1.min(p.1)), (hi.0.max(p.0), hi.1.max(p.1)))
        });
    let size = dist(lo, hi);
    if size < 1e-3 {
        return (pts.to_vec(), closed_as_drawn);
    }
    let tol = 0.2 * size * (level.clamp(0.0, 100.0) / 100.0).powf(2.5);
    let gap = dist(q[0], *q.last().unwrap());
    if gap <= 0.1 * size
        && let Some(shape) = shape_ladder(&q).into_iter().find(|(_, dev)| *dev <= tol).map(|x| x.0)
    {
        return (shape, true);
    }
    let closed = gap <= tol;
    let mut keep = vec![false; q.len()];
    keep[0] = true;
    *keep.last_mut().unwrap() = true;
    rdp(&q, 0, q.len() - 1, tol.max(1e-9), &mut keep);
    let mut out: Vec<P> = q.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p).collect();
    if closed && out.len() > 3 {
        out.pop();
    }
    let closed = closed && out.len() >= 3;
    (out, closed)
}

/// Points evenly along a path (`n` of them, the ends kept).
fn resample(path: &[P], n: usize) -> Vec<P> {
    let lens: Vec<f64> = path.windows(2).map(|w| dist(w[0], w[1])).collect();
    let total: f64 = lens.iter().sum();
    if total <= 0.0 || n < 2 {
        return path.to_vec();
    }
    let mut out = Vec::with_capacity(n);
    let (mut seg, mut acc) = (0usize, 0.0);
    for i in 0..n {
        let want = total * i as f64 / (n - 1) as f64;
        while seg + 1 < lens.len() && acc + lens[seg] < want {
            acc += lens[seg];
            seg += 1;
        }
        let t = if lens[seg] > 0.0 { ((want - acc) / lens[seg]).clamp(0.0, 1.0) } else { 0.0 };
        out.push(lerp(path[seg], path[seg + 1], t));
    }
    out
}

fn mean(p: &[P]) -> P {
    let n = p.len().max(1) as f64;
    (p.iter().map(|q| q.0).sum::<f64>() / n, p.iter().map(|q| q.1).sum::<f64>() / n)
}

fn dist_to_path(p: P, path: &[P]) -> f64 {
    path.windows(2).map(|w| seg_dist(p, w[0], w[1])).fold(f64::INFINITY, f64::min)
}

/// How far a closed shape strays from the loop, both ways.
fn deviation(r: &[P], shape: &[P]) -> f64 {
    let mut s = shape.to_vec();
    s.push(shape[0]);
    let a = r.iter().map(|&p| dist_to_path(p, &s)).fold(0.0, f64::max);
    let b = resample(&s, 60).into_iter().map(|p| dist_to_path(p, r)).fold(0.0, f64::max);
    a.max(b)
}

fn ellipse_pts(c: P, a: f64, b: f64, angle: f64) -> Vec<P> {
    let (sa, ca) = angle.sin_cos();
    (0..96)
        .map(|i| {
            let t = TAU * i as f64 / 96.0;
            let (x, y) = (a * t.cos(), b * t.sin());
            (c.0 + x * ca - y * sa, c.1 + x * sa + y * ca)
        })
        .collect()
}

/// The shapes a loop may become, simplest first, each with how far it strays.
fn shape_ladder(q: &[P]) -> Vec<(Vec<P>, f64)> {
    let mut ring = q.to_vec();
    ring.push(q[0]);
    let r = resample(&ring, 120);
    let size = r.iter().step_by(6).flat_map(|a| r.iter().step_by(6).map(move |b| dist(*a, *b))).fold(0.0, f64::max);
    let c = mean(&r);
    // Round: the loop's spread gives its axes.
    let n = r.len() as f64;
    let sxx = r.iter().map(|p| (p.0 - c.0).powi(2)).sum::<f64>() / n;
    let syy = r.iter().map(|p| (p.1 - c.1).powi(2)).sum::<f64>() / n;
    let sxy = r.iter().map(|p| (p.0 - c.0) * (p.1 - c.1)).sum::<f64>() / n;
    let angle = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    let half = ((sxx - syy) / 2.0).hypot(sxy);
    let (l1, l2) = ((sxx + syy) / 2.0 + half, ((sxx + syy) / 2.0 - half).max(0.0));
    let (a, b) = ((2.0 * l1).sqrt(), (2.0 * l2).sqrt());
    let ellipse = (b > 1e-9).then(|| {
        let (sa, ca) = angle.sin_cos();
        let rho = r
            .iter()
            .map(|p| {
                let (dx, dy) = (p.0 - c.0, p.1 - c.1);
                ((dx * ca + dy * sa) / a).hypot((-dx * sa + dy * ca) / b)
            })
            .sum::<f64>()
            / n;
        ellipse_pts(c, a * rho, b * rho, angle)
    });
    let circle = {
        let rad = r.iter().map(|p| dist(*p, c)).sum::<f64>() / n;
        ellipse_pts(c, rad, rad, 0.0)
    };
    let boxed = min_box(&r);
    let polys: Vec<(usize, Vec<P>)> = (3..=6).filter_map(|k| best_polygon(&r, k).map(|p| (k, p))).collect();
    // The kind that fits best, counting against each extra corner/setting.
    const COST: f64 = 0.012;
    let mut kinds: Vec<(f64, u8)> = Vec::new();
    if let Some(e) = &ellipse {
        kinds.push((deviation(&r, e) + COST * size * 5.0, 0));
    }
    if let Some((bc, bd, hw, hh)) = boxed {
        kinds.push((deviation(&r, &box_pts(bc, bd, hw, hh)) + COST * size * 5.0, 1));
    }
    for (k, p) in &polys {
        kinds.push((deviation(&r, p) + COST * size * 2.0 * *k as f64, 10 + *k as u8));
    }
    let Some(&(_, kind)) = kinds.iter().min_by(|x, y| x.0.total_cmp(&y.0)) else {
        return Vec::new();
    };
    let shapes: Vec<Vec<P>> = match kind {
        0 => vec![circle, ellipse.unwrap_or_default()],
        1 | 14 => {
            let mut v = Vec::new();
            if let Some((bc, bd, hw, hh)) = boxed {
                let m = (hw + hh) / 2.0;
                v.push(box_pts(bc, bd, m, m));
                v.push(box_pts(bc, bd, hw, hh));
            }
            if let Some((_, p)) = polys.iter().find(|(k, _)| *k == 4) {
                v.push(p.clone());
            }
            v
        }
        k => polys.iter().filter(|(n, _)| *n == usize::from(k - 10)).map(|(_, p)| p.clone()).collect(),
    };
    shapes
        .into_iter()
        .filter(|s| s.len() >= 3)
        .map(|s| {
            let d = deviation(&r, &s);
            (s, d)
        })
        .collect()
}

fn box_pts(c: P, d: P, hw: f64, hh: f64) -> Vec<P> {
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .iter()
        .map(|(su, sv)| (c.0 + su * hw * d.0 - sv * hh * d.1, c.1 + su * hw * d.1 + sv * hh * d.0))
        .collect()
}

fn hull(p: &[P]) -> Vec<P> {
    let mut v = p.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v.dedup();
    if v.len() < 3 {
        return v;
    }
    let cross = |o: P, a: P, b: P| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut lower: Vec<P> = Vec::new();
    for &q in &v {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], q) <= 0.0 {
            lower.pop();
        }
        lower.push(q);
    }
    let mut upper: Vec<P> = Vec::new();
    for &q in v.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], q) <= 0.0 {
            upper.pop();
        }
        upper.push(q);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// The loop's rectangle: turned like its smallest bounding box, each side
/// where the loop's points nearest it are on average.
fn min_box(r: &[P]) -> Option<(P, P, f64, f64)> {
    let h = hull(r);
    let mut best: Option<(f64, P, [f64; 4])> = None;
    for i in 0..h.len() {
        let (a, b) = (h[i], h[(i + 1) % h.len()]);
        let d = dist(a, b);
        if d < 1e-12 {
            continue;
        }
        let u = ((b.0 - a.0) / d, (b.1 - a.1) / d);
        let us: Vec<f64> = h.iter().map(|p| p.0 * u.0 + p.1 * u.1).collect();
        let vs: Vec<f64> = h.iter().map(|p| -p.0 * u.1 + p.1 * u.0).collect();
        let e = [
            us.iter().copied().fold(f64::INFINITY, f64::min),
            us.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            vs.iter().copied().fold(f64::INFINITY, f64::min),
            vs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        ];
        let area = (e[1] - e[0]) * (e[3] - e[2]);
        if best.as_ref().is_none_or(|b| area < b.0) {
            best = Some((area, u, e));
        }
    }
    let (_, u, e) = best?;
    let mut sides: [Vec<f64>; 4] = Default::default();
    for p in r {
        let (pu, pv) = (p.0 * u.0 + p.1 * u.1, -p.0 * u.1 + p.1 * u.0);
        let d = [pu - e[0], e[1] - pu, pv - e[2], e[3] - pv];
        let i = (0..4).min_by(|&x, &y| d[x].total_cmp(&d[y])).unwrap();
        sides[i].push(if i < 2 { pu } else { pv });
    }
    let avg = |s: &Vec<f64>, fallback: f64| {
        if s.is_empty() { fallback } else { s.iter().sum::<f64>() / s.len() as f64 }
    };
    let (u0, u1, v0, v1) = (avg(&sides[0], e[0]), avg(&sides[1], e[1]), avg(&sides[2], e[2]), avg(&sides[3], e[3]));
    if u1 - u0 < 1e-9 || v1 - v0 < 1e-9 {
        return None;
    }
    let (cu, cv) = ((u0 + u1) / 2.0, (v0 + v1) / 2.0);
    Some(((cu * u.0 - cv * u.1, cu * u.1 + cv * u.0), u, (u1 - u0) / 2.0, (v1 - v0) / 2.0))
}

/// The polygon of at most `n` corners following the loop most closely.
fn best_polygon(r: &[P], n: usize) -> Option<Vec<P>> {
    let ring = &r[..r.len() - 1];
    let c = mean(ring);
    let i = (0..ring.len()).max_by(|&a, &b| dist(ring[a], c).total_cmp(&dist(ring[b], c)))?;
    let mut lp: Vec<P> = ring[i..].iter().chain(ring[..i].iter()).copied().collect();
    lp.push(ring[i]);
    let (mut lo, mut hi) = (0.0, lp.iter().map(|p| dist(lp[0], *p)).fold(0.0, f64::max));
    let mut best = None;
    for _ in 0..16 {
        let mid = (lo + hi) / 2.0;
        let mut keep = vec![false; lp.len()];
        keep[0] = true;
        *keep.last_mut().unwrap() = true;
        rdp(&lp, 0, lp.len() - 1, mid, &mut keep);
        let idx: Vec<usize> = (0..lp.len() - 1).filter(|&j| keep[j]).collect();
        if idx.len() > n {
            lo = mid;
        } else {
            hi = mid;
            if idx.len() >= 3 {
                best = Some(idx.iter().map(|&j| lp[j]).collect::<Vec<P>>());
            }
        }
    }
    best.filter(|b| b.len() == n)
}

/// A straight curve from `a` to `b` (handles at a third and two thirds).
pub fn straight_curve(a: P, b: P) -> Vec<P> {
    vec![a, lerp(a, b, 1.0 / 3.0), lerp(a, b, 2.0 / 3.0), b]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(strokes: Vec<Stroke>) -> Drawing {
        Drawing { strokes, ..Drawing::default() }
    }

    #[test]
    fn the_area_brush_replaces_only_the_regions_it_crosses() {
        let frame = Stroke::new(Kind::Square, vec![(100.0, 100.0), (900.0, 900.0)], true);
        let mut divider = Stroke::new(Kind::Line, vec![(500.0, 100.0), (500.0, 900.0)], false);
        divider.role = StrokeRole::FillBoundary;
        let mut drawing = d(vec![frame, divider]);
        let map = board_area_map(&drawing).unwrap();
        let (left, right) = ((250.0, 500.0), (750.0, 500.0));
        assert_ne!(board_area_at(&map, left).unwrap(), board_area_at(&map, right).unwrap());
        assert_eq!(board_area_at(&map, (50.0, 500.0)), None);

        drawing.areas = paint_board_areas(&map, &[], [left, right, right], Some(3)).unwrap().unwrap();
        assert_eq!(drawing.areas.len(), 2);
        assert!(paint_board_areas(&map, &drawing.areas, [right], Some(3)).unwrap().is_none());
        drawing.areas = paint_board_areas(&map, &drawing.areas, [left], Some(0)).unwrap().unwrap();
        drawing.areas = paint_board_areas(&map, &drawing.areas, [right], None).unwrap().unwrap();
        assert_eq!(drawing.areas, vec![AreaMark { at: left, color: 0 }]);
    }

    #[test]
    fn strokes_flatten_to_their_outlines() {
        let sq = Stroke::new(Kind::Square, vec![(100.0, 100.0), (300.0, 200.0)], true);
        assert_eq!(sq.flatten(), [(100.0, 100.0), (300.0, 100.0), (300.0, 200.0), (100.0, 200.0)]);
        let c = Stroke::new(Kind::Circle, vec![(0.0, 0.0), (200.0, 100.0)], true);
        let f = c.flatten();
        assert_eq!(f.len(), 64);
        assert!(f.iter().all(|p| ((p.0 - 100.0) / 100.0).powi(2) + ((p.1 - 50.0) / 50.0).powi(2) - 1.0 < 1e-9));
        // An arc through three points of a circle stays on it, from start to end.
        let a = arc_points((0.0, 500.0), (500.0, 1000.0), (1000.0, 500.0));
        assert!(a.iter().all(|p| (dist(*p, (500.0, 500.0)) - 500.0).abs() < 1e-6));
        assert!(dist(a[0], (0.0, 500.0)) < 1e-9 && dist(*a.last().unwrap(), (1000.0, 500.0)) < 1e-9);
        assert!(a.iter().all(|p| p.1 >= 500.0 - 1e-9), "goes through the top, not the bottom");
        let cv = Stroke::new(Kind::Curve, straight_curve((0.0, 0.0), (90.0, 0.0)), false);
        assert!(cv.flatten().iter().all(|p| p.1.abs() < 1e-12));
    }

    #[test]
    fn open_strokes_meeting_end_to_end_make_one_closed_outline() {
        // A half heart and its mirror: two curves sharing both ends.
        let left = Stroke::new(Kind::Poly, vec![(500.0, 0.0), (0.0, 600.0), (250.0, 1000.0), (500.0, 800.0)], false);
        let right =
            Stroke::new(Kind::Poly, vec![(500.0, 800.0), (750.0, 1000.0), (1000.0, 600.0), (500.0, 0.0)], false);
        let o = outlines(&d(vec![left.clone(), right]));
        assert_eq!(o.len(), 1);
        assert!(o[0].1, "closed");
        assert_eq!(o[0].0.len(), 6);
        // Alone, the half stays open; hidden strokes are left out.
        let mut hidden = left.clone();
        hidden.visible = false;
        let o = outlines(&d(vec![left, hidden]));
        assert_eq!(o.len(), 1);
        assert!(!o[0].1);
    }

    #[test]
    fn the_library_entry_stretches_to_the_box_and_marks_open_strokes() {
        let sq = Stroke::new(Kind::Square, vec![(200.0, 200.0), (400.0, 300.0)], true);
        let ln = Stroke::new(Kind::Line, vec![(200.0, 200.0), (400.0, 300.0)], false);
        let e = library_entry(&d(vec![sq, ln]), " My: shape ", 1000).unwrap();
        assert_eq!(e, "My shape: 0,0 1000,0 1000,1000 0,1000 | ~0,0 1000,1000");
        // It parses as the generator's library.
        let lib = crate::transform::generator::custom::parse_library(&e).unwrap();
        assert_eq!(lib[0].0, "My shape");
        assert!(!lib[0].1[0].open && lib[0].1[1].open);
        assert!(library_entry(&Drawing::default(), "x", 100).is_err());
        assert!(
            library_entry(&d(vec![Stroke::new(Kind::Line, vec![(1.0, 1.0), (2.0, 2.0)], false)]), "  ", 10).is_err()
        );
    }

    #[test]
    fn many_points_are_simplified_to_the_budget() {
        let pts: Vec<P> = (0..5000)
            .map(|i| {
                let t = TAU * i as f64 / 5000.0;
                (500.0 + 400.0 * t.cos(), 500.0 + 400.0 * t.sin())
            })
            .collect();
        let e = library_entry(&d(vec![Stroke::new(Kind::Free, pts, true)]), "Ring", 300).unwrap();
        let n = e.split_once(':').unwrap().1.split_whitespace().count();
        assert!(n <= 300 && n >= 20, "{n}");
    }

    #[test]
    fn slicing_cuts_open_strokes_where_crossed_and_closed_ones_through() {
        let mut dr = d(vec![
            Stroke::new(Kind::Line, vec![(0.0, 500.0), (1000.0, 500.0)], false),
            Stroke::new(Kind::Square, vec![(100.0, 100.0), (300.0, 300.0)], true),
        ]);
        // A vertical cut at x = 200 crosses the line once and the square twice.
        assert_eq!(slice(&mut dr, (200.0, 0.0), (200.0, 1000.0), None), 2);
        assert_eq!(dr.strokes.len(), 4);
        assert!(dr.strokes.iter().all(|s| !s.closed && s.kind == Kind::Poly));
        assert_eq!(dr.strokes[0].pts, [(0.0, 500.0), (200.0, 500.0)]);
        assert_eq!(dr.strokes[1].pts, [(200.0, 500.0), (1000.0, 500.0)]);
        // The square's two halves, each its side of the cut.
        assert_eq!(dr.strokes[2].pts, [(200.0, 100.0), (300.0, 100.0), (300.0, 300.0), (200.0, 300.0)]);
        assert_eq!(dr.strokes[3].pts, [(200.0, 300.0), (100.0, 300.0), (100.0, 100.0), (200.0, 100.0)]);
        // Together they are still one closed outline.
        let o = outlines(&dr);
        assert_eq!(o.iter().filter(|x| x.1).count(), 1);
        // A cut that only enters a closed stroke leaves it whole.
        let mut dr = d(vec![Stroke::new(Kind::Square, vec![(100.0, 100.0), (300.0, 300.0)], true)]);
        assert_eq!(slice(&mut dr, (200.0, 0.0), (200.0, 200.0), None), 0);
    }

    #[test]
    fn the_lasso_cuts_along_the_loop_and_picks_what_is_inside() {
        let mut dr = d(vec![
            Stroke::new(Kind::Line, vec![(0.0, 500.0), (1000.0, 500.0)], false),
            Stroke::new(Kind::Square, vec![(450.0, 450.0), (480.0, 480.0)], true),
            Stroke::new(Kind::Line, vec![(0.0, 900.0), (100.0, 900.0)], false),
        ]);
        let ring = [(400.0, 400.0), (600.0, 400.0), (600.0, 600.0), (400.0, 600.0)];
        let picked = lasso(&mut dr, &ring, None);
        // The long line is cut into three; its middle and the square are picked.
        assert_eq!(dr.strokes.len(), 5);
        let what: Vec<Vec<P>> = picked.iter().map(|&i| dr.strokes[i].flatten()).collect();
        assert_eq!(what.len(), 2);
        assert!(what.iter().any(|p| p == &[(400.0, 500.0), (600.0, 500.0)]));
    }

    #[test]
    fn mirror_maps_and_snapping() {
        let h = Mirror::Horizontal.maps();
        assert_eq!(h[0]((100.0, 200.0)), (900.0, 200.0));
        assert_eq!(Mirror::Both.maps().len(), 3);
        let dr = d(vec![Stroke::new(Kind::Line, vec![(103.0, 207.0), (500.0, 500.0)], false)]);
        assert_eq!(snap(&dr, (105.0, 205.0), 10, 5.0, None), (103.0, 207.0));
        assert_eq!(snap(&dr, (140.0, 260.0), 10, 5.0, None), (100.0, 300.0));
        assert_eq!(snap(&dr, (140.4, 260.0), 0, 5.0, None), (140.4, 260.0));
        // Crossings, then grid lines on a line, then onto the line.
        let x = d(vec![
            Stroke::new(Kind::Line, vec![(0.0, 0.0), (1000.0, 1000.0)], false),
            Stroke::new(Kind::Line, vec![(0.0, 1000.0), (1000.0, 0.0)], false),
        ]);
        assert_eq!(snap_kind(&x, (503.0, 498.0), 10, 8.0, None), ((500.0, 500.0), Stuck::Crossing));
        assert_eq!(snap_kind(&x, (302.0, 299.0), 10, 8.0, None), ((300.0, 300.0), Stuck::GridOnLine));
        let (q, k) = snap_kind(&x, (352.0, 348.0), 4, 8.0, None);
        assert_eq!(k, Stuck::Line);
        assert!((q.0 - 350.0).abs() < 1e-9 && (q.1 - 350.0).abs() < 1e-9);
    }

    #[test]
    fn deform_turn_keeps_distances_and_bulge_pushes_out() {
        let mut dr = d(vec![Stroke::new(Kind::Poly, vec![(400.0, 500.0), (600.0, 500.0)], false)]);
        deform(&mut dr, &[], &AreaCarry::default(), Deform::Turn, 50.0);
        let p = &dr.strokes[0].pts;
        assert!((p[0].0 - 500.0).abs() < 1e-9 && (p[0].1 - 400.0).abs() < 1e-9, "{p:?}");
        // Bulge 100 %: a point halfway out (r = 50 of 100) moves to 87.5.
        let mut dr = d(vec![Stroke::new(Kind::Poly, vec![(400.0, 500.0), (600.0, 500.0)], false)]);
        deform(&mut dr, &[], &AreaCarry::default(), Deform::Bulge, 100.0);
        let p = &dr.strokes[0].pts;
        assert_eq!(p.len(), 21);
        assert!(p.iter().any(|q| (q.0 - 412.5).abs() < 1e-9), "{p:?}");
        assert_eq!(p[0], (400.0, 500.0), "the rim stays");
    }

    #[test]
    fn the_tighter_enclosure_carries_its_mark_and_whole_drawing_turns_both() {
        let mut drawing = d(vec![
            Stroke::new(Kind::Square, vec![(100.0, 100.0), (900.0, 900.0)], true),
            Stroke::new(Kind::Square, vec![(200.0, 200.0), (400.0, 400.0)], true),
        ]);
        drawing.areas = vec![AreaMark { at: (280.0, 300.0), color: 5 }, AreaMark { at: (750.0, 700.0), color: 0 }];
        let selected = [1];
        let carried = AreaCarry::for_strokes(&drawing, &selected);
        let original = drawing.clone();
        map_strokes(&mut drawing, &selected, &carried, &|(x, y)| (x + 340.0, y), true);
        assert_eq!(drawing.areas[0], AreaMark { at: (620.0, 300.0), color: 5 });
        assert_eq!(drawing.areas[1], original.areas[1]);
        let map = board_area_map(&drawing).unwrap();
        let inner = board_area_at(&map, drawing.areas[0].at).unwrap();
        let outer = board_area_at(&map, drawing.areas[1].at).unwrap();
        assert_ne!(inner, outer);
        assert_eq!(board_area_at(&map, original.areas[0].at), Some(outer));

        let all = AreaCarry::all(&original);
        let mut turned = original.clone();
        deform(&mut turned, &[], &all, Deform::Turn, 0.0);
        assert_eq!(turned, original);
        deform(&mut turned, &[], &all, Deform::Turn, 50.0);
        assert!(dist(turned.areas[0].at, (700.0, 280.0)) < 1e-9);
        assert!(dist(turned.areas[1].at, (300.0, 750.0)) < 1e-9);
    }

    #[test]
    fn drawings_save_and_read_back_and_damage_is_refused() {
        let mut s = Stroke::new(Kind::Curve, straight_curve((0.0, 0.0), (300.0, 600.0)), false);
        s.name = "Stem".into();
        s.locked = true;
        let mut f = Stroke::new(Kind::Free, vec![(0.0, 0.0), (10.0, 5.0), (20.0, 0.0)], false);
        f.smooth = 40;
        let dr = d(vec![s, Stroke::new(Kind::Circle, vec![(10.5, 20.25), (30.0, 40.0)], true), f]);
        let text = write(&dr, "Flower");
        let (name, back) = read(&text).unwrap();
        assert_eq!(name, "Flower");
        assert_eq!(back, dr);
        assert!(read("nope").is_err());
        assert!(read(&format!("{HEADER}\nname x\nblob 1 1 0 0 \n1,2 3,4\n")).is_err());
        assert!(read(&format!("{HEADER}\nname x\narc 0 1 0 0 \n1,2 3,4\n")).is_err());
        assert!(read(&format!("{HEADER}\nname x\nline 0 1 0 0 \n1,2 NaN,4\n")).is_err());
        assert!(read(&format!("{HEADER}\nname x\nfree 0 1 0 101 \n1,2 3,4\n")).is_err());
        // Version 1 (no smoothing number) still reads.
        let (_, old) = read("PlumSpirit drawing 1\nname x\nline 0 1 0 Stem\n1,2 3,4\n").unwrap();
        assert_eq!(old.strokes[0].name, "Stem");
    }

    #[test]
    fn smoothing_makes_wobbly_loops_perfect_shapes_and_keeps_tilt() {
        // A wobbly circle: radius 300 ± 6.
        let wob: Vec<P> = (0..200)
            .map(|i| {
                let t = TAU * i as f64 / 200.0;
                let r = 300.0 + 6.0 * (7.0 * t).sin();
                (500.0 + r * t.cos(), 500.0 + r * t.sin())
            })
            .collect();
        let (c, closed) = smooth(&wob, 60.0);
        assert!(closed);
        assert_eq!(c.len(), 96);
        // A circle about its own middle (≈ the drawing's), radius ≈ 300.
        let m = mean(&c);
        let radii: Vec<f64> = c.iter().map(|p| dist(*p, m)).collect();
        let (lo, hi) = radii.iter().fold((f64::MAX, 0.0f64), |(a, b), r| (a.min(*r), b.max(*r)));
        assert!(hi - lo < 1e-6 && (lo - 300.0).abs() < 4.0, "{lo} … {hi}");
        assert!(dist(m, (500.0, 500.0)) < 5.0, "{m:?}");
        // Level 0: as drawn.
        assert_eq!(smooth(&wob, 0.0).0, wob);
        // A hand-drawn rectangle 400 × 200 becomes four corners.
        let mut rect = Vec::new();
        for (a, b) in [
            ((100.0, 100.0), (500.0, 100.0)),
            ((500.0, 100.0), (500.0, 300.0)),
            ((500.0, 300.0), (100.0, 300.0)),
            ((100.0, 300.0), (100.0, 100.0)),
        ] {
            for i in 0..50 {
                let t = i as f64 / 50.0;
                let p = lerp(a, b, t);
                rect.push((p.0 + 2.0 * (i as f64 * 1.3).sin(), p.1 + 2.0 * (i as f64 * 0.7).cos()));
            }
        }
        let (r, closed) = smooth(&rect, 50.0);
        assert!(closed);
        assert_eq!(r.len(), 4, "{r:?}");
        // An open wobbly line becomes straight lines.
        let line: Vec<P> = (0..100).map(|i| (i as f64 * 5.0, 300.0 + 3.0 * (i as f64).sin())).collect();
        let (l, closed) = smooth(&line, 50.0);
        assert!(!closed);
        assert_eq!(l.len(), 2);
    }

    #[test]
    fn names_and_file_names_are_safe() {
        assert_eq!(clean_name("  a:b;c|d  ").unwrap(), "abcd");
        assert!(clean_name(" \t ").is_err());
        assert_eq!(file_stem("a<b>c:d\"e/f\\g|h?i*j. "), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(file_stem("con"), "_con");
        assert_eq!(file_stem("COM1.x"), "_COM1.x");
        assert_eq!(file_stem("Console"), "Console");
    }

    /// v1.4: a Spiderweb drawer shape file (0 … 1 box) opens as a drawing on
    /// the board; projects and other JSON are not shape files.
    #[test]
    fn spiderweb_shape_files_become_drawings() {
        let text = r#"{"name": "Star",
 "strokes": [
  {"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]},
  {"kind": "poly", "pts": [[0.5, 0.5], [0.75, 0.5]], "free": true},
  {"kind": "arc", "pts": [[0, 0.5], [0.5, 1], [1, 0.5]], "k": 1},
  {"kind": "ellipse", "box": [0.25, 0.25, 0.75, 0.75]}
 ],
 "areas": [{"at": [0.5, 0.5], "colour": 2}]}"#;
        let (name, d, areas) = from_spiderweb_shape(text).unwrap().unwrap();
        assert_eq!(name, "Star");
        assert_eq!(areas, 1);
        let kinds: Vec<Kind> = d.strokes.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, vec![Kind::Poly, Kind::Free, Kind::Arc, Kind::Circle]);
        assert!(d.strokes[0].closed);
        assert_eq!(d.strokes[0].pts, vec![(100.0, 100.0), (900.0, 100.0), (900.0, 900.0), (100.0, 900.0)]);
        assert_eq!(d.strokes[3].pts, vec![(300.0, 300.0), (700.0, 700.0)]);
        // A project is not a shape file; a broken shape file says so.
        assert!(from_spiderweb_shape(r#"{"version": 3, "shapes": []}"#).is_none());
        assert!(from_spiderweb_shape(r#"{"strokes": [], "version": 3}"#).is_none());
        assert!(
            from_spiderweb_shape(r#"{"name": "x", "strokes": [{"kind": "arc", "pts": [[0, 0]]}]}"#).unwrap().is_err()
        );
    }

    /// v1.4 (parity S43): a drawing goes out as a Spiderweb share code of a
    /// drawing and comes back the same; a Spiderweb drawing code pastes in.
    #[test]
    fn drawings_go_out_and_in_as_spiderweb_share_codes() {
        let text = r#"{"name": "Star",
 "strokes": [
  {"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]},
  {"kind": "poly", "pts": [[0.5, 0.5], [0.75, 0.5]], "free": true},
  {"kind": "arc", "pts": [[0, 0.5], [0.5, 1], [1, 0.5]], "k": 1},
  {"kind": "ellipse", "box": [0.25, 0.25, 0.75, 0.75]}
 ]}"#;
        let (_, d, _) = from_spiderweb_shape(text).unwrap().unwrap();
        let code = drawing_share_code(&d, "Star").unwrap();
        assert!(code.starts_with("SPIDERWEB1:"), "{code}");
        let (name, back, areas) = drawing_from_share_code(&code).unwrap().unwrap();
        assert_eq!(name, "Star");
        assert_eq!(areas, 0);
        let kinds = |d: &Drawing| d.strokes.iter().map(|s| (s.kind, s.closed)).collect::<Vec<_>>();
        assert_eq!(kinds(&back), kinds(&d));
        for (a, b) in back.strokes.iter().zip(&d.strokes) {
            assert_eq!(a.pts.len(), b.pts.len());
            assert!(a.pts.iter().zip(&b.pts).all(|(p, q)| dist(*p, *q) < 1e-3));
        }
        // (text without a share code, or a code of shapes: not a drawing)
        assert!(drawing_from_share_code("hello").is_none());
        let shapes = crate::spiderweb::share::shapes_line(&[]);
        assert!(drawing_from_share_code(&shapes).is_none());
    }

    #[test]
    fn imported_layer_groups_round_trip_without_exporting_hidden_geometry() {
        use crate::json::Value;

        let source = r#"{"name":"Bridge","strokes":[
            {"kind":"poly","pts":[[0,0],[1,1]],"layer":{"name":"Cable 1","group":"Câbles","lock":true}},
            {"kind":"poly","pts":[[0,1],[1,0]],"layer":{"name":"Cable 2","group":"Câbles","hidden":true}},
            {"kind":"poly","pts":[[0,0.5],[1,0.5]],"layer":{"hidden":false,"lock":"true"}}
        ]}"#;
        let (name, drawing, _) = from_spiderweb_shape(source).unwrap().unwrap();
        let a = &drawing.strokes[0];
        assert_eq!((&*a.name, &*a.group, a.visible, a.locked), ("Cable 1", "Câbles", true, true));
        assert!(!drawing.strokes[1].visible);
        assert!(!drawing.strokes[2].locked);
        let saved = write(&drawing, &name);
        assert!(saved.starts_with(HEADER_4));
        assert_eq!(read(&saved).unwrap(), (name.clone(), drawing.clone()));
        let share = drawing_share_code(&drawing, &name).unwrap();
        let (_, pasted, _) = drawing_from_share_code(&share).unwrap().unwrap();
        assert_eq!(pasted, drawing);
        let geometry = fitted_spiderweb_drawing(&drawing, &name).unwrap();
        let strokes = geometry.get("strokes").and_then(Value::as_arr).unwrap();
        assert_eq!(strokes.len(), 2);
        assert!(strokes.iter().all(|s| !s.has("layer")));
    }

    #[test]
    fn linked_mirror_points_follow_a_reflected_copy_and_survive_save_and_share() {
        let mut d = Drawing::default();
        d.strokes = d
            .mirrored_strokes(Stroke::new(Kind::Line, vec![(300.0, 200.0), (450.0, 350.0)], false), Mirror::Both)
            .unwrap();
        d.strokes[2].locked = true;
        d.strokes[3].visible = false;
        d.move_point(1, 0, (800.0, 250.0), true);
        assert_eq!(
            d.strokes.iter().map(|s| s.pts[0]).collect::<Vec<_>>(),
            [(200.0, 250.0), (800.0, 250.0), (300.0, 800.0), (800.0, 750.0)]
        );
        let saved = write(&d, "Mirror");
        assert!(saved.starts_with(HEADER_5));
        assert_eq!(read(&saved).unwrap().1, d);
        let share = drawing_share_code(&d, "Mirror").unwrap();
        assert_eq!(drawing_from_share_code(&share).unwrap().unwrap().1, d);
        assert_eq!(to_spiderweb_strokes(&d).len(), 3);
        d.move_point(1, 0, (900.0, 300.0), false);
        assert_eq!(d.strokes[0].pts[0], (200.0, 250.0));
    }

    #[test]
    fn a_self_reflecting_stroke_is_drawn_once_and_its_opposite_point_moves() {
        let mut d = Drawing::default();
        d.strokes = d
            .mirrored_strokes(Stroke::new(Kind::Line, vec![(200.0, 200.0), (800.0, 200.0)], false), Mirror::Horizontal)
            .unwrap();
        assert_eq!(d.strokes.len(), 1);
        d.move_point(0, 0, (100.0, 300.0), true);
        assert_eq!(d.strokes[0].pts, [(100.0, 300.0), (900.0, 300.0)]);
    }

    #[test]
    fn a_mirror_drag_reflects_one_layers_movement_and_carries_both_area_colors() {
        let mut d = Drawing::default();
        d.strokes = d
            .mirrored_strokes(Stroke::new(Kind::Square, vec![(100.0, 100.0), (200.0, 200.0)], true), Mirror::Horizontal)
            .unwrap();
        d.areas = vec![AreaMark { at: (150.0, 150.0), color: 1 }, AreaMark { at: (850.0, 150.0), color: 2 }];
        StrokeMove::new(&d, &[0], true).apply(&mut d, (50.0, 20.0));
        assert_eq!(d.strokes[0].pts[0], (150.0, 120.0));
        assert_eq!(d.strokes[1].pts[0], (850.0, 120.0));
        assert_eq!(
            d.areas.iter().map(|a| (a.at, a.color)).collect::<Vec<_>>(),
            [((200.0, 170.0), 1), ((800.0, 170.0), 2)]
        );

        StrokeMove::new(&d, &[0, 1], true).apply(&mut d, (30.0, 40.0));
        assert_eq!(d.strokes[0].mirror.unwrap().at, (530.0, 540.0));
        assert_eq!(d.strokes[1].mirror.unwrap().at, (530.0, 540.0));
        assert_eq!(d.strokes[0].pts[0], (180.0, 160.0));
        assert_eq!(d.strokes[1].pts[0], (880.0, 160.0));
        d.move_point(0, 0, (190.0, 170.0), true);
        assert_eq!(d.strokes[1].pts[0], (870.0, 170.0));

        d.strokes[1].locked = true;
        StrokeMove::new(&d, &[0, 1], true).apply(&mut d, (10.0, 10.0));
        assert_eq!(d.strokes[0].pts[0], (200.0, 180.0));
        assert_eq!(d.strokes[1].pts[0], (870.0, 170.0));
        assert_eq!(d.strokes[0].mirror.unwrap().at, (530.0, 540.0));
    }
}
