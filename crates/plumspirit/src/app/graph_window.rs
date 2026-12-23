//! v1.2 Graph Controls window (contract §007–§009; owner DOCX page 2, the
//! "Graph: Size" screenshot): a **Graph** button next to every setting that
//! can carry a graph opens its own editor — the tool › function › setting in
//! the title, the value along the domain with labelled axes, draggable points
//! (v1.3: every point, the two end points too, moves with a plain left drag),
//! click to add, right-click to delete, a precise point
//! inspector, Flat (off) / Rise / Fall / Hill / Valley, the range shown
//! (From / To), the domain and how the graph meets the box's value, a
//! formula (`x` = 0 at the start, 1 at the end), its own Undo / Redo, and
//! OK / Cancel. The graph is stored per setting (`transform::graph`), so one
//! window's draft never touches another setting's graph; nothing reaches the
//! tool's values before OK.

use egui::{Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use plumspirit_engine::model::project::KeyRange;
use plumspirit_engine::transform::definition::{Combine, ToolDefinition};
use plumspirit_engine::transform::drivers::Input;
use plumspirit_engine::transform::graph::{self, GraphBinding, Graphability, Template};
use plumspirit_engine::transform::param::{Curve, MAX_CURVE_POINTS, ParamSet, ParamSpec};
use std::collections::HashSet;
use std::sync::OnceLock;

/// v1.2 (V12-GRAPH-11): the graph editor's clipboard (Copy / Paste between graphs of any setting).
fn clipboard() -> &'static std::sync::Mutex<Option<Curve>> {
    static C: OnceLock<std::sync::Mutex<Option<Curve>>> = OnceLock::new();
    C.get_or_init(|| std::sync::Mutex::new(None))
}

/// v1.2 (V12-GRAPH-11): named graph presets, saved in the settings folder
/// (`graph_presets.txt`: one `name|x,y;x,y;…|smoothness` per line).
pub(crate) mod presets {
    use plumspirit_engine::transform::param::Curve;

    fn path() -> Option<std::path::PathBuf> {
        crate::settings::config_dir().map(|d| d.join("graph_presets.txt"))
    }

    /// Parses the file's text (bad lines are skipped).
    pub fn parse(text: &str) -> Vec<(String, Curve)> {
        let mut out = Vec::new();
        for line in text.lines() {
            let mut it = line.split('|');
            let (Some(name), Some(pts), smooth) = (it.next(), it.next(), it.next()) else {
                continue;
            };
            let pts: Option<Vec<(f64, f64)>> = pts
                .split(';')
                .filter(|p| !p.trim().is_empty())
                .map(|p| {
                    let (x, y) = p.split_once(',')?;
                    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
                })
                .collect();
            let Some(pts) = pts.filter(|p| p.len() >= 2) else {
                continue;
            };
            let s: f64 = smooth.and_then(|s| s.trim().parse().ok()).unwrap_or(0.0);
            let c = Curve::new(pts).with_smoothness(s.clamp(0.0, 1.0)).sanitized();
            out.push((name.trim().to_string(), c));
        }
        out
    }

    /// The file's text for `list`.
    pub fn format(list: &[(String, Curve)]) -> String {
        let mut s = String::new();
        for (name, c) in list {
            let pts: Vec<String> = c.points.iter().map(|(x, y)| format!("{x},{y}")).collect();
            s.push_str(&format!("{}|{}|{}\n", name.replace(['|', '\n'], " "), pts.join(";"), c.smoothness));
        }
        s
    }

    pub fn load() -> Vec<(String, Curve)> {
        path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default()
    }

    /// Saves `curve` under `name` (replacing one of that name).
    pub fn save(name: &str, curve: &Curve) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Name the graph preset first.".into());
        }
        let mut list = load();
        list.retain(|(n, _)| n != name);
        list.push((name.to_string(), curve.clone()));
        list.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        let p = path().ok_or("There is no settings folder to save graph presets in.")?;
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(&p, format(&list)).map_err(|e| format!("The graph preset could not be saved: {e}."))
    }
}

/// Most steps of a window's own Undo history.
const UNDO_DEPTH: usize = 64;

/// The tools whose settings can carry graphs: the platform applies its functions (graphs included) only around eligible
/// tools, so the others show no Graph button (contract §007: honest availability).
fn eligible(tool: &str) -> bool {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        plumspirit_engine::transform::definition::definitions()
            .into_iter()
            .filter(|d| plumspirit_engine::transform::definition::eligible(d.id, d.family))
            .map(|d| d.id)
            .collect()
    })
    .contains(tool)
}

/// Whether the setting `spec` of `tool` shows a Graph button.
pub(super) fn has_button(tool: &str, spec: &ParamSpec) -> bool {
    // v1.4 (P14-GRAPH): the shared Subchannel / Pitch Offset Drivers' switches and settings take graphs (evaluated per
    // output note); Remove Note Overlaps and the legacy Control Sweep's own settings do not.
    let shared = ["m.sub", "m.pitch"]
        .iter()
        .any(|p| spec.key == *p || spec.key.strip_prefix(p).is_some_and(|r| r.starts_with('.')));
    (!spec.key.starts_with("m.") || shared)
        && !matches!(graph::graphability(spec), Graphability::Not(_))
        && eligible(tool)
        // v1.3 (V13-GRAPH-COVERAGE): no button where a graph cannot change
        // the result (the tool reads the setting once).
        && graph::unsupported(tool, spec.key).is_none()
}

/// One open graph editor (per tool window; opening another setting's graph replaces an unconfirmed draft).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Draft {
    pub tool: String,
    /// A number (its combine mode can change) rather than a menu / switch.
    pub numeric: bool,
    pub spec_label: &'static str,
    pub unit: &'static str,
    pub gb: GraphBinding,
    /// The value in the box (the setting's own value).
    pub base: f64,
    pub formula: String,
    pub message: Option<String>,
    pub undo: Vec<Curve>,
    pub redo: Vec<Curve>,
    pub selected: Option<usize>,
    dragging: Option<usize>,
    /// v1.3: the grabbed point's offset from the pointer (screen points), so a
    /// drag moves the point by the pointer's motion instead of snapping it.
    grab: Vec2,
    /// v1.3: the plot's data rectangle of the last frame (tests aim at it).
    plot_rect: Option<Rect>,
    /// v1.4 (P14-GRAPH-03): the chosen graph operation, its three settings and the formula of "Formula of x and y".
    pub op: usize,
    pub op_args: [f64; 3],
    pub op_formula: String,
}

/// v1.3 (V13-GRAPH-LEFT-DRAG): how close (screen points) a press must be to a point to grab it. Larger than the drawn
/// 10-point square so a hurried press still lands; the nearest point wins.
const HIT_RADIUS: f32 = 12.0;

/// v1.3: points closer than this in x (a Stepped riser is 1e-6 wide) move together, so the step stays vertical.
const TWIN: f64 = 1e-4;

