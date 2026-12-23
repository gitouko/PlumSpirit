//! v1.1 V11-AUT-01 / V11-AUT-02 — the Automation Clip window (contract §015): pick a Control Change (or Pitch Bend) and
//! channel, shape the curve with draggable points and tension handles, add an LFO, and Apply — the sampled values
//! become ordinary events of the selected track (or the clip the Piano Roll is editing, e.g. a pattern member),
//! replacing that parameter's events in the span. One undo step; re-open to edit.
//!
//! Curve editor: drag a point; click empty space to add one; right-click a point to remove it; drag the small square
//! between two points up / down for tension.

use super::PlumSpiritApp;
use crate::ui::status_bar::StatusKind;
use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use plumspirit_engine::editor::automation::{self, AutoPoint, AutomationClip, EndMode, Interp, Lfo, Param, Wave};
use plumspirit_engine::editor::controllers::ControllerKind;
use plumspirit_engine::model::{ClipId, ContentRef, PlumDocument};
use plumspirit_engine::view::grid::MeterMap;

#[derive(Default)]
pub struct AutomationWindow {
    pub open: bool,
    pub draft: Option<AutomationClip>,
    start_text: String,
    error: Option<String>,
    drag: Option<Drag>,
    /// The last Apply's events / step (fidelity line).
    pub report: Option<automation::ApplyReport>,
}

#[derive(Clone, Copy)]
enum Drag {
    Point(usize),
    Tension(usize, f64),
}

/// What the window asks for (also what tests drive).
#[derive(Clone, Debug, PartialEq)]
pub enum AutomationAction {
    Apply,
    Delete,
    Load(u32),
    New,
}

/// Ticks per quarter note (an SMPTE file: 480, a beat of 24 frames there
/// is not musical, so the window's beat fields use this nominal value).
fn ppqn_of(doc: &PlumDocument) -> u64 {
    match doc.division().kind() {
        plumspirit_engine::model::TimingKind::Ppqn(p) => u64::from(p).max(1),
        _ => 480,
    }
}

fn meter(doc: &PlumDocument) -> MeterMap {
    MeterMap::new(doc.division(), &doc.conductor().meter_events())
}

impl PlumSpiritApp {
    /// Track → Automation Clip…: opens with the track's first clip, or a new CC 1 ramp of one bar at the edit cursor.
    pub(super) fn open_automation(&mut self, track: Option<usize>) {
        if let Some(i) = track {
            self.select_track(i);
        }
        if self.conductor_selected() {
            self.set_status("Select a track or subtrack: automation writes its MIDI channel events.", StatusKind::Info);
            return;
        }
        self.automation_window.open = true;
        let existing = self.doc().and_then(|d| {
            let id = d.track(self.active_track())?.id();
            automation::clips(d).into_iter().find(|c| c.track == id)
        });
        match existing {
            Some(c) => self.load_automation(c),
            None => self.new_automation_draft(),
        }
    }

    /// A double-click on its strip in the Track List.
    pub(super) fn open_automation_clip(&mut self, id: u32) {
        let Some(c) = self.doc().and_then(|d| automation::clips(d).into_iter().find(|c| c.id == id)) else {
            return;
        };
        if let Some(i) = self.doc().and_then(|d| d.index_of(c.track)) {
            self.select_track(i);
        }
        self.automation_window.open = true;
        self.load_automation(c);
    }

    fn load_automation(&mut self, c: AutomationClip) {
        let text = self.doc().map(|d| meter(d).format_position(c.start)).unwrap_or_default();
        let w = &mut self.automation_window;
        w.start_text = text;
        w.draft = Some(c);
        w.error = None;
        w.report = None;
    }

    fn new_automation_draft(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        let Some(t) = doc.track(self.active_track()) else {
            return;
        };
        let ppqn = ppqn_of(&doc);
        let channel = t.notes.iter().next().map_or(0, |n| n.attrs.channel());
        let start = self.edit_cursor();
        let m = meter(doc);
        let bar = m.measure_length_at(start).unwrap_or(4 * ppqn).max(1);
        let mut c = AutomationClip::new(t.id(), channel, Param::Cc(1), start, bar, ppqn);
        // The clip the Piano Roll edits (a pattern member, say) hosts it.
        if let Some(s) = self.clip_session()
            && let Some(p) = doc.clips().placement(s.clip)
            && let ContentRef::Owned(content) = p.content
        {
            c.content = Some(content);
            c.start = start.saturating_sub(p.start).saturating_add(p.offset);
        }
        let text = m.format_position(c.start);
        let w = &mut self.automation_window;
        w.start_text = text;
        w.draft = Some(c);
        w.error = None;
        w.report = None;
    }

