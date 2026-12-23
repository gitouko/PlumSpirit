//! v1.2 Graph Controls: one graph per parameter (contract §007–§011).
//!
//! v0.9's Control Sweep let a tool declare at most ten sweep *targets* in a static table
//! ([`super::definition::sweep_targets`], keys `m.sweep.<id>`). Graph Controls replace that table with **sparse,
//! per-parameter bindings** stored next to the tool's values under the parameter's own key, so every numeric (and every
//! discrete) parameter of every tool can carry its own graph without a per-tool limit and without new parameter specs:
//!
//! ```text
//! graph.<param>          Bool    the graph is on
//! graph.<param>.curve    Curve   the drawn graph (x 0 … 1 along the domain, y 0 … 1)
//! graph.<param>.dom      Choice  the domain (Input::NAMES; 6 = the tool's dimension)
//! graph.<param>.lo/.hi   Float   what y = 0 / y = 1 mean (percent / 100 for Multiply)
//! graph.<param>.how      Choice  Replace / Add / Multiply ("% of the box's value")
//! ```
//!
//! (`graph.` because geometry tools already use `g.` for their own settings
//! — `g.fill`, `g.pivot_x` …; no tool key starts with `graph.`.)
//!
//! ```text
//! ```
//!
//! A binding is evaluated by the shared Control Sweep engine ([`super::sweep`]): it becomes a [`Sweep`] whose target is
//! built from the parameter's own spec, so grouping, unit sweeps, bounds and Preview = Apply are exactly the
//! platform's. Legacy `m.sweep.<id>` values keep working unchanged and can be turned into bindings with
//! [`migrate_legacy`] (contract §011); a graph on a parameter replaces a legacy sweep of the same parameter (graph
//! wins, `docs/v1_2/DECISIONS.md` D-004).

use super::definition::{Combine, SweepTarget};
use super::drivers::Input;
use super::param::{Curve, MAX_CURVE_POINTS, ParamKind, ParamSet, ParamSpec, ParamValue};
use super::sweep::Sweep;
use crate::editor::expr::Expr;
use crate::model::project::KeyRange;

/// Prefix of every Graph Controls key.
pub const PREFIX: &str = "graph.";
/// Storage version of the bindings (written as `graph.version`).
pub const VERSION_KEY: &str = "graph.version";
pub const VERSION: i64 = 1;
/// Domain menu (the shared driver inputs, then the tool's own dimension).
pub const DOMAINS: &[&str] = &[
    "Time (selection start → end)",
    "Pitch (lowest → highest)",
    "Note index (first → last)",
    "Velocity (lowest → highest)",
    "Subchannel (first → last in the list)",
    "Pattern phase (one bar)",
    "The tool's own dimension",
];

/// How many of [`DOMAINS`] a graph can be drawn along (the Along menu): the six shared inputs, each measured on the
/// selected notes (or a generator's own units) before the tool runs. "The tool's own dimension" (copy, stroke, stage …)
/// only exists once the tool has made its notes, so a graph cannot choose a parameter by it; it stays with the Offset
/// drivers, which run after the tool (`docs/v1_2/DECISIONS.md` D-033). The stored index 6 is still read, so nothing
/// saved is lost.
pub const GRAPH_DOMAINS: usize = 6;

/// Whether Graph Controls measure domain `d` (every shared input; not the tool's own dimension, see [`GRAPH_DOMAINS`]).
pub fn measured(d: Input) -> bool {
    !matches!(d, Input::Tool)
}

/// Shown in the graph window for a graph saved along the tool's own dimension.
pub const TOOL_DOMAIN_WARNING: &str = "This graph was set along the tool's own dimension, which exists only after the tool has run, so the graph's value at its left end is used for every note. Choose another domain to draw it along.";

/// What x = 0 and x = 1 of a graph along `d` are (the window's axis names).
pub fn domain_ends(d: Input) -> (&'static str, &'static str) {
    match d {
        Input::Time => ("selection start", "selection end"),
        Input::Pitch => ("lowest note", "highest note"),
        Input::NoteIndex => ("first note", "last note"),
        Input::Velocity => ("lowest velocity", "highest velocity"),
        Input::Subchannel => ("first subchannel", "last subchannel"),
        Input::PatternPhase => ("bar start", "bar end"),
        Input::Tool => ("first unit", "last unit"),
    }
}

/// Combine menu.
pub const COMBINES: &[&str] = &["Replace the value", "Add to the value", "% of the value"];

/// The fields of a binding (suffixes after `g.<param>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    On,
    Curve,
    Domain,
    Lo,
    Hi,
    How,
}