/// v1.4: the settings each graph operation starts with (see `graph_ops::OPS`).
pub(crate) const OP_DEFAULTS: [[f64; 3]; 21] = [
    [0.0, 1.0, 0.0],
    [1.5, 0.5, 0.0],
    [0.1, 0.0, 0.0],
    [0.5, 0.0, 0.5],
    [0.0, 0.0, 0.0],
    [0.0, 0.0, 0.0],
    [0.0, 0.5, 2.0],
    [2.0, 0.0, 0.0],
    [0.25, 0.0, 0.0],
    [8.0, 0.0, 0.0],
    [4.0, 0.0, 0.0],
    [0.2, 1.0, 0.0],
    [0.7, 0.0, 0.0],
    [0.02, 0.0, 0.0],
    [16.0, 1.0, 0.0],
    [2.0, 0.0, 0.0],
    [0.5, 0.0, 0.0],
    [2.0, 0.6, 0.0],
    [0.1, 8.0, 1.0],
    [0.0, 0.0, 0.0],
    [0.25, 0.75, 1.5],
];

fn draft_id(tool: &str) -> egui::Id {
    egui::Id::new(("v12-graph-draft", tool))
}

impl Draft {
    /// The editor for `spec` with the stored graph (or the flat default).
    pub fn open(tool: &str, spec: &ParamSpec, values: &ParamSet, keys: KeyRange) -> Option<Draft> {
        let base_v = values.get_raw(spec.key).cloned().unwrap_or_else(|| spec.default_in(keys).into_owned());
        let gb = GraphBinding::read(values, spec, keys).or_else(|| GraphBinding::default_for(spec, &base_v, keys))?;
        let unit = match &spec.kind {
            plumspirit_engine::transform::param::ParamKind::Float { unit, .. } => *unit,
            plumspirit_engine::transform::param::ParamKind::Ticks { .. } => "ticks",
            plumspirit_engine::transform::param::ParamKind::Pitch => "key",
            _ => "",
        };
        Some(Draft {
            tool: tool.to_owned(),
            numeric: graph::graphability(spec) == Graphability::Numeric,
            spec_label: spec.label,
            unit,
            base: graph::numeric(&base_v).unwrap_or(0.0),
            gb,
            formula: String::new(),
            message: None,
            undo: Vec::new(),
            redo: Vec::new(),
            selected: None,
            dragging: None,
            grab: Vec2::ZERO,
            plot_rect: None,
            op: 0,
            op_args: OP_DEFAULTS[0],
            op_formula: "1 - y".into(),
        })
    }

    fn scale(&self) -> f64 {
        graph::display_scale(&self.gb)
    }

    /// The display unit of the graph's values.
    pub fn display_unit(&self) -> &'static str {
        if self.gb.combine == Combine::Multiply { "%" } else { self.unit }
    }

    /// y (0 … 1) → the value shown (percent for "% of the value").
    pub fn shown(&self, y: f64) -> f64 {
        (self.gb.lo + y * (self.gb.hi - self.gb.lo)) * self.scale()
    }

    /// A value shown → y (unclamped).
    pub fn y_of(&self, shown: f64) -> f64 {
        let span = self.gb.hi - self.gb.lo;
        if span.abs() < f64::EPSILON { 0.0 } else { (shown / self.scale() - self.gb.lo) / span }
    }

    /// The window's note for a graph saved along a domain graphs do not measure (the tool's own dimension, D-033).
    pub fn domain_warning(&self) -> Option<&'static str> {
        (!graph::measured(self.gb.domain)).then_some(graph::TOOL_DOMAIN_WARNING)
    }

    pub fn push_undo(&mut self) {
        self.undo.push(self.gb.curve.clone());
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(c) => {
                self.redo.push(std::mem::replace(&mut self.gb.curve, c));
                self.selected = None;
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        match self.redo.pop() {
            Some(c) => {
                self.undo.push(std::mem::replace(&mut self.gb.curve, c));
                self.selected = None;
                true
            }
            None => false,
        }
    }

    pub fn template(&mut self, t: Template) {
        self.push_undo();
        self.gb.curve = t.curve(&self.gb, self.base);
        self.gb.enabled = t != Template::Flat || self.gb.enabled;
        self.selected = None;
    }

    pub fn apply_formula(&mut self) {
        match graph::curve_from_formula(&self.formula, &self.gb) {
            Ok((c, err)) => {
                self.push_undo();
                self.gb.curve = c;
                self.gb.enabled = true;
                self.message = Some(format!(
                    "Sampled at {MAX_CURVE_POINTS} points; the drawn graph differs from the formula by at most {:.3} {}.",
                    err,
                    self.display_unit()
                ));
            }
            Err(e) => self.message = Some(e),
        }
    }

    /// Changes the range shown (From / To, in display units) keeping every
    /// point's value (points outside the new range are clamped to it).
    pub fn set_range(&mut self, from: f64, to: f64) -> Result<(), String> {
        if !(from.is_finite() && to.is_finite()) || (to - from).abs() < 1e-9 {
            return Err("From and To must be different numbers.".into());
        }
        let old: Vec<(f64, f64)> = self.gb.curve.points.iter().map(|&(x, y)| (x, self.shown(y))).collect();
        self.push_undo();
        let s = self.scale();
        self.gb.lo = from / s;
        self.gb.hi = to / s;
        let ys: Vec<f64> = old.iter().map(|&(_, v)| self.y_of(v).clamp(0.0, 1.0)).collect();
        for (p, y) in self.gb.curve.points.iter_mut().zip(ys) {
            p.1 = y;
        }
        Ok(())
    }

    /// Adds a point at (x, y) between its neighbours; its index.
    pub fn add_point(&mut self, x: f64, y: f64) -> Option<usize> {
        let pts = &self.gb.curve.points;
        if pts.len() >= MAX_CURVE_POINTS {
            self.message = Some(format!("A graph has at most {MAX_CURVE_POINTS} points."));
            return None;
        }
        let x = x.clamp(0.0, 1.0);
        let i = pts.iter().position(|p| p.0 > x).unwrap_or(pts.len());
        self.push_undo();
        self.gb.curve.points.insert(i, (x, y.clamp(0.0, 1.0)));
        if !self.gb.curve.local.is_empty() {
            self.gb.curve.local.insert(i.min(self.gb.curve.local.len()), None);
        }
        self.gb.enabled = true;
        Some(i)
    }

    /// Deletes point `i` (a graph keeps at least two points).
    pub fn delete_point(&mut self, i: usize) -> bool {
        if self.gb.curve.points.len() <= 2 || i >= self.gb.curve.points.len() {
            return false;
        }
        self.push_undo();
        self.gb.curve.points.remove(i);
        if i < self.gb.curve.local.len() {
            self.gb.curve.local.remove(i);
        }
        self.selected = None;
        true
    }

    /// Moves point `i` to (x, y). v1.3 (owner DOCX O-4, V13-GRAPH-ENDPOINTS, D13-008): every point moves in x and y —
    /// the two end points too, with a plain drag (no Shift). Points stay in order: x stays between the neighbours (the
    /// first point ≥ 0, the last ≤ 1). Points coinciding in x with point `i` (a Stepped riser) move with it. Before the
    /// first and after the last point the graph keeps the end point's value (`Outside::Clamp`), which the plot draws.
    pub fn move_point(&mut self, i: usize, x: f64, y: f64) {
        let pts = &self.gb.curve.points;
        let n = pts.len();
        if i >= n {
            return;
        }
        let (mut a, mut b) = (i, i);
        while a > 0 && (pts[a].0 - pts[a - 1].0).abs() <= TWIN {
            a -= 1;
        }
        while b + 1 < n && (pts[b + 1].0 - pts[b].0).abs() <= TWIN {
            b += 1;
        }
        let lo = if a == 0 { 0.0 } else { pts[a - 1].0 } + (pts[i].0 - pts[a].0);
        let hi = if b + 1 == n { 1.0 } else { pts[b + 1].0 } - (pts[b].0 - pts[i].0);
        let nx = if lo <= hi { x.clamp(lo, hi) } else { pts[i].0 };
        let dx = nx - pts[i].0;
        for p in &mut self.gb.curve.points[a..=b] {
            p.0 = (p.0 + dx).clamp(0.0, 1.0);
        }
        self.gb.curve.points[i].1 = y.clamp(0.0, 1.0);
        self.gb.enabled = true;
    }

    /// Stores the draft in `values` (OK).
    /// v1.2 (V12-GRAPH-11): the curve as steps — each point's value held
    /// until the next point (straight segments, no smoothing; at most
    /// 32 steps, the curve's 64-point limit).
    pub fn make_stepped(&mut self) {
        let pts = self.gb.curve.points.clone();
        if pts.len() < 2 {
            return;
        }
        self.push_undo();
        let pts: Vec<(f64, f64)> = pts.into_iter().take(32).collect();
        let mut out: Vec<(f64, f64)> = Vec::with_capacity(pts.len() * 2);
        for (i, &(x, y)) in pts.iter().enumerate() {
            out.push((x, y));
            if let Some(&(nx, _)) = pts.get(i + 1) {
                let edge = (nx - 1e-6).max(x);
                if edge > x {
                    out.push((edge, y));
                }
            }
        }
        let mut c = Curve::new(out);
        c.overshoot = self.gb.curve.overshoot;
        self.gb.curve = c.with_smoothness(0.0);
        self.gb.enabled = true;
        self.selected = None;
    }

    /// v1.2: copies the curve to the editor's clipboard (shared by every graph window of this run).
    pub fn copy(&self) {
        if let Ok(mut c) = clipboard().lock() {
            *c = Some(self.gb.curve.clone());
        }
    }

    /// v1.2: pastes the copied curve (its shape, in this graph's range).
    pub fn paste(&mut self) -> bool {
        let Some(c) = clipboard().lock().ok().and_then(|c| c.clone()) else {
            return false;
        };
        self.push_undo();
        self.gb.curve = c;
        self.gb.enabled = true;
        self.selected = None;
        true
    }

    /// v1.2: keyboard access inside the plot — the selected point moves by
    /// `dx`, `dy` (shares of the plot; Shift: ten times as far).
    pub fn nudge(&mut self, dx: f64, dy: f64) {
        let Some(i) = self.selected else {
            return;
        };
        let Some(&(x, y)) = self.gb.curve.points.get(i) else {
            return;
        };
        self.push_undo();
        self.move_point(i, x + dx, y + dy);
    }

    /// v1.2: selects the next (or previous) point.
    pub fn select_step(&mut self, forward: bool) {
        let n = self.gb.curve.points.len();
        if n == 0 {
            return;
        }
        self.selected = Some(match (self.selected, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        });
    }

    /// v1.4 (P14-GRAPH-03): applies the chosen operation to the graph (one
    /// step of the window's own Undo; the live preview follows).
    pub fn apply_op(&mut self) {
        use plumspirit_engine::transform::graph_ops;
        let other = clipboard().lock().ok().and_then(|c| c.clone());
        let [a, b, c] = self.op_args;
        match graph_ops::apply(self.op, &self.gb.curve, a, b, c, other.as_ref(), &self.op_formula) {
            Ok(curve) => {
                let change = graph_ops::max_difference(&curve, &self.gb.curve);
                self.push_undo();
                self.gb.curve = curve;
                self.selected = None;
                self.message = Some(format!(
                    "{}: done ({} points, largest change {:.3} of the graph's height).",
                    graph_ops::OPS[self.op].0,
                    self.gb.curve.points.len(),
                    change
                ));
            }
            Err(e) => self.message = Some(e),
        }
    }

    pub fn commit(&self, values: &mut ParamSet) {
        self.gb.write(values);
    }
}