    pub(super) fn apply_automation_action(&mut self, a: AutomationAction) {
        match a {
            AutomationAction::New => self.new_automation_draft(),
            AutomationAction::Load(id) => {
                if let Some(c) = self.doc().and_then(|d| automation::clips(d).into_iter().find(|c| c.id == id)) {
                    self.load_automation(c);
                }
            }
            AutomationAction::Apply => {
                let Some(doc) = self.doc() else { return };
                let Some(mut c) = self.automation_window.draft.clone() else {
                    return;
                };
                match meter(doc).parse_position(&self.automation_window.start_text) {
                    Ok(t) => c.start = t,
                    Err(_) => match self.automation_window.start_text.trim().replace(',', "").parse::<u64>() {
                        Ok(t) => c.start = t,
                        Err(_) => {
                            self.automation_window.error = Some("Start: enter Bar:Beat:Tick or ticks.".into());
                            return;
                        }
                    },
                }
                match automation::plan_apply(doc, &c) {
                    Ok((op, rep)) => {
                        if self.apply_op(op).is_some() {
                            let stored = self.doc().and_then(|d| {
                                automation::clips(d)
                                    .into_iter()
                                    .filter(|x| x.track == c.track)
                                    .find(|x| c.id == 0 || x.id == c.id)
                                    .or_else(|| automation::clips(d).into_iter().last())
                            });
                            let w = &mut self.automation_window;
                            if let Some(s) = stored.filter(|_| c.id != 0) {
                                w.draft = Some(s);
                            } else if let Some(d) = self.open.as_ref().map(|o| o.doc.clone()) {
                                w.draft = automation::clips(&d).into_iter().last();
                            }
                            w.report = Some(rep);
                            w.error = None;
                            self.set_status(
                                format!(
                                    "Automation written: {} events of {} (one every {} ticks where the value changes).",
                                    rep.events,
                                    c.param.kind().full_label(),
                                    rep.step
                                ),
                                StatusKind::Info,
                            );
                        }
                    }
                    Err(e) => self.automation_window.error = Some(e),
                }
            }
            AutomationAction::Delete => {
                let Some(doc) = self.doc() else { return };
                let Some(id) = self.automation_window.draft.as_ref().map(|c| c.id).filter(|&i| i != 0) else {
                    self.automation_window.draft = None;
                    return;
                };
                match automation::plan_delete(doc, id) {
                    Ok(op) => {
                        if self.apply_op(op).is_some() {
                            self.automation_window.draft = None;
                            self.set_status("Automation clip and its events deleted.", StatusKind::Info);
                        }
                    }
                    Err(e) => self.automation_window.error = Some(e),
                }
            }
        }
    }

