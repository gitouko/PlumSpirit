//! Funnel Generator (v1.2 contract §022, `gen.funnel`): lines leading to a wall, opening along curves, filled with spam
//! or long notes — on the existing Rust funnel geometry ([`crate::spiderweb::funnel`], the port of Spiderweb's
//! `funnel.py`; Spiderweb's front end is not used). The funnel is built in the generation box: a line at the box's
//! middle key from its start to 35 % of its width, opening at the line's end along Spiderweb's default curves to a wall
//! at the box's end that spans its keys, spam filled with notes one grid step long.
//!
//! Functions (ids `c01` – `c21`):
//!
//! * construction: c01 the line runs to the wall and opens part-way along it; c03 every selected note is a line (up to
//!   64); c04 a slanted, shorter or taller wall; c05 the wall's ends at chosen keys; c14 several openings along the
//!   line (branches); c13 nested walls (layers); c21 several funnels across the box; c20 reversed in time or dual
//!   (opening then closing);
//! * the opening curves, the first that is on: c18 bend points you place, c15 a formula f(u), c11 separate bends for
//!   the upper and lower curve, c10 a curvature mode, c02 one bend point;
//! * fill: c06 long notes, c07 spam gates from an inner to an outer value, c08 gates changing smoothly along the wall,
//!   c09 gates following the curve instead of time, c19 the fill reaching past the wall;
//! * notes: c12 lead-in / trailing cutoff, c16 a density gradient (notes cut into pieces from one length to another
//!   over time), c17 Subchannels by distance from the line or by time bands.

use super::super::param::*;
use super::super::registry::{BuildCtx, ToolDef, ToolSpec};
use super::super::source::Source;
use super::super::{Kernel, TransformError};
use super::pen::{Brush, Draw};
use super::{Frame, Shapes};
use crate::editor::expr::Expr;
use crate::json::Value;
use crate::spiderweb::funnel::funnel_notes;
use crate::spiderweb::paths::P;
use crate::transform::shared::fast_hash::FastMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const FUNNEL: ToolDef = ToolDef { id: "gen.funnel", spec: funnel_spec, build: funnel_build };

pub const FUNCTIONS: &[(&str, &str, u16)] = &[
    ("c01_line_to_wall", "Line-to-Wall Construction", 10),
    ("c02_curved_opening", "Curved Opening Boundaries", 20),
    ("c03_multi_line", "Multi-Line Source Inputs", 30),
    ("c04_wall_profile", "Variable Wall Profile", 40),
    ("c05_custom_target", "Custom Wall Target", 50),
    ("c06_long_fill", "Long-Note Fill", 60),
    ("c07_spam_gates", "Spam-Gate Fill", 70),
    ("c08_gate_taper", "Gate Taper Along the Wall", 80),
    ("c09_gate_follow", "Gate Follows the Curve", 90),
    ("c10_curvature", "Opening Curvature Mode", 100),
    ("c11_fan", "Symmetric / Asymmetric Fan", 110),
    ("c12_cutoff", "Lead-In and Trailing Cutoff", 120),
    ("c13_layers", "Layered Funnel Walls", 130),
    ("c14_branches", "Branching Funnel Paths", 140),
    ("c15_formula", "Formula Opening Map", 150),
    ("c16_density", "Frequency / Density Gradient", 160),
    ("c17_subchannels", "Subchannel Progression", 170),
    ("c18_bends", "Bend-Point Shaping", 180),
    ("c19_wall_past", "Fill Past the Wall", 190),
    ("c20_reverse", "Reverse / Dual Funnel", 200),
    ("c21_multi", "Multi-Funnel Composite", 210),
];

/// Most spam steps across one funnel: a finer box gets longer notes (on
/// the grid), so a huge box costs at most this many columns.
pub const STEP_CAP: f64 = 16_384.0;
/// Most lines c03 reads from the selection.
pub const MAX_LINES: usize = 64;

const MODES: &[&str] = &["Concave (opens late)", "Convex (opens early)", "Straight", "S-curve"];
const REVERSE: &[&str] = &["Reversed (the wall first)", "Dual (opening, then closing)"];
const SUB_BY: &[&str] = &["Distance from the line (bands of keys)", "Time bands (steps)"];