/// The axis names of a domain (x = 0, x = 1).
pub(crate) fn domain_ends(d: Input) -> (&'static str, &'static str) {
    graph::domain_ends(d)
}

/// The Along menu: the domains a graph is measured along (V12-GRAPH-07,
/// D-033; the tool's own dimension is not one of them).
pub(crate) fn along_choices() -> &'static [&'static str] {
    &graph::DOMAINS[..graph::GRAPH_DOMAINS]
}

fn fmt(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 { format!("{}", v.round() as i64) } else { format!("{v:.2}") }
}

/// The Graph button after a setting's editor (inside its row).
pub(super) fn graph_button(ui: &mut Ui, tool: &str, spec: &ParamSpec, values: &mut ParamSet, keys: KeyRange) {
    if !has_button(tool, spec) {
        // v1.3: a graph stored by v1.2 on a setting the tool reads once did nothing; it can still be removed.
        if let Some(why) = graph::unsupported(tool, spec.key)
            && GraphBinding::read(values, spec, keys).is_some()
            && ui
                .small_button(RichText::new("Remove graph").small())
                .on_hover_text(format!("{why} This setting's stored graph has no effect."))
                .clicked()
        {
            graph::clear(values, spec.key);
        }
        return;
    }
    let on = GraphBinding::read(values, spec, keys).is_some_and(|g| g.enabled);
    let text = if on { RichText::new("Graph ●").small().strong() } else { RichText::new("Graph").small() };
    let tip = if on {
        format!("“{}” follows its graph. Click to edit it.", spec.label)
    } else {
        format!("Open “{}”'s own graph: its value along time, pitch, note order …", spec.label)
    };
    if ui.small_button(text).on_hover_text(tip).clicked()
        && let Some(d) = Draft::open(tool, spec, values, keys)
    {
        ui.data_mut(|m| m.insert_temp(draft_id(tool), Some(d)));
    }
}

/// v1.4 (P14-PREVIEW): the binding of `tool`'s open Graph window, without
/// cloning the rest of the draft (its undo stacks).
fn open_binding(ctx: &egui::Context, tool: &str) -> Option<GraphBinding> {
    ctx.data_mut(|m| m.get_temp_mut_or::<Option<Draft>>(draft_id(tool), None).as_ref().map(|d| d.gb.clone()))
}

/// Opens (`Some`) or closes (`None`) `tool`'s Graph window state directly (tests drive the window without drawing it).
#[cfg(test)]
pub(super) fn put_draft(ctx: &egui::Context, tool: &str, d: Option<Draft>) {
    ctx.data_mut(|m| m.insert_temp(draft_id(tool), d));
}

/// v1.4 (P14-PREVIEW): whether `tool` has an open Graph window.
pub(super) fn is_open(ctx: &egui::Context, tool: &str) -> bool {
    ctx.data_mut(|m| m.get_temp_mut_or::<Option<Draft>>(draft_id(tool), None).is_some())
}

