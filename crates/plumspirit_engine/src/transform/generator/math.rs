//! Math Functions — Generator (v1.2 contract §015, `gen.math`): notes from formulas in the shared expression language
//! (`editor::expr`, V12-EXPR-01) on the shared generator engine (the generation box, the resolution grid, Preview,
//! presets, one Undo step).
//!
//! Formulas work in **box fractions**: `t` (or `x`) runs from 0 at the box's start to 1 at its end, `p` (or `y`) from 0
//! at its lowest key to 1 at its highest; the constants `a` – `d` are the tool's settings; `i`, `n` and `k` are an
//! index, a count and a function's own variable where it says so. Every function also understands the v1.2 language:
//! `if`, `piecewise`, comparisons, `lerp`, `smoothstep`, `rand(seed, i)`, `deriv`, `integral` …
//!
//! **The base** (no function on): the waveform `y = F(t)` (Formula) sampled at `Samples` even steps and joined by
//! strokes on the grid. A function that is on **replaces** the base; several functions draw together, in catalog order.
//! The 21 functions (ids `c01_…` – `c21_…`, controls `<id>.<name>`):
//!
//! | | Function | What it draws |
//! |---|---|---|
//! | c01 | Cartesian parametric | the curve (X(t), Y(t)) |
//! | c02 | Time-domain waveform | one note per grid step at key F(t) |
//! | c03 | Pitch-domain inverse | one note per key at time G(p) |
//! | c04 | Polar | radius R(t) at angle 2π·turns·t about the box's centre |
//! | c05 | Implicit contour | the line where F(t, p) = 0 (marching squares) |
//! | c06 | Inequality region | every cell where F(t, p) > threshold, as runs |
//! | c07 | Recurrence | x(k+1) = G(x, k) from x(0), one note per step |
//! | c08 | Modular lattice | cells where (A·column + B·row) mod M = R |
//! | c09 | Piecewise curve | three formulas on t < B1, t < B2, the rest |
//! | c10 | Superposition | Σ amp(k)·sin(2π·k·f·t), normalized |
//! | c11 | FM / PM | sin(2π·fc·t + I(t)·sin(2π·fm·t)) |
//! | c12 | Escape-time fractal | Mandelbrot / Julia cells escaping late |
//! | c13 | Cellular automaton | an elementary rule, one generation per step |
//! | c14 | Chaotic attractor | Clifford / De Jong points, normalized |
//! | c15 | Probability sampler | seeded samples weighted by W(t, p) |
//! | c16 | Derivative / integral | F′(t) or ∫₀ᵗ F, normalized |
//! | c17 | Streamlines | paths along the vector field (U, V) |
//! | c18 | Ribbon | a band of half-width W(t) around C(t), filled |
//! | c19 | Tiling | a tile formula repeated with a phase per tile |
//! | c20 | Cross-track map | the selected notes moved by (X′(x, y), Y′(x, y)) |
//! | c21 | Multi-output map | n notes, start / key / gate / velocity / Subchannel by formulas |
//!
//! Everything is bounded before it is drawn (samples, cells, iterations and points have caps named in sentences); only
//! c13 (random start) and c15 draw random values, from the Seed. A formula without a value somewhere refuses the run
//! with a sentence naming it — except c07, whose sequence simply ends where it leaves the finite numbers.

use super::super::param::*;
use super::super::registry::{BuildCtx, ToolDef, ToolSpec};
use super::super::rng::Rng;
use super::super::source::Source;
use super::super::{Kernel, TransformError};
use super::path::most_notes;
use super::pen::{Brush, Draw};
use super::{Frame, Shapes};
use crate::editor::expr::Expr;
use crate::midi::group_digits;
use crate::transform::shared::fast_hash::FastSet;
use std::f64::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const MATH: ToolDef = ToolDef { id: "gen.math", spec: math_spec, build: math_build };

/// The 21 functions (catalog id, name, order).
pub const FUNCTIONS: &[(&str, &str, u16)] = &[
    ("c01_cartesian", "Cartesian Parametric Plot", 10),
    ("c02_waveform", "Time-Domain Waveform", 20),
    ("c03_inverse", "Pitch-Domain Inverse Sampling", 30),
    ("c04_polar", "Polar Parametric Plot", 40),
    ("c05_contour", "Implicit Contour", 50),
    ("c06_region", "Inequality Filled Region", 60),
    ("c07_recurrence", "Iterated Recurrence", 70),
    ("c08_lattice", "Modular Lattice", 80),
    ("c09_piecewise", "Piecewise Conditional Curve", 90),
    ("c10_superposition", "Wave Superposition", 100),
    ("c11_modulation", "Frequency / Phase Modulation", 110),
    ("c12_fractal", "Fractal Escape-Time Field", 120),
    ("c13_automaton", "Cellular-Automaton Rows", 130),
    ("c14_attractor", "Chaotic Attractor Projection", 140),
    ("c15_density", "Probability-Density Sampler", 150),
    ("c16_calculus", "Derivative / Integral Trajectory", 160),
    ("c17_streamlines", "Vector-Field Streamlines", 170),
    ("c18_ribbon", "Path Envelope / Ribbon", 180),
    ("c19_tiling", "Note-Art Tiling", 190),
    ("c20_cross_track", "Cross-Track Function Map", 200),
    ("c21_multi_output", "Multi-Output Math Map", 210),
];

/// The formulas' variables, in evaluation order.
pub const VARS: [&str; 11] = ["t", "p", "x", "y", "i", "n", "k", "a", "b", "c", "d"];
const T: usize = 0;
const P: usize = 1;
const X: usize = 2;
const Y: usize = 3;
const I: usize = 4;
const N: usize = 5;
const K: usize = 6;

/// Most samples of one curve.
pub const SAMPLE_CAP: usize = 16_384;
/// Most cells of one field (columns × rows).
pub const CELL_CAP: u64 = 4_000_000;
/// Most shapes (points, notes) one run builds.
pub const SHAPE_CAP: usize = 2_000_000;
/// Most iterations of one escape-time cell.
pub const ITER_CAP: i64 = 1_000;

const KINDS: &[&str] = &["Clifford", "De Jong"];
const CALCULUS: &[&str] = &["Derivative F′(t)", "Integral ∫₀ᵗ F"];
const STARTS: &[&str] = &["One cell in the middle", "Random (Seed)"];
const SETS: &[&str] = &["Mandelbrot", "Julia"];

