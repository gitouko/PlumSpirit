//! Clip Properties (v1.1 V11-CLIP-01, DOCX p.2: "behaves and provides similar inbuilt features as the existing Note
//! Properties … also features that manipulate notes inside that selection"). **Alt+Enter**, the clip menu (Track List)
//! and Edit → *Clip Properties…* (Piano Roll: the opened clip): one window for every selected clip —
//!
//! * the clips: name, colour, mute, start (one clip) or *Move by* (several), length, window offset, Loop and its
//!   length. A field shows the common value; one that differs between the clips shows *Mixed* and is left alone unless
//!   it is edited (as in Note Properties);
//! * the notes the clips play (their windows; a looping clip: its loop): *Transpose* by semitones and *Velocity* set to
//!   / changed by a value. Linked clips share their notes, so each note changes once.
//!
//! Apply is one undo step (*Clip Properties*); nothing changes half-way: a value that cannot apply to every clip (a
//! pitch past the keyboard, a clip before the song's start) is refused with the reason and the window stays open.

use super::PlumSpiritApp;
use super::dialogs::Dialog;
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::editor::clip_ops::{target_of, windows};
use plumspirit_engine::editor::clips::{ClipProps, set_props};
use plumspirit_engine::editor::mass_change::{MassChange, MassField};
use plumspirit_engine::history::Operation;
use plumspirit_engine::model::{ClipId, ClipPlacement, PlumDocument};
use plumspirit_engine::view::grid::MeterMap;

/// What Velocity does to the clips' notes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VelocityMode {
    #[default]
    Keep,
    /// Every note gets the value (1 – 127).
    Set,
    /// Every note's velocity changes by the value (−126 – +126, kept in
    /// 1 – 127).
    Add,
}

/// Mute / Loop / Colour choice: keep each clip's value, or set one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tri {
    #[default]
    Keep,
    On,
    Off,
}

impl Tri {
    fn of(v: Option<bool>) -> Tri {
        match v {
            Some(true) => Tri::On,
            Some(false) => Tri::Off,
            None => Tri::Keep,
        }
    }
}

/// The colour choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorChoice {
    #[default]
    Keep,
    Track,
    Custom([u8; 3]),
}

/// The values the window opened with (a field equal to its opening value is left alone).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Opening {
    name: String,
    muted: Tri,
    color: ColorChoice,
    start: String,
    length: String,
    offset: String,
    looping: Tri,
    loop_len: String,
}

/// The Clip Properties window's state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipPropsDialog {
    pub ids: Vec<ClipId>,
    pub name: String,
    pub name_mixed: bool,
    pub color: ColorChoice,
    pub muted: Tri,
    /// One clip: its start (ticks or Measure:Beat:Tick); several: Move by (± ticks).
    pub start: String,
    pub length: String,
    pub offset: String,
    pub looping: Tri,
    pub loop_len: String,
    pub transpose: i32,
    pub velocity: VelocityMode,
    pub velocity_value: i32,
    pub error: Option<String>,
    /// How many notes the clips play (their windows, each shared note once).
    pub notes: usize,
    /// v1.2 (V12-CLIPPROPS-MASS-CHANGE): Domino's Mass Change, one text per
    /// field in [`MassField::ALL`] order (V, S, G, N, T).
    pub mass: [String; 5],
    /// The last Preview's summary (cleared when a field changes).
    pub preview: Option<String>,
    /// v1.2 (V12-CLIP-PROPERTIES): the Advanced Operations chain.
    pub adv: Advanced,
    opening: Opening,
}

/// v1.2 (contract §024): Clip Properties — Advanced Operations. One switch, one text and one menu choice per operation
/// F01 – F20; F21 is the chain order (`chain`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advanced {
    pub on: [bool; 20],
    pub text: [String; 20],
    pub choice: [usize; 20],
    pub chain: String,
    /// F20's drawn graph (V12-GRAPH-10): 33 values ×1,000 evenly over the
    /// notes (shares for velocity / gate, semitones for the key).
    pub drawn: Vec<i64>,
    /// The last check's sentence.
    pub checked: Option<String>,
}

impl Default for Advanced {
    fn default() -> Advanced {
        let text = [
            "0", "+960", "3840", "+0", "960 x 4", "", "{name} {n}", "#e05050, #50a0e0", "+12", "100", "50%, +0",
            "200%", "=x", "=x", "=x", "=x", "0, 1", "1, 2", "v >= 64", "100%, 50%",
        ]
        .map(String::from);
        Advanced { on: [false; 20], text, choice: [0; 20], chain: String::new(), drawn: Vec::new(), checked: None }
    }
}

/// What each operation's text holds (shown as its hint).
const ADV_HINTS: [&str; 20] = [
    "start (ticks or Bar:Beat:Tick)",
    "± ticks",
    "ticks, or percent with Scale",
    "± ticks",
    "period x count (ticks)",
    "",
    "{name} {n}",
    "#rrggbb, #rrggbb …",
    "± semitones",
    "velocity / change",
    "scale %, ± ticks",
    "percent",
    "n, n%, *n, /n, +n, -n or =formula (x, i, n)",
    "n, n%, *n, /n, +n, -n or =formula (x, i, n)",
    "n, n%, *n, /n, +n, -n or =formula (x, i, n)",
    "n, n%, *n, /n, +n, -n or =formula (x, i, n)",
    "Subchannel positions: 0, 1, 2 …",
    "MIDI channels 1 – 16: 1, 2 …",
    "formula of p, v, t, g, i, n (true ≠ 0)",
    "from %, to %",
];