/// v1.4 (P14-PREVIEW): `values` with the open, unconfirmed graph of `tool` written in — what the live preview computes
/// while the Graph window is open. OK writes the same binding into the settings; Cancel or closing the window drops it,
/// and the preview returns to the settings. `None` without an open Graph window. An invalid formula never reaches the
/// binding (the window keeps the last valid curve and shows the error), so the overlay is always a valid setting.
pub(super) fn draft_overlay(ctx: &egui::Context, tool: &str, values: &ParamSet) -> Option<ParamSet> {
    let gb = open_binding(ctx, tool)?;
    let mut v = values.clone();
    gb.write(&mut v);
    Some(v)
}

/// The open graph window of the tool (if any), drawn as its own window.
pub(super) fn show(ctx: &egui::Context, def: &ToolDefinition, values: &mut ParamSet) {
    let id = draft_id(def.id);
    let Some(Some(mut d)) = ctx.data(|m| m.get_temp::<Option<Draft>>(id)) else {
        return;
    };
    let function = def
        .params
        .iter()
        .find(|p| p.spec.key == d.gb.param)
        .and_then(|p| (p.spec.adv > 0).then(|| def.functions.iter().find(|f| f.n == p.spec.adv)).flatten())
        .map_or("Settings", |f| f.name);
    let title = format!("Graph: {} › {} › {}", def.name, function, d.spec_label);
    let mut open = true;
    let mut close = false;
    egui::Window::new(title.as_str())
        .id(egui::Id::new(("v12-graph-window", def.id)))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .show(ctx, |ui| {
            close = body(ui, &mut d, values);
        });
    if !open || close {
        ctx.data_mut(|m| m.insert_temp::<Option<Draft>>(id, None));
    } else {
        ctx.data_mut(|m| m.insert_temp(id, Some(d)));
    }
}

/// The window's content; true when OK or Cancel closed it.
fn body(ui: &mut Ui, d: &mut Draft, values: &mut ParamSet) -> bool {
    let unit = d.display_unit();
    let (x0, x1) = domain_ends(d.gb.domain);
    let what = match d.gb.combine {
        Combine::Multiply => {
            format!("{} along the domain: 100 % = the box's {} {}.", d.spec_label, fmt(d.base), d.unit)
        }
        Combine::Add => format!(
            "{} along the domain: the graph's value is added to the box's {} {}.",
            d.spec_label,
            fmt(d.base),
            d.unit
        ),
        Combine::Replace => format!(
            "{} along the domain: the graph's value replaces the box's {} {}.",
            d.spec_label,
            fmt(d.base),
            d.unit
        ),
    };
    ui.horizontal(|ui| {
        ui.checkbox(&mut d.gb.enabled, "Graph on")
            .on_hover_text("Off keeps the drawing but the setting uses the box's value.");
        ui.label(RichText::new(what).weak());
    });
    plot(ui, d, unit, x0, x1);
    ui.horizontal(|ui| {
        for t in Template::ALL {
            if ui.button(t.label()).clicked() {
                d.template(t);
            }
        }
        if ui
            .button("Stepped")
            .on_hover_text("Turns the graph into steps: each point's value holds until the next point")
            .clicked()
        {
            d.make_stepped();
        }
        ui.separator();
        if ui.button("Copy").on_hover_text("Copies this graph's shape").clicked() {
            d.copy();
            d.message = Some("Graph copied.".into());
        }
        if ui
            .add_enabled(clipboard().lock().is_ok_and(|c| c.is_some()), egui::Button::new("Paste"))
            .on_hover_text("Pastes the copied graph's shape here")
            .clicked()
        {
            d.paste();
        }
        ui.separator();
        if ui
            .add_enabled(!d.undo.is_empty(), egui::Button::new("Undo"))
            .on_hover_text("Undo the last change to this graph (the Undo shortcut does the same while the pointer is over the graph)")
            .clicked()
        {
            d.undo();
        }
        if ui
            .add_enabled(!d.redo.is_empty(), egui::Button::new("Redo"))
            .on_hover_text("Redo the change (the Redo shortcut does the same while the pointer is over the graph)")
            .clicked()
        {
            d.redo();
        }
    });
    // v1.2: named graph presets.
    ui.horizontal(|ui| {
        ui.label("Preset");
        let id = egui::Id::new(("v12-graph-preset-name", d.tool.clone(), d.gb.param));
        let mut name: String = ui.data_mut(|m| m.get_temp(id).unwrap_or_default());
        ui.add(egui::TextEdit::singleline(&mut name).hint_text("name").desired_width(120.0));
        ui.data_mut(|m| m.insert_temp(id, name.clone()));
        if ui.button("Save").on_hover_text("Saves this graph's shape under the name, for any setting's graph").clicked()
        {
            d.message = Some(match presets::save(&name, &d.gb.curve) {
                Ok(()) => format!("Saved the graph preset \"{}\".", name.trim()),
                Err(e) => e,
            });
        }
        let list = presets::load();
        egui::ComboBox::from_id_salt(("v12-graph-preset-load", d.tool.clone(), d.gb.param))
            .selected_text("Load…")
            .show_ui(ui, |ui| {
                if list.is_empty() {
                    ui.weak("No saved presets yet");
                }
                for (n, c) in &list {
                    if ui.selectable_label(false, n).clicked() {
                        d.push_undo();
                        d.gb.curve = c.clone();
                        d.gb.enabled = true;
                        d.selected = None;
                    }
                }
            });
    });
    // Range shown, domain, combine.
    ui.horizontal(|ui| {
        ui.label("Show");
        let (mut from, mut to) = (d.shown(0.0), d.shown(1.0));
        let a = ui.add(egui::DragValue::new(&mut from).speed(1.0).prefix("From "));
        let b = ui.add(egui::DragValue::new(&mut to).speed(1.0).prefix("to "));
        ui.label(unit);
        if (a.changed() || b.changed())
            && let Err(e) = d.set_range(from, to)
        {
            d.message = Some(e);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Along");
        let mut dom = graph::DOMAINS.iter().position(|n| *n == domain_name(d.gb.domain)).unwrap_or(0);
        let before = dom;
        egui::ComboBox::from_id_salt(("v12-graph-dom", d.tool.clone(), d.gb.param))
            .selected_text(graph::DOMAINS[dom])
            .width(230.0)
            .show_ui(ui, |ui| {
                for (i, n) in along_choices().iter().enumerate() {
                    ui.selectable_value(&mut dom, i, *n);
                }
            });
        if dom != before {
            d.gb.domain = domain_at(dom);
        }
        if d.numeric {
            ui.label("Value");
            let mut how = match d.gb.combine {
                Combine::Replace => 0,
                Combine::Add => 1,
                Combine::Multiply => 2,
            };
            let before = how;
            egui::ComboBox::from_id_salt(("v12-graph-how", d.tool.clone(), d.gb.param))
                .selected_text(graph::COMBINES[how])
                .show_ui(ui, |ui| {
                    for (i, n) in graph::COMBINES.iter().enumerate() {
                        ui.selectable_value(&mut how, i, *n);
                    }
                });
            if how != before {
                d.push_undo();
                let new = match how {
                    1 => Combine::Add,
                    2 => Combine::Multiply,
                    _ => Combine::Replace,
                };
                // The new mode starts flat at the box's value.
                let (lo, hi) = match new {
                    Combine::Multiply => (0.0, 2.0),
                    Combine::Add => (-(d.base.abs().max(1.0)), d.base.abs().max(1.0)),
                    Combine::Replace => (d.gb.lo.min(d.base), d.gb.hi.max(d.base)),
                };
                d.gb.combine = new;
                d.gb.lo = lo;
                d.gb.hi = hi;
                d.gb.curve = Curve::flat(d.gb.identity_y(d.base));
            }
        }
    });
    if let Some(w) = d.domain_warning() {
        ui.colored_label(Color32::from_rgb(230, 170, 60), w);
    }
    ui.horizontal(|ui| {
        ui.label("Formula");
        let r = ui.add(egui::TextEdit::singleline(&mut d.formula).desired_width(260.0).hint_text("50+50*sin(x*2*pi)"));
        if ui.button("Apply").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
            d.apply_formula();
        }
    });
    ui.label(
        RichText::new(format!(
            "x = 0 at the {x0}, 1 at the {x1}; the result is in {}. E.g. 100*x   50+50*sin(x*2*pi)",
            if unit.is_empty() { "the setting's unit" } else { unit }
        ))
        .weak()
        .small(),
    );
    ui.label(
        RichText::new(
            "Hold the left mouse button on any point and drag to move it — the first and last points too. \
             Click empty space to add a point, right-click a point to delete it; Tab selects a point and the arrow keys \
             nudge it (Shift: ten times as far). Before the first and after the last point the graph keeps that \
             point's value. The selected point's numbers are below.",
        )
        .weak()
        .small(),
    );
    if let Some(i) = d.selected.filter(|&i| i < d.gb.curve.points.len()) {
        ui.horizontal(|ui| {
            let (px, py) = d.gb.curve.points[i];
            let mut xp = px * 100.0;
            let mut v = d.shown(py);
            ui.label(format!("Point {}", i + 1));
            let a = ui.add(egui::DragValue::new(&mut xp).range(0.0..=100.0).speed(0.5).suffix(" % along"));
            let b = ui.add(egui::DragValue::new(&mut v).speed(0.5).suffix(format!(" {unit}")));
            if a.drag_started() || b.drag_started() || a.gained_focus() || b.gained_focus() {
                d.push_undo();
            }
            if a.changed() || b.changed() {
                let y = d.y_of(v);
                d.move_point(i, xp / 100.0, y);
            }
            if ui.small_button("Delete point").clicked() {
                d.delete_point(i);
            }
        });
    }
    // v1.4 (P14-GRAPH-03): the graph operations.
    egui::CollapsingHeader::new("Operations")
        .id_salt(("v14-graph-ops", d.gb.param))
        .show(ui, |ui| {
            use plumspirit_engine::transform::graph_ops::OPS;
            ui.horizontal(|ui| {
                let before = d.op;
                egui::ComboBox::from_id_salt(("v14-graph-op", d.gb.param))
                    .selected_text(OPS[d.op].0)
                    .show_ui(ui, |ui| {
                        for (i, (name, _)) in OPS.iter().enumerate() {
                            ui.selectable_value(&mut d.op, i, *name);
                        }
                    });
                if d.op != before {
                    d.op_args = OP_DEFAULTS[d.op];
                }
                if ui
                    .button("Apply operation")
                    .on_hover_text("Changes this graph (Undo in this window takes it back); the preview follows.")
                    .clicked()
                {
                    d.apply_op();
                }
            });
            ui.horizontal(|ui| {
                for (k, label) in OPS[d.op].1.iter().enumerate() {
                    if !label.is_empty() {
                        ui.label(RichText::new(*label).small());
                        ui.add(egui::DragValue::new(&mut d.op_args[k]).speed(0.01));
                    }
                }
                if d.op == 19 {
                    ui.label("y′ =");
                    ui.add(egui::TextEdit::singleline(&mut d.op_formula).desired_width(200.0));
                }
            });
            ui.label(
                RichText::new("x and y are the graph's own 0 – 1 coordinates. Sampling operations use 64 points; a formula is exact at those points.")
                    .weak()
                    .small(),
            );
        });
    if let Some(m) = &d.message {
        ui.label(RichText::new(m).small());
    }
    ui.separator();
    let mut closed = false;
    ui.horizontal(|ui| {
        if ui.button("Remove graph").on_hover_text("Deletes this setting's graph (the box's value is used).").clicked()
        {
            graph::clear(values, d.gb.param);
            closed = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Cancel").clicked() {
                closed = true;
            }
            if ui.button("OK").clicked() {
                d.commit(values);
                closed = true;
            }
        });
    });
    closed
}