fn math_spec() -> ToolSpec {
    let own = vec![
        super::seed_spec(),
        text("math.f", "Formula F(t)", 1000, "0.5 + 0.5*sin(2*pi*a*t)")
            .help("The base waveform: the key at time t as a share of the box's height (0 its lowest key, 1 its highest)."),
        text("math.attrs", "Attributes (one line)", 2000, "").help(
            "One line of named formulas, e.g. `x = t; y = 0.5 + 0.4*sin(2*pi*t); vel = 64 + 50*t; gate = 0.8; sub = floor(4*t)`. x, y (box fractions, from t, i, n) replace the curve when no function is on; vel (1–127), gate (0–1) and sub (0–4095) shape every note from the point's t, x, y. Empty: off.",
        ),
        int("math.samples", "Samples", 2, SAMPLE_CAP as i64, 256)
            .help("Even steps of t from the box's start to its end, joined by strokes (curves of every function)."),
        float("math.a", "Constant a", -1e6, 1e6, 2.0, "").help("The value of a in every formula."),
        float("math.b", "Constant b", -1e6, 1e6, 1.0, "").help("The value of b in every formula."),
        float("math.c", "Constant c", -1e6, 1e6, 0.0, "").help("The value of c in every formula."),
        float("math.d", "Constant d", -1e6, 1e6, 0.0, "").help("The value of d in every formula."),
        flag("c01_cartesian", "Cartesian Parametric Plot", false),
        text("c01_cartesian.x", "X(t)", 1000, "0.5 + 0.45*sin(3*2*pi*t)")
            .help("The point's time as a share of the box's width, for t from 0 to 1."),
        text("c01_cartesian.y", "Y(t)", 1000, "0.5 + 0.45*sin(4*2*pi*t)")
            .help("The point's key as a share of the box's height."),
        flag("c02_waveform", "Time-Domain Waveform", false),
        text("c02_waveform.f", "Key F(t)", 1000, "0.5 + 0.45*sin(2*pi*3*t)")
            .help("One note per grid step at this key (a share of the box's height); a value outside 0 – 1 leaves the step empty."),
        flag("c03_inverse", "Pitch-Domain Inverse Sampling", false),
        text("c03_inverse.g", "Time G(p)", 1000, "0.5 + 0.4*sin(2*pi*p)")
            .help("One note per key of the box, at this time (a share of the box's width) for the key's height p."),
        int("c03_inverse.len", "Note length (steps)", 1, 4096, 1).help("Each note's length in grid steps."),
        flag("c04_polar", "Polar Parametric Plot", false),
        text("c04_polar.r", "R(t)", 1000, "0.3 + 0.15*cos(5*2*pi*t)")
            .help("The radius (1 reaches the box's edge from its center) at angle 2π·turns·t."),
        float("c04_polar.turns", "Turns", 0.01, 1000.0, 1.0, "").help("How many times the angle goes round while t runs from 0 to 1."),
        flag("c05_contour", "Implicit Contour", false),
        text("c05_contour.f", "F(t, p)", 1000, "(t-0.5)^2 + (p-0.5)^2 - 0.1")
            .help("The contour is where this is 0: drawn across a grid of cells (marching squares)."),
        int("c05_contour.res", "Cells across", 2, 1024, 64).help("Grid cells across each side of the box."),
        flag("c06_region", "Inequality Filled Region", false),
        text("c06_region.f", "F(t, p)", 1000, "sin(6*pi*t)*cos(4*pi*p)")
            .help("Every grid step and key where this is above the threshold sounds (neighboring steps join into one note)."),
        float("c06_region.thr", "Threshold", -1e6, 1e6, 0.0, "").help("The value F must pass."),
        flag("c07_recurrence", "Iterated Recurrence", false),
        text("c07_recurrence.g", "Next x = G(x, k)", 1000, "3.9*x*(1 - x)")
            .help("The next value from the current one (x) and the step number (k); keys follow x (a share of the box's height, kept inside it)."),
        float("c07_recurrence.x0", "Start value x(0)", -1e6, 1e6, 0.3, ""),
        int("c07_recurrence.n", "Steps", 1, 65_536, 64).help("Values in time order across the box, each one a note."),
        flag("c08_lattice", "Modular Lattice", false),
        int("c08_lattice.a", "Column factor A", -1000, 1000, 1),
        int("c08_lattice.b", "Row factor B", -1000, 1000, 2),
        int("c08_lattice.m", "Modulus M", 1, 1000, 5).help("Cells where (A·column + B·row) mod M equals R sound."),
        int("c08_lattice.r", "Residue R", 0, 999, 0),
        flag("c09_piecewise", "Piecewise Conditional Curve", false),
        text("c09_piecewise.f1", "F1 (t below B1)", 1000, "0.2 + t"),
        text("c09_piecewise.f2", "F2 (t below B2)", 1000, "0.9 - (t - 0.33)"),
        text("c09_piecewise.f3", "F3 (the rest)", 1000, "0.3 + 0.2*sin(40*t)"),
        float("c09_piecewise.b1", "Boundary B1", 0.0, 1.0, 0.33, ""),
        float("c09_piecewise.b2", "Boundary B2", 0.0, 1.0, 0.66, ""),
        flag("c10_superposition", "Wave Superposition", false),
        int("c10_superposition.h", "Harmonics", 1, 256, 5),
        text("c10_superposition.amp", "Amplitude of harmonic k", 1000, "1/k")
            .help("Each harmonic's amplitude (k = 1, 2, …); the sum is scaled to fill the box."),
        float("c10_superposition.freq", "Base cycles across the box", 0.01, 10_000.0, 2.0, ""),
        flag("c11_modulation", "Frequency / Phase Modulation", false),
        float("c11_modulation.fc", "Carrier cycles", 0.0, 10_000.0, 2.0, ""),
        float("c11_modulation.fm", "Modulator cycles", 0.0, 10_000.0, 6.0, ""),
        text("c11_modulation.index", "Index I(t)", 1000, "3*t").help("How far the modulator bends the carrier's phase at time t."),
        flag("c12_fractal", "Fractal Escape-Time Field", false),
        choice("c12_fractal.set", "Set", SETS, 0),
        float("c12_fractal.cx", "Center (real)", -10.0, 10.0, -0.5, ""),
        float("c12_fractal.cy", "Center (imaginary)", -10.0, 10.0, 0.0, ""),
        float("c12_fractal.span", "Width", 1e-9, 100.0, 3.0, "").help("How much of the complex plane the box's width shows."),
        int("c12_fractal.iter", "Iterations", 1, ITER_CAP, 48),
        int("c12_fractal.thr", "Sounds from iteration", 0, ITER_CAP, 12).help("A cell sounds when it escapes this late or never."),
        float("c12_fractal.jx", "Julia constant (real)", -10.0, 10.0, -0.8, ""),
        float("c12_fractal.jy", "Julia constant (imaginary)", -10.0, 10.0, 0.156, ""),
        flag("c13_automaton", "Cellular-Automaton Rows", false),
        int("c13_automaton.rule", "Rule (0–255)", 0, 255, 90),
        choice("c13_automaton.start", "First generation", STARTS, 0),
        flag("c14_attractor", "Chaotic Attractor Projection", false),
        choice("c14_attractor.kind", "Attractor", KINDS, 0),
        float("c14_attractor.a", "a", -10.0, 10.0, -1.4, ""),
        float("c14_attractor.b", "b", -10.0, 10.0, 1.6, ""),
        float("c14_attractor.c", "c", -10.0, 10.0, 1.0, ""),
        float("c14_attractor.d", "d", -10.0, 10.0, 0.7, ""),
        int("c14_attractor.n", "Points", 1, 1_000_000, 3000),
        flag("c15_density", "Probability-Density Sampler", false),
        text("c15_density.w", "Weight W(t, p)", 1000, "exp(-((t-0.5)^2 + (p-0.5)^2)*20)")
            .help("How likely each grid step and key is (negative counts as 0)."),
        int("c15_density.n", "Samples", 1, 1_000_000, 200),
        flag("c16_calculus", "Derivative / Integral Trajectory", false),
        choice("c16_calculus.mode", "Draw", CALCULUS, 0),
        text("c16_calculus.f", "F(t)", 1000, "sin(2*pi*2*t) + t"),
        flag("c17_streamlines", "Vector-Field Streamlines", false),
        text("c17_streamlines.u", "U(x, y) (time)", 1000, "y - 0.5"),
        text("c17_streamlines.v", "V(x, y) (key)", 1000, "-(x - 0.5)"),
        int("c17_streamlines.seeds", "Lines", 1, 256, 6),
        int("c17_streamlines.steps", "Steps per line", 1, 100_000, 600),
        float("c17_streamlines.h", "Step size", 1e-6, 1.0, 0.01, ""),
        flag("c18_ribbon", "Path Envelope / Ribbon", false),
        text("c18_ribbon.c", "Center C(t)", 1000, "0.5 + 0.3*sin(2*pi*t)"),
        text("c18_ribbon.w", "Half-width W(t)", 1000, "0.04 + 0.1*t"),
        flag("c19_tiling", "Note-Art Tiling", false),
        int("c19_tiling.tiles", "Tiles", 1, 4096, 4),
        text("c19_tiling.f", "Tile F(t)", 1000, "t*t").help("The key across one tile (t from 0 to 1 inside it)."),
        text("c19_tiling.phase", "Phase of tile i", 1000, "0.25*i").help("Added to the tile's keys (wrapped into the box)."),
        flag("c20_cross_track", "Cross-Track Function Map", false),
        text("c20_cross_track.x", "X′(x, y)", 1000, "x"),
        text("c20_cross_track.y", "Y′(x, y)", 1000, "1 - y"),
        flag("c21_multi_output", "Multi-Output Math Map", false),
        int("c21_multi_output.n", "Notes (n)", 1, 1_000_000, 32),
        text("c21_multi_output.start", "Start (i, n)", 1000, "i/n"),
        text("c21_multi_output.key", "Key (i, n)", 1000, "0.5 + 0.4*sin(2*pi*i/n)"),
        text("c21_multi_output.gate", "Gate in steps (i, n)", 1000, "1 + i % 3"),
        text("c21_multi_output.vel", "Velocity (i, n)", 1000, "40 + 80*i/n"),
        text("c21_multi_output.sub", "Subchannel offset (i, n)", 1000, "i % 2"),
    ];
    let mut own = own;
    with_help(&mut own, HELP);
    super::spec(
        "gen.math",
        "Math Functions — Generator",
        "Generates notes from formulas: a waveform across the generation box to start from (where, length and pitch range above), sampled in t and joined on the resolution grid.",
        own,
        FUNCTIONS,
    )
}