fn funnel_spec() -> ToolSpec {
    let own = vec![
        float("funnel.line", "Line length", 1.0, 95.0, 35.0, "% of the box"),
        flag("c01_line_to_wall", "Line-to-Wall Construction", false),
        float("c01_line_to_wall.at", "Opening along the line", 0.0, 100.0, 12.0, "%"),
        flag("c02_curved_opening", "Curved Opening Boundaries", false),
        float("c02_curved_opening.u", "Bend: along", 1.0, 99.0, 50.0, "%"),
        float("c02_curved_opening.f", "Bend: open", 0.1, 99.9, 10.0, "%"),
        flag("c03_multi_line", "Multi-Line Source Inputs", false),
        flag("c04_wall_profile", "Variable Wall Profile", false),
        float("c04_wall_profile.slant", "Slant (top end earlier)", -50.0, 50.0, 15.0, "% of the box"),
        float("c04_wall_profile.height", "Wall height", 10.0, 100.0, 70.0, "%"),
        flag("c05_custom_target", "Custom Wall Target", false),
        float("c05_custom_target.top", "Top end", 0.0, 100.0, 90.0, "% of the keys"),
        float("c05_custom_target.bottom", "Bottom end", 0.0, 100.0, 40.0, "% of the keys"),
        flag("c06_long_fill", "Long-Note Fill", false),
        flag("c07_spam_gates", "Spam-Gate Fill", false),
        float("c07_spam_gates.inner", "Gate at the line (steps)", 0.25, 64.0, 1.0, ""),
        float("c07_spam_gates.outer", "Gate at the wall (steps)", 0.25, 64.0, 4.0, ""),
        flag("c08_gate_taper", "Gate Taper Along the Wall", false),
        float("c08_gate_taper.from", "Gate at the start (steps)", 0.25, 64.0, 4.0, ""),
        float("c08_gate_taper.to", "Gate at the wall (steps)", 0.25, 64.0, 1.0, ""),
        flag("c09_gate_follow", "Gate Follows the Curve", false),
        flag("c10_curvature", "Opening Curvature Mode", false),
        choice("c10_curvature.mode", "Mode", MODES, 1),
        flag("c11_fan", "Symmetric / Asymmetric Fan", false),
        float("c11_fan.upper", "Upper curve: open", 0.1, 99.9, 60.0, "%"),
        float("c11_fan.lower", "Lower curve: open", 0.1, 99.9, 10.0, "%"),
        flag("c12_cutoff", "Lead-In and Trailing Cutoff", false),
        float("c12_cutoff.lead", "Lead-in cut", 0.0, 100.0, 10.0, "% of the box"),
        float("c12_cutoff.trail", "Trailing cut", 0.0, 100.0, 10.0, "% of the box"),
        flag("c13_layers", "Layered Funnel Walls", false),
        int("c13_layers.count", "Walls", 2, 8, 3),
        float("c13_layers.spacing", "Wall spacing", 1.0, 50.0, 15.0, "% of the box"),
        int("c13_layers.sub", "Subchannel step per wall", -64, 64, 1),
        flag("c14_branches", "Branching Funnel Paths", false),
        int("c14_branches.count", "Openings", 2, 8, 3),
        flag("c15_formula", "Formula Opening Map", false),
        text("c15_formula.f", "Opening f(u)", 1000, "u^3"),
        flag("c16_density", "Frequency / Density Gradient", false),
        float("c16_density.from", "Note length at the start (steps)", 0.25, 64.0, 4.0, ""),
        float("c16_density.to", "Note length at the end (steps)", 0.25, 64.0, 1.0, ""),
        flag("c17_subchannels", "Subchannel Progression", false),
        choice("c17_subchannels.by", "By", SUB_BY, 0),
        int("c17_subchannels.band", "Band size", 1, 4096, 3),
        int("c17_subchannels.count", "Subchannels", 1, 64, 4),
        flag("c18_bends", "Bend-Point Shaping", false),
        list("c18_bends.points", "Bend points (‰ along, ‰ open)", 0, 1000, 64, &[300, 50, 700, 300]),
        flag("c19_wall_past", "Fill Past the Wall", false),
        flag("c20_reverse", "Reverse / Dual Funnel", false),
        choice("c20_reverse.mode", "Mode", REVERSE, 0),
        flag("c21_multi", "Multi-Funnel Composite", false),
        int("c21_multi.count", "Funnels", 2, 16, 3),
        int("c21_multi.sub", "Subchannel step per funnel", -64, 64, 1),
    ];
    let mut own = own;
    with_help(&mut own, HELP);
    super::spec(
        "gen.funnel",
        "Funnel Generator",
        "Draws a funnel in the generation box: a line leading to a wall, opening along curves, filled with short (spam) or long notes — Spiderweb's funnel geometry.",
        own,
        FUNCTIONS,
    )
}