impl Field {
    const ALL: [(Field, &'static str); 6] = [
        (Field::On, ""),
        (Field::Curve, ".curve"),
        (Field::Domain, ".dom"),
        (Field::Lo, ".lo"),
        (Field::Hi, ".hi"),
        (Field::How, ".how"),
    ];

    pub fn suffix(self) -> &'static str {
        Field::ALL.iter().find(|(f, _)| *f == self).unwrap().1
    }

    /// The kind its value is stored and validated as.
    pub fn kind(self) -> ParamKind {
        match self {
            Field::On => ParamKind::Bool,
            Field::Curve => ParamKind::Curve,
            Field::Domain => ParamKind::Choice(DOMAINS),
            Field::Lo | Field::Hi => ParamKind::Float { min: -1e15, max: 1e15, unit: "" },
            Field::How => ParamKind::Choice(COMBINES),
        }
    }
}

/// The storage key of `field` of the graph on `param`.
pub fn key(param: &str, field: Field) -> String {
    format!("{PREFIX}{param}{}", field.suffix())
}

/// Splits a Graph Controls key into its parameter and field (`None` for
/// keys that are not binding fields, `graph.version` included).
pub fn parse_key<'a>(k: &'a str, specs: &[ParamSpec]) -> Option<(&'a str, Field)> {
    if specs.iter().any(|s| s.key == k) {
        return None; // a tool's own setting, whatever its name
    }
    let rest = k.strip_prefix(PREFIX)?;
    // Longest suffix first: a parameter key may itself contain dots.
    for (f, suf) in Field::ALL.iter().rev() {
        if suf.is_empty() {
            continue;
        }
        if let Some(p) = rest.strip_suffix(suf)
            && specs.iter().any(|s| s.key == p)
        {
            return Some((p, *f));
        }
    }
    specs.iter().any(|s| s.key == rest).then_some((rest, Field::On))
}

/// Whether and how a parameter can carry a graph (contract §007: honest availability; no fake Graph buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Graphability {
    /// A number (Int, Float, Ticks, Pitch): the graph gives it a value.
    Numeric,
    /// A switch or a menu: the graph's value is rounded to an option (a switch is on from the graph's middle up).
    Discrete,
    /// No meaningful graph; the reason is shown instead of a Graph button.
    Not(&'static str),
}

pub fn graphability(spec: &ParamSpec) -> Graphability {
    if spec.key.starts_with("m.sweep") {
        return Graphability::Not("The old Control Sweep's own settings are replaced by a graph on each parameter.");
    }
    match spec.kind {
        ParamKind::Int { .. } | ParamKind::Float { .. } | ParamKind::Ticks { .. } | ParamKind::Pitch => {
            Graphability::Numeric
        }
        ParamKind::Bool | ParamKind::Choice(_) => Graphability::Discrete,
        ParamKind::Curve => Graphability::Not("This setting is already a graph; it is edited in its own graph editor."),
        ParamKind::Seed => Graphability::Not(
            "Neighboring seeds give unrelated results, so a graph over a seed has no meaning; graph the function's amount or probability instead.",
        ),
        ParamKind::Text { .. } => Graphability::Not("Text is not a number; a graph cannot interpolate between texts."),
        ParamKind::List { .. } => {
            Graphability::Not("A list holds many values; graph the setting that uses the list instead.")
        }
    }
}

/// v1.3 (V13-GRAPH-COVERAGE, D13-011): settings of the tools whose units are not the selected notes (generators, Group
/// Notes' groups) that the tool reads once for its whole result, so a graph on them would change nothing (measured by
/// `examples/v13_graph_effects.rs`: a constant value changes the notes, no graph does). They show no Graph button
/// ([`unsupported`]). The list is generated from `docs/v1_3/GRAPH_EFFECTS.toml`; a test checks each entry is a real
/// setting.
pub const READ_ONCE: &[(&str, &str)] = &[
    // v1.4: what is left (Chord Progression's settings that act at one place of the progression — its second half, its
    // end, its phrases' ends — or only on a harmonized melody).
];

/// v1.4 (P14-GRAPH-01, D14-010): menus that choose one order or permutation for all of a tool's units together (how the
/// groups are ranked or trade places). A value per unit has no meaning — a unit cannot be ranked by time while its
/// neighbor is ranked by pitch — so they carry no graph; the settings that step through the order do.
pub const ONE_ORDER: &[(&str, &str)] = &[
    ("group", "n02.order"),
    ("group", "n03.order"),
    ("group", "n08.order"),
    ("group", "n10.order"),
    ("group", "n11.order"),
    // How the Randomizer cuts the selection into its regions (the units the other settings vary over).
    ("randomize", "n01.region"),
    // The Riff Machine's length and its copies (n08: how many, how laid
    // out, their seeds) — the span and the copies the units live in.
    ("riff", "bars"),
    ("riff", "n08.count"),
    ("riff", "n08.layout"),
    ("riff", "n08.step"),
    // The ending happens once, at the riff's end: one unit, one value.
    ("riff", "n11"),
    ("riff", "n11.kind"),
    // Chord Progression's chord count and length: the grid of chord slots.
    ("chord_progression", "count"),
    ("chord_progression", "length"),
];