const HELP: &[(&str, &str)] = &[
    ("c01_cartesian.x", "The point's time as a share of the box's width, for t from 0 to 1."),
    ("c01_cartesian.y", "The point's key as a share of the box's height (x holds X(t) here)."),
    ("c02_waveform.f", "The key for each grid step's time t, as a share of the box's height."),
    ("c03_inverse.g", "The time for each key's height p, as a share of the box's width."),
    ("c04_polar.r", "The radius at angle 2π·turns·t (k holds the angle); 1 reaches the box's edge."),
    ("c05_contour.f", "A formula of time t and key p; the contour is where it is 0."),
    ("c06_region.f", "A formula of time t and key p; cells above the threshold sound."),
    ("c07_recurrence.g", "The next value from the current one x and the step k."),
    ("c07_recurrence.x0", "The first value of the sequence."),
    ("c08_lattice.a", "How much each column adds before the modulus."),
    ("c08_lattice.b", "How much each row (key) adds before the modulus."),
    ("c08_lattice.r", "The remainder that sounds."),
    ("c09_piecewise.f1", "The key for times before Boundary B1."),
    ("c09_piecewise.f2", "The key for times from B1 to Boundary B2."),
    ("c09_piecewise.f3", "The key for times from B2 to the end."),
    ("c09_piecewise.b1", "Where F1 ends and F2 begins (a share of the box's width)."),
    ("c09_piecewise.b2", "Where F2 ends and F3 begins (a share of the box's width)."),
    ("c10_superposition.h", "How many harmonics are added."),
    ("c10_superposition.freq", "How many cycles the first harmonic makes across the box."),
    ("c11_modulation.fc", "How many cycles the carrier makes across the box."),
    ("c11_modulation.fm", "How many cycles the modulator makes across the box."),
    ("c12_fractal.set", "Mandelbrot (each cell is a constant) or Julia (one constant, each cell a start)."),
    ("c12_fractal.cx", "The real part at the box's center."),
    ("c12_fractal.cy", "The imaginary part at the box's center."),
    ("c12_fractal.iter", "The most iterations per cell."),
    ("c12_fractal.jx", "The Julia constant's real part."),
    ("c12_fractal.jy", "The Julia constant's imaginary part."),
    ("c13_automaton.rule", "The elementary rule number (Wolfram's numbering), 90 draws a Sierpinski triangle."),
    ("c13_automaton.start", "One live cell in the middle, or a random first generation from the Seed."),
    ("c14_attractor.kind", "Which attractor's equations are iterated."),
    ("c14_attractor.a", "The attractor's parameter a."),
    ("c14_attractor.b", "The attractor's parameter b."),
    ("c14_attractor.c", "The attractor's parameter c."),
    ("c14_attractor.d", "The attractor's parameter d."),
    ("c14_attractor.n", "How many points are computed (each grid cell sounds once)."),
    ("c15_density.w", "How likely each grid step and key is; negative values count as 0."),
    ("c15_density.n", "How many samples are drawn (a cell drawn twice sounds once)."),
    ("c16_calculus.mode", "The slope of F, or the running area under it from the box's start."),
    ("c16_calculus.f", "The formula whose slope or area is drawn."),
    ("c17_streamlines.u", "How fast a path moves in time at the point (x, y)."),
    ("c17_streamlines.v", "How fast a path moves in key at the point (x, y)."),
    ("c17_streamlines.seeds", "How many paths start."),
    ("c17_streamlines.steps", "The most steps of one path (it also ends at the box's edge)."),
    ("c17_streamlines.h", "How far one step goes along the field."),
    ("c18_ribbon.c", "The band's center key at time t."),
    ("c18_ribbon.w", "Half the band's height at time t (shares of the box's height)."),
    ("c19_tiling.tiles", "How many copies of the tile across the box."),
    ("c20_cross_track.x", "The new time from the note's time x and key y (shares of the box)."),
    ("c20_cross_track.y", "The new key from the note's time x and key y (shares of the box)."),
    ("c21_multi_output.n", "How many notes are made (i runs from 0 to n − 1)."),
    ("c21_multi_output.start", "Each note's start as a share of the box's width."),
    ("c21_multi_output.key", "Each note's key as a share of the box's height."),
    ("c21_multi_output.gate", "Each note's length in grid steps."),
    ("c21_multi_output.vel", "Each note's velocity (1–127)."),
    ("c21_multi_output.sub", "Added to the box's Subchannel for each note."),
    ("c01_cartesian", "A curve given by two formulas: time X(t) and key Y(t), for t from 0 to 1."),
    ("c02_waveform", "A note on every grid step at the key the formula gives for that time."),
    ("c03_inverse", "The other way round: for every key of the box, a note at the time the formula gives."),
    ("c04_polar", "A curve around the box's center: the radius as a formula of the angle."),
    ("c05_contour", "The line where a formula of time and key is zero, traced over a grid."),
    ("c06_region", "Fills every step and key where a formula of time and key is above a threshold."),
    ("c07_recurrence", "A sequence: each value comes from the one before (logistic map by default)."),
    ("c08_lattice", "A grid pattern from modular arithmetic on column and row numbers."),
    ("c09_piecewise", "Three formulas, each for its own part of the box's time."),
    ("c10_superposition", "A sum of sine harmonics with amplitudes from a formula."),
    ("c11_modulation", "A carrier sine whose phase is bent by a modulator (FM)."),
    ("c12_fractal", "The Mandelbrot or a Julia set: cells that escape late or never sound."),
    ("c13_automaton", "An elementary cellular automaton: keys are cells, each grid step a generation."),
    ("c14_attractor", "Points of a chaotic attractor, scaled to the box."),
    ("c15_density", "Seeded random notes, more where the weight formula is larger."),
    ("c16_calculus", "The slope or the running area of a formula, scaled to the box."),
    ("c17_streamlines", "Paths that follow a vector field from evenly spread starts."),
    ("c18_ribbon", "A band around a center line, its width a formula, filled with notes."),
    ("c19_tiling", "A tile formula repeated across the box, each copy shifted by its phase."),
    (
        "c20_cross_track",
        "The selected notes (else the base waveform's points) moved by two formulas of their time x and key y.",
    ),
    ("c21_multi_output", "n notes, each with its own start, key, gate, velocity and Subchannel formula."),
];