const HELP: &[(&str, &str)] = &[
    ("funnel.line", "How far the line runs before the funnel opens, as a share of the box's width."),
    ("c01_line_to_wall", "Runs the line all the way to the wall and opens the funnel part-way along it."),
    ("c01_line_to_wall.at", "Where along the line the funnel opens."),
    ("c02_curved_opening", "Bends the opening curves through one bend point."),
    ("c02_curved_opening.u", "The bend point's place along the opening."),
    ("c02_curved_opening.f", "How open the funnel is at the bend point (a share of the wall's half height)."),
    (
        "c03_multi_line",
        "Makes every selected note a line leading to the wall (up to 64); with nothing selected, two lines at a third and two thirds of the box's keys.",
    ),
    ("c04_wall_profile", "Slants the wall and changes its height."),
    (
        "c04_wall_profile.slant",
        "How much earlier the wall's top end is than its bottom end, as a share of the box's width (negative: later).",
    ),
    ("c04_wall_profile.height", "The wall's height as a share of the box's keys."),
    ("c05_custom_target", "Puts the wall's ends at the keys you choose."),
    ("c05_custom_target.top", "The wall's top end as a share of the box's keys from the bottom."),
    ("c05_custom_target.bottom", "The wall's bottom end as a share of the box's keys from the bottom."),
    ("c06_long_fill", "Fills the funnel with long notes, one per key and opening."),
    ("c07_spam_gates", "Fills with short notes whose length changes from the line to the wall."),
    ("c07_spam_gates.inner", "The note length near the line, in grid steps."),
    ("c07_spam_gates.outer", "The note length at the wall, in grid steps."),
    ("c08_gate_taper", "Changes the note length smoothly along the funnel instead of in steps."),
    ("c08_gate_taper.from", "The note length where the funnel opens, in grid steps."),
    ("c08_gate_taper.to", "The note length at the wall, in grid steps."),
    (
        "c09_gate_follow",
        "Makes the note length follow the opening curve instead of time (lengths from 1 to 4 steps unless Spam-Gate Fill or Gate Taper sets them).",
    ),
    ("c10_curvature", "Chooses how the funnel opens."),
    (
        "c10_curvature.mode",
        "Concave opens late, convex opens early, straight opens evenly, S-curve opens in the middle.",
    ),
    ("c11_fan", "Gives the upper and lower curves their own bends (a lopsided fan)."),
    ("c11_fan.upper", "How open the upper curve is half-way."),
    ("c11_fan.lower", "How open the lower curve is half-way."),
    ("c12_cutoff", "Cuts the funnel's notes near the box's start and end."),
    ("c12_cutoff.lead", "How much of the box's start is cut."),
    ("c12_cutoff.trail", "How much of the box's end is cut."),
    ("c13_layers", "Adds walls inside the funnel, each with its own fill and Subchannel step."),
    ("c13_layers.count", "How many walls there are."),
    ("c13_layers.spacing", "How far apart the walls are, as a share of the box's width."),
    ("c13_layers.sub", "How many Subchannel positions each wall's fill moves."),
    ("c14_branches", "Opens the funnel at several points along the line."),
    ("c14_branches.count", "How many openings there are."),
    ("c15_formula", "Opens the funnel along a formula."),
    (
        "c15_formula.f",
        "How open the funnel is (0 – 1) at u, from 0 where it opens to 1 at the wall (the expression language of Math Functions).",
    ),
    (
        "c16_density",
        "Cuts the notes into pieces whose length changes from the start to the end of the box (dense or sparse).",
    ),
    ("c16_density.from", "The piece length at the box's start, in grid steps."),
    ("c16_density.to", "The piece length at the box's end, in grid steps."),
    ("c17_subchannels", "Spreads the funnel's notes over Subchannels."),
    ("c17_subchannels.by", "By how far a note is from the line (in bands of keys) or by time bands (in steps)."),
    ("c17_subchannels.band", "How many keys or steps one band is."),
    ("c17_subchannels.count", "How many Subchannels the bands cycle through."),
    ("c18_bends", "Shapes the opening curves through bend points you place."),
    ("c18_bends.points", "The bend points: along and open, in ‰."),
    ("c19_wall_past", "Lets the fill reach past the wall instead of stopping inside it."),
    ("c20_reverse", "Reverses the funnel in time, or draws it opening and then closing."),
    (
        "c20_reverse.mode",
        "Reversed puts the wall first; Dual draws the funnel and its mirror image one after the other.",
    ),
    ("c21_multi", "Draws several funnels side by side across the box."),
    ("c21_multi.count", "How many funnels there are."),
    ("c21_multi.sub", "How many Subchannel positions each next funnel moves."),
];