fn num(text: &str, what: &str) -> Result<f64, String> {
    let t = text.trim().replace([',', '_', ' ', '%'], "").replace('−', "-");
    t.trim_start_matches('+').parse::<f64>().map_err(|_| format!("{what}: \"{}\" is not a number.", text.trim()))
}

fn nums(text: &str, what: &str) -> Result<Vec<i64>, String> {
    text.split([',', ' ', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<i64>().map_err(|_| format!("{what}: \"{s}\" is not a whole number.")))
        .collect()
}

impl Advanced {
    pub fn any(&self) -> bool {
        self.on.iter().any(|&b| b)
    }

    /// The chain, in its order (F21), or the sentence of the first error.
    pub fn ops(&self, meter: Option<&MeterMap>) -> Result<Vec<plumspirit_engine::editor::clip_ops::ClipOp>, String> {
        use plumspirit_engine::editor::clip_ops::{self as co, ClipOp, GraphTarget, MuteOp, Resize};
        let mut v = Vec::new();
        for k in 0..20 {
            if !self.on[k] {
                continue;
            }
            let t = self.text[k].as_str();
            let name = co::NAMES[k];
            let op = match k {
                0 => ClipOp::Place(parse_position(t, meter, "start")?),
                1 => ClipOp::Shift(parse_signed(t)?),
                2 => ClipOp::Resize(match self.choice[k] {
                    0 => Resize::Set(parse_position(t, None, "length")?),
                    1 => Resize::Scale(num(t, name)? / 100.0),
                    _ => Resize::ToNotes,
                }),
                3 => ClipOp::Window(parse_signed(t)?),
                4 => {
                    let parts: Vec<&str> = t.split(['x', 'X', '×', '*']).collect();
                    if parts.len() != 2 {
                        return Err(format!("{name}: write the period and the count, like 960 x 4."));
                    }
                    ClipOp::Loop {
                        period: num(parts[0], name)?.max(1.0) as u64,
                        count: num(parts[1], name)?.clamp(1.0, 1e6) as u32,
                    }
                }
                5 => ClipOp::Mute([MuteOp::Mute, MuteOp::Unmute, MuteOp::Toggle][self.choice[k].min(2)]),
                6 => ClipOp::Name(t.to_string()),
                7 => ClipOp::Color(co::palette(t)?),
                8 => ClipOp::Transpose(num(t, name)?.round() as i32),
                9 => {
                    let x = num(t, name)?.round();
                    if self.choice[k] == 0 {
                        ClipOp::Velocity { set: Some(x.clamp(1.0, 127.0) as u8), add: 0 }
                    } else {
                        ClipOp::Velocity { set: None, add: x as i32 }
                    }
                }
                10 => {
                    let parts: Vec<&str> = t.split(',').collect();
                    let scale = num(parts[0], name)? / 100.0;
                    let offset = parts.get(1).map_or(Ok(0.0), |p| num(p, name))?.round() as i64;
                    ClipOp::Gate { scale, offset }
                }
                11 => ClipOp::Stretch((num(t, name)? / 100.0).max(0.001)),
                12 => ClipOp::Key(co::mass_op(t, name)?),
                13 => ClipOp::Start(co::mass_op(t, name)?),
                14 => ClipOp::GateExpr(co::mass_op(t, name)?),
                15 => ClipOp::VelExpr(co::mass_op(t, name)?),
                16 => ClipOp::SubMap(nums(t, name)?.into_iter().map(|x| x.max(0) as u32).collect()),
                17 => ClipOp::ChannelMap(nums(t, name)?.into_iter().map(|x| (x.clamp(1, 16) - 1) as u8).collect()),
                18 => ClipOp::Filter(co::filter(t)?),
                _ if self.choice[k] >= 12 => {
                    let target =
                        [GraphTarget::Velocity, GraphTarget::Gate, GraphTarget::Key][(self.choice[k] - 12).min(2)];
                    if self.drawn.is_empty() {
                        return Err(format!("{name}: draw the graph first (Graph below the list)."));
                    }
                    ClipOp::IndexDrawn { samples: self.drawn.iter().map(|&v| v as f64 / 1000.0).collect(), target }
                }
                _ => {
                    let parts: Vec<&str> = t.split(',').collect();
                    if parts.len() != 2 {
                        return Err(format!("{name}: write the start and end values, like 100%, 50%."));
                    }
                    let target = [GraphTarget::Velocity, GraphTarget::Gate, GraphTarget::Key][self.choice[k] / 4 % 3];
                    let scale = if target == GraphTarget::Key { 1.0 } else { 100.0 };
                    ClipOp::IndexGraph {
                        from: num(parts[0], name)? / scale,
                        to: num(parts[1], name)? / scale,
                        curve: self.choice[k] % 4,
                        target,
                    }
                }
            };
            v.push(op);
        }
        co::ordered(v, &self.chain)
    }
}

/// The value every clip shares, or `None` (Mixed).
fn common<T: PartialEq + Clone>(v: impl IntoIterator<Item = T>) -> Option<T> {
    let mut it = v.into_iter();
    let first = it.next()?;
    it.all(|x| x == first).then_some(first)
}

fn ticks(t: u64) -> String {
    plumspirit_engine::midi::group_digits(t)
}

/// Parses a tick count or (with a meter) `Measure:Beat:Tick`.
fn parse_position(text: &str, meter: Option<&MeterMap>, what: &str) -> Result<u64, String> {
    if text.contains(':') {
        return meter.ok_or_else(|| "This project has no bars; enter ticks.".to_string())?.parse_position(text);
    }
    super::dialogs::parse_tick(text, what)
}

/// Parses a signed tick count ("−480", "+960").
fn parse_signed(text: &str) -> Result<i64, String> {
    let t = text.trim().replace([',', '_', ' '], "").replace('−', "-");
    if t.is_empty() {
        return Ok(0);
    }
    t.trim_start_matches('+').parse::<i64>().map_err(|_| format!("\"{}\" is not a whole number of ticks.", text.trim()))
}

impl ClipPropsDialog {
    /// The window for clips `ids` of `doc`.
    pub fn new(doc: &PlumDocument, ids: Vec<ClipId>, meter: Option<&MeterMap>) -> ClipPropsDialog {
        let ps: Vec<ClipPlacement> = ids.iter().filter_map(|&id| doc.clips().placement(id)).collect();
        let one = ps.len() == 1;
        let name = common(ps.iter().map(|p| p.name.clone()));
        let muted = Tri::of(common(ps.iter().map(|p| p.muted)));
        let color = match common(ps.iter().map(|p| p.color)) {
            Some(None) => ColorChoice::Track,
            Some(Some(c)) => ColorChoice::Custom([(c >> 16) as u8, (c >> 8) as u8, c as u8]),
            None => ColorChoice::Keep,
        };
        let start = if one {
            meter.map_or_else(|| ticks(ps[0].start), |m| m.format_position(ps[0].start))
        } else {
            "0".to_string()
        };
        let span = |p: &ClipPlacement| {
            let (a, b) = plumspirit_engine::editor::clips::clip_span(doc, p);
            b.saturating_sub(a)
        };
        let length = common(ps.iter().map(span)).map(ticks).unwrap_or_default();
        let offset = common(ps.iter().map(|p| p.offset)).map(ticks).unwrap_or_default();
        let looping = Tri::of(common(ps.iter().map(ClipPlacement::loops)));
        let loop_len =
            common(ps.iter().map(|p| p.loop_region().map(|r| r.len))).flatten().map(ticks).unwrap_or_default();
        let notes = windows(doc, &ps)
            .iter()
            .filter_map(|(c, ws)| {
                let n = doc.notes_of(*c)?;
                let mut ws = ws.clone();
                ws.sort_unstable();
                // Each note once: merge the windows first.
                let mut merged: Vec<(u64, u64)> = Vec::new();
                for (a, b) in ws {
                    match merged.last_mut() {
                        Some(l) if a <= l.1 => l.1 = l.1.max(b),
                        _ => merged.push((a, b)),
                    }
                }
                Some(merged.iter().map(|&(a, b)| if b > a { n.count_starting_in(a, b - 1) } else { 0 }).sum::<usize>())
            })
            .sum();
        let opening = Opening {
            name: name.clone().flatten().unwrap_or_default(),
            muted,
            color,
            start: start.clone(),
            length: length.clone(),
            offset: offset.clone(),
            looping,
            loop_len: loop_len.clone(),
        };
        ClipPropsDialog {
            ids,
            name: opening.name.clone(),
            name_mixed: name.is_none(),
            color,
            muted,
            start,
            length,
            offset,
            looping,
            loop_len,
            transpose: 0,
            velocity: VelocityMode::Keep,
            velocity_value: 100,
            error: None,
            notes,
            mass: Default::default(),
            preview: None,
            adv: Advanced::default(),
            opening,
        }
    }

    /// v1.2: whether a Mass Change field is filled.
    pub fn uses_mass(&self) -> bool {
        self.mass.iter().any(|m| !m.trim().is_empty())
    }

    /// v1.2: the Mass Change, with Transpose and Velocity applied first.
    pub fn mass_change(&self) -> Result<MassChange, String> {
        let [v, s, g, n, t] = &self.mass;
        let mut mc = MassChange::parse(v, s, g, n, t)?;
        mc.transpose = self.transpose;
        match self.velocity {
            VelocityMode::Keep => {}
            VelocityMode::Set => mc.velocity_set = Some(self.velocity_value.clamp(1, 127) as u8),
            VelocityMode::Add => mc.velocity_add = self.velocity_value,
        }
        Ok(mc)
    }

    /// One clip (absolute Start) or several (Move by).
    pub fn single(&self) -> bool {
        self.ids.len() == 1
    }

    /// The clip changes the fields ask for (unedited fields keep each clip's value).
    pub fn props(&self, meter: Option<&MeterMap>) -> Result<ClipProps, String> {
        let o = &self.opening;
        let mut e = ClipProps::default();
        if self.name != o.name {
            e.name = Some(Some(self.name.clone()).filter(|n| !n.trim().is_empty()));
        }
        if self.color != o.color {
            e.color = match self.color {
                ColorChoice::Keep => None,
                ColorChoice::Track => Some(None),
                ColorChoice::Custom(c) => Some(Some(c)),
            };
        }
        if self.muted != o.muted {
            e.muted = match self.muted {
                Tri::On => Some(true),
                Tri::Off => Some(false),
                Tri::Keep => None,
            };
        }
        if self.start.trim() != o.start.trim() {
            if self.single() {
                e.start = Some(parse_position(&self.start, meter, "start")?);
            } else {
                e.move_by = parse_signed(&self.start)?;
            }
        }
        if self.length.trim() != o.length.trim() {
            e.length = Some(parse_position(&self.length, None, "length")?);
        }
        if self.offset.trim() != o.offset.trim() {
            e.offset = Some(parse_position(&self.offset, None, "offset")?);
        }
        if self.looping != o.looping {
            e.looping = match self.looping {
                Tri::On => Some(true),
                Tri::Off => Some(false),
                Tri::Keep => None,
            };
        }
        if self.loop_len.trim() != o.loop_len.trim() && !self.loop_len.trim().is_empty() {
            e.loop_len = Some(parse_position(&self.loop_len, None, "loop length")?);
        }
        Ok(e)
    }

    /// Whether the notes change.
    pub fn changes_notes(&self) -> bool {
        self.uses_mass()
            || self.transpose != 0
            || match self.velocity {
                VelocityMode::Keep => false,
                VelocityMode::Set => true,
                VelocityMode::Add => self.velocity_value != 0,
            }
    }
}

/// Builds the undo step: the notes the clips play first (transpose, then velocity; each shared note once), then the
/// clips. Selects exactly those notes in their contents (the selection is what note edits change), like Select All in
/// the Track Aggregate.
pub(super) fn build_operation(
    doc: &mut PlumDocument, d: &ClipPropsDialog, meter: Option<&MeterMap>,
) -> Result<Option<Operation>, String> {
    if d.adv.any() {
        // v1.2: the Advanced Operations chain is its own undo step; the
        // basic fields would be planned on the same state, so they wait.
        if d.changes_notes() || !d.props(meter)?.is_empty() {
            return Err("Apply the basic changes first (or clear them): Advanced Operations run on their own.".into());
        }
        let ops = d.adv.ops(meter)?;
        let (op, _) = plumspirit_engine::editor::clip_ops::build(doc, &d.ids, &ops)?;
        return Ok(op);
    }
    let props = d.props(meter)?;
    let ps: Vec<ClipPlacement> = d
        .ids
        .iter()
        .map(|&id| doc.clips().placement(id).ok_or("A selected clip no longer exists."))
        .collect::<Result<_, _>>()?;
    let mut ops: Vec<Operation> = Vec::new();
    if d.changes_notes() {
        for (content, ws) in windows(doc, &ps) {
            let Some(p) = ps.iter().find(|p| p.content == content) else {
                continue;
            };
            let Some(target) = target_of(doc, p) else {
                continue;
            };
            let n = plumspirit_engine::editor::notes_mut(doc, target).map_err(|e| e.to_string())?;
            n.clear_selection();
            let mut any = 0;
            for (a, b) in ws {
                any += n.select_range(a, b, false);
            }
            if any == 0 && n.selected_count() == 0 {
                continue;
            }
            if d.uses_mass() {
                // v1.2: one edit with Transpose and Velocity folded in.
                let mc = d.mass_change()?;
                let edit = plumspirit_engine::editor::mass_change::prepare_mass_change(
                    doc,
                    target,
                    &mc,
                    plumspirit_engine::editor::EditControl::default(),
                )
                .map_err(|e| e.to_string())?;
                ops.push(Operation::Prepared { edit, label: "Mass Change" });
                continue;
            }
            if d.transpose != 0 {
                let edit = plumspirit_engine::editor::prepare_move(
                    doc,
                    target,
                    0,
                    d.transpose,
                    plumspirit_engine::editor::EditControl::default(),
                )
                .map_err(|e| e.to_string())?;
                ops.push(Operation::Prepared { edit, label: "Transpose" });
            }
            match d.velocity {
                VelocityMode::Keep => {}
                VelocityMode::Set => {
                    let v = u8::try_from(d.velocity_value.clamp(1, 127)).unwrap_or(100);
                    ops.push(Operation::SetVelocity { track: target, velocity: v });
                }
                VelocityMode::Add if d.velocity_value != 0 => {
                    let n = doc.notes_of(content).ok_or("A clip's notes no longer exist.")?;
                    let ranks = n.selected_ranks();
                    let delta = d.velocity_value;
                    let values = n.selected_attr_bytes(|a| (i32::from(a.velocity()) + delta).clamp(1, 127) as u8);
                    ops.push(Operation::SetVelocities {
                        track: target,
                        ranks,
                        values: values.map_err(|e| e.to_string())?,
                    });
                }
                VelocityMode::Add => {}
            }
        }
    }
    if !props.is_empty() {
        ops.push(set_props(doc, &d.ids, &props).map_err(|e| e.0)?);
    }
    Ok(match ops.len() {
        0 => None,
        _ => Some(Operation::Group { ops, label: "Clip Properties" }),
    })
}

/// v1.2: the Preview of a Mass Change — what each changed field becomes,
/// over every note the clips play (each shared note once), without editing.
pub(super) fn mass_preview(doc: &PlumDocument, d: &ClipPropsDialog) -> Result<String, String> {
    use plumspirit_engine::editor::mass_change::apply;
    let mc = d.mass_change()?;
    let ps: Vec<ClipPlacement> = d.ids.iter().filter_map(|&id| doc.clips().placement(id)).collect();
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for (content, mut ws) in windows(doc, &ps) {
        let Some(n) = doc.notes_of(content) else {
            continue;
        };
        ws.sort_unstable();
        let recs: Vec<_> = n
            .iter()
            .filter(|v| ws.iter().any(|&(a, b)| v.start_tick >= a && v.start_tick < b))
            .map(|v| v.record())
            .collect();
        let out = apply(&recs, &mc, doc.project().keys)?;
        let mut sorted = recs;
        sorted.sort_by_key(|r| r.start_tick);
        before.extend(sorted);
        after.extend(out);
    }
    if before.is_empty() {
        return Err("The clips play no notes.".into());
    }
    let range = |v: &[u64]| {
        let (lo, hi) = (v.iter().min().copied().unwrap_or(0), v.iter().max().copied().unwrap_or(0));
        if lo == hi { format!("{lo}") } else { format!("{lo}–{hi}") }
    };
    let mut lines = vec![format!("{} notes:", ticks(before.len() as u64))];
    let field = |name: &str, f: &dyn Fn(&plumspirit_engine::model::NoteRecord) -> u64| {
        let b: Vec<u64> = before.iter().map(f).collect();
        let a: Vec<u64> = after.iter().map(f).collect();
        (b != a).then(|| format!("{name} {} → {}", range(&b), range(&a)))
    };
    for l in [
        field("velocity", &|r| u64::from(r.attrs.velocity())),
        field("key", &|r| u64::from(r.attrs.pitch())),
        field("gate", &|r| r.duration_ticks),
        field("start", &|r| r.start_tick),
    ]
    .into_iter()
    .flatten()
    {
        lines.push(l);
    }
    if lines.len() == 1 {
        lines.push("nothing changes.".into());
    }
    Ok(lines.join("  ·  "))
}

impl PlumSpiritApp {
    /// v1.2: Preview in Clip Properties' Mass Change.
    pub(super) fn preview_clip_properties(&mut self) {
        let Some(Dialog::ClipProperties(d)) = self.dialog.as_ref() else {
            return;
        };
        let d = (**d).clone();
        let text = match self.doc() {
            Some(doc) => mass_preview(doc, &d),
            None => Err("No project is open.".into()),
        };
        if let Some(Dialog::ClipProperties(d)) = self.dialog.as_mut() {
            match text {
                Ok(t) => {
                    d.preview = Some(t);
                    d.error = None;
                }
                Err(e) => {
                    d.preview = None;
                    d.error = Some(e);
                }
            }
        }
    }

    /// The clips Clip Properties edits: the Track List's selection there; in the Piano Roll the opened clip (or the one
    /// it edits in the Track Aggregate).
    pub(super) fn clip_props_targets(&self) -> Vec<ClipId> {
        let Some(doc) = self.doc() else {
            return Vec::new();
        };
        if self.main_view == super::track_list::MainView::TrackList && !self.track_list.selected.is_empty() {
            return self.track_list.selected.iter().copied().collect();
        }
        if let Some(s) = self.clip_session() {
            return vec![s.clip];
        }
        if let Some(id) = self.aggregate_focus() {
            return vec![id];
        }
        if !self.track_list.selected.is_empty() {
            return self.track_list.selected.iter().copied().collect();
        }
        plumspirit_engine::editor::clips::default_pick(doc, self.active_track()).map(|p| vec![p.id]).unwrap_or_default()
    }

    /// Clip Properties… (Alt+Enter, clip menu, Edit menu).
    pub(super) fn open_clip_properties(&mut self) {
        let ids = self.clip_props_targets();
        if ids.is_empty() {
            self.set_status("Select one or more clips first.", StatusKind::Warning);
            return;
        }
        let meter = self.meter_map().cloned();
        let Some(doc) = self.doc() else {
            return;
        };
        let d = ClipPropsDialog::new(doc, ids, meter.as_ref());
        self.dialog = Some(Dialog::ClipProperties(Box::new(d)));
    }

    /// Apply: one undo step. `Err`: the sentence for the window.
    pub(super) fn apply_clip_properties(&mut self) -> Result<(), String> {
        let Some(Dialog::ClipProperties(d)) = self.dialog.as_ref() else {
            return Ok(());
        };
        let d = (**d).clone();
        let meter = self.meter_map().cloned();
        let op = {
            let Some(doc) = self.doc_mut() else {
                return Err("The project is busy; try again in a moment.".into());
            };
            build_operation(doc, &d, meter.as_ref())?
        };
        let Some(op) = op else {
            return Err("Nothing to change.".into());
        };
        self.apply_op(op).ok_or_else(|| "The clips were not changed.".to_string())?;
        let n = d.ids.len();
        self.set_status(
            format!(
                "Changed the properties of {} {}.",
                plumspirit_engine::midi::group_digits(n as u64),
                if n == 1 { "clip" } else { "clips" }
            ),
            StatusKind::Info,
        );
        Ok(())
    }
}

/// The window's body.
pub(super) fn ui(
    ui: &mut egui::Ui, d: &mut ClipPropsDialog, accept_enter: bool, outcome: &mut super::dialogs::DialogOutcome,
) {
    use super::dialogs::DialogOutcome;
    let n = d.ids.len();
    ui.label(if n == 1 {
        "One clip.".to_string()
    } else {
        format!("{} clips. A field marked Mixed keeps each clip's own value unless you change it.", ticks(n as u64))
    });
    ui.add_space(4.0);
    let mixed = |ui: &mut egui::Ui, text: &str| {
        if text.is_empty() {
            ui.weak("Mixed");
        }
    };
    egui::Grid::new("clip_props_grid").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("Name");
        ui.add(egui::TextEdit::singleline(&mut d.name).hint_text(if d.name_mixed {
            "Mixed"
        } else {
            "The track's name"
        }));
        ui.end_row();

        ui.label("Color");
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("clip_props_color")
                .selected_text(match d.color {
                    ColorChoice::Keep => "Mixed (keep)",
                    ColorChoice::Track => "The track's color",
                    ColorChoice::Custom(_) => "Custom",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut d.color, ColorChoice::Keep, "Mixed (keep)");
                    ui.selectable_value(&mut d.color, ColorChoice::Track, "The track's color");
                    if ui.selectable_label(matches!(d.color, ColorChoice::Custom(_)), "Custom").clicked()
                        && !matches!(d.color, ColorChoice::Custom(_))
                    {
                        d.color = ColorChoice::Custom([0x4C, 0x8B, 0xF5]);
                    }
                });
            if let ColorChoice::Custom(c) = &mut d.color {
                ui.color_edit_button_srgb(c);
            }
        });
        ui.end_row();

        ui.label("Mute");
        tri_combo(ui, "clip_props_mute", &mut d.muted, "Muted", "Plays");
        ui.end_row();

        ui.label(if d.single() { "Start" } else { "Move by" });
        ui.add(egui::TextEdit::singleline(&mut d.start).desired_width(140.0)).on_hover_text(if d.single() {
            "Ticks, or Measure:Beat:Tick (for example 5:1:0)"
        } else {
            "Ticks to move every clip (negative: earlier); their spacing is kept"
        });
        ui.end_row();

        ui.label("Length");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut d.length).desired_width(140.0))
                .on_hover_text("Ticks; a looping clip repeats to fill it");
            mixed(ui, &d.length);
        });
        ui.end_row();

        ui.label("Offset");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut d.offset).desired_width(140.0))
                .on_hover_text("The content tick shown at the clip's start (slips the notes inside the clip)");
            mixed(ui, &d.offset);
        });
        ui.end_row();

        ui.label("Loop");
        tri_combo(ui, "clip_props_loop", &mut d.looping, "Loops", "Plays once");
        ui.end_row();

        ui.label("Loop length");
        ui.horizontal(|ui| {
            ui.add_enabled(d.looping != Tri::Off, egui::TextEdit::singleline(&mut d.loop_len).desired_width(140.0))
                .on_hover_text("Ticks; empty: whole bars around the clip's notes");
            if d.loop_len.is_empty() && d.looping != Tri::Off {
                ui.weak("Auto (whole bars)");
            }
        });
        ui.end_row();
    });
    ui.add_space(6.0);
    ui.separator();
    ui.label(format!("Notes in these clips ({}): what you set changes every one of them.", ticks(d.notes as u64)));
    egui::Grid::new("clip_props_notes").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("Transpose");
        ui.add(egui::DragValue::new(&mut d.transpose).range(-127..=127).suffix(" semitones"));
        ui.end_row();
        ui.label("Velocity");
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("clip_props_velocity")
                .selected_text(match d.velocity {
                    VelocityMode::Keep => "Keep",
                    VelocityMode::Set => "Set to",
                    VelocityMode::Add => "Change by",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut d.velocity, VelocityMode::Keep, "Keep");
                    ui.selectable_value(&mut d.velocity, VelocityMode::Set, "Set to");
                    ui.selectable_value(&mut d.velocity, VelocityMode::Add, "Change by");
                });
            match d.velocity {
                VelocityMode::Keep => {}
                VelocityMode::Set => {
                    ui.add(egui::DragValue::new(&mut d.velocity_value).range(1..=127));
                }
                VelocityMode::Add => {
                    ui.add(egui::DragValue::new(&mut d.velocity_value).range(-126..=126));
                }
            }
        });
        ui.end_row();
    });
    // v1.2 (V12-CLIPPROPS-MASS-CHANGE): Domino-style Mass Change.
    egui::CollapsingHeader::new("Mass Change (Domino style)")
        .id_salt("clip_props_mass")
        .default_open(d.uses_mass())
        .show(ui, |ui| {
            ui.weak("Each field: n (set), n% (percent of the value), *n, /n, +n, -n, or =formula with x (the value), i (the note's order) and n (the count). Empty fields change nothing.");
            egui::Grid::new("clip_props_mass_grid")
                .num_columns(3)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    for (k, f) in MassField::ALL.iter().enumerate() {
                        ui.strong(f.letter());
                        ui.label(f.label());
                        let r = ui
                            .add(
                                egui::TextEdit::singleline(&mut d.mass[k])
                                    .hint_text("e.g. 64, 50%, *2, +10")
                                    .desired_width(160.0),
                            )
                            .on_hover_text(f.tip());
                        if r.changed() {
                            d.preview = None;
                        }
                        ui.end_row();
                    }
                });
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(d.uses_mass(), egui::Button::new("Preview"))
                    .on_hover_text("Shows what each changed field becomes, without changing the notes")
                    .clicked()
                {
                    *outcome = DialogOutcome::ClipPropsPreview;
                }
                if d.preview.is_some() && ui.button("Clear").clicked() {
                    d.preview = None;
                }
            });
            if let Some(p) = &d.preview {
                ui.label(p);
            }
        });
    // v1.2 (V12-CLIP-PROPERTIES): Advanced Operations, one chain.
    egui::CollapsingHeader::new("Advanced Operations (21)")
        .id_salt("clip_props_adv")
        .default_open(d.adv.any())
        .show(ui, |ui| {
            ui.weak("Switch on the operations to run; they run in their number order unless the Chain order names another. Linked clips change their shared notes once. One undo step.");
            egui::ScrollArea::vertical().max_height(320.0).id_salt("clip_props_adv_scroll").show(ui, |ui| {
                egui::Grid::new("clip_props_adv_grid").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
                    for k in 0..20 {
                        let label = format!("F{:02} {}", k + 1, plumspirit_engine::editor::clip_ops::NAMES[k]);
                        if ui.checkbox(&mut d.adv.on[k], label).changed() {
                            d.adv.checked = None;
                        }
                        let choices: &[&str] = match k {
                            2 => &["Set", "Scale %", "To the notes' end"],
                            5 => &["Mute", "Unmute", "Toggle"],
                            9 => &["Set", "Add"],
                            19 => &[
                                "Velocity · rise", "Velocity · fall", "Velocity · hill", "Velocity · valley",
                                "Gate · rise", "Gate · fall", "Gate · hill", "Gate · valley",
                                "Key · rise", "Key · fall", "Key · hill", "Key · valley",
                                "Velocity · drawn graph", "Gate · drawn graph", "Key · drawn graph",
                            ],
                            _ => &[],
                        };
                        if choices.is_empty() {
                            ui.label("");
                        } else {
                            egui::ComboBox::from_id_salt(("clip_props_adv_choice", k))
                                .selected_text(choices[d.adv.choice[k].min(choices.len() - 1)])
                                .show_ui(ui, |ui| {
                                    for (i, c) in choices.iter().enumerate() {
                                        ui.selectable_value(&mut d.adv.choice[k], i, *c);
                                    }
                                });
                        }
                        if k == 5 {
                            ui.label("");
                        } else if ui
                            .add_enabled(
                                d.adv.on[k],
                                egui::TextEdit::singleline(&mut d.adv.text[k]).hint_text(ADV_HINTS[k]).desired_width(200.0),
                            )
                            .changed()
                        {
                            d.adv.checked = None;
                        }
                        ui.end_row();
                    }
                    ui.label("F21 Chain order");
                    ui.label("");
                    if ui
                        .add(egui::TextEdit::singleline(&mut d.adv.chain).hint_text("for example 13, 9, 2").desired_width(200.0))
                        .on_hover_text("The operations' numbers in the order they run; the ones not named follow in number order")
                        .changed()
                    {
                        d.adv.checked = None;
                    }
                    ui.end_row();
                });
            });
            // V12-GRAPH-10: F20's drawn graph, edited like any Graph.
            if d.adv.on[19] && d.adv.choice[19] >= 12 {
                let key = d.adv.choice[19] - 12;
                ui.label(egui::RichText::new("F20 graph — over the notes in time order").strong());
                super::graph_window::clip_graph(ui, key, &mut d.adv.drawn);
            }
            ui.horizontal(|ui| {
                if ui.add_enabled(d.adv.any(), egui::Button::new("Check")).on_hover_text("Reads every switched-on operation and shows the order they run in").clicked() {
                    d.adv.checked = Some(match d.adv.ops(None) {
                        Ok(ops) => format!(
                            "Runs: {}.",
                            ops.iter()
                                .map(|o| format!("F{:02} {}", o.number(), plumspirit_engine::editor::clip_ops::NAMES[usize::from(o.number()) - 1]))
                                .collect::<Vec<_>>()
                                .join(" → ")
                        ),
                        Err(e) => e,
                    });
                }
            });
            if let Some(c) = &d.adv.checked {
                ui.label(c);
            }
        });
    super::dialogs::buttons_right(ui, |ui| {
        if ui.button("Cancel").clicked() {
            *outcome = DialogOutcome::Closed;
        }
        let typing = ui.memory(|m| m.focused().is_some());
        let enter = accept_enter && !typing && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.button("Apply").clicked() || enter {
            *outcome = DialogOutcome::ClipPropsApply;
        }
    });
}