/// One formula and its control's label (for sentences).
struct F {
    e: Expr,
    name: &'static str,
}

impl F {
    fn eval(&self, v: &[f64; 11]) -> Result<f64, TransformError> {
        self.e
            .eval_vars(v)
            .map_err(|e| TransformError::Invalid(format!("{}: {}.", self.name, e.message.trim_end_matches('.'))))
    }
}

fn formula(p: &Params, key: &'static str, name: &'static str) -> Result<F, TransformError> {
    Expr::parse_vars(&p.text(key), &VARS)
        .map(|e| F { e, name })
        .map_err(|e| TransformError::Invalid(format!("{name}: {e}.")))
}

/// What a run draws, in box fractions (u: time 0 – 1, v: key 0 – 1).
#[derive(Clone, Debug, PartialEq)]
enum Shape {
    Line(Vec<(f64, f64)>),
    /// A note `[u0, u1)` at key `v` with its own brush (None: the box's).
    Note {
        u0: f64,
        u1: f64,
        v: f64,
        brush: Option<Brush>,
    },
    Fill(Vec<(f64, f64)>),
    /// v1.4 (P14-MATH-02): a polyline whose segment i is drawn with
    /// `brushes[i]` (the one-line attributes evaluated at point i).
    Painted(Vec<(f64, f64)>, Vec<Brush>),
}

/// v1.4 (P14-MATH-01): the one-line multi-attribute formulas of `math.attrs` — `name = formula` parts separated by `;`.
#[derive(Default)]
struct Attrs {
    x: Option<F>,
    y: Option<F>,
    vel: Option<F>,
    gate: Option<F>,
    sub: Option<F>,
}

impl Attrs {
    /// The canonical grammar: `name = expression` parts separated by `;`
    /// (empty parts ignored); names x, y, vel, gate, sub, each at most once.
    fn parse(text: &str) -> Result<Attrs, TransformError> {
        let mut a = Attrs::default();
        for (k, part) in text.split(';').enumerate() {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let Some((name, rhs)) = part.split_once('=') else {
                return Err(TransformError::Invalid(format!(
                    "Attributes, part {}: write name = formula (x, y, vel, gate or sub).",
                    k + 1
                )));
            };
            let (slot, label): (&mut Option<F>, &'static str) = match name.trim() {
                "x" => (&mut a.x, "Attribute x"),
                "y" => (&mut a.y, "Attribute y"),
                "vel" => (&mut a.vel, "Attribute vel"),
                "gate" => (&mut a.gate, "Attribute gate"),
                "sub" => (&mut a.sub, "Attribute sub"),
                other => {
                    return Err(TransformError::Invalid(format!(
                        "Attributes: “{other}” is not an attribute (x, y, vel, gate or sub)."
                    )));
                }
            };
            if slot.is_some() {
                return Err(TransformError::Invalid(format!("Attributes: {} is given twice.", name.trim())));
            }
            let e = Expr::parse_vars(rhs, &VARS).map_err(|e| TransformError::Invalid(format!("{label}: {e}.")))?;
            *slot = Some(F { e, name: label });
        }
        Ok(a)
    }

    fn paints(&self) -> bool {
        self.vel.is_some() || self.gate.is_some() || self.sub.is_some()
    }

    /// The brush at a point (`v` holds its t, x, y, p, i, n).
    fn brush(&self, base: Brush, v: &[f64; 11]) -> Result<Brush, TransformError> {
        let mut b = base;
        if let Some(f) = &self.vel {
            b.vel = f.eval(v)?.round().clamp(1.0, 127.0) as u8;
        }
        if let Some(f) = &self.gate {
            b.gate = f.eval(v)?.clamp(0.01, 1.0);
        }
        if let Some(f) = &self.sub {
            let s = f.eval(v)?.round().clamp(0.0, 4095.0) as u32;
            b.sub = base.sub.saturating_add(s).min(4095);
        }
        Ok(b)
    }
}

struct Cfg {
    f: F,
    attrs: Attrs,
    samples: usize,
    consts: [f64; 4],
    seed: u64,
    on: [bool; 21],
    /// The settings, owned (the kernel outlives the build's `Params`).
    specs: Vec<ParamSpec>,
    set: ParamSet,
    keys: crate::model::project::KeyRange,
}

type Built = Result<Arc<Vec<Shape>>, TransformError>;

struct Math {
    cfg: Cfg,
    built: OnceLock<Built>,
    /// c20: the selected notes as box fractions (set by `source`, which comes after the first bound).
    refs: Mutex<Option<Vec<(f64, f64)>>>,
    sourced: AtomicBool,
}

fn frac01(x: f64) -> f64 {
    x - x.floor()
}

impl Math {
    fn vals(&self) -> [f64; 11] {
        let mut v = [0.0; 11];
        v[7..11].copy_from_slice(&self.cfg.consts);
        v
    }

    fn sample_line(
        &self, n: usize, mut at: impl FnMut(f64, &mut [f64; 11]) -> Result<Option<(f64, f64)>, TransformError>,
    ) -> Result<Vec<Shape>, TransformError> {
        let mut out = Vec::new();
        let mut cur: Vec<(f64, f64)> = Vec::new();
        let mut v = self.vals();
        for s in 0..n {
            let t = if n == 1 { 0.0 } else { s as f64 / (n - 1) as f64 };
            v[T] = t;
            v[X] = t;
            v[I] = s as f64;
            v[N] = n as f64;
            match at(t, &mut v)? {
                Some(pt) if pt.0.is_finite() && pt.1.is_finite() => cur.push(pt),
                _ => {
                    if cur.len() > 1 {
                        out.push(Shape::Line(std::mem::take(&mut cur)));
                    }
                    cur.clear();
                }
            }
        }
        if cur.len() > 1 {
            out.push(Shape::Line(cur));
        } else if let Some(&(u, v)) = cur.first() {
            out.push(Shape::Note { u0: u, u1: u, v, brush: None });
        }
        Ok(out)
    }

    /// Grid columns (resolution steps) and rows of the box, bounded.
    fn grid(&self, f: &Frame) -> Result<(u64, u64), TransformError> {
        let (cols, rows) = (f.steps(), f.rows());
        if cols.saturating_mul(rows) > CELL_CAP {
            return Err(TransformError::Invalid(format!(
                "The box has {} grid cells (steps × keys); a field function samples at most {}. Use a coarser resolution or a smaller box.",
                group_digits(cols.saturating_mul(rows)),
                group_digits(CELL_CAP)
            )));
        }
        Ok((cols, rows))
    }

    fn cell(cols: u64, rows: u64, c: u64, r: u64) -> Shape {
        Shape::Note {
            u0: c as f64 / cols as f64,
            u1: (c + 1) as f64 / cols as f64,
            v: if rows > 1 { r as f64 / (rows - 1) as f64 } else { 0.0 },
            brush: None,
        }
    }