fn pts_value(pts: &[P]) -> Value {
    Value::Arr(pts.iter().map(|p| Value::Arr(vec![Value::Num(p[0]), Value::Num(p[1])])).collect())
}

/// The settings, read once.
struct Cfg {
    on: [bool; 21],
    line: f64,
    vals: FastMap<&'static str, f64>,
    choices: FastMap<&'static str, usize>,
    bends_list: Vec<i64>,
    formula: Option<Expr>,
}

impl Cfg {
    fn on(&self, n: usize) -> bool {
        self.on[n - 1]
    }
    fn f(&self, k: &str) -> f64 {
        self.vals.get(k).copied().unwrap_or(0.0)
    }
    fn c(&self, k: &str) -> usize {
        self.choices.get(k).copied().unwrap_or(0)
    }

    /// The opening curves' bends (upper, lower): Spiderweb's old format,
    /// `[[along, open], …]` (None: the default curve).
    fn bends(&self) -> Result<(Value, Value), TransformError> {
        let list = |b: &[P]| pts_value(b);
        if self.on(18) {
            let mut b: Vec<P> =
                self.bends_list.chunks_exact(2).map(|q| [q[0] as f64 / 1000.0, q[1] as f64 / 1000.0]).collect();
            b.sort_by(|x, y| x[0].total_cmp(&y[0]));
            if !b.is_empty() {
                return Ok((list(&b), list(&b)));
            }
        }
        if self.on(15)
            && let Some(e) = &self.formula
        {
            let mut b = Vec::new();
            for i in 1..10 {
                let u = f64::from(i) / 10.0;
                let v = e.eval_vars(&[u]).map_err(|e| {
                    TransformError::Invalid(format!("Opening f(u): {}.", e.message.trim_end_matches('.')))
                })?;
                if !v.is_finite() {
                    return Err(TransformError::Invalid(format!("Opening f(u) has no value at u = {u:.1}.")));
                }
                b.push([u, v.clamp(0.001, 0.999)]);
            }
            return Ok((list(&b), list(&b)));
        }
        if self.on(11) {
            return Ok((
                list(&[[0.5, self.f("c11_fan.upper") / 100.0]]),
                list(&[[0.5, self.f("c11_fan.lower") / 100.0]]),
            ));
        }
        if self.on(10) {
            let b: Vec<P> = match self.c("c10_curvature.mode") {
                0 => vec![[0.75, 0.2]],
                1 => vec![[0.25, 0.8]],
                2 => vec![[0.5, 0.5]],
                _ => vec![[0.3, 0.1], [0.7, 0.9]],
            };
            return Ok((list(&b), list(&b)));
        }
        if self.on(2) {
            let b = [[self.f("c02_curved_opening.u") / 100.0, self.f("c02_curved_opening.f") / 100.0]];
            return Ok((list(&b), list(&b)));
        }
        let d = [crate::spiderweb::funnel::FUNNEL_BEND];
        Ok((list(&d), list(&d)))
    }
}

/// One funnel's notes: (start tick, end tick, key, Subchannel offset).
type Notes = Vec<(f64, f64, i64, i64)>;

struct FunnelGen {
    cfg: Cfg,
    built: OnceLock<Result<Arc<Notes>, TransformError>>,
    /// c03: the selected notes (start, end, key) once known.
    lines: Mutex<Option<Vec<(u64, u64, u8)>>>,
    sourced: AtomicBool,
}