    /// The window (once per frame while open).
    pub(super) fn automation_ui(&mut self, ctx: &egui::Context) {
        if !self.automation_window.open {
            return;
        }
        let Some(doc) = self.open.as_ref().map(|o| o.doc.clone()) else {
            self.automation_window.open = false;
            return;
        };
        let track_id = doc.track(self.active_track()).map(|t| t.id());
        let list: Vec<(u32, String)> = automation::clips(&doc)
            .into_iter()
            .filter(|c| Some(c.track) == track_id)
            .map(|c| (c.id, c.name.clone()))
            .collect();
        let ppqn = ppqn_of(&doc);
        let mut open = true;
        let mut action = None;
        let w = &mut self.automation_window;
        egui::Window::new("Automation Clip")
            .id(egui::Id::new("v11_automation_window"))
            .open(&mut open)
            .resizable(true)
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Clip:");
                    let current = w.draft.as_ref().map(|c| c.id).unwrap_or(0);
                    let text = list
                        .iter()
                        .find(|(i, _)| *i == current)
                        .map_or("New (not applied yet)".to_string(), |(_, n)| n.clone());
                    egui::ComboBox::from_id_salt("v11_auto_pick")
                        .selected_text(text)
                        .show_ui(ui, |ui| {
                            for (id, name) in &list {
                                if ui.selectable_label(*id == current, name).clicked() {
                                    action = Some(AutomationAction::Load(*id));
                                }
                            }
                            if ui.selectable_label(false, "New…").clicked() {
                                action = Some(AutomationAction::New);
                            }
                        });
                });
                let Some(c) = w.draft.as_mut() else {
                    ui.label("Choose a clip or New.");
                    return;
                };
                egui::Grid::new("v11_auto_grid").num_columns(2).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut c.name);
                    ui.end_row();
                    ui.label("Channel");
                    let mut ch = c.channel + 1;
                    ui.add(egui::DragValue::new(&mut ch).range(1..=16));
                    c.channel = ch - 1;
                    ui.end_row();
                    ui.label("Parameter");
                    ui.horizontal(|ui| {
                        let mut is_pb = c.param == Param::PitchBend;
                        if ui.radio(!is_pb, "Control Change").clicked() {
                            is_pb = false;
                            if c.param == Param::PitchBend {
                                c.param = Param::Cc(1);
                            }
                        }
                        if ui.radio(is_pb, "Pitch Bend").clicked() {
                            c.param = Param::PitchBend;
                        }
                        match c.param {
                            Param::Cc(mut n) | Param::Cc14(mut n) => {
                                let wide = matches!(c.param, Param::Cc14(_));
                                ui.add(egui::DragValue::new(&mut n).range(0..=if wide { 31 } else { 127 }));
                                ui.weak(ControllerKind::Cc(n).label());
                                let mut w = wide;
                                if n < 32 {
                                    ui.checkbox(&mut w, "14-bit")
                                        .on_hover_text("Writes the controller and its fine partner (+32) for 16,384 steps. Use it only if your synthesizer reads 14-bit controllers.");
                                } else {
                                    w = false;
                                }
                                c.param = if w { Param::Cc14(n.min(31)) } else { Param::Cc(n) };
                            }
                            Param::PitchBend => {}
                        }
                    });
                    ui.end_row();
                    ui.label("Start");
                    ui.text_edit_singleline(&mut w.start_text)
                        .on_hover_text("Bar:Beat:Tick or ticks (of the clip's notes when a clip is open in the Piano Roll)");
                    ui.end_row();
                    ui.label("Length (beats)");
                    let mut beats = c.length as f64 / ppqn as f64;
                    if ui
                        .add(egui::DragValue::new(&mut beats).range(1.0 / ppqn as f64..=100_000.0).speed(0.25))
                        .changed()
                    {
                        let new = ((beats * ppqn as f64).round() as u64).max(1);
                        let scale = new as f64 / c.length.max(1) as f64;
                        for p in &mut c.points {
                            p.at = ((p.at as f64 * scale).round() as u64).min(new);
                        }
                        c.length = new;
                    }
                    ui.end_row();
                    ui.label("Interpolation");
                    ui.horizontal(|ui| {
                        for i in Interp::ALL {
                            ui.radio_value(&mut c.interp, i, i.label());
                        }
                    });
                    ui.end_row();
                    ui.label("Sample every");
                    ui.add(egui::DragValue::new(&mut c.step).range(1..=ppqn * 4).suffix(" ticks"));
                    ui.end_row();
                    ui.label("After the clip");
                    ui.horizontal(|ui| {
                        let mut reset = matches!(c.end, EndMode::Reset(_));
                        if ui.radio(!reset, "Hold last value").clicked() {
                            reset = false;
                            c.end = EndMode::Hold;
                        }
                        if ui.radio(reset, "Reset to").clicked() {
                            c.end = EndMode::Reset(match c.param {
                                Param::PitchBend | Param::Cc14(_) => 8192,
                                Param::Cc(_) => 64,
                            });
                        }
                        if let EndMode::Reset(v) = &mut c.end {
                            ui.add(egui::DragValue::new(v).range(0..=c.param.max()));
                        }
                    });
                    ui.end_row();
                });
                ui.separator();
                curve_editor(ui, c, &mut w.drag);
                ui.separator();
                let mut lfo_on = c.lfo.is_some();
                if ui.checkbox(&mut lfo_on, "LFO").changed() {
                    c.lfo = lfo_on.then(|| Lfo {
                        period: ppqn,
                        ..Lfo::default()
                    });
                }
                if let Some(l) = c.lfo.as_mut() {
                    egui::Grid::new("v11_lfo_grid").num_columns(2).show(ui, |ui| {
                        ui.label("Rate");
                        ui.horizontal(|ui| {
                            if l.seconds {
                                let mut ms = l.period as f64;
                                if ui
                                    .add(egui::DragValue::new(&mut ms).range(1.0..=600_000.0).speed(5.0).suffix(" ms per cycle"))
                                    .changed()
                                {
                                    l.period = (ms.round() as u64).max(1);
                                }
                            } else {
                                let mut b = l.period as f64 / ppqn as f64;
                                if ui
                                    .add(egui::DragValue::new(&mut b).range(1.0 / ppqn as f64..=1024.0).speed(0.05).suffix(" beats per cycle"))
                                    .changed()
                                {
                                    l.period = ((b * ppqn as f64).round() as u64).max(1);
                                }
                            }
                            let mut secs = l.seconds;
                            if ui
                                .checkbox(&mut secs, "In seconds")
                                .on_hover_text("Off: the rate follows the song's tempo (beats). On: clock time, the same speed through tempo changes.")
                                .changed()
                            {
                                l.seconds = secs;
                                l.period = if secs { 500 } else { ppqn };
                            }
                        });
                        ui.end_row();
                        ui.label("Wave");
                        ui.horizontal(|ui| {
                            for wv in Wave::ALL {
                                ui.radio_value(&mut l.wave, wv, wv.label());
                            }
                        });
                        ui.end_row();
                        ui.label("Phase");
                        ui.add(egui::Slider::new(&mut l.phase, 0.0..=1.0));
                        ui.end_row();
                        ui.label("Pulse width / skew");
                        ui.add(egui::Slider::new(&mut l.pulse_width, 0.01..=0.99));
                        ui.end_row();
                        ui.label("Depth");
                        ui.add(egui::Slider::new(&mut l.depth, 0.0..=1.0));
                        ui.end_row();
                        ui.label("Offset");
                        ui.add(egui::Slider::new(&mut l.offset, -1.0..=1.0));
                        ui.end_row();
                    });
                }
                ui.separator();
                let (pts, step) = automation::sample_for(&doc, c);
                ui.small(format!(
                    "Will write {} {} events (sampled every {step} ticks; equal values dropped). They replace this parameter's events in the span; other controllers and channels are untouched.",
                    plumspirit_engine::midi::group_digits((pts.len() * c.param.kinds().len()) as u64),
                    c.param.label()
                ));
                if let Some(r) = w.report {
                    ui.small(format!("Last applied: {} events.", r.events));
                }
                if let Some(e) = &w.error {
                    ui.colored_label(Color32::from_rgb(230, 90, 70), e);
                }
                ui.horizontal(|ui| {
                    if ui.button("Apply").clicked() {
                        action = Some(AutomationAction::Apply);
                    }
                    if ui
                        .add_enabled(c.id != 0, egui::Button::new("Delete Clip and Its Events"))
                        .clicked()
                    {
                        action = Some(AutomationAction::Delete);
                    }
                });
            });
        self.automation_window.open = open;
        // The window's reference to the document goes first: Apply and Delete need it exclusively ("busy" otherwise).
        drop(doc);
        if let Some(a) = action {
            self.apply_automation_action(a);
        }
    }
}