    /// Runs of lit cells along time, one note each.
    fn runs(
        cols: u64, rows: u64, lit: impl Fn(u64, u64) -> Result<bool, TransformError>, out: &mut Vec<Shape>,
    ) -> Result<(), TransformError> {
        for r in 0..rows {
            let mut start: Option<u64> = None;
            for c in 0..=cols {
                let on = c < cols && lit(c, r)?;
                match (on, start) {
                    (true, None) => start = Some(c),
                    (false, Some(s)) => {
                        out.push(Shape::Note {
                            u0: s as f64 / cols as f64,
                            u1: c as f64 / cols as f64,
                            v: if rows > 1 { r as f64 / (rows - 1) as f64 } else { 0.0 },
                            brush: None,
                        });
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn build(&self, f: &Frame) -> Result<Vec<Shape>, TransformError> {
        let pp = Params { specs: &self.cfg.specs, set: &self.cfg.set, keys: self.cfg.keys };
        let p = &pp;
        let n = self.cfg.samples;
        let mut out: Vec<Shape> = Vec::new();
        let on = self.cfg.on;
        if !on.iter().any(|&b| b) {
            let ff = &self.cfg.f;
            let at = &self.cfg.attrs;
            out.extend(self.sample_line(n, |t, v| {
                let x = match &at.x {
                    Some(fx) => fx.eval(v)?,
                    None => t,
                };
                let y = match &at.y {
                    Some(fy) => fy.eval(v)?,
                    None => ff.eval(v)?,
                };
                Ok(Some((x, y)))
            })?);
            return self.painted(f, out);
        }
        let check = |out: &Vec<Shape>| -> Result<(), TransformError> {
            if out.len() > SHAPE_CAP {
                Err(TransformError::Invalid(format!(
                    "The functions make more than {} shapes; lower their counts or samples.",
                    group_digits(SHAPE_CAP as u64)
                )))
            } else {
                Ok(())
            }
        };
        if on[0] {
            let (fx, fy) = (formula(p, "c01_cartesian.x", "X(t)")?, formula(p, "c01_cartesian.y", "Y(t)")?);
            out.extend(self.sample_line(n, |_, v| {
                let x = fx.eval(v)?;
                v[X] = x;
                Ok(Some((x, fy.eval(v)?)))
            })?);
        }
        if on[1] {
            let ff = formula(p, "c02_waveform.f", "Key F(t)")?;
            let (cols, _) = self.grid(f)?;
            let mut v = self.vals();
            for c in 0..cols {
                let t = (c as f64 + 0.5) / cols as f64;
                v[T] = t;
                v[X] = t;
                v[I] = c as f64;
                v[N] = cols as f64;
                let y = ff.eval(&v)?;
                if (0.0..=1.0).contains(&y) {
                    out.push(Shape::Note {
                        u0: c as f64 / cols as f64,
                        u1: (c + 1) as f64 / cols as f64,
                        v: y,
                        brush: None,
                    });
                }
            }
        }
        if on[2] {
            let g = formula(p, "c03_inverse.g", "Time G(p)")?;
            let len = p.int("c03_inverse.len").max(1) as f64;
            let rows = f.rows();
            let cols = f.steps() as f64;
            let mut v = self.vals();
            for r in 0..rows {
                let y = if rows > 1 { r as f64 / (rows - 1) as f64 } else { 0.0 };
                v[P] = y;
                v[Y] = y;
                v[I] = r as f64;
                v[N] = rows as f64;
                let u = g.eval(&v)?;
                if (0.0..=1.0).contains(&u) {
                    out.push(Shape::Note { u0: u, u1: (u + len / cols).min(1.0), v: y, brush: None });
                }
            }
        }
        if on[3] {
            let r = formula(p, "c04_polar.r", "R(t)")?;
            let turns = p.float("c04_polar.turns");
            out.extend(self.sample_line(n, |t, v| {
                let th = TAU * turns * t;
                v[K] = th;
                let rad = r.eval(v)?;
                Ok(Some((0.5 + 0.5 * rad * th.cos(), 0.5 + 0.5 * rad * th.sin())))
            })?);
        }
        if on[4] {
            let ff = formula(p, "c05_contour.f", "F(t, p)")?;
            let res = p.int("c05_contour.res").clamp(2, 1024) as usize;
            let mut v = self.vals();
            let mut grid = vec![0.0f64; (res + 1) * (res + 1)];
            for j in 0..=res {
                for i in 0..=res {
                    let (t, y) = (i as f64 / res as f64, j as f64 / res as f64);
                    v[T] = t;
                    v[X] = t;
                    v[P] = y;
                    v[Y] = y;
                    grid[j * (res + 1) + i] = ff.eval(&v)?;
                }
            }
            let at = |i: usize, j: usize| grid[j * (res + 1) + i];
            for j in 0..res {
                for i in 0..res {
                    // Corners in order: (i,j) (i+1,j) (i+1,j+1) (i,j+1).
                    let c = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
                    let mut pts: Vec<(f64, f64)> = Vec::new();
                    for e in 0..4 {
                        let (a, b) = (c[e], c[(e + 1) % 4]);
                        let (fa, fb) = (at(a.0, a.1), at(b.0, b.1));
                        if (fa < 0.0) != (fb < 0.0) {
                            let s = fa / (fa - fb);
                            let x = a.0 as f64 + s * (b.0 as f64 - a.0 as f64);
                            let y = a.1 as f64 + s * (b.1 as f64 - a.1 as f64);
                            pts.push((x / res as f64, y / res as f64));
                        }
                    }
                    for pair in pts.chunks_exact(2) {
                        out.push(Shape::Line(vec![pair[0], pair[1]]));
                    }
                }
            }
            check(&out)?;
        }
        if on[5] {
            let ff = formula(p, "c06_region.f", "F(t, p)")?;
            let thr = p.float("c06_region.thr");
            let (cols, rows) = self.grid(f)?;
            let base = self.vals();
            Self::runs(
                cols,
                rows,
                |c, r| {
                    let mut v = base;
                    let t = (c as f64 + 0.5) / cols as f64;
                    let y = if rows > 1 { r as f64 / (rows - 1) as f64 } else { 0.0 };
                    (v[T], v[X], v[P], v[Y]) = (t, t, y, y);
                    Ok(ff.eval(&v)? > thr)
                },
                &mut out,
            )?;
            check(&out)?;
        }
        if on[6] {
            let g = formula(p, "c07_recurrence.g", "Next x = G(x, k)")?;
            let steps = p.int("c07_recurrence.n").max(1) as usize;
            let mut v = self.vals();
            let mut x = p.float("c07_recurrence.x0");
            for k in 0..steps {
                out.push(Shape::Note {
                    u0: k as f64 / steps as f64,
                    u1: (k + 1) as f64 / steps as f64,
                    v: x.clamp(0.0, 1.0),
                    brush: None,
                });
                v[X] = x;
                v[K] = k as f64;
                v[I] = k as f64;
                v[N] = steps as f64;
                // A sequence that leaves the finite numbers ends there.
                match g.eval(&v) {
                    Ok(next) => x = next,
                    Err(_) => break,
                }
            }
        }
        if on[7] {
            let (a, b) = (p.int("c08_lattice.a"), p.int("c08_lattice.b"));
            let m = p.int("c08_lattice.m").max(1);
            let r0 = p.int("c08_lattice.r").rem_euclid(m);
            let (cols, rows) = self.grid(f)?;
            for r in 0..rows {
                for c in 0..cols {
                    if (a * c as i64 + b * r as i64).rem_euclid(m) == r0 {
                        out.push(Self::cell(cols, rows, c, r));
                    }
                }
            }
            check(&out)?;
        }
        if on[8] {
            let fs = [
                formula(p, "c09_piecewise.f1", "F1")?,
                formula(p, "c09_piecewise.f2", "F2")?,
                formula(p, "c09_piecewise.f3", "F3")?,
            ];
            let (b1, b2) = (p.float("c09_piecewise.b1"), p.float("c09_piecewise.b2"));
            let seg = |t: f64| usize::from(t >= b1) + usize::from(t >= b2.max(b1));
            // A break between the segments: each one is its own line.
            for s in 0..3 {
                out.extend(
                    self.sample_line(n, |t, v| Ok((seg(t) == s).then(|| fs[s].eval(v)).transpose()?.map(|y| (t, y))))?,
                );
            }
        }
        if on[9] {
            let h = p.int("c10_superposition.h").clamp(1, 256) as usize;
            let amp = formula(p, "c10_superposition.amp", "Amplitude")?;
            let freq = p.float("c10_superposition.freq");
            let mut v = self.vals();
            let mut amps = Vec::with_capacity(h);
            for k in 1..=h {
                v[K] = k as f64;
                amps.push(amp.eval(&v)?);
            }
            let total: f64 = amps.iter().map(|a| a.abs()).sum::<f64>().max(1e-12);
            out.extend(self.sample_line(n, |t, _| {
                let s: f64 = amps.iter().enumerate().map(|(k, a)| a * (TAU * (k + 1) as f64 * freq * t).sin()).sum();
                Ok(Some((t, 0.5 + 0.45 * s / total)))
            })?);
        }
        if on[10] {
            let (fc, fm) = (p.float("c11_modulation.fc"), p.float("c11_modulation.fm"));
            let idx = formula(p, "c11_modulation.index", "Index I(t)")?;
            out.extend(self.sample_line(n, |t, v| {
                let i = idx.eval(v)?;
                Ok(Some((t, 0.5 + 0.45 * (TAU * fc * t + i * (TAU * fm * t).sin()).sin())))
            })?);
        }
        if on[11] {
            let (cols, rows) = self.grid(f)?;
            let julia = p.choice("c12_fractal.set") == 1;
            let (cx, cy, span) = (p.float("c12_fractal.cx"), p.float("c12_fractal.cy"), p.float("c12_fractal.span"));
            let iter = p.int("c12_fractal.iter").clamp(1, ITER_CAP);
            let thr = p.int("c12_fractal.thr").clamp(0, ITER_CAP);
            let (jx, jy) = (p.float("c12_fractal.jx"), p.float("c12_fractal.jy"));
            let hspan = span * rows as f64 / cols.max(1) as f64;
            Self::runs(
                cols,
                rows,
                |c, r| {
                    let re = cx + span * ((c as f64 + 0.5) / cols as f64 - 0.5);
                    let im = cy + hspan * ((r as f64 + 0.5) / rows as f64 - 0.5);
                    let (mut zx, mut zy, kx, ky) = if julia { (re, im, jx, jy) } else { (0.0, 0.0, re, im) };
                    let mut k = 0;
                    while k < iter && zx * zx + zy * zy <= 4.0 {
                        (zx, zy) = (zx * zx - zy * zy + kx, 2.0 * zx * zy + ky);
                        k += 1;
                    }
                    Ok(k >= thr)
                },
                &mut out,
            )?;
            check(&out)?;
        }
        if on[12] {
            let (cols, rows) = self.grid(f)?;
            let rule = p.int("c13_automaton.rule").clamp(0, 255) as u8;
            let mut cells = vec![false; rows as usize];
            if p.choice("c13_automaton.start") == 1 {
                let mut rng = Rng::new(self.cfg.seed ^ 0xCA11);
                for c in &mut cells {
                    *c = rng.unit() < 0.5;
                }
            } else {
                cells[rows as usize / 2] = true;
            }
            let mut lit = vec![vec![false; cols as usize]; rows as usize];
            for c in 0..cols as usize {
                for (r, &on) in cells.iter().enumerate() {
                    lit[r][c] = on;
                }
                let prev = cells.clone();
                for r in 0..rows as usize {
                    let l = r.checked_sub(1).is_some_and(|q| prev[q]);
                    let m = prev[r];
                    let rr = prev.get(r + 1).copied().unwrap_or(false);
                    let idx = (u8::from(l) << 2) | (u8::from(m) << 1) | u8::from(rr);
                    cells[r] = (rule >> idx) & 1 == 1;
                }
            }
            Self::runs(cols, rows, |c, r| Ok(lit[r as usize][c as usize]), &mut out)?;
            check(&out)?;
        }
        if on[13] {
            let (a, b, c, d) = (
                p.float("c14_attractor.a"),
                p.float("c14_attractor.b"),
                p.float("c14_attractor.c"),
                p.float("c14_attractor.d"),
            );
            let count = p.int("c14_attractor.n").clamp(1, 1_000_000) as usize;
            let dejong = p.choice("c14_attractor.kind") == 1;
            let (mut x, mut y) = (0.1f64, 0.1f64);
            let mut pts = Vec::with_capacity(count);
            for _ in 0..count + 100 {
                (x, y) = if dejong {
                    ((a * y).sin() - (b * x).cos(), (c * x).sin() - (d * y).cos())
                } else {
                    ((a * y).sin() + c * (a * x).cos(), (b * x).sin() + d * (b * y).cos())
                };
                pts.push((x, y));
            }
            let pts = &pts[100..];
            let (x0, x1) = pts.iter().fold((f64::MAX, f64::MIN), |m, q| (m.0.min(q.0), m.1.max(q.0)));
            let (y0, y1) = pts.iter().fold((f64::MAX, f64::MIN), |m, q| (m.0.min(q.1), m.1.max(q.1)));
            let (cols, rows) = self.grid(f)?;
            let mut seen = FastSet::default();
            for &(x, y) in pts {
                let u = (x - x0) / (x1 - x0).max(1e-12);
                let w = (y - y0) / (y1 - y0).max(1e-12);
                let cc = ((u * cols as f64) as u64).min(cols - 1);
                let rr = ((w * (rows - 1) as f64).round() as u64).min(rows - 1);
                if seen.insert((cc, rr)) {
                    out.push(Self::cell(cols, rows, cc, rr));
                }
            }
            check(&out)?;
        }
        if on[14] {
            let w = formula(p, "c15_density.w", "Weight W(t, p)")?;
            let count = p.int("c15_density.n").clamp(1, 1_000_000) as usize;
            let (cols, rows) = self.grid(f)?;
            let mut v = self.vals();
            let mut cdf = Vec::with_capacity((cols * rows) as usize);
            let mut total = 0.0;
            for r in 0..rows {
                for c in 0..cols {
                    let t = (c as f64 + 0.5) / cols as f64;
                    let y = if rows > 1 { r as f64 / (rows - 1) as f64 } else { 0.0 };
                    (v[T], v[X], v[P], v[Y]) = (t, t, y, y);
                    total += w.eval(&v)?.max(0.0);
                    cdf.push(total);
                }
            }
            if total > 0.0 {
                let mut rng = Rng::new(self.cfg.seed ^ 0xDE57);
                let mut seen = FastSet::default();
                for _ in 0..count {
                    let target = rng.unit() * total;
                    let k = cdf.partition_point(|&q| q <= target).min(cdf.len() - 1) as u64;
                    if seen.insert(k) {
                        out.push(Self::cell(cols, rows, k % cols, k / cols));
                    }
                }
            }
            check(&out)?;
        }
        if on[15] {
            let ff = formula(p, "c16_calculus.f", "F(t)")?;
            let integral = p.choice("c16_calculus.mode") == 1;
            let mut v = self.vals();
            let mut ys = Vec::with_capacity(n);
            let mut acc = 0.0;
            let mut prev: Option<(f64, f64)> = None;
            for s in 0..n {
                let t = if n == 1 { 0.0 } else { s as f64 / (n - 1) as f64 };
                let y = if integral {
                    v[T] = t;
                    v[X] = t;
                    let fy = ff.eval(&v)?;
                    if let Some((pt, py)) = prev {
                        acc += 0.5 * (fy + py) * (t - pt);
                    }
                    prev = Some((t, fy));
                    acc
                } else {
                    let h = 1e-5;
                    v[T] = t + h;
                    v[X] = t + h;
                    let hi = ff.eval(&v)?;
                    v[T] = t - h;
                    v[X] = t - h;
                    let lo = ff.eval(&v)?;
                    (hi - lo) / (2.0 * h)
                };
                ys.push((t, y));
            }
            let (lo, hi) = ys.iter().fold((f64::MAX, f64::MIN), |m, q| (m.0.min(q.1), m.1.max(q.1)));
            // A flat result (within the numerical differences' rounding)
            // stays flat, in the box's middle.
            let span = hi - lo;
            let flat = span <= 1e-6 * (1.0 + hi.abs().max(lo.abs()));
            out.push(Shape::Line(
                ys.into_iter().map(|(t, y)| (t, if flat { 0.5 } else { 0.05 + 0.9 * (y - lo) / span })).collect(),
            ));
        }
        if on[16] {
            let (fu, fv) = (formula(p, "c17_streamlines.u", "U(x, y)")?, formula(p, "c17_streamlines.v", "V(x, y)")?);
            let seeds = p.int("c17_streamlines.seeds").clamp(1, 256) as usize;
            let steps = p.int("c17_streamlines.steps").clamp(1, 100_000) as usize;
            let h = p.float("c17_streamlines.h");
            let mut v = self.vals();
            let field = |x: f64, y: f64, v: &mut [f64; 11]| -> Result<(f64, f64), TransformError> {
                (v[X], v[T], v[Y], v[P]) = (x, x, y, y);
                Ok((fu.eval(v)?, fv.eval(v)?))
            };
            for s in 0..seeds {
                let (mut x, mut y) = (0.5 + 0.45 * (s + 1) as f64 / (seeds + 1) as f64, 0.5);
                if seeds > 1 && s % 2 == 1 {
                    // Alternate starts on the left edge for fields that flow
                    // across the box.
                    (x, y) = (0.02, (s as f64 + 0.5) / seeds as f64);
                }
                let mut line = vec![(x, y)];
                for _ in 0..steps {
                    let (a, b) = field(x, y, &mut v)?;
                    let (mx, my) = (x + 0.5 * h * a, y + 0.5 * h * b);
                    let (c, d) = field(mx, my, &mut v)?;
                    (x, y) = (x + h * c, y + h * d);
                    if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                        break;
                    }
                    line.push((x, y));
                }
                if line.len() > 1 {
                    out.push(Shape::Line(line));
                }
            }
            check(&out)?;
        }
        if on[17] {
            let (fc, fw) = (formula(p, "c18_ribbon.c", "Center C(t)")?, formula(p, "c18_ribbon.w", "Half-width W(t)")?);
            let mut v = self.vals();
            let mut top = Vec::with_capacity(n);
            let mut bottom = Vec::with_capacity(n);
            for s in 0..n {
                let t = if n == 1 { 0.0 } else { s as f64 / (n - 1) as f64 };
                (v[T], v[X], v[I], v[N]) = (t, t, s as f64, n as f64);
                let (c, w) = (fc.eval(&v)?, fw.eval(&v)?.abs());
                top.push((t, c + w));
                bottom.push((t, c - w));
            }
            bottom.reverse();
            top.extend(bottom);
            out.push(Shape::Fill(top));
        }
        if on[18] {
            let tiles = p.int("c19_tiling.tiles").clamp(1, 4096) as usize;
            let (ft, fph) = (formula(p, "c19_tiling.f", "Tile F(t)")?, formula(p, "c19_tiling.phase", "Phase")?);
            let per = (n / tiles).max(2);
            let mut v = self.vals();
            for i in 0..tiles {
                v[I] = i as f64;
                v[N] = tiles as f64;
                let ph = fph.eval(&v)?;
                let mut line: Vec<(f64, f64)> = Vec::new();
                for s in 0..per {
                    let lt = s as f64 / (per - 1) as f64;
                    (v[T], v[X]) = (lt, lt);
                    let y = frac01(ft.eval(&v)? + ph);
                    let u = (i as f64 + lt) / tiles as f64;
                    if let Some(&(_, py)) = line.last()
                        && (y - py).abs() > 0.5
                    {
                        out.push(Shape::Line(std::mem::take(&mut line)));
                    }
                    line.push((u, y));
                }
                if line.len() > 1 {
                    out.push(Shape::Line(line));
                }
            }
            check(&out)?;
        }
        if on[19] {
            let (fx, fy) = (formula(p, "c20_cross_track.x", "X′(x, y)")?, formula(p, "c20_cross_track.y", "Y′(x, y)")?);
            let refs =
                self.refs.lock().map(|r| r.clone()).unwrap_or_default().filter(|r| !r.is_empty()).unwrap_or_else(
                    || {
                        // No selection: the base waveform's points.
                        let mut v = self.vals();
                        (0..n)
                            .filter_map(|s| {
                                let t = if n == 1 { 0.0 } else { s as f64 / (n - 1) as f64 };
                                v[T] = t;
                                self.cfg.f.eval(&v).ok().map(|y| (t, y))
                            })
                            .collect()
                    },
                );
            let cols = f.steps() as f64;
            let mut v = self.vals();
            for (k, &(x, y)) in refs.iter().enumerate() {
                (v[X], v[Y], v[T], v[P], v[I], v[N]) = (x, y, x, y, k as f64, refs.len() as f64);
                let (u, w) = (fx.eval(&v)?, fy.eval(&v)?);
                if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&w) {
                    out.push(Shape::Note { u0: u, u1: (u + 1.0 / cols).min(1.0), v: w, brush: None });
                }
            }
            check(&out)?;
        }
        if on[20] {
            let count = p.int("c21_multi_output.n").clamp(1, 1_000_000) as usize;
            let fs = [
                formula(p, "c21_multi_output.start", "Start")?,
                formula(p, "c21_multi_output.key", "Key")?,
                formula(p, "c21_multi_output.gate", "Gate")?,
                formula(p, "c21_multi_output.vel", "Velocity")?,
                formula(p, "c21_multi_output.sub", "Subchannel offset")?,
            ];
            let cols = f.steps() as f64;
            let mut v = self.vals();
            for i in 0..count {
                (v[I], v[N]) = (i as f64, count as f64);
                let u = fs[0].eval(&v)?;
                let y = fs[1].eval(&v)?;
                if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&y) {
                    continue;
                }
                let gate = fs[2].eval(&v)?.max(0.0);
                let vel = fs[3].eval(&v)?.round().clamp(1.0, 127.0) as u8;
                let sub = fs[4].eval(&v)?.round().clamp(0.0, 4095.0) as u32;
                out.push(Shape::Note {
                    u0: u,
                    u1: (u + gate.max(1.0) / cols).min(1.0 + 1.0 / cols),
                    v: y,
                    brush: Some(Brush { vel, gate: f.brush.gate, sub: f.brush.sub.saturating_add(sub).min(4095) }),
                });
            }
            check(&out)?;
        }
        self.painted(f, out)
    }

    /// v1.4 (P14-MATH-02): the one-line attributes applied to the shapes — lines get a brush per segment (evaluated
    /// where each segment starts), notes their own, filled shapes become their rows (one brush per row).
    fn painted(&self, f: &Frame, shapes: Vec<Shape>) -> Result<Vec<Shape>, TransformError> {
        let at = &self.cfg.attrs;
        if !at.paints() {
            return Ok(shapes);
        }
        let mut v = self.vals();
        let mut out = Vec::with_capacity(shapes.len());
        let set = |v: &mut [f64; 11], u: f64, y: f64, i: usize, n: usize| {
            v[T] = u;
            v[X] = u;
            v[Y] = y;
            v[P] = y;
            v[I] = i as f64;
            v[N] = n as f64;
        };
        let count = shapes.len();
        for (si, s) in shapes.into_iter().enumerate() {
            match s {
                Shape::Line(l) => {
                    let mut b = Vec::with_capacity(l.len());
                    for (i, &(u, y)) in l.iter().enumerate() {
                        set(&mut v, u, y, i, l.len());
                        b.push(at.brush(f.brush, &v)?);
                    }
                    out.push(Shape::Painted(l, b));
                }
                Shape::Note { u0, u1, v: y, brush } => {
                    set(&mut v, u0, y, si, count);
                    let br = at.brush(brush.unwrap_or(f.brush), &v)?;
                    out.push(Shape::Note { u0, u1, v: y, brush: Some(br) });
                }
                Shape::Fill(poly) => {
                    // Even–odd spans at each row's centre (as the pen fills).
                    let rows = f.rows();
                    for r in 0..rows {
                        let y = if rows > 1 { r as f64 / (rows - 1) as f64 } else { 0.0 };
                        let mut xs: Vec<f64> = Vec::new();
                        for k in 0..poly.len() {
                            let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
                            if (a.1 <= y && b.1 > y) || (b.1 <= y && a.1 > y) {
                                xs.push(a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0));
                            }
                        }
                        xs.sort_by(f64::total_cmp);
                        for pair in xs.chunks_exact(2) {
                            set(&mut v, pair[0], y, r as usize, rows as usize);
                            let br = at.brush(f.brush, &v)?;
                            out.push(Shape::Note { u0: pair[0], u1: pair[1], v: y, brush: Some(br) });
                        }
                    }
                }
                other => out.push(other),
            }
        }
        if out.len() > SHAPE_CAP {
            return Err(TransformError::Invalid(format!(
                "The attributes split the shapes into more than {} parts; lower the samples or rows.",
                group_digits(SHAPE_CAP as u64)
            )));
        }
        Ok(out)
    }

    /// The shapes; kept once final (c20: after the selection is known).
    fn built(&self, f: &Frame) -> Built {
        if self.cfg.on[19] && !self.sourced.load(Ordering::Acquire) {
            return self.build(f).map(Arc::new);
        }
        self.built.get_or_init(|| self.build(f).map(Arc::new)).clone()
    }
}

/// Box fractions → (ticks, rows), kept inside the box.
fn place(f: &Frame, u: f64, v: f64) -> (f64, f64) {
    (f.x(u.clamp(0.0, 1.0)), f.y(v.clamp(0.0, 1.0)))
}

impl Shapes for Math {
    fn draw(&self, f: &Frame, pen: &mut dyn Draw) -> bool {
        let Ok(shapes) = self.built(f) else {
            return true;
        };
        let mut pts: Vec<(f64, f64)> = Vec::new();
        for s in shapes.iter() {
            let ok = match s {
                Shape::Line(l) => {
                    pts.clear();
                    pts.extend(l.iter().map(|&(u, v)| place(f, u, v)));
                    pen.stroke(&pts, f.brush)
                }
                Shape::Fill(l) => {
                    pts.clear();
                    pts.extend(l.iter().map(|&(u, v)| place(f, u, v)));
                    pen.fill(&pts, f.brush)
                }
                Shape::Painted(l, b) => {
                    pts.clear();
                    pts.extend(l.iter().map(|&(u, v)| place(f, u, v)));
                    pen.stroke_with(&pts, b)
                }
                Shape::Note { u0, u1, v, brush } => {
                    let (x0, y) = place(f, *u0, *v);
                    let x1 = f.x(u1.clamp(0.0, 1.0)).max(x0 + 1.0);
                    pen.note(x0, x1, y.floor() as i64, brush.unwrap_or(f.brush))
                }
            };
            if !ok {
                return false;
            }
        }
        true
    }

