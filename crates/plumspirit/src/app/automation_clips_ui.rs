//! v1.1.2 V112-AUT-CLIP-01 — FL Studio-style Automation Clips in the app.
//!
//! * The **Automation Clips** list in the Pattern picker (FL Studio's picker lists patterns and automation clips): a
//!   curve preview, the name, the parameter and the number of placements. Click: choose it and turn Paint on — a click
//!   on a track's empty timeline places it there (drag: several). Double-click: its properties (name included).
//!   Right-click: Properties, Delete with every placement. **➕** makes a new one on the active track at the edit
//!   cursor.
//! * The **properties window**: name, parameter (Control Change number, 14-bit controller or Pitch Bend), MIDI
//!   channels, curve type, color and length. Every placement follows (they share the curve).
//! * On the Track List a placement shows its curve; its points are dragged
//!   there (`track_list.rs`). All edits are one undo step each.

use super::PlumSpiritApp;
use super::track_list::AutoMap;
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::editor::autoclips::{self, AutoClip};
use plumspirit_engine::editor::automation::{Interp, Param};
use plumspirit_engine::model::{ContentId, PlumDocument};
use std::sync::Arc;

const ROW_H: f32 = 22.0;

/// What the list and the window keep between frames.
#[derive(Default)]
pub struct AutoClipsUi {
    /// The map of the last document seen (by its address and clip revision).
    cache: Option<((usize, u64), Arc<AutoMap>)>,
    /// The clip Paint places (with the Pattern bar's brush on).
    pub selected: Option<u32>,
    pub window: Option<AutoWindow>,
    /// Requests of this frame, run after the Track List frame.
    pub(super) pending: Vec<AutoAction>,
    open_section: Option<bool>,
}

/// The properties window: a new clip (placed on `track` at `start`) or an existing one.
pub struct AutoWindow {
    pub draft: AutoClip,
    pub new: Option<(usize, u64)>,
    pub error: Option<String>,
    /// The parameter kind chosen (0 CC, 1 14-bit CC, 2 Pitch Bend) and the controller number.
    kind: u8,
    cc: u8,
    beats: f64,
}

pub(super) enum AutoAction {
    Choose(u32),
    Props(u32),
    New,
    Delete(u32),
}

fn param_parts(p: Param) -> (u8, u8) {
    match p {
        Param::Cc(n) => (0, n),
        Param::Cc14(n) => (1, n),
        Param::PitchBend => (2, 1),
    }
}

impl AutoWindow {
    fn of(draft: AutoClip, new: Option<(usize, u64)>, ppq: u32) -> Self {
        let (kind, cc) = param_parts(draft.param);
        let beats = draft.length as f64 / f64::from(ppq.max(1));
        AutoWindow { draft, new, error: None, kind, cc, beats }
    }
}

/// The Automation Clips of `doc` by content.
pub fn map_of(doc: &PlumDocument) -> AutoMap {
    autoclips::library(doc).clips.into_iter().map(|c| (c.content, Arc::new(c))).collect()
}