/// Why `tool`'s setting `key` cannot carry a graph although its kind could ([`READ_ONCE`], [`ONE_ORDER`]), or `None`.
pub fn unsupported(tool: &str, key: &str) -> Option<&'static str> {
    if ONE_ORDER.iter().any(|&(t, k)| t == tool && k == key) {
        return Some(
            "This setting decides the structure all the units share — their order, how the selection is cut into them, or how many copies of the whole there are — so it has no value per unit and cannot carry a graph. Graph the settings that vary over those units instead.",
        );
    }
    if !READ_ONCE.iter().any(|&(t, k)| t == tool && k == key) {
        return None;
    }
    Some(match tool {
        "chord_progression" => {
            "Chord Progression reads this setting once for the whole progression, so a graph on it would not change the chords. The functions that vary per chord can carry graphs."
        }
        "riff" => {
            "Riff Machine reads this setting once for the whole riff, so a graph on it would not change the notes. The functions that vary per note can carry graphs."
        }
        "randomize" => {
            "The Randomizer reads this setting once for everything it generates, so a graph on it would not change the notes. The functions that vary per note can carry graphs."
        }
        "group" => {
            "Group Notes reads this setting once for all groups, so a graph on it would not change the result. The settings that vary per group can carry graphs."
        }
        _ => "This tool reads this setting once for its whole result, so a graph on it would not change the notes.",
    })
}

/// One parameter's graph.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphBinding {
    /// The driven parameter (its spec key).
    pub param: &'static str,
    pub enabled: bool,
    pub curve: Curve,
    pub domain: Input,
    /// The values the graph's y = 0 and y = 1 stand for (for [`Combine::Multiply`] a factor: 2.0 = 200 %).
    pub lo: f64,
    pub hi: f64,
    pub combine: Combine,
}

fn combine_index(c: Combine) -> u32 {
    match c {
        Combine::Replace => 0,
        Combine::Add => 1,
        Combine::Multiply => 2,
    }
}

fn combine_of(i: u32) -> Combine {
    match i {
        1 => Combine::Add,
        2 => Combine::Multiply,
        _ => Combine::Replace,
    }
}

pub(super) fn domain_index(d: Input) -> u32 {
    match d {
        Input::Time => 0,
        Input::Pitch => 1,
        Input::NoteIndex => 2,
        Input::Velocity => 3,
        Input::Subchannel => 4,
        Input::PatternPhase => 5,
        Input::Tool => 6,
    }
}

fn domain_of(i: u32) -> Input {
    match i {
        1 => Input::Pitch,
        2 => Input::NoteIndex,
        3 => Input::Velocity,
        4 => Input::Subchannel,
        5 => Input::PatternPhase,
        6 => Input::Tool,
        _ => Input::Time,
    }
}

/// The numeric range of a parameter in key range `keys` (options for a
/// menu, 0 – 1 for a switch); `None` when it has no number.
pub fn param_range(spec: &ParamSpec, keys: KeyRange) -> Option<(f64, f64)> {
    match &spec.kind {
        ParamKind::Int { .. } | ParamKind::Pitch => spec.range_in(keys).map(|(a, b)| (a as f64, b as f64)),
        ParamKind::Ticks { min, max } => Some((*min as f64, (*max).min(1 << 53) as f64)),
        ParamKind::Float { min, max, .. } => Some((*min, *max)),
        ParamKind::Choice(o) => Some((0.0, o.len().saturating_sub(1) as f64)),
        ParamKind::Bool => Some((0.0, 1.0)),
        _ => None,
    }
}