    fn bound(&self, f: &Frame) -> u64 {
        let Ok(shapes) = self.built(f) else {
            return 0;
        };
        let (steps, rows) = (f.steps() as f64, f.rows() as f64);
        // c20 before the selection is known: any selection, up to the cap.
        let mut total =
            if self.cfg.on[19] && !self.sourced.load(Ordering::Acquire) { SHAPE_CAP as f64 } else { 0.0f64 };
        for s in shapes.iter() {
            total += match s {
                Shape::Line(l) => {
                    l.windows(2)
                        .map(|w| (w[1].0 - w[0].0).abs() * steps + (w[1].1 - w[0].1).abs() * rows + 2.0)
                        .sum::<f64>()
                        + 1.0
                }
                Shape::Fill(l) => (rows + 1.0) * (l.len() as f64 / 2.0 + 1.0),
                // A brush change can end a note at every joint.
                Shape::Painted(l, _) => {
                    l.windows(2)
                        .map(|w| (w[1].0 - w[0].0).abs() * steps + (w[1].1 - w[0].1).abs() * rows + 3.0)
                        .sum::<f64>()
                        + 1.0
                }
                Shape::Note { .. } => 1.0,
            };
        }
        most_notes(total)
    }

    fn source(&self, src: &Source, f: &Frame) -> Result<(), TransformError> {
        if self.cfg.on[19] {
            let (w, h) = (f.width().max(1.0), f64::from(f.hi.saturating_sub(f.lo)).max(1.0));
            let pts: Vec<(f64, f64)> = src
                .notes
                .iter()
                .take(SHAPE_CAP)
                .map(|n| ((n.start as f64 - f.t0 as f64) / w, (f64::from(n.pitch) - f64::from(f.lo)) / h))
                .collect();
            if let Ok(mut r) = self.refs.lock() {
                *r = Some(pts);
            }
            self.sourced.store(true, Ordering::Release);
        }
        // Built now (after the selection is known), refusing with the reason.
        self.built(f).map(|_| ())
    }
}

fn math_build(p: &Params, b: &BuildCtx) -> Result<Box<dyn Kernel>, TransformError> {
    let mut on = [false; 21];
    for (k, (id, _, _)) in FUNCTIONS.iter().enumerate() {
        on[k] = p.flag(id);
    }
    let cfg = Cfg {
        f: formula(p, "math.f", "Formula F(t)")?,
        attrs: Attrs::parse(&p.text("math.attrs"))?,
        samples: p.int("math.samples").clamp(2, SAMPLE_CAP as i64) as usize,
        consts: [p.float("math.a"), p.float("math.b"), p.float("math.c"), p.float("math.d")],
        seed: p.seed("gen.seed"),
        on,
        specs: p.specs.to_vec(),
        set: p.set.clone(),
        keys: p.keys,
    };
    let m = Math { cfg, built: OnceLock::new(), refs: Mutex::new(None), sourced: AtomicBool::new(false) };
    // Formulas are checked now (sentences before anything runs); c20 waits for the selection in `source`.
    if !m.cfg.on[19] {
        let f = Frame::of(p, b.ctx, b.stats);
        m.built(&f)?;
    }
    super::kernel(p, b, m)
}