/// The Automation Clips section of the Pattern picker (`editable`: edits are allowed now). Requests go to `st.pending`.
pub(super) fn picker_section(ui: &mut egui::Ui, doc: &PlumDocument, st: &mut AutoClipsUi, editable: bool, brush: bool) {
    let lib = autoclips::library(doc);
    let mut counts: std::collections::HashMap<ContentId, usize> = Default::default();
    for p in doc.clips().explicit_placements() {
        if let plumspirit_engine::model::ContentRef::Owned(k) = p.content {
            *counts.entry(k).or_default() += 1;
        }
    }
    let open = st.open_section.unwrap_or(true);
    let header = egui::CollapsingHeader::new(format!("Automation Clips ({})", lib.clips.len()))
        .id_salt("v112_autoclip_section")
        .open(Some(open))
        .show(ui, |ui| {
            if ui
                .add_enabled(editable, egui::Button::new("➕ New Automation Clip").small())
                .on_hover_text("A new Automation Clip (a Control Change or Pitch Bend curve) on the active track at the edit cursor, like FL Studio's")
                .clicked()
            {
                st.pending.push(AutoAction::New);
            }
            if lib.clips.is_empty() {
                ui.weak("None yet. FL Studio projects bring theirs.");
                return;
            }
            let dark = ui.visuals().dark_mode;
            egui::ScrollArea::vertical()
                .id_salt("v112_autoclip_rows")
                .max_height(ROW_H * 8.0)
                .auto_shrink([false, true])
                .show_rows(ui, ROW_H, lib.clips.len(), |ui, range| {
                    for c in &lib.clips[range] {
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), ROW_H),
                            egui::Sense::click(),
                        );
                        let is_sel = brush && st.selected == Some(c.id);
                        let painter = ui.painter_at(rect);
                        if is_sel {
                            painter.rect_filled(rect, 0.0, ui.visuals().selection.bg_fill);
                        } else if resp.hovered() {
                            painter.rect_filled(rect, 0.0, ui.visuals().widgets.hovered.weak_bg_fill);
                        }
                        let color = c.color.map_or(
                            if dark {
                                egui::Color32::from_rgb(120, 170, 230)
                            } else {
                                egui::Color32::from_rgb(40, 100, 180)
                            },
                            |v| {
                                let [_, r, g, b] = v.to_be_bytes();
                                egui::Color32::from_rgb(r, g, b)
                            },
                        );
                        // A preview of the curve over its length.
                        let tb = egui::Rect::from_min_size(
                            rect.min + egui::vec2(4.0, 3.0),
                            egui::vec2(44.0, ROW_H - 6.0),
                        );
                        painter.rect_stroke(
                            tb,
                            0.0,
                            egui::Stroke::new(1.0, color.gamma_multiply(0.5)),
                            egui::StrokeKind::Inside,
                        );
                        let len = c.length.max(c.curve_end()).max(1);
                        let pts: Vec<egui::Pos2> = (0..=21)
                            .map(|k| {
                                let t = len * k / 21;
                                egui::pos2(
                                    tb.left() + 1.0 + (tb.width() - 2.0) * k as f32 / 21.0,
                                    tb.bottom() - 2.0 - c.value(t) as f32 * (tb.height() - 4.0),
                                )
                            })
                            .collect();
                        painter.add(egui::Shape::line(pts, egui::Stroke::new(1.5, color)));
                        let n = counts.get(&c.content).copied().unwrap_or(0);
                        let text_color = if is_sel {
                            ui.visuals().selection.stroke.color
                        } else {
                            ui.visuals().text_color()
                        };
                        painter.text(
                            egui::pos2(tb.right() + 5.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            &c.name,
                            egui::FontId::proportional(12.5),
                            text_color,
                        );
                        painter.text(
                            egui::pos2(rect.right() - 4.0, rect.center().y),
                            egui::Align2::RIGHT_CENTER,
                            format!("×{n}"),
                            egui::FontId::proportional(11.0),
                            ui.visuals().weak_text_color(),
                        );
                        let resp = resp.on_hover_text(format!(
                            "{}, {n} placement(s). Click: choose it and Paint it on a track. Double-click: properties. Right-click: more.",
                            c.label()
                        ));
                        if resp.double_clicked() {
                            st.pending.push(AutoAction::Props(c.id));
                        } else if resp.clicked() {
                            st.pending.push(AutoAction::Choose(c.id));
                        }
                        resp.context_menu(|ui| {
                            ui.add_enabled_ui(editable, |ui| {
                                if ui.button("Properties…").clicked() {
                                    st.pending.push(AutoAction::Props(c.id));
                                    ui.close();
                                }
                                if ui.button("Delete with Every Placement").clicked() {
                                    st.pending.push(AutoAction::Delete(c.id));
                                    ui.close();
                                }
                            });
                        });
                    }
                });
        });
    if header.header_response.clicked() {
        st.open_section = Some(!open);
    }
}

impl PlumSpiritApp {
    /// The Automation Clips by content, rebuilt when the document changes.
    pub(super) fn autoclip_map(&mut self) -> Arc<AutoMap> {
        let Some(doc) = self.open.as_ref().map(|o| o.doc.clone()) else {
            return Arc::new(AutoMap::default());
        };
        let key = (Arc::as_ptr(&doc) as usize, doc.clips().revision());
        if let Some((k, m)) = &self.auto_clips.cache
            && *k == key
        {
            return m.clone();
        }
        let m = Arc::new(map_of(&doc));
        self.auto_clips.cache = Some((key, m.clone()));
        m
    }