impl FunnelGen {
    /// One funnel in the box `[x0, x1]` beats, keys `lo – hi`.
    fn one(&self, f: &Frame, x0: f64, x1: f64, lo: f64, hi: f64) -> Result<Notes, TransformError> {
        let c = &self.cfg;
        let ppq = f.ppq.max(1) as f64;
        let w = (x1 - x0).max(1e-9);
        let mid = (lo + hi) / 2.0;
        // The wall: its ends (top, bottom) at its time(s).
        let (mut top, mut bottom) = (hi, lo);
        if c.on(4) {
            let h = (hi - lo) * c.f("c04_wall_profile.height") / 100.0;
            top = mid + h / 2.0;
            bottom = mid - h / 2.0;
        }
        if c.on(5) {
            top = lo + (hi - lo) * c.f("c05_custom_target.top") / 100.0;
            bottom = lo + (hi - lo) * c.f("c05_custom_target.bottom") / 100.0;
        }
        let slant = if c.on(4) { w * c.f("c04_wall_profile.slant") / 100.0 } else { 0.0 };
        let (wt, wb) = (x1 - slant.max(0.0), x1 + slant.min(0.0));
        // The lines: the box's middle, or the selected notes (c03).
        let mut lines: Vec<(P, P)> = Vec::new();
        if c.on(3)
            && let Ok(g) = self.lines.lock()
            && let Some(v) = g.as_ref()
        {
            for &(s, e, k) in v.iter().take(MAX_LINES) {
                let (a, b) = (s as f64 / ppq, (e as f64 / ppq).min(wt.min(wb) - 1e-6));
                if b > a {
                    lines.push(([a, f64::from(k)], [b, f64::from(k)]));
                }
            }
        }
        if lines.is_empty() && c.on(3) {
            // Nothing selected: two lines at a third and two thirds.
            let end = (x0 + w * c.line / 100.0).max(x0 + 1e-6);
            for k in [lo + (hi - lo) / 3.0, lo + 2.0 * (hi - lo) / 3.0] {
                lines.push(([x0, k.round()], [end, k.round()]));
            }
        }
        if lines.is_empty() {
            let end = if c.on(1) { wt.min(wb) - 1e-6 } else { x0 + w * c.line / 100.0 };
            lines.push(([x0, mid], [end.max(x0 + 1e-6), mid]));
        }
        let mut pts: Vec<P> = vec![lines[0].0, lines[0].1, [wt, top], [wb, bottom]];
        for l in &lines[1..] {
            pts.push(l.0);
            pts.push(l.1);
        }
        let (up, down) = c.bends()?;
        let mut starts = Vec::new();
        let openings: Vec<f64> = if c.on(14) {
            let n = c.f("c14_branches.count").round().clamp(2.0, 8.0) as usize;
            (0..n).map(|i| (i + 1) as f64 / n as f64).collect()
        } else if c.on(1) {
            vec![c.f("c01_line_to_wall.at") / 100.0]
        } else {
            vec![1.0]
        };
        for li in 0..lines.len() {
            for &at in &openings {
                let mut st = Value::obj();
                st.set("line", Value::Num(li as f64));
                st.set("at", Value::Num(at.clamp(0.0, 1.0)));
                st.set("ends", Value::Arr(vec![up.clone(), down.clone()]));
                starts.push(st);
            }
        }
        let step = f.step as f64 / ppq;
        let (g0, g1) = if c.on(7) {
            (c.f("c07_spam_gates.inner") * step, c.f("c07_spam_gates.outer") * step)
        } else if c.on(8) {
            (c.f("c08_gate_taper.from") * step, c.f("c08_gate_taper.to") * step)
        } else if c.on(9) {
            // Following the curve needs lengths that change: 1 → 4 steps.
            (step, 4.0 * step)
        } else {
            (step, step)
        };
        let floor = (w / STEP_CAP).max(1e-6);
        let (g0, g1) = (g0.max(floor), g1.max(floor));
        let mut sh = Value::obj();
        sh.set("kind", Value::Str("funnel".into()));
        sh.set("pts", pts_value(&pts));
        sh.set("starts", Value::Arr(starts));
        sh.set("fill", Value::Str(if c.on(6) { "long" } else { "spam" }.into()));
        sh.set("gate0", Value::Num(g0.max(1e-6)));
        sh.set("gate1", Value::Num(g1.max(1e-6)));
        sh.set("vary", Value::Bool((g0 - g1).abs() > 1e-9));
        sh.set("change", Value::Str(if c.on(8) { "smooth" } else { "steps" }.into()));
        sh.set("follow", Value::Str(if c.on(9) { "curve" } else { "time" }.into()));
        sh.set("wall", Value::Str(if c.on(19) { "past" } else { "in" }.into()));
        let Some(sh) = crate::spiderweb::clean_shape(&sh) else {
            return Err(TransformError::Invalid("The funnel could not be built from these settings.".into()));
        };
        let raw = funnel_notes(&sh, f.ppq.max(1) as u32);
        Ok(raw.into_iter().map(|[s, e, k]| (s as f64, e as f64, k, 0)).collect())
    }