/// A parameter's current value as a number (`None` for non-numbers).
pub fn numeric(v: &ParamValue) -> Option<f64> {
    match v {
        ParamValue::Int(i) => Some(*i as f64),
        ParamValue::Float(f) => Some(*f),
        ParamValue::Choice(c) => Some(f64::from(*c)),
        ParamValue::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

impl GraphBinding {
    /// The default graph for `spec`: flat, so switching it on changes nothing until the user draws (the screenshot's
    /// "Flat (off)"). Positive values get "% of the value" over 0 – 200 % (Graph: Size); values that may be zero or
    /// negative, menus and switches get "Replace" over the parameter's own range.
    pub fn default_for(spec: &ParamSpec, base: &ParamValue, keys: KeyRange) -> Option<GraphBinding> {
        let g = graphability(spec);
        if matches!(g, Graphability::Not(_)) {
            return None;
        }
        let (min, max) = param_range(spec, keys)?;
        let b = numeric(base).unwrap_or(min);
        let percent = g == Graphability::Numeric && min >= 0.0 && b > 0.0;
        let (lo, hi, combine) = if percent {
            (0.0, 2.0, Combine::Multiply)
        } else {
            // Ticks / huge ranges: a usable window around the value.
            let span = max - min;
            if span > 1e6 {
                let w = (b.abs() * 2.0).max(960.0);
                ((b - w).max(min), (b + w).min(max), Combine::Replace)
            } else {
                (min, max, Combine::Replace)
            }
        };
        let mut gb = GraphBinding {
            param: spec.key,
            enabled: false,
            curve: Curve::flat(0.5),
            domain: Input::Time,
            lo,
            hi,
            combine,
        };
        gb.curve = Curve::flat(gb.identity_y(b));
        Some(gb)
    }

    /// The graph's y (0 … 1) that leaves base value `base` unchanged.
    pub fn identity_y(&self, base: f64) -> f64 {
        let target = match self.combine {
            Combine::Replace => base,
            Combine::Add => 0.0,
            Combine::Multiply => 1.0,
        };
        if (self.hi - self.lo).abs() < f64::EPSILON {
            return 0.0;
        }
        ((target - self.lo) / (self.hi - self.lo)).clamp(0.0, 1.0)
    }

    /// The value the graph gives at domain position `u` (0 … 1).
    pub fn value(&self, u: f64) -> f64 {
        self.lo + self.curve.eval(u.clamp(0.0, 1.0)) * (self.hi - self.lo)
    }

    /// Reads the graph on `spec` from `set` (`None` when none is stored).
    /// Damaged fields fall back to the defaults field by field.
    pub fn read(set: &ParamSet, spec: &ParamSpec, keys: KeyRange) -> Option<GraphBinding> {
        let present = Field::ALL.iter().any(|(f, _)| set.get_raw(&key(spec.key, *f)).is_some());
        if !present {
            return None;
        }
        let base = set.get_raw(spec.key).cloned().unwrap_or_else(|| spec.default_in(keys).into_owned());
        let mut gb = GraphBinding::default_for(spec, &base, keys)?;
        if let Some(ParamValue::Bool(b)) = set.get_raw(&key(spec.key, Field::On)) {
            gb.enabled = *b;
        }
        if let Some(ParamValue::Curve(c)) = set.get_raw(&key(spec.key, Field::Curve)) {
            gb.curve = c.clone();
        }
        if let Some(ParamValue::Choice(d)) = set.get_raw(&key(spec.key, Field::Domain)) {
            gb.domain = domain_of(*d);
        }
        if let Some(ParamValue::Float(v)) = set.get_raw(&key(spec.key, Field::Lo))
            && v.is_finite()
        {
            gb.lo = *v;
        }
        if let Some(ParamValue::Float(v)) = set.get_raw(&key(spec.key, Field::Hi))
            && v.is_finite()
        {
            gb.hi = *v;
        }
        if let Some(ParamValue::Choice(c)) = set.get_raw(&key(spec.key, Field::How)) {
            gb.combine = combine_of(*c);
        }
        if graphability(spec) == Graphability::Discrete {
            // Menus and switches take a value, never a sum or a share.
            gb.combine = Combine::Replace;
        }
        Some(gb)
    }

    /// Stores the graph in `set` (all fields, plus the storage version).
    pub fn write(&self, set: &mut ParamSet) {
        set.set(VERSION_KEY, ParamValue::Int(VERSION));
        set.set(&key(self.param, Field::On), ParamValue::Bool(self.enabled));
        set.set(&key(self.param, Field::Curve), ParamValue::Curve(self.curve.clone()));
        set.set(&key(self.param, Field::Domain), ParamValue::Choice(domain_index(self.domain)));
        set.set(&key(self.param, Field::Lo), ParamValue::Float(self.lo));
        set.set(&key(self.param, Field::Hi), ParamValue::Float(self.hi));
        set.set(&key(self.param, Field::How), ParamValue::Choice(combine_index(self.combine)));
    }

    /// The sweep target the shared engine evaluates (strings from the spec).
    pub fn target(&self, spec: &ParamSpec) -> SweepTarget {
        SweepTarget {
            id: spec.key,
            on: "",
            graph: "",
            label: spec.label,
            graph_label: spec.label,
            param: spec.key,
            domain: self.domain,
            range: (self.lo, self.hi),
            combine: self.combine,
        }
    }
}

/// Removes every field of the graph on `param` from `set`.
pub fn clear(set: &mut ParamSet, param: &str) {
    for (f, _) in Field::ALL {
        set.remove(&key(param, f));
    }
}

/// Every stored graph of a tool with `specs`, in declaration order.
pub fn read_all(set: &ParamSet, specs: &[ParamSpec], keys: KeyRange) -> Vec<GraphBinding> {
    specs.iter().filter_map(|s| GraphBinding::read(set, s, keys)).collect()
}

/// Whether any graph is switched on in `set` (cheap: no specs needed).
pub fn any_enabled(set: &ParamSet) -> bool {
    // Only the switch field of a binding is a Bool.
    set.iter().any(|(k, v)| k.starts_with(PREFIX) && matches!(v, ParamValue::Bool(true)))
}

/// The switched-on graphs of a tool as sweeps for the shared engine, in
/// declaration order. Only declared parameters with supported types can drive a sweep.
pub fn active_sweeps(set: &ParamSet, specs: &[ParamSpec], keys: KeyRange) -> Result<Vec<Sweep>, String> {
    let mut out = Vec::new();
    for spec in specs {
        let Some(gb) = GraphBinding::read(set, spec, keys) else {
            continue;
        };
        if !gb.enabled {
            continue;
        }
        if let Graphability::Not(why) = graphability(spec) {
            return Err(format!("\"{}\" cannot have a graph: {why}", spec.label));
        }
        out.push(Sweep { target: gb.target(spec), graph: gb.curve });
    }
    Ok(out)
}

/// Graph templates (the screenshot's buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    /// Flat at the value in the box: no change ("Flat (off)").
    Flat,
    Rise,
    Fall,
    Hill,
    Valley,
}

impl Template {
    pub const ALL: [Template; 5] = [Template::Flat, Template::Rise, Template::Fall, Template::Hill, Template::Valley];

    pub fn label(self) -> &'static str {
        match self {
            Template::Flat => "Flat (off)",
            Template::Rise => "Rise",
            Template::Fall => "Fall",
            Template::Hill => "Hill",
            Template::Valley => "Valley",
        }
    }

    /// The template's curve for `gb` with base value `base`: Rise / Fall run between the identity level and the graph's
    /// top / bottom; Hill / Valley go there and back.
    pub fn curve(self, gb: &GraphBinding, base: f64) -> Curve {
        let id = gb.identity_y(base);
        let (top, bottom) = (1.0, 0.0);
        let mut c = match self {
            Template::Flat => Curve::flat(id),
            Template::Rise => Curve::new(vec![(0.0, bottom), (1.0, top)]),
            Template::Fall => Curve::new(vec![(0.0, top), (1.0, bottom)]),
            Template::Hill => Curve::new(vec![(0.0, id), (0.5, top), (1.0, id)]),
            Template::Valley => Curve::new(vec![(0.0, id), (0.5, bottom), (1.0, id)]),
        };
        if matches!(self, Template::Hill | Template::Valley) {
            c.smoothness = 1.0;
        }
        c
    }
}