fn tri_combo(ui: &mut egui::Ui, salt: &str, v: &mut Tri, on: &str, off: &str) {
    egui::ComboBox::from_id_salt(salt)
        .selected_text(match v {
            Tri::Keep => "Mixed (keep)",
            Tri::On => on,
            Tri::Off => off,
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(v, Tri::Keep, "Mixed (keep)");
            ui.selectable_value(v, Tri::On, on);
            ui.selectable_value(v, Tri::Off, off);
        });
}

#[cfg(test)]
mod adv_tests {
    use super::*;

    #[test]
    fn advanced_operations_parse_in_chain_order_with_sentences() {
        let mut a = Advanced::default();
        assert!(!a.any());
        a.on[8] = true; // F09 transpose +12
        a.on[1] = true; // F02 shift +960
        a.on[19] = true; // F20 velocity 100 % → 50 %
        a.chain = "20, 9".into();
        let ops = a.ops(None).unwrap();
        assert_eq!(ops.iter().map(|o| o.number()).collect::<Vec<_>>(), vec![20, 9, 2]);
        a.text[8] = "up".into();
        assert!(a.ops(None).unwrap_err().contains("not a number"));
        a.text[8] = "+12".into();
        a.on[4] = true;
        a.text[4] = "960".into();
        assert!(a.ops(None).unwrap_err().contains("period and the count"));
        a.text[4] = "960 x 2".into();
        a.chain = "F99".into();
        assert!(a.ops(None).unwrap_err().contains("F99"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::Command;
    use crate::app::dialogs::DialogOutcome;
    use crate::app::test_support::Harness;
    use crate::app::track_list::{ClipIntent, MainView};
    use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord};

    fn note(t: u64, d: u64, p: u8, v: u8) -> NoteRecord {
        NoteRecord::new(t, d, NoteAttrs::new(p, v, 0, 0, NoteOffKind::NoteOff).unwrap())
    }

    /// Two tracks of 4 notes (960 PPQ); track 1's clip linked twice.
    fn song() -> PlumDocument {
        let mut d = PlumDocument::new_project("props".into(), Bpm::DEFAULT, 960);
        d.add_track().unwrap();
        for (i, base) in [(0usize, 60u8), (1, 40)] {
            let a: Vec<NoteRecord> = (0..4u64).map(|k| note(k * 960, 480, base + k as u8, 90)).collect();
            d.track_mut(i).unwrap().notes.insert_sorted_batch(&a, false).unwrap();
        }
        d
    }

    fn pitches(h: &Harness, i: usize) -> Vec<(u64, u8, u8)> {
        h.doc().track(i).unwrap().notes.iter().map(|r| (r.start_tick, r.attrs.pitch(), r.attrs.velocity())).collect()
    }

    fn open(h: &mut Harness) -> ClipPropsDialog {
        assert!(h.command(Command::ClipProperties));
        match h.app.dialog.as_ref() {
            Some(Dialog::ClipProperties(d)) => (**d).clone(),
            other => panic!("{other:?}"),
        }
    }

    fn set(h: &mut Harness, d: ClipPropsDialog) {
        h.app.dialog = Some(Dialog::ClipProperties(Box::new(d)));
    }

    #[test]
    fn several_clips_show_mixed_and_one_apply_changes_clips_and_their_notes_in_one_step() {
        let mut h = Harness::new(song());
        let a = ClipId::Primary(h.id(0));
        let b = ClipId::Primary(h.id(1));
        // Track 2's clip: 2 bars long, renamed; track 1's open.
        h.clip(ClipIntent::Resize { id: b, start: 0, offset: 0, length: Some(7_680) });
        h.clip(ClipIntent::Rename(b, Some("Bass".into())));
        h.app.main_view = MainView::TrackList;
        h.app.track_list.selected = [a, b].into_iter().collect();
        let mut d = open(&mut h);
        assert_eq!(d.ids.len(), 2);
        assert!(d.name_mixed);
        assert_eq!(d.notes, 8);
        assert_eq!(d.length, "", "mixed");
        assert_eq!(d.offset, "0");
        assert_eq!(d.start, "0", "Move by");
        // Move both by a bar, mute, transpose +2, velocity +10.
        d.start = "3,840".into();
        d.muted = Tri::On;
        d.transpose = 2;
        d.velocity = VelocityMode::Add;
        d.velocity_value = 10;
        set(&mut h, d);
        h.dialog_outcome(DialogOutcome::ClipPropsApply);
        assert!(h.app.dialog.is_none(), "applied and closed");
        let pa = h.doc().clips().placement(a).unwrap();
        let pb = h.doc().clips().placement(b).unwrap();
        assert_eq!((pa.start, pb.start), (3_840, 3_840));
        assert!(pa.muted && pb.muted);
        assert_eq!(pb.name.as_deref(), Some("Bass"), "a Mixed name is kept");
        assert_eq!(pb.length, Some(7_680), "a Mixed length is kept");
        assert_eq!(pitches(&h, 0)[0], (0, 62, 100));
        assert_eq!(pitches(&h, 1)[3], (2_880, 45, 100));
        // One undo step brings everything back.
        assert_eq!(h.app.open.as_ref().unwrap().history.undo_label(), Some("Clip Properties"));
        assert!(h.command(Command::Undo));
        assert_eq!(h.doc().clips().placement(a).unwrap().start, 0);
        assert_eq!(pitches(&h, 0)[0], (0, 60, 90));
        assert!(!h.doc().clips().placement(b).unwrap().muted);
    }

    #[test]
    fn a_looping_clip_and_a_linked_copy_change_their_shared_notes_once() {
        let mut h = Harness::new(song());
        let a = ClipId::Primary(h.id(0));
        h.clip(ClipIntent::Resize { id: a, start: 0, offset: 0, length: Some(3_840) });
        h.clip(ClipIntent::Duplicate { copies: vec![(a, 1, 30_720)], linked: true });
        let copy = h.doc().clips().explicit_placements().iter().find(|p| p.id != a).unwrap().id;
        h.app.main_view = MainView::TrackList;
        h.app.track_list.selected = [a, copy].into_iter().collect();
        let mut d = open(&mut h);
        assert_eq!(d.notes, 4, "linked copies share their notes");
        // Loop on with a 2-bar loop, 4 bars long; velocity set to 64.
        d.looping = Tri::On;
        d.loop_len = "7680".into();
        d.length = "15360".into();
        d.velocity = VelocityMode::Set;
        d.velocity_value = 64;
        set(&mut h, d);
        h.dialog_outcome(DialogOutcome::ClipPropsApply);
        assert!(h.app.dialog.is_none());
        for id in [a, copy] {
            let p = h.doc().clips().placement(id).unwrap();
            assert_eq!(p.looping.map(|r| r.len), Some(7_680));
            assert_eq!(p.length, Some(15_360));
        }
        assert!(pitches(&h, 0).iter().all(|n| n.2 == 64));
        // A pitch past the keyboard is refused: nothing changes, the window stays open with the reason.
        let mut d = open(&mut h);
        d.transpose = 100;
        d.muted = Tri::On;
        set(&mut h, d);
        h.dialog_outcome(DialogOutcome::ClipPropsApply);
        match h.app.dialog.as_ref() {
            Some(Dialog::ClipProperties(d)) => assert!(d.error.is_some()),
            other => panic!("{other:?}"),
        }
        assert!(!h.doc().clips().placement(a).unwrap().muted);
        assert_eq!(pitches(&h, 0)[0].1, 60);
    }

    #[test]
    fn the_piano_roll_edits_the_opened_clip_and_one_clip_takes_a_position() {
        let mut h = Harness::new(song());
        let a = ClipId::Primary(h.id(0));
        h.clip(ClipIntent::Resize { id: a, start: 0, offset: 0, length: Some(3_840) });
        h.clip(ClipIntent::Open(a));
        h.app.main_view = MainView::PianoRoll;
        let mut d = open(&mut h);
        assert_eq!(d.ids, vec![a]);
        assert_eq!(d.start, "1:1:0");
        assert_eq!(d.length, "3,840");
        // Measure 3 (4/4, 960 PPQ) = tick 7,680.
        d.start = "3:1:0".into();
        d.name = "Lead".into();
        set(&mut h, d);
        h.dialog_outcome(DialogOutcome::ClipPropsApply);
        let p = h.doc().clips().placement(a).unwrap();
        assert_eq!(p.start, 7_680);
        assert_eq!(p.name.as_deref(), Some("Lead"));
        // Nothing changed: refused with a reason, the window stays.
        let d = open(&mut h);
        set(&mut h, d);
        h.dialog_outcome(DialogOutcome::ClipPropsApply);
        assert!(
            matches!(h.app.dialog, Some(Dialog::ClipProperties(ref d)) if d.error.as_deref() == Some("Nothing to change."))
        );
    }
}