    fn build(&self, f: &Frame) -> Result<Notes, TransformError> {
        let c = &self.cfg;
        let ppq = f.ppq.max(1) as f64;
        let (bx0, bx1) = (f.t0 as f64 / ppq, f.t1 as f64 / ppq);
        let (lo, hi) = (f64::from(f.lo), f64::from(f.hi));
        let mut out: Notes = Vec::new();
        // c21: funnels side by side; c20 dual: the box in two halves.
        let n = if c.on(21) { c.f("c21_multi.count").round().clamp(2.0, 16.0) as usize } else { 1 };
        let dual = c.on(20) && c.c("c20_reverse.mode") == 1;
        let w = (bx1 - bx0) / n as f64;
        for i in 0..n {
            let (a, b) = (bx0 + w * i as f64, bx0 + w * (i + 1) as f64);
            let sub = if c.on(21) { i as i64 * c.f("c21_multi.sub") as i64 } else { 0 };
            let walls = if c.on(13) { c.f("c13_layers.count").round().clamp(2.0, 8.0) as usize } else { 1 };
            for layer in 0..walls {
                let gap = (b - a) * c.f("c13_layers.spacing") / 100.0 * layer as f64;
                let lsub = if c.on(13) { layer as i64 * c.f("c13_layers.sub") as i64 } else { 0 };
                let end = if dual { a + (b - a) / 2.0 } else { b } - gap;
                if end <= a + 1e-6 {
                    continue;
                }
                let notes = self.one(f, a, end, lo, hi)?;
                let mirror = |x: f64, m0: f64, m1: f64| m0 + m1 - x;
                let (ta, tb) = (a * ppq, b * ppq);
                out.try_reserve(notes.len() * if dual { 2 } else { 1 })
                    .map_err(|_| TransformError::out_of_memory(out.len()))?;
                for (s, e, k, _) in notes {
                    let s0 = sub + lsub;
                    if c.on(20) && !dual {
                        out.push((mirror(e, ta, tb), mirror(s, ta, tb), k, s0));
                    } else {
                        out.push((s, e, k, s0));
                        if dual {
                            out.push((mirror(e, ta, tb), mirror(s, ta, tb), k, s0));
                        }
                    }
                }
            }
        }
        let (t0, t1) = (f.t0 as f64, f.t1 as f64);
        if c.on(12) {
            // On grid lines (the pen draws on the grid).
            let st = f.step.max(1) as f64;
            let lead = t0 + ((t1 - t0) * c.f("c12_cutoff.lead") / 100.0 / st).ceil() * st;
            let trail = t1 - ((t1 - t0) * c.f("c12_cutoff.trail") / 100.0 / st).ceil() * st;
            out = out
                .into_iter()
                .filter_map(|(s, e, k, sb)| {
                    let (s, e) = (s.max(lead), e.min(trail));
                    (e > s).then_some((s, e, k, sb))
                })
                .collect();
        }
        if c.on(16) {
            let step = f.step as f64;
            let floor = (t1 - t0) / STEP_CAP;
            let (la, lb) = ((c.f("c16_density.from") * step).max(floor), (c.f("c16_density.to") * step).max(floor));
            // Each key's touching notes as one run, then cut by the
            // gradient (spam gets denser or sparser along time).
            out.sort_by(|a, b| a.2.cmp(&b.2).then(a.3.cmp(&b.3)).then(a.0.total_cmp(&b.0)));
            let mut runs: Notes = Vec::with_capacity(out.len());
            for n in out {
                match runs.last_mut() {
                    Some(r) if r.2 == n.2 && r.3 == n.3 && n.0 <= r.1 + 1e-9 => r.1 = r.1.max(n.1),
                    _ => runs.push(n),
                }
            }
            let mut cut = Vec::with_capacity(runs.len());
            for (s, e, k, sb) in runs {
                let mut x = s;
                while x < e {
                    let u = ((x - t0) / (t1 - t0).max(1.0)).clamp(0.0, 1.0);
                    let len = (la * (lb / la).powf(u)).max(1.0);
                    let y = (x + len).min(e);
                    if cut.len() == cut.capacity() {
                        cut.try_reserve(cut.len().max(1024)).map_err(|_| TransformError::out_of_memory(cut.len()))?;
                    }
                    cut.push((x, y, k, sb));
                    x = y;
                }
            }
            out = cut;
        }
        if c.on(17) {
            let band = c.f("c17_subchannels.band").max(1.0);
            let count = c.f("c17_subchannels.count").max(1.0) as i64;
            let mid = (lo + hi) / 2.0;
            for n in &mut out {
                let k = if c.c("c17_subchannels.by") == 0 {
                    ((n.2 as f64 - mid).abs() / band).floor() as i64
                } else {
                    ((n.0 - t0) / (f.step as f64 * band)).floor() as i64
                };
                n.3 += k.rem_euclid(count);
            }
        }
        out.sort_by(|a, b| a.2.cmp(&b.2).then(a.0.total_cmp(&b.0)));
        Ok(out)
    }