/// The unit a binding's values are typed and shown in: percent for "% of
/// the value", the parameter's own unit otherwise.
pub fn display_scale(gb: &GraphBinding) -> f64 {
    if gb.combine == Combine::Multiply { 100.0 } else { 1.0 }
}

/// A curve sampled from formula `src` in `x` (0 at the domain's start, 1 at its end) whose result is in the binding's
/// display unit (percent for "% of the value", like the screenshot's `50+50*sin(x*2*pi)`). Returns the curve and the
/// largest error between the formula and the drawn curve at the midpoints of the samples (in display units), so a
/// precise drawing can be judged (contract §010: interpolation error is shown).
pub fn curve_from_formula(src: &str, gb: &GraphBinding) -> Result<(Curve, f64), String> {
    let e = Expr::parse_vars(src, &["x"]).map_err(|e| format!("Formula: {e}"))?;
    let scale = display_scale(gb);
    let (lo, hi) = (gb.lo * scale, gb.hi * scale);
    if (hi - lo).abs() < f64::EPSILON {
        return Err("The graph's range is empty; set different From / To values.".into());
    }
    let eval = |x: f64| -> Result<f64, String> {
        let v = e.eval_vars(&[x]).map_err(|err| format!("Formula at x = {x:.4}: {err}"))?;
        if v < lo.min(hi) - 1e-9 || v > lo.max(hi) + 1e-9 {
            return Err(format!(
                "The formula gives {v:.4} at x = {x:.4}, outside the graph's range {} to {}; widen the range (Show … From / To) or change the formula.",
                fmt_num(lo),
                fmt_num(hi)
            ));
        }
        Ok((v - lo) / (hi - lo))
    };
    let n = MAX_CURVE_POINTS;
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let x = i as f64 / (n - 1) as f64;
        pts.push((x, eval(x)?));
    }
    let mut c = Curve::new(pts);
    c.smoothness = 1.0;
    let mut err = 0.0f64;
    for i in 0..n - 1 {
        let x = (i as f64 + 0.5) / (n - 1) as f64;
        let want = eval(x)?;
        err = err.max((c.eval(x) - want).abs() * (hi - lo).abs());
    }
    Ok((c, err))
}