/// The curve editor: points, tension handles, the sampled result.
fn curve_editor(ui: &mut egui::Ui, c: &mut AutomationClip, drag: &mut Option<Drag>) {
    let size = Vec2::new(ui.available_width().clamp(240.0, 640.0), 150.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let p = ui.painter_at(rect);
    let vis = ui.visuals();
    p.rect_filled(rect, 0.0, vis.extreme_bg_color);
    let len = c.length.max(1) as f32;
    let to_screen = |at: u64, v: f64| -> Pos2 {
        Pos2::new(
            rect.left() + rect.width() * (at as f32 / len),
            rect.bottom() - rect.height() * v.clamp(0.0, 1.0) as f32,
        )
    };
    let from_screen = |pos: Pos2| -> (u64, f64) {
        let x = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let y = ((rect.bottom() - pos.y) / rect.height()).clamp(0.0, 1.0);
        ((x * len).round() as u64, f64::from(y))
    };
    // The result (curve + LFO), one sample per pixel.
    let max = f64::from(c.param.max());
    let n = rect.width().max(2.0) as usize;
    let line: Vec<Pos2> = (0..=n)
        .map(|i| {
            let at = (i as f64 / n as f64 * c.length as f64) as u64;
            to_screen(at, f64::from(c.value_at(at)) / max)
        })
        .collect();
    p.add(egui::Shape::line(line, Stroke::new(1.5, vis.selection.bg_fill)));
    // Envelope points and tension handles.
    let hover = resp.hover_pos();
    for (i, q) in c.points.iter().enumerate() {
        let s = to_screen(q.at, q.value);
        let hot = hover.is_some_and(|h| h.distance(s) < 7.0);
        p.circle_filled(s, if hot { 5.5 } else { 4.0 }, vis.strong_text_color());
        if c.interp == Interp::Curve
            && let Some(r) = c.points.get(i + 1)
        {
            let mid_at = (q.at + r.at) / 2;
            let m = to_screen(mid_at, c.envelope(mid_at));
            p.rect_stroke(
                Rect::from_center_size(m, Vec2::splat(7.0)),
                0.0,
                Stroke::new(1.0, vis.text_color()),
                egui::StrokeKind::Inside,
            );
        }
    }
    let hit_point =
        |pos: Pos2, c: &AutomationClip| c.points.iter().position(|q| to_screen(q.at, q.value).distance(pos) < 8.0);
    let hit_handle = |pos: Pos2, c: &AutomationClip| {
        (0..c.points.len().saturating_sub(1)).find(|&i| {
            let mid = (c.points[i].at + c.points[i + 1].at) / 2;
            to_screen(mid, c.envelope(mid)).distance(pos) < 7.0
        })
    };
    if resp.drag_started()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        *drag = hit_point(pos, c).map(Drag::Point).or_else(|| {
            (c.interp == Interp::Curve)
                .then(|| hit_handle(pos, c).map(|i| Drag::Tension(i, c.points[i].tension)))
                .flatten()
        });
    }
    if resp.dragged()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        match *drag {
            Some(Drag::Point(i)) => {
                let (at, v) = from_screen(pos);
                let lo = if i == 0 { 0 } else { c.points[i - 1].at };
                let hi = c.points.get(i + 1).map_or(c.length, |q| q.at);
                c.points[i].at = at.clamp(lo, hi);
                c.points[i].value = v;
            }
            Some(Drag::Tension(i, start)) => {
                let dy = f64::from(resp.drag_delta().y);
                let t = (c.points[i].tension + dy / 80.0).clamp(-0.95, 0.95);
                c.points[i].tension = if t.is_finite() { t } else { start };
            }
            None => {}
        }
    }
    if resp.drag_stopped() {
        *drag = None;
    }
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
        && hit_point(pos, c).is_none()
        && c.points.len() < automation::MAX_POINTS
    {
        let (at, v) = from_screen(pos);
        let i = c.points.partition_point(|q| q.at <= at);
        c.points.insert(i, AutoPoint { at, value: v, tension: 0.0 });
    }
    if resp.secondary_clicked()
        && let Some(pos) = resp.interact_pointer_pos()
        && let Some(i) = hit_point(pos, c)
        && c.points.len() > 1
    {
        c.points.remove(i);
    }
    let _ = ClipId::Primary;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::Command;
    use crate::app::test_support::Harness;
    use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord};

    /// The window's real Apply and Delete buttons, clicked in full app frames (1.1.0 refused them as "the project is
    /// busy": the window kept its reference to the document while applying).
    #[test]
    fn automation_window_buttons_apply_in_a_real_frame() {
        let mut d = PlumDocument::new_project("a".into(), Bpm::DEFAULT, 480);
        let v: Vec<NoteRecord> = (0..4u64)
            .map(|k| NoteRecord::new(k * 480, 240, NoteAttrs::new(60, 100, 2, 0, NoteOffKind::NoteOff).unwrap()))
            .collect();
        d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, false).unwrap();
        let mut h = Harness::new(d);
        let size = egui::vec2(1600.0, 1000.0);
        h.set_track(0);
        assert!(h.command(Command::AutomationClip));
        assert!(h.app.automation_window.open);
        assert!(h.click_text(size, "Apply"), "the Apply button is drawn");
        assert_eq!(automation::clips(h.doc()).len(), 1, "{}", h.status());
        assert!(!h.status().contains("busy"), "{}", h.status());
        let written = h.app.automation_window.report.expect("applied").events;
        assert!(written > 0);
        assert!(h.click_text(size, "Delete Clip and Its Events"));
        assert!(automation::clips(h.doc()).is_empty(), "{}", h.status());
    }

    /// Track → Automation Clip… on a track: a new ramp at the edit cursor on the track's channel; Apply writes events
    /// (one undo step); reopening loads it; editing and Delete remove its events; the Conductor refuses; the window
    /// renders.
    #[test]
    fn automation_window_creates_edits_and_deletes_a_clip() {
        let mut d = PlumDocument::new_project("a".into(), Bpm::DEFAULT, 480);
        let v: Vec<NoteRecord> = (0..4u64)
            .map(|k| NoteRecord::new(k * 480, 240, NoteAttrs::new(60, 100, 5, 0, NoteOffKind::NoteOff).unwrap()))
            .collect();
        d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, false).unwrap();
        let mut h = Harness::new(d);
        h.set_conductor();
        assert!(h.command(Command::AutomationClip));
        assert!(!h.app.automation_window.open, "the Conductor has no channel events");
        h.set_track(0);
        assert!(h.command(Command::AutomationClip));
        assert!(h.app.automation_window.open);
        let draft = h.app.automation_window.draft.clone().unwrap();
        assert_eq!(draft.channel, 5, "the track's channel");
        assert_eq!(draft.length, 1920, "one bar");
        // Make it CC 74 with an LFO and apply.
        if let Some(c) = h.app.automation_window.draft.as_mut() {
            c.param = Param::Cc(74);
            c.lfo = Some(Lfo { period: 480, depth: 0.3, ..Lfo::default() });
        }
        h.app.apply_automation_action(AutomationAction::Apply);
        let k = ControllerKind::Cc(74);
        let count = |h: &Harness| {
            h.doc().track(0).unwrap().events.events().iter().filter(|e| k.value_of(e, 5).is_some()).count()
        };
        let n = count(&h);
        assert!(n > 10, "{n}");
        assert_eq!(h.app.automation_window.report.unwrap().events, n);
        let stored = automation::clips(h.doc());
        assert_eq!(stored.len(), 1);
        assert_eq!(h.app.automation_window.draft.as_ref().unwrap().id, stored[0].id);
        h.app_frame(egui::vec2(1280.0, 900.0), 1.0);
        // Its strip in the Track List; a double-click there re-opens it.
        let strips = crate::app::track_list::automation_strips(h.doc());
        assert_eq!(strips.len(), 1);
        assert_eq!((strips[0].track, strips[0].start, strips[0].end), (0, 0, 1920));
        h.app.automation_window.open = false;
        h.clip(crate::app::track_list::ClipIntent::OpenAutomation(strips[0].id));
        assert!(h.app.automation_window.open);
        // Re-open: loads the clip; shorten it and apply again.
        h.app.automation_window.open = false;
        assert!(h.command(Command::AutomationClip));
        assert_eq!(h.app.automation_window.draft.as_ref().unwrap().id, stored[0].id);
        if let Some(c) = h.app.automation_window.draft.as_mut() {
            c.lfo = None;
        }
        let expect = h.app.automation_window.draft.as_ref().unwrap().sample().0;
        h.app.apply_automation_action(AutomationAction::Apply);
        let written: Vec<(u64, u16)> = h
            .doc()
            .track(0)
            .unwrap()
            .events
            .events()
            .iter()
            .filter_map(|e| k.value_of(e, 5).map(|v| (e.tick, v)))
            .collect();
        assert_eq!(written, expect, "the re-applied curve replaces the old one exactly");
        assert_eq!(automation::clips(h.doc()).len(), 1);
        h.app.apply_automation_action(AutomationAction::Delete);
        assert_eq!(count(&h), 0);
        assert!(automation::clips(h.doc()).is_empty());
        for _ in 0..3 {
            assert!(h.command(Command::Undo));
        }
        assert_eq!(count(&h), 0);
        assert!(automation::clips(h.doc()).is_empty());
    }
}