    fn built(&self, f: &Frame) -> Result<Arc<Notes>, TransformError> {
        if self.cfg.on(3) && !self.sourced.load(Ordering::Acquire) {
            return self.build(f).map(Arc::new);
        }
        self.built.get_or_init(|| self.build(f).map(Arc::new)).clone()
    }
}

impl Shapes for FunnelGen {
    fn draw(&self, f: &Frame, pen: &mut dyn Draw) -> bool {
        let Ok(notes) = self.built(f) else {
            return true;
        };
        for &(s, e, k, sb) in notes.iter() {
            let b = Brush { sub: (i64::from(f.brush.sub) + sb).rem_euclid(4096) as u32, ..f.brush };
            if e > s && !pen.note(s, e, k, b) {
                return false;
            }
        }
        true
    }

    /// Every column of every row, for each funnel, wall and half: made
    /// without building the notes (this runs on the UI thread).
    fn bound(&self, f: &Frame) -> u64 {
        let c = &self.cfg;
        let rows = u64::from(f.hi - f.lo) + 2;
        let columns = STEP_CAP as u64 + 2;
        let funnels = if c.on(21) { 16 } else { 1 } * if c.on(13) { 8 } else { 1 };
        // Both halves of a dual funnel; a density gradient cuts each row's runs again.
        rows * columns * funnels * if c.on(20) { 2 } else { 1 } * if c.on(16) { 2 } else { 1 }
    }

    fn source(&self, src: &Source, f: &Frame) -> Result<(), TransformError> {
        if self.cfg.on(3) {
            let mut v: Vec<(u64, u64, u8)> = src.notes.iter().map(|n| (n.start, n.end(), n.pitch)).collect();
            v.sort_unstable();
            v.truncate(MAX_LINES);
            if let Ok(mut l) = self.lines.lock() {
                *l = Some(v);
            }
            self.sourced.store(true, Ordering::Release);
        }
        self.built(f).map(|_| ())
    }
}

fn funnel_build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let mut on = [false; 21];
    for (k, (id, _, _)) in FUNCTIONS.iter().enumerate() {
        on[k] = p.flag(id);
    }
    let mut vals = FastMap::default();
    let mut choices = FastMap::default();
    for s in p.specs {
        match s.kind {
            ParamKind::Float { .. } => {
                vals.insert(s.key, p.float(s.key));
            }
            ParamKind::Int { .. } => {
                vals.insert(s.key, p.int(s.key) as f64);
            }
            ParamKind::Choice(_) => {
                choices.insert(s.key, p.choice(s.key));
            }
            _ => {}
        }
    }
    let formula = if on[14] {
        Some(
            Expr::parse_vars(&p.text("c15_formula.f"), &["u"])
                .map_err(|e| TransformError::Invalid(format!("Opening f(u): {e}.")))?,
        )
    } else {
        None
    };
    let g = FunnelGen {
        cfg: Cfg {
            on,
            line: p.float("funnel.line").clamp(1.0, 95.0),
            vals,
            choices,
            bends_list: p.list("c18_bends.points"),
            formula,
        },
        built: OnceLock::new(),
        lines: Mutex::new(None),
        sourced: AtomicBool::new(false),
    };
    if !g.cfg.on(3) {
        let f = Frame::of(p, b.ctx, b.stats);
        g.built(&f)?;
    }
    super::kernel(p, b, g)
}