fn fmt_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 { format!("{}", v.round() as i64) } else { format!("{v:.3}") }
}

/// The result of turning legacy Control Sweep values into graphs.
#[derive(Clone, Debug, PartialEq)]
pub struct Migration {
    /// The values with the migrated targets' switches off and their graphs stored per parameter. The legacy graphs stay
    /// in the values (nothing is discarded), so the change can be undone or reverted.
    pub values: ParamSet,
    /// (legacy target id, parameter) of every migrated target.
    pub migrated: Vec<(&'static str, &'static str)>,
    /// Targets that could not be migrated, as full sentences; they keep running as legacy sweeps.
    pub notices: Vec<String>,
}

/// Contract §011: the legacy `m.sweep.<id>` values of a tool with sweep `targets` and parameter `specs` as
/// per-parameter graphs. A target that is switched on or whose graph differs from its default is migrated with its
/// domain, range, combine mode, curve and switch; when two legacy targets drive the same parameter, the first is
/// migrated and the other stays a legacy sweep (reported). Applying the result runs exactly like the legacy values.
pub fn migrate_legacy(values: &ParamSet, targets: &[SweepTarget], specs: &[ParamSpec], keys: KeyRange) -> Migration {
    let master = matches!(values.get_raw(super::functions::SWEEP), Some(ParamValue::Bool(true)));
    let mut out = values.clone();
    let mut migrated = Vec::new();
    let mut notices = Vec::new();
    let mut taken: Vec<&str> = read_all(values, specs, keys).iter().map(|g| g.param).collect();
    let mut legacy_left = false;
    for t in targets {
        let on = matches!(values.get_raw(t.on), Some(ParamValue::Bool(true)));
        // A drawing differs from the declared default graph (defaults are
        // stored for every target, so presence alone says nothing).
        let default = specs.iter().find(|s| s.key == t.graph).map(|s| &s.default);
        let drawn = values.get_raw(t.graph).is_some_and(|v| Some(v) != default);
        if !(on || drawn) {
            continue;
        }
        let Some(spec) = specs.iter().find(|s| s.key == t.param) else {
            notices.push(format!(
                "The old sweep \"{}\" drives a setting this version no longer has; it is kept unchanged.",
                t.label
            ));
            legacy_left |= on;
            continue;
        };
        if taken.contains(&t.param) {
            notices.push(format!(
                "The old sweep \"{}\" drives \"{}\", which already has a graph; it stays an old-style sweep so nothing changes.",
                t.label, spec.label
            ));
            legacy_left |= on;
            continue;
        }
        let curve = match values.get_raw(t.graph) {
            Some(ParamValue::Curve(c)) => c.clone(),
            _ => match specs.iter().find(|s| s.key == t.graph).map(|s| &s.default) {
                Some(ParamValue::Curve(c)) => c.clone(),
                _ => Curve::identity(),
            },
        };
        let gb = GraphBinding {
            param: spec.key,
            enabled: master && on,
            curve,
            domain: t.domain,
            lo: t.range.0,
            hi: t.range.1,
            combine: t.combine,
        };
        gb.write(&mut out);
        out.set(t.on, ParamValue::Bool(false));
        taken.push(t.param);
        migrated.push((t.id, t.param));
    }
    if master && !legacy_left {
        out.set(super::functions::SWEEP, ParamValue::Bool(false));
    }
    Migration { values: out, migrated, notices }
}