    fn ppq_now(&self) -> u32 {
        self.doc().map_or(480, autoclips::ppq_of)
    }

    /// Opens the properties window for clip `id`.
    pub(super) fn open_autoclip_props(&mut self, id: u32) {
        let Some(doc) = self.doc() else { return };
        let Some(c) = autoclips::library(doc).get(id).cloned() else {
            self.set_status("That automation clip no longer exists.", StatusKind::Warning);
            return;
        };
        let ppq = self.ppq_now();
        self.auto_clips.window = Some(AutoWindow::of(c, None, ppq));
    }

    /// ➕ New Automation Clip: the window for a new one on the active track
    /// at the edit cursor (CC 7 on the track's first channel, one bar).
    pub(super) fn new_autoclip(&mut self) {
        if self.conductor_selected() {
            self.set_status(
                "Select a track: an automation clip writes that track's MIDI channel events.",
                StatusKind::Info,
            );
            return;
        }
        let Some(doc) = self.doc() else { return };
        let track = self.active_track();
        let channel =
            doc.track(track).and_then(|t| t.notes.iter_audible().next().map(|n| n.attrs.channel())).unwrap_or(0);
        let start = self.roll.cursor_tick;
        let length = self.bar_length_at(start).max(1);
        let param = Param::Cc(7);
        let draft = AutoClip {
            id: 0,
            name: String::new(),
            color: None,
            content: ContentId(0),
            param,
            channels: 1 << (channel & 15),
            length,
            points: autoclips::default_points(param, length),
            interp: Interp::Curve,
            range: (0, param.max()),
        };
        let ppq = self.ppq_now();
        self.auto_clips.window = Some(AutoWindow::of(draft, Some((track, start)), ppq));
    }

    /// Runs this frame's list requests (after the Track List frame).
    pub(super) fn run_autoclip_actions(&mut self) {
        for a in std::mem::take(&mut self.auto_clips.pending) {
            match a {
                AutoAction::Choose(id) => {
                    self.auto_clips.selected = Some(id);
                    self.pattern_bar.selected = None;
                    self.pattern_bar.brush = true;
                    let name = self
                        .doc()
                        .and_then(|d| autoclips::library(d).get(id).map(|c| c.name.clone()))
                        .unwrap_or_default();
                    self.set_status(
                        format!("Paint is on: click a track's timeline to place “{name}” (Esc turns Paint off)."),
                        StatusKind::Info,
                    );
                }
                AutoAction::Props(id) => self.open_autoclip_props(id),
                AutoAction::New => self.new_autoclip(),
                AutoAction::Delete(id) => {
                    let plan = self.doc().map(|d| autoclips::delete(d, id));
                    if let Some(Ok(op)) = plan {
                        if self.apply_op(op).is_some() {
                            if self.auto_clips.selected == Some(id) {
                                self.auto_clips.selected = None;
                            }
                            self.set_status("Automation clip deleted.", StatusKind::Info);
                        }
                    } else if let Some(Err(e)) = plan {
                        self.set_status(e.0, StatusKind::Warning);
                    }
                }
            }
        }
    }