fn domain_name(d: Input) -> &'static str {
    graph::DOMAINS[match d {
        Input::Time => 0,
        Input::Pitch => 1,
        Input::NoteIndex => 2,
        Input::Velocity => 3,
        Input::Subchannel => 4,
        Input::PatternPhase => 5,
        Input::Tool => 6,
    }]
}

fn domain_at(i: usize) -> Input {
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

/// The plot: labelled value axis, domain ends, the curve and its points. V12-GRAPH-10: the Graph editor inside Clip
/// Properties (Advanced Operations F20): templates, Stepped, Copy / Paste, Undo and the plot over the notes in time
/// order. `target` 0 velocity / 1 gate (shares in %), 2 key (semitones). Writes 33 evenly spaced values ×1,000 to
/// `out`.
pub(crate) fn clip_graph(ui: &mut Ui, target: usize, out: &mut Vec<i64>) {
    let spec = if target == 2 {
        plumspirit_engine::transform::param::float("clip.f20", "Key shift", -48.0, 48.0, 0.0, "semitones")
    } else {
        plumspirit_engine::transform::param::float(
            "clip.f20",
            if target == 0 { "Velocity" } else { "Gate" },
            0.0,
            400.0,
            100.0,
            "%",
        )
    };
    let id = egui::Id::new(("v12-clip-graph", target));
    let mut d: Draft = ui.data_mut(|m| m.get_temp::<Draft>(id)).unwrap_or_else(|| {
        let values = ParamSet::defaults(std::slice::from_ref(&spec));
        let mut d = Draft::open("clip_properties", &spec, &values, KeyRange::Standard).expect("a number setting");
        d.gb.enabled = true;
        d
    });
    ui.horizontal(|ui| {
        for t in Template::ALL {
            if ui.button(t.label()).clicked() {
                d.template(t);
            }
        }
        if ui.button("Stepped").clicked() {
            d.make_stepped();
        }
        if ui.button("Copy").clicked() {
            d.copy();
        }
        if ui.add_enabled(clipboard().lock().is_ok_and(|c| c.is_some()), egui::Button::new("Paste")).clicked() {
            d.paste();
        }
        if ui.add_enabled(!d.undo.is_empty(), egui::Button::new("Undo")).clicked() {
            d.undo();
        }
    });
    let unit = if target == 2 { "semitones" } else { "%" };
    plot(ui, &mut d, unit, "first note", "last note");
    let scale = if target == 2 { 1.0 } else { 100.0 };
    *out = (0..33).map(|i| (d.gb.value(f64::from(i) / 32.0) / scale * 1000.0).round() as i64).collect();
    ui.data_mut(|m| m.insert_temp(id, d));
}

fn plot(ui: &mut Ui, d: &mut Draft, unit: &str, x0: &str, x1: &str) {
    let size = Vec2::new(ui.available_width().clamp(320.0, 900.0), 230.0);
    let (outer, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let left = 54.0;
    let r = Rect::from_min_max(
        Pos2::new(outer.left() + left, outer.top() + 8.0),
        Pos2::new(outer.right() - 10.0, outer.bottom() - 18.0),
    );
    let p = ui.painter_at(outer);
    let vis = ui.visuals();
    p.rect_filled(r, 0.0, vis.extreme_bg_color);
    let grid = Stroke::new(1.0, vis.weak_text_color().gamma_multiply(0.35));
    for k in 0..=8 {
        let y = r.bottom() - r.height() * k as f32 / 8.0;
        p.line_segment([Pos2::new(r.left(), y), Pos2::new(r.right(), y)], grid);
        p.text(
            Pos2::new(r.left() - 4.0, y),
            Align2::RIGHT_CENTER,
            format!("{} {unit}", fmt(d.shown(k as f64 / 8.0))),
            FontId::proportional(10.0),
            vis.weak_text_color(),
        );
    }
    for k in 1..4 {
        let x = r.left() + r.width() * k as f32 / 4.0;
        p.line_segment([Pos2::new(x, r.top()), Pos2::new(x, r.bottom())], grid);
    }
    p.rect_stroke(r, 0.0, Stroke::new(1.0, vis.weak_text_color()), egui::StrokeKind::Inside);
    p.text(
        Pos2::new(r.left(), r.bottom() + 2.0),
        Align2::LEFT_TOP,
        x0,
        FontId::proportional(10.0),
        vis.weak_text_color(),
    );
    p.text(
        Pos2::new(r.right(), r.bottom() + 2.0),
        Align2::RIGHT_TOP,
        x1,
        FontId::proportional(10.0),
        vis.weak_text_color(),
    );
    let to_screen =
        |x: f64, y: f64| Pos2::new(r.left() + r.width() * x as f32, r.bottom() - r.height() * y.clamp(0.0, 1.0) as f32);
    let from_screen = |q: Pos2| {
        (
            f64::from((q.x - r.left()) / r.width()).clamp(0.0, 1.0),
            f64::from((r.bottom() - q.y) / r.height()).clamp(0.0, 1.0),
        )
    };
    // The curve (sampled, so smoothness and outside policies show as run).
    let col = if d.gb.enabled { Color32::from_rgb(200, 30, 30) } else { vis.weak_text_color() };
    let pts: Vec<Pos2> = (0..=200)
        .map(|k| {
            let x = k as f64 / 200.0;
            to_screen(x, d.gb.curve.eval(x))
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(2.0, col)));
    d.plot_rect = Some(r);
    let hit = |q: Pos2, pts: &[(f64, f64)]| {
        pts.iter()
            .enumerate()
            .map(|(i, &(x, y))| (i, to_screen(x, y).distance(q)))
            .filter(|(_, dist)| *dist <= HIT_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    };
    let hovered = d.dragging.or_else(|| resp.hover_pos().and_then(|h| hit(h, &d.gb.curve.points)));
    for (i, &(x, y)) in d.gb.curve.points.iter().enumerate() {
        let c = to_screen(x, y);
        let big = hovered == Some(i) || d.selected == Some(i);
        let sq = Rect::from_center_size(c, Vec2::splat(if big { 12.0 } else { 10.0 }));
        p.rect_filled(sq, 0.0, if hovered == Some(i) { col.gamma_multiply(0.45) } else { vis.extreme_bg_color });
        p.rect_stroke(
            sq,
            0.0,
            Stroke::new(if d.selected == Some(i) { 2.5 } else { 1.5 }, col),
            egui::StrokeKind::Inside,
        );
    }
    // v1.3 (V13-GRAPH-LEFT-DRAG / -EVERY-POINT): egui reports a drag only after the pointer has moved past its drag
    // threshold, and the pointer is already there by then; the point is grabbed where the button went down (the press
    // origin), so a quick drag never misses its point.
    if resp.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
        if let Some(o) = origin
            && let Some(i) = hit(o, &d.gb.curve.points)
        {
            d.push_undo();
            let (x, y) = d.gb.curve.points[i];
            d.grab = to_screen(x, y) - o;
            d.dragging = Some(i);
            d.selected = Some(i);
        }
    }
    if resp.dragged()
        && let (Some(i), Some(q)) = (d.dragging, resp.interact_pointer_pos())
    {
        let (x, y) = from_screen(q + d.grab);
        d.move_point(i, x, y);
    }
    if resp.drag_stopped() {
        d.dragging = None;
        d.grab = Vec2::ZERO;
    }
    if d.dragging.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if hovered.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    if resp.clicked()
        && let Some(q) = resp.interact_pointer_pos()
    {
        match hit(q, &d.gb.curve.points) {
            Some(i) => d.selected = Some(i),
            None => {
                let (x, y) = from_screen(q);
                d.selected = d.add_point(x, y);
            }
        }
    }
    if resp.secondary_clicked()
        && let Some(q) = resp.interact_pointer_pos()
        && let Some(i) = hit(q, &d.gb.curve.points)
    {
        d.delete_point(i);
    }
    if let Some(h) = resp.hover_pos() {
        let tip = match hovered.and_then(|i| d.gb.curve.points.get(i).map(|p| (i, *p))) {
            Some((i, (x, y))) => format!(
                "Point {}: {:.1} % along, {} {unit} — hold the left button and drag to move it; right-click deletes it",
                i + 1,
                x * 100.0,
                fmt(d.shown(y))
            ),
            None => {
                let (x, y) = from_screen(h);
                format!("{:.0} % along: {} {unit} — click to add a point", x * 100.0, fmt(d.shown(y)))
            }
        };
        resp.clone().on_hover_text(tip);
        // The window's own Undo / Redo while the pointer is over the graph
        // (consumed, so the project's Undo does not also run).
        let (z, yk) = ui.input_mut(|i| {
            (i.consume_key(egui::Modifiers::COMMAND, Key::Z), i.consume_key(egui::Modifiers::COMMAND, Key::Y))
        });
        if z {
            d.undo();
        }
        if yk {
            d.redo();
        }
        // v1.2 (V12-GRAPH-11): keyboard access — Tab / Shift+Tab select a point, the arrow keys move it (Shift: ten
        // times as far), Delete removes it.
        let (tab, back, left, right, up, down, del, big) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, Key::Tab),
                i.consume_key(egui::Modifiers::SHIFT, Key::Tab),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::Delete),
                i.modifiers.shift,
            )
        });
        if tab {
            d.select_step(true);
        }
        if back {
            d.select_step(false);
        }
        let step = if big { 0.05 } else { 0.005 };
        let dx = if right {
            step
        } else if left {
            -step
        } else {
            0.0
        };
        let dy = if up {
            step
        } else if down {
            -step
        } else {
            0.0
        };
        if dx != 0.0 || dy != 0.0 {
            d.nudge(dx, dy);
        }
        if del && let Some(i) = d.selected {
            d.delete_point(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumspirit_engine::transform::param::float;

    fn spec() -> ParamSpec {
        float("size", "Size", 0.0, 1000.0, 10.0, "keys")
    }

    fn open() -> Draft {
        let s = spec();
        let values = ParamSet::defaults(std::slice::from_ref(&s));
        Draft::open("tumours", &s, &values, KeyRange::Standard).unwrap()
    }

    #[test]
    fn stepped_copy_paste_keyboard_and_presets() {
        let mut d = open();
        d.add_point(0.5, 0.9).unwrap();
        d.make_stepped();
        // Held until the next point.
        let c = &d.gb.curve;
        assert!((c.eval(0.25) - c.eval(0.0)).abs() < 1e-9);
        assert!((c.eval(0.75) - 0.9).abs() < 1e-6, "{}", c.eval(0.75));
        d.copy();
        let mut e = open();
        assert!(e.paste());
        assert_eq!(e.gb.curve, d.gb.curve);
        e.undo();
        assert_ne!(e.gb.curve, d.gb.curve);
        // Keyboard: select the first point and move it up.
        e.select_step(true);
        let y0 = e.gb.curve.points[0].1;
        e.nudge(0.0, 0.05);
        assert!(e.gb.curve.points[0].1 > y0);
        e.select_step(false);
        assert_eq!(e.selected, Some(e.gb.curve.points.len() - 1));
        // Presets: format / parse round trip, bad lines skipped.
        let list = vec![("Ramp".to_string(), d.gb.curve.clone())];
        let text = presets::format(&list) + "broken line\n";
        let back = presets::parse(&text);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].0, "Ramp");
        assert_eq!(back[0].1.points.len(), d.gb.curve.points.len());
    }

    /// V12-GRAPH-07 / D-033: the Along menu offers the six measured domains, each with named ends; a graph saved along
    /// the tool's own dimension keeps it and is explained in the window.
    #[test]
    fn the_along_menu_offers_measured_domains_and_explains_the_tool_dimension() {
        let menu = along_choices();
        assert_eq!(menu.len(), 6);
        assert!(!menu.iter().any(|n| n.contains("own dimension")));
        for (i, n) in menu.iter().enumerate() {
            assert_eq!(domain_name(domain_at(i)), *n);
            let (a, b) = domain_ends(domain_at(i));
            assert_ne!(a, b);
        }
        let mut d = open();
        assert_eq!(d.domain_warning(), None);
        d.gb.domain = Input::Tool;
        assert!(d.domain_warning().is_some_and(|w| w.ends_with('.')));
    }

    #[test]
    fn the_size_graph_opens_flat_at_100_percent_over_0_to_200() {
        let d = open();
        assert_eq!(d.display_unit(), "%");
        assert!((d.shown(0.0) - 0.0).abs() < 1e-9 && (d.shown(1.0) - 200.0).abs() < 1e-9);
        assert!(d.gb.curve.points.iter().all(|p| (d.shown(p.1) - 100.0).abs() < 1e-9));
        assert!(!d.gb.enabled, "a new graph is off until something is drawn");
    }

    #[test]
    fn points_add_move_delete_and_undo_redo_inside_the_window() {
        let mut d = open();
        let i = d.add_point(0.5, 0.9).unwrap();
        assert_eq!(i, 1);
        assert!(d.gb.enabled);
        d.push_undo();
        d.move_point(1, 0.7, 0.2);
        assert_eq!(d.gb.curve.points[1], (0.7, 0.2));
        // v1.3: end points move in x too (no Shift), but not past a neighbour.
        d.move_point(0, 0.3, 0.4);
        assert_eq!(d.gb.curve.points[0], (0.3, 0.4));
        assert!(d.undo());
        assert_eq!(d.gb.curve.points[1], (0.5, 0.9));
        assert!(d.redo());
        assert!(d.delete_point(1));
        assert!(!d.delete_point(0) || d.gb.curve.points.len() >= 2);
        assert_eq!(d.gb.curve.points.len(), 2);
        assert!(!d.delete_point(0), "two points always remain");
    }

    /// Draws the plot in a headless egui context, feeding `events` (v1.3).
    fn plot_frame(ctx: &egui::Context, d: &mut Draft, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 400.0))),
            events,
            ..Default::default()
        };
        let mut o = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| plot(ui, d, "keys", "start", "end"));
        });
        o.textures_delta.clear();
    }

    /// Presses the left button on `from`, moves to `to` in one frame (a quick drag: egui reports the drag only once the
    /// pointer is already at `to`) and releases there.
    fn drag(ctx: &egui::Context, d: &mut Draft, from: Pos2, to: Pos2) {
        let b = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        plot_frame(ctx, d, vec![egui::Event::PointerMoved(from)]);
        plot_frame(ctx, d, vec![b(from, true)]);
        plot_frame(ctx, d, vec![egui::Event::PointerMoved(to)]);
        plot_frame(ctx, d, vec![b(to, false)]);
        plot_frame(ctx, d, vec![]);
    }

    fn screen(d: &Draft, i: usize) -> Pos2 {
        let r = d.plot_rect.expect("plot drawn");
        let (x, y) = d.gb.curve.points[i];
        Pos2::new(r.left() + r.width() * x as f32, r.bottom() - r.height() * y as f32)
    }

    /// v1.3 (owner DOCX O-4; V13-GRAPH-ENDPOINTS, -LEFT-DRAG, -EVERY-POINT): a plain left drag (no Shift) moves every
    /// point in x and y — the two default end points too — even when the pointer is 30 points away from the point by
    /// the time egui reports the drag (the v1.2 hit test, made at that moment with an 8-point radius, grabbed nothing).
    #[test]
    fn every_point_moves_with_a_plain_left_drag_even_a_quick_one() {
        let ctx = egui::Context::default();
        let mut d = open();
        d.add_point(0.5, 0.5).unwrap();
        plot_frame(&ctx, &mut d, vec![]);
        let r = d.plot_rect.unwrap();
        let before = d.gb.curve.points.clone();
        // First point: right and up.
        let p0 = screen(&d, 0);
        drag(&ctx, &mut d, p0, p0 + Vec2::new(30.0, -30.0));
        // Last point: left and down.
        let p2 = screen(&d, 2);
        drag(&ctx, &mut d, p2, p2 + Vec2::new(-30.0, 30.0));
        // Middle point: up only.
        let p1 = screen(&d, 1);
        drag(&ctx, &mut d, p1, p1 + Vec2::new(0.0, -40.0));
        let after = &d.gb.curve.points;
        let (dx, dy) = (30.0 / f64::from(r.width()), 30.0 / f64::from(r.height()));
        assert!((after[0].0 - (before[0].0 + dx)).abs() < 1e-3, "{after:?}");
        assert!((after[0].1 - (before[0].1 + dy)).abs() < 1e-3, "{after:?}");
        assert!((after[2].0 - (before[2].0 - dx)).abs() < 1e-3, "{after:?}");
        assert!((after[2].1 - (before[2].1 - dy).max(0.0)).abs() < 1e-3, "{after:?}");
        assert!((after[1].0 - 0.5).abs() < 1e-3, "{after:?}");
        assert!(after[1].1 > 0.5 + 0.1, "{after:?}");
        assert!(d.gb.enabled);
        // Each drag is one Undo step of the window.
        assert_eq!(d.undo.len(), 4, "add + three drags");
        // Outside the moved end points the graph keeps their values.
        assert!((d.gb.curve.eval(0.0) - after[0].1).abs() < 1e-9);
        assert!((d.gb.curve.eval(1.0) - after[2].1).abs() < 1e-9);
    }

    /// v1.3: a point cannot be dragged past its neighbour; a press away from
    /// every point grabs nothing (and a plain click there adds a point).
    #[test]
    fn points_keep_their_order_and_empty_space_is_not_grabbed() {
        let ctx = egui::Context::default();
        let mut d = open();
        d.add_point(0.5, 0.5).unwrap();
        plot_frame(&ctx, &mut d, vec![]);
        let p0 = screen(&d, 0);
        drag(&ctx, &mut d, p0, p0 + Vec2::new(600.0, 0.0));
        let pts = d.gb.curve.points.clone();
        assert!((pts[0].0 - pts[1].0).abs() < 1e-9 && pts[0].0 <= pts[1].0, "{pts:?}");
        let r = d.plot_rect.unwrap();
        let empty = Pos2::new(r.left() + r.width() * 0.25, r.top() + 5.0);
        drag(&ctx, &mut d, empty, empty + Vec2::new(40.0, 40.0));
        assert_eq!(d.gb.curve.points, pts, "nothing grabbed");
    }

    /// v1.3: a Stepped riser (two points 1e-6 apart) moves as one, so the step stays vertical.
    #[test]
    fn a_stepped_riser_moves_as_one() {
        let mut d = open();
        d.add_point(0.5, 0.8).unwrap();
        d.make_stepped();
        let i = d.gb.curve.points.iter().position(|p| (p.0 - 0.5).abs() < 1e-12).unwrap();
        let twin = d.gb.curve.points[i - 1].0;
        assert!((0.5 - twin) < 1e-5);
        d.move_point(i, 0.6, 0.8);
        let pts = &d.gb.curve.points;
        assert!((pts[i].0 - 0.6).abs() < 1e-12, "{pts:?}");
        assert!((pts[i].0 - pts[i - 1].0 - (0.5 - twin)).abs() < 1e-12, "{pts:?}");
        assert!(pts.windows(2).all(|w| w[0].0 <= w[1].0), "{pts:?}");
    }

    #[test]
    fn changing_the_shown_range_keeps_each_point_value() {
        let mut d = open();
        d.add_point(0.5, 0.75); // 150 %
        d.set_range(0.0, 400.0).unwrap();
        let v: Vec<f64> = d.gb.curve.points.iter().map(|p| d.shown(p.1)).collect();
        assert!((v[1] - 150.0).abs() < 1e-9, "{v:?}");
        assert!(d.set_range(5.0, 5.0).is_err());
    }

    #[test]
    fn the_formula_and_ok_write_the_graph_and_cancel_writes_nothing() {
        let s = spec();
        let mut values = ParamSet::defaults(std::slice::from_ref(&s));
        let before = values.clone();
        let mut d = Draft::open("tumours", &s, &values, KeyRange::Standard).unwrap();
        d.formula = "50+50*sin(x*2*pi)".into();
        d.apply_formula();
        assert!(d.message.as_deref().unwrap().starts_with("Sampled at"));
        assert_eq!(values, before, "nothing reaches the values before OK");
        d.commit(&mut values);
        let gb = GraphBinding::read(&values, &s, KeyRange::Standard).unwrap();
        assert!(gb.enabled);
        assert!((gb.value(0.25) - 1.0).abs() < 0.01);
    }

    /// v1.4 (P14-PREVIEW): what the preview computes while a Graph window is open follows every change of the draft
    /// before OK; Cancel restores the settings; OK makes the settings equal to what was previewed.
    #[test]
    fn the_live_preview_follows_the_open_draft_and_cancel_restores_the_settings() {
        let ctx = egui::Context::default();
        let s = spec();
        let mut values = ParamSet::defaults(std::slice::from_ref(&s));
        let before = values.clone();
        assert!(!is_open(&ctx, "tumours"));
        assert_eq!(draft_overlay(&ctx, "tumours", &values), None);
        // Open the window: the draft is stored per tool, nothing is written.
        let mut d = Draft::open("tumours", &s, &values, KeyRange::Standard).unwrap();
        ctx.data_mut(|m| m.insert_temp(draft_id("tumours"), Some(d.clone())));
        assert!(is_open(&ctx, "tumours"));
        assert!(!is_open(&ctx, "other_tool"), "drafts are per tool");
        let first = draft_overlay(&ctx, "tumours", &values).unwrap();
        // Drag a point (what `plot` does on a drag frame): the overlay moves
        // with it although the settings are untouched.
        let i = d.add_point(0.5, 0.2).unwrap();
        d.move_point(i, 0.5, 0.9);
        ctx.data_mut(|m| m.insert_temp(draft_id("tumours"), Some(d.clone())));
        let dragged = draft_overlay(&ctx, "tumours", &values).unwrap();
        assert_ne!(dragged.fingerprint(), first.fingerprint());
        assert_eq!(values, before, "the settings change only on OK");
        let live = GraphBinding::read(&dragged, &s, KeyRange::Standard).unwrap();
        assert!((live.curve.points[i].1 - d.gb.curve.points[i].1).abs() < 1e-12);
        // An invalid formula keeps the last valid curve in the overlay.
        d.formula = "50+".into();
        d.apply_formula();
        assert!(d.message.is_some());
        ctx.data_mut(|m| m.insert_temp(draft_id("tumours"), Some(d.clone())));
        assert_eq!(draft_overlay(&ctx, "tumours", &values).unwrap().fingerprint(), dragged.fingerprint());
        // Cancel: the window's state is dropped, the preview reads the settings.
        ctx.data_mut(|m| m.insert_temp::<Option<Draft>>(draft_id("tumours"), None));
        assert!(!is_open(&ctx, "tumours"));
        assert_eq!(draft_overlay(&ctx, "tumours", &values), None);
        // OK: the settings become exactly what the preview showed.
        d.commit(&mut values);
        assert_eq!(values.fingerprint(), dragged.fingerprint());
    }

    /// v1.4 (P14-GRAPH-03): every operation runs on the draft as one step of
    /// the window's own Undo, and the live preview overlay follows it.
    #[test]
    fn graph_operations_edit_the_draft_with_local_undo_and_reach_the_preview() {
        use plumspirit_engine::transform::graph_ops::OPS;
        let ctx = egui::Context::default();
        let s = spec();
        let values = ParamSet::defaults(std::slice::from_ref(&s));
        let mut d = open();
        d.add_point(0.3, 0.8).unwrap();
        d.add_point(0.7, 0.2).unwrap();
        for op in 0..OPS.len() {
            if op == 16 {
                d.copy();
            }
            let before = d.gb.curve.clone();
            d.op = op;
            d.op_args = OP_DEFAULTS[op];
            d.apply_op();
            assert!(d.message.is_some(), "{}", OPS[op].0);
            if d.gb.curve != before {
                put_draft(&ctx, "tumours", Some(d.clone()));
                let live = draft_overlay(&ctx, "tumours", &values).unwrap();
                let g = GraphBinding::read(&live, &s, KeyRange::Standard).unwrap();
                assert_eq!(g.curve, d.gb.curve, "{}", OPS[op].0);
                assert!(d.undo(), "{}: one Undo step", OPS[op].0);
                assert_eq!(d.gb.curve, before, "{}", OPS[op].0);
                assert!(d.redo());
            }
        }
    }
}