/// Validates and parses one Graph Controls value of a preset line
/// (`Ok(None)` when `key` is not a binding of these specs).
pub fn parse_preset_value(k: &str, text: &str, specs: &[ParamSpec]) -> Result<Option<ParamValue>, String> {
    if k == VERSION_KEY {
        let v: i64 = text.trim().parse().map_err(|_| "The preset's graph version is damaged.".to_string())?;
        if v > VERSION {
            return Err(format!(
                "This preset's graphs were saved by a newer PlumSpirit (graph version {v}); update PlumSpirit to load it."
            ));
        }
        return Ok(Some(ParamValue::Int(v)));
    }
    let Some((param, field)) = parse_key(k, specs) else {
        return Ok(None);
    };
    let spec = specs.iter().find(|s| s.key == param).unwrap();
    let v = ParamValue::parse(&field.kind(), text)
        .ok_or_else(|| format!("The preset's graph for \"{}\" is not valid.", spec.label))?;
    Ok(Some(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::param::{choice, flag, float, int, seed, ticks};

    fn keys() -> KeyRange {
        KeyRange::default()
    }

    fn specs() -> Vec<ParamSpec> {
        vec![
            float("size", "Size", 0.0, 1000.0, 10.0, "keys"),
            int("rot", "Rotation", -360, 360, 0),
            ticks("len", "Length", 0, 1 << 40, 120),
            choice("side", "Side", &["Left", "Right", "Alternating"], 2),
            flag("fit", "Fit", false),
            seed("seed"),
        ]
    }

    #[test]
    fn positive_values_default_to_percent_of_the_box_from_0_to_200_percent() {
        let s = &specs()[0];
        let gb = GraphBinding::default_for(s, &ParamValue::Float(10.0), keys()).unwrap();
        assert_eq!((gb.lo, gb.hi, gb.combine), (0.0, 2.0, Combine::Multiply));
        assert!(!gb.enabled);
        // Flat at 100 %: the value in the box, unchanged everywhere.
        for u in [0.0, 0.3, 1.0] {
            assert!((gb.value(u) - 1.0).abs() < 1e-12);
        }
    }

    /// V12-GRAPH-07 / D-033: the Along menu is the six measured inputs, each
    /// naming both ends; the tool's own dimension is read but not offered.
    #[test]
    fn graphs_are_drawn_along_the_six_measured_domains() {
        assert_eq!(DOMAINS.len(), GRAPH_DOMAINS + 1);
        for i in 0..DOMAINS.len() as u32 {
            let d = domain_of(i);
            assert_eq!(domain_index(d), i);
            assert_eq!(measured(d), (i as usize) < GRAPH_DOMAINS, "{}", DOMAINS[i as usize]);
            let (a, b) = domain_ends(d);
            assert!(!a.is_empty() && !b.is_empty() && a != b);
        }
        assert!(TOOL_DOMAIN_WARNING.ends_with('.'));
        // A binding saved along the tool's dimension still reads back.
        let s = &specs()[0];
        let mut gb = GraphBinding::default_for(s, &ParamValue::Float(10.0), keys()).unwrap();
        gb.domain = Input::Tool;
        let mut v = ParamSet::default();
        gb.write(&mut v);
        assert_eq!(GraphBinding::read(&v, s, keys()).unwrap().domain, Input::Tool);
    }

    #[test]
    fn zero_or_signed_values_default_to_replace_over_the_parameter_range() {
        let s = &specs()[1];
        let gb = GraphBinding::default_for(s, &ParamValue::Int(0), keys()).unwrap();
        assert_eq!((gb.lo, gb.hi, gb.combine), (-360.0, 360.0, Combine::Replace));
        assert!((gb.value(0.7)).abs() < 1e-9, "flat at the box's 0 degrees");
    }

    #[test]
    fn seeds_text_lists_and_curves_say_why_they_have_no_graph() {
        assert!(matches!(graphability(&specs()[5]), Graphability::Not(_)));
        assert_eq!(graphability(&specs()[3]), Graphability::Discrete);
        assert_eq!(graphability(&specs()[4]), Graphability::Discrete);
        assert!(GraphBinding::default_for(&specs()[5], &ParamValue::Int(1), keys()).is_none());
    }

    #[test]
    fn a_binding_round_trips_through_the_values_and_a_preset_line() {
        let sp = specs();
        let mut gb = GraphBinding::default_for(&sp[0], &ParamValue::Float(10.0), keys()).unwrap();
        gb.enabled = true;
        gb.curve = Template::Rise.curve(&gb, 10.0);
        gb.domain = Input::NoteIndex;
        let mut set = ParamSet::defaults(&sp);
        gb.write(&mut set);
        assert_eq!(GraphBinding::read(&set, &sp[0], keys()), Some(gb.clone()));
        // Every stored field parses back from its preset text.
        for (k, v) in set.iter() {
            if k.starts_with(PREFIX) {
                let back = parse_preset_value(k, &v.to_text(), &sp).unwrap().unwrap();
                assert_eq!(&back, v, "{k}");
            }
        }
        assert!(any_enabled(&set));
        clear(&mut set, "size");
        assert!(GraphBinding::read(&set, &sp[0], keys()).is_none());
    }

    #[test]
    fn keys_of_parameters_with_dots_split_on_the_longest_field() {
        let sp = vec![float("a1.curve", "Odd name", 0.0, 1.0, 0.5, "")];
        assert_eq!(parse_key("graph.a1.curve", &sp), Some(("a1.curve", Field::On)));
        assert_eq!(parse_key("graph.a1.curve.curve", &sp), Some(("a1.curve", Field::Curve)));
        assert_eq!(parse_key("graph.a1.curve.hi", &sp), Some(("a1.curve", Field::Hi)));
        assert_eq!(parse_key("graph.nothing", &sp), None);
    }

    #[test]
    fn templates_match_the_screenshot_buttons() {
        let sp = specs();
        let gb = GraphBinding::default_for(&sp[0], &ParamValue::Float(10.0), keys()).unwrap();
        let v = |t: Template, u: f64| {
            let mut g = gb.clone();
            g.curve = t.curve(&gb, 10.0);
            g.value(u)
        };
        assert!((v(Template::Flat, 0.4) - 1.0).abs() < 1e-12);
        assert!((v(Template::Rise, 0.0) - 0.0).abs() < 1e-12);
        assert!((v(Template::Rise, 1.0) - 2.0).abs() < 1e-12);
        assert!((v(Template::Fall, 0.0) - 2.0).abs() < 1e-12);
        assert!((v(Template::Hill, 0.5) - 2.0).abs() < 1e-12);
        assert!((v(Template::Hill, 0.0) - 1.0).abs() < 1e-12);
        assert!((v(Template::Valley, 0.5) - 0.0).abs() < 1e-12);
    }

    #[test]
    fn the_screenshot_formula_is_sampled_in_percent_with_its_error_reported() {
        let sp = specs();
        let gb = GraphBinding::default_for(&sp[0], &ParamValue::Float(10.0), keys()).unwrap();
        let (c, err) = curve_from_formula("50+50*sin(x*2*pi)", &gb).unwrap();
        let mut g = gb.clone();
        g.curve = c;
        // 50 % at the start, 100 % a quarter in, 0 % three quarters in.
        assert!((g.value(0.0) - 0.5).abs() < 1e-9);
        assert!((g.value(0.25) - 1.0).abs() < 0.01);
        assert!((g.value(0.75) - 0.0).abs() < 0.01);
        assert!(err < 0.5, "sampling error {err} % is reported and small");
        let (lin, e2) = curve_from_formula("100*x", &gb).unwrap();
        assert!(e2 < 1e-9);
        assert!((lin.eval(0.5) - 0.25).abs() < 1e-9);
    }

    #[test]
    fn formulas_outside_the_range_or_invalid_are_refused_with_the_reason() {
        let sp = specs();
        let gb = GraphBinding::default_for(&sp[0], &ParamValue::Float(10.0), keys()).unwrap();
        let e = curve_from_formula("300", &gb).unwrap_err();
        assert!(e.contains("outside the graph's range 0 to 200"), "{e}");
        let e = curve_from_formula("1/(x-x)", &gb).unwrap_err();
        assert!(e.starts_with("Formula at x"), "{e}");
        assert!(curve_from_formula("os.exit()", &gb).is_err());
        assert!(curve_from_formula("y", &gb).is_err(), "only x is a variable");
    }

    #[test]
    fn active_sweeps_support_all_declared_graphs_in_declaration_order() {
        let sp: Vec<ParamSpec> = (0..70)
            .map(|i| {
                let k: &'static str = Box::leak(format!("p{i:02}").into_boxed_str());
                float(k, k, 0.0, 10.0, 1.0, "")
            })
            .collect();
        let mut set = ParamSet::defaults(&sp);
        for s in sp.iter().take(3).rev() {
            let mut gb = GraphBinding::default_for(s, &ParamValue::Float(1.0), keys()).unwrap();
            gb.enabled = true;
            gb.write(&mut set);
        }
        let sw = active_sweeps(&set, &sp, keys()).unwrap();
        let order: Vec<_> = sw.iter().map(|s| s.target.param).collect();
        assert_eq!(order, ["p00", "p01", "p02"]);
        for s in &sp {
            let mut gb = GraphBinding::default_for(s, &ParamValue::Float(1.0), keys()).unwrap();
            gb.enabled = true;
            gb.write(&mut set);
        }
        let all = active_sweeps(&set, &sp, keys()).unwrap();
        assert_eq!(all.len(), 70);
        assert!(all.iter().zip(&sp).all(|(s, p)| s.target.param == p.key));
    }

    #[test]
    fn a_newer_graph_version_is_refused_by_name() {
        let e = parse_preset_value(VERSION_KEY, "2", &specs()).unwrap_err();
        assert!(e.contains("newer PlumSpirit"), "{e}");
    }
}