    /// The properties window.
    pub(super) fn autoclip_window_ui(&mut self, ctx: &egui::Context) {
        let Some(w) = self.auto_clips.window.as_mut() else {
            return;
        };
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        let title = if w.new.is_some() { "New Automation Clip" } else { "Automation Clip Properties" };
        egui::Window::new(title)
            .id(egui::Id::new("v112_autoclip_window"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                egui::Grid::new("v112_autoclip_grid").num_columns(2).show(ui, |ui| {
                    ui.label("Name");
                    ui.add(egui::TextEdit::singleline(&mut w.draft.name).hint_text("Automation 1"));
                    ui.end_row();
                    ui.label("Parameter");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut w.kind, 0, "Control Change");
                        ui.selectable_value(&mut w.kind, 1, "14-bit CC");
                        ui.selectable_value(&mut w.kind, 2, "Pitch Bend");
                        if w.kind != 2 {
                            let max = if w.kind == 1 { 31 } else { 127 };
                            ui.add(egui::DragValue::new(&mut w.cc).range(0..=max).prefix("CC "));
                        }
                    });
                    ui.end_row();
                    ui.label("MIDI channels");
                    ui.horizontal_wrapped(|ui| {
                        for ch in 0..16u16 {
                            let mut on = w.draft.channels & (1 << ch) != 0;
                            if ui.toggle_value(&mut on, format!("{}", ch + 1)).changed() {
                                if on {
                                    w.draft.channels |= 1 << ch;
                                } else {
                                    w.draft.channels &= !(1 << ch);
                                }
                            }
                        }
                    });
                    ui.end_row();
                    ui.label("Curve");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut w.draft.interp, Interp::Curve, "Curve (tension)");
                        ui.selectable_value(&mut w.draft.interp, Interp::Linear, "Linear");
                        ui.selectable_value(&mut w.draft.interp, Interp::Step, "Hold");
                    });
                    ui.end_row();
                    ui.label("Length");
                    ui.add(egui::DragValue::new(&mut w.beats).range(0.0625..=4096.0).speed(0.25).suffix(" beats"))
                        .on_hover_text("A new placement's length (existing placements keep theirs)");
                    ui.end_row();
                    ui.label("Color");
                    ui.horizontal(|ui| {
                        if ui.selectable_label(w.draft.color.is_none(), "Track").clicked() {
                            w.draft.color = None;
                        }
                        for (c, name) in super::patterns_ui::SWATCHES {
                            let [_, r, g, b] = c.to_be_bytes();
                            let sw = egui::Color32::from_rgb(r, g, b);
                            let resp = ui
                                .add(egui::Button::new(egui::RichText::new("■").color(sw)).small())
                                .on_hover_text(name);
                            if resp.clicked() {
                                w.draft.color = Some(c);
                            }
                        }
                    });
                    ui.end_row();
                });
                ui.weak("On the Track List: drag a point; double-click the curve to add one; right-click a point to remove it; drag a small circle up or down for tension. Every placement shares the curve.");
                if let Some(e) = &w.error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                ui.horizontal(|ui| {
                    if ui.button(if w.new.is_some() { "Create" } else { "Apply" }).clicked() {
                        apply = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if !open || cancel {
            self.auto_clips.window = None;
            return;
        }
        if !apply {
            return;
        }
        let ppq = self.ppq_now();
        let Some(w) = self.auto_clips.window.as_mut() else {
            return;
        };
        let param = match w.kind {
            1 => Param::Cc14(w.cc.min(31)),
            2 => Param::PitchBend,
            _ => Param::Cc(w.cc.min(127)),
        };
        let mut c = w.draft.clone();
        if c.param.max() != param.max() {
            c.range = (0, param.max());
        }
        c.param = param;
        c.length = ((w.beats * f64::from(ppq)).round() as u64).max(1);
        if let Err(e) = c.check() {
            w.error = Some(e);
            return;
        }
        let new = w.new;
        let plan = self.doc().map(|d| match new {
            Some((track, start)) => {
                // FL Studio: a new automation clip gets a playlist track of
                // its own (below the track whose channel it writes).
                autoclips::create_on_new_track(d, track, start, c.clone()).map(|(op, id)| (op, Some(id)))
            }
            None => autoclips::edit(d, &c, "Edit Automation Clip").map(|op| (op, None)),
        });
        match plan {
            Some(Ok((op, id))) => {
                if self.apply_op(op).is_some() {
                    self.auto_clips.window = None;
                    if let Some(id) = id {
                        self.auto_clips.selected = Some(id);
                        self.set_status(
                            "Automation clip created on a new track. Choose it in the Pattern picker and Paint to place it again.",
                            StatusKind::Info,
                        );
                    }
                }
            }
            Some(Err(e)) => {
                if let Some(w) = self.auto_clips.window.as_mut() {
                    w.error = Some(e.0);
                }
            }
            None => self.auto_clips.window = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::test_support::Harness;
    use crate::app::track_list::ClipIntent;
    use plumspirit_engine::editor::autoclips;
    use plumspirit_engine::model::{Bpm, PlumDocument};

    const SIZE: egui::Vec2 = egui::vec2(1400.0, 900.0);
    const BAR: u64 = 4 * 960;

    /// V112-AUT-CLIP-01: the user's journey — ➕ New Automation Clip in the picker, Create in its window, Paint it twice
    /// more on the timeline, change its parameter in Properties (every placement follows), and the MIDI file written
    /// holds what the Track List shows.
    #[test]
    fn a_new_automation_clip_is_created_painted_edited_and_exported() {
        let mut h = Harness::new(PlumDocument::new_project("auto".into(), Bpm::DEFAULT, 960));
        h.app.settings.pattern_picker = true;
        let texts: Vec<String> = Harness::texts(&h.app_frame(SIZE, 1.0)).into_iter().map(|t| t.0).collect();
        assert!(texts.iter().any(|t| t.contains("Automation Clips (0)")), "{texts:?}");
        assert!(h.click_text(SIZE, "➕ New Automation Clip"));
        assert!(h.app.auto_clips.window.is_some(), "{}", h.status());
        assert!(h.click_text(SIZE, "Create"));
        let lib = autoclips::library(h.doc());
        assert_eq!(lib.clips.len(), 1, "{}", h.status());
        let c = lib.clips[0].clone();
        assert_eq!(c.name, "Automation 1");
        assert_eq!(c.length, BAR);
        let first = autoclips::placements(h.doc(), &c);
        assert_eq!(first.len(), 1);
        // FL Studio style: on a new track of its own, named after it, below the active track (whose channel it writes).
        assert_eq!(h.doc().track_count(), 2);
        assert_eq!(h.doc().index_of(first[0].track), Some(1));
        assert_eq!(h.doc().track(1).unwrap().name(), Some("Automation 1"));
        // One undo step removes the clip and its track; redo brings both back.
        h.app.undo();
        assert_eq!(h.doc().track_count(), 1);
        assert!(autoclips::library(h.doc()).clips.is_empty());
        h.app.redo();
        assert_eq!(h.doc().track_count(), 2);
        assert_eq!(autoclips::library(h.doc()).clips.len(), 1);
        // Choose it in the picker: Paint places it where the user clicks.
        h.app.auto_clips.pending.push(super::AutoAction::Choose(c.id));
        h.app.run_autoclip_actions();
        assert_eq!(h.app.auto_brush(), Some(c.id));
        assert_eq!(h.app.pattern_brush(), Some(BAR), "Paint uses the clip's length");
        h.clip(ClipIntent::PlaceAutomation { id: c.id, track: 1, starts: vec![2 * BAR, 3 * BAR] });
        assert_eq!(autoclips::placements(h.doc(), &c).len(), 3);
        // Properties: Pitch Bend instead of CC 7 — every placement follows.
        h.app.open_autoclip_props(c.id);
        h.app_frame(SIZE, 1.0);
        assert!(h.click_text(SIZE, "Pitch Bend"));
        assert!(h.click_text(SIZE, "Apply"));
        let c2 = autoclips::library(h.doc()).get(c.id).cloned().unwrap();
        assert_eq!(c2.param, plumspirit_engine::editor::automation::Param::PitchBend);
        // The exported file: Pitch Bend from every placement, no CC 7 left. (The engine's v112_automation_clips tests
        // read the written file back with an independent reader; here: it writes, and what plays holds the bends of
        // every placement.)
        assert!(plumspirit_engine::midi::export_to_bytes(h.doc()).is_ok());
        let lanes: Vec<plumspirit_engine::model::PlacedLane> =
            h.doc().placed_contents(1).iter().map(plumspirit_engine::model::PlacedLane::of).collect();
        let starts: Vec<u64> = plumspirit_engine::model::placed::PlacedEvents::new(
            h.doc().track(1).unwrap().events.events(),
            &lanes,
        )
        .filter(|(_, e)| {
            matches!(e.kind, plumspirit_engine::model::RawKind::Channel { status, .. } if status & 0xF0 == 0xE0)
        })
        .map(|(t, _)| t)
        .filter(|t| t % BAR == 0)
        .collect();
        assert!(starts.contains(&0) && starts.contains(&(2 * BAR)) && starts.contains(&(3 * BAR)), "{starts:?}");
    }
}
