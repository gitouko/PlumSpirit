//! v1.1 V11-MIC-01 — the Layers panel (Microtracks, contract §007C).
//!
//! Lists the selected track's (or subtrack's) layers: the Default layer (its own notes) first, then the others in
//! order. The active layer is the one the Piano Roll draws into, pastes into and edits with every tool (its Track
//! Aggregate focus); the other visible layers are drawn with it and their notes can be selected unless locked. A hidden
//! layer is not drawn and cannot be selected; a locked layer is drawn but cannot be selected or made active. Hidden
//! layers still play and export (layers are a view of the track, never separate MIDI). Every change is one undo step.

use super::PlumSpiritApp;
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::editor::layers::{self, Layer};
use plumspirit_engine::model::{ClipId, ClipPlacement, PlumDocument};

/// The Layers window's state.
#[derive(Default)]
pub struct LayersWindow {
    pub open: bool,
    /// Isolate: the Piano Roll shows the active layer alone (a view only: the others still play; not saved).
    pub isolate: bool,
    /// Layer being renamed and the text typed so far.
    rename: Option<(ClipId, String)>,
    /// Delete was pressed for this layer: ask whether its notes go.
    confirm_delete: Option<ClipId>,
}

/// What the panel asks for (also what tests drive).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayersAction {
    New,
    Activate(ClipId),
    SetFlags { clip: ClipId, visible: bool, locked: bool },
    Rename(ClipId, String),
    Move(ClipId, bool),
    Duplicate(ClipId),
    Delete { clip: ClipId, keep_notes: bool },
    MoveSelectionHere(ClipId),
}

/// Whether placement `p` can be drawn (V11-MIC-01: hidden layers are not).
pub fn layer_visible(p: &ClipPlacement) -> bool {
    p.layer.is_none_or(|f| f.visible)
}

/// Whether placement `p`'s notes can be selected and edited (visible and not locked).
pub fn layer_editable(p: &ClipPlacement) -> bool {
    p.layer.is_none_or(|f| f.visible && !f.locked)
}

impl PlumSpiritApp {
    pub(super) fn open_layers(&mut self, track: Option<usize>) {
        if let Some(i) = track {
            self.select_track(i);
        }
        self.layers_window.open = true;
    }

    /// The active layer of the selected track: the Track Aggregate's focus when it is one of the track's layers, else
    /// the first layer that can be edited.
    pub(super) fn active_layer(&self, list: &[Layer]) -> Option<ClipId> {
        let focus = self.aggregate_focus();
        list.iter()
            .find(|l| Some(l.clip) == focus)
            .or_else(|| list.iter().find(|l| l.flags.visible && !l.flags.locked))
            .map(|l| l.clip)
    }

    /// Applies a panel action (one undo step for every change of the project).
    pub(super) fn apply_layers_action(&mut self, a: LayersAction) {
        if self.conductor_selected() || self.job.is_some() {
            return;
        }
        let track = self.active_track();
        let Some(doc) = self.doc() else {
            return;
        };
        let plan = match &a {
            LayersAction::New => layers::add_layer(doc, track, None),
            LayersAction::Activate(clip) => {
                let list = layers::layers_of(doc, track);
                match list.iter().find(|l| l.clip == *clip) {
                    Some(l) if l.flags.visible && !l.flags.locked => {
                        self.set_active_layer(*clip);
                    }
                    Some(_) => self.set_status("Show and unlock the layer to draw into it.", StatusKind::Warning),
                    None => {}
                }
                return;
            }
            LayersAction::SetFlags { clip, visible, locked } => layers::set_layer_flags(doc, *clip, *visible, *locked),
            LayersAction::Rename(clip, name) => layers::rename_layer(doc, *clip, name),
            LayersAction::Move(clip, up) => layers::move_layer(doc, track, *clip, *up),
            LayersAction::Duplicate(clip) => layers::duplicate_layer(doc, track, *clip),
            LayersAction::Delete { clip, keep_notes } => layers::delete_layer(doc, track, *clip, *keep_notes),
            LayersAction::MoveSelectionHere(clip) => {
                let from: Vec<_> = layers::layers_of(doc, track)
                    .iter()
                    .filter(|l| l.flags.visible && !l.flags.locked)
                    .map(|l| l.target(track))
                    .collect();
                layers::move_selected_to_layer(doc, track, &from, *clip)
            }
        };
        match plan {
            Ok(op) => {
                let made_new = matches!(a, LayersAction::New | LayersAction::Duplicate(_));
                if self.apply_op(op).is_some() {
                    if made_new
                        && let Some(doc) = self.doc()
                        && let Some(last) = layers::layers_of(doc, track).last()
                    {
                        self.set_active_layer(last.clip);
                    }
                    self.after_layer_change();
                }
            }
            Err(e) => self.set_status(e.0, StatusKind::Warning),
        }
    }

    /// Makes `clip` (a layer of the selected track) the one the roll edits.
    pub(super) fn set_active_layer(&mut self, clip: ClipId) {
        let Some(doc) = self.doc() else {
            return;
        };
        let Some(p) = doc.clips().placement(clip).or_else(|| match clip {
            ClipId::Primary(t) => Some(ClipPlacement::primary(t)),
            ClipId::Placed(_) => None,
        }) else {
            return;
        };
        let track = p.track;
        if let Some(o) = self.open.as_mut() {
            o.clip_session = Some(super::clip_session::ClipSession { clip, track, aggregate: true });
        }
        self.roll.cancel_gesture();
    }

    /// After hiding / locking / deleting: the active layer must stay one that can be edited.
    fn after_layer_change(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        let list = layers::layers_of(doc, self.active_track());
        let focus = self.aggregate_focus();
        let ok = list.iter().any(|l| Some(l.clip) == focus && l.flags.visible && !l.flags.locked);
        if !ok && let Some(l) = list.iter().find(|l| l.flags.visible && !l.flags.locked) {
            let c = l.clip;
            self.set_active_layer(c);
        }
        // Hidden / locked layers keep no selection (nothing invisible is edited by a selection-wide command).
        let track = self.active_track();
        let hidden: Vec<_> = list.iter().filter(|l| !l.flags.visible || l.flags.locked).map(|l| l.content).collect();
        if let Some(d) = self.doc_mut() {
            let _ = track;
            for c in hidden {
                if let Some(n) = d.notes_of_mut(c) {
                    n.clear_selection();
                }
            }
        }
    }

    /// The Layers window (once per frame while open).
    pub(super) fn layers_ui(&mut self, ctx: &egui::Context) {
        if !self.layers_window.open {
            return;
        }
        let mut open = true;
        let mut actions: Vec<LayersAction> = Vec::new();
        let conductor = self.conductor_selected();
        let track = self.active_track();
        let (title, list, active) = match self.doc() {
            Some(doc) if !conductor => {
                let list = layers::layers_of(doc, track);
                let name = doc
                    .track(track)
                    .and_then(|t| t.name().map(String::from))
                    .unwrap_or_else(|| format!("Track {}", track + 1));
                let active = self.active_layer(&list);
                (name, list, active)
            }
            _ => (String::new(), Vec::new(), None),
        };
        let selected_anywhere = self.doc().is_some_and(|d| selection_count(d, &list) > 0);
        let w = &mut self.layers_window;
        egui::Window::new("Layers")
            .id(egui::Id::new("v11_layers_window"))
            .open(&mut open)
            .resizable(true)
            .default_width(360.0)
            .show(ctx, |ui| {
                if list.is_empty() {
                    ui.label("Select a track or subtrack to see its layers. The Conductor has none.");
                    return;
                }
                ui.label(format!("Layers of {title}"));
                ui.small("The active layer receives new notes. The others are drawn dimmed behind it. Hidden layers still play and export.");
                ui.checkbox(&mut w.isolate, "Isolate the active layer")
                    .on_hover_text("The Piano Roll shows the active layer alone, a view only. The other layers still play.");
                ui.separator();
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    egui::Grid::new("v11_layers_grid").striped(true).show(ui, |ui| {
                        ui.strong("");
                        ui.strong("Show");
                        ui.strong("Lock");
                        ui.strong("Layer");
                        ui.strong("Notes");
                        ui.strong("");
                        ui.end_row();
                        let n_layers = list.len();
                        for (i, l) in list.iter().enumerate() {
                            if ui
                                .radio(active == Some(l.clip), "")
                                .on_hover_text("Draw, paste and edit in this layer")
                                .clicked()
                            {
                                actions.push(LayersAction::Activate(l.clip));
                            }
                            let mut vis = l.flags.visible;
                            if ui.checkbox(&mut vis, "").on_hover_text("Show / hide (a view only: it still plays)").changed() {
                                actions.push(LayersAction::SetFlags { clip: l.clip, visible: vis, locked: l.flags.locked });
                            }
                            let mut lock = l.flags.locked;
                            if ui.checkbox(&mut lock, "").on_hover_text("Lock: drawn, but its notes cannot be selected or edited").changed() {
                                actions.push(LayersAction::SetFlags { clip: l.clip, visible: l.flags.visible, locked: lock });
                            }
                            match &mut w.rename {
                                Some((c, text)) if *c == l.clip => {
                                    let r = ui.text_edit_singleline(text);
                                    if r.lost_focus() {
                                        actions.push(LayersAction::Rename(l.clip, text.clone()));
                                        w.rename = None;
                                    } else {
                                        r.request_focus();
                                    }
                                }
                                _ => {
                                    if ui
                                        .selectable_label(active == Some(l.clip), &l.name)
                                        .on_hover_text("Double-click to rename")
                                        .double_clicked()
                                    {
                                        w.rename = Some((l.clip, l.name.clone()));
                                    }
                                }
                            }
                            ui.label(plumspirit_engine::midi::group_digits(l.notes as u64));
                            ui.horizontal(|ui| {
                                let movable = !l.default;
                                if ui.add_enabled(movable && i > 1, egui::Button::new("⏶").small()).on_hover_text("Move up").clicked() {
                                    actions.push(LayersAction::Move(l.clip, true));
                                }
                                if ui.add_enabled(movable && i + 1 < n_layers, egui::Button::new("⏷").small()).on_hover_text("Move down").clicked() {
                                    actions.push(LayersAction::Move(l.clip, false));
                                }
                            });
                            ui.end_row();
                        }
                    });
                });
                ui.separator();
                let act = active.and_then(|a| list.iter().find(|l| l.clip == a));
                ui.horizontal_wrapped(|ui| {
                    if ui.button("New Layer").clicked() {
                        actions.push(LayersAction::New);
                    }
                    if let Some(a) = act {
                        if ui.button("Duplicate").on_hover_text("A new layer with a copy of the active layer's notes").clicked() {
                            actions.push(LayersAction::Duplicate(a.clip));
                        }
                        if ui.add_enabled(!a.default, egui::Button::new("Delete…")).clicked() {
                            w.confirm_delete = Some(a.clip);
                        }
                        if ui
                            .add_enabled(selected_anywhere, egui::Button::new("Move Selected Notes Here"))
                            .on_hover_text("The selected notes of the other visible, unlocked layers move into the active layer (same ticks, keys, channels, velocities and lengths)")
                            .clicked()
                        {
                            actions.push(LayersAction::MoveSelectionHere(a.clip));
                        }
                    }
                });
                if let Some(c) = w.confirm_delete {
                    let name = list.iter().find(|l| l.clip == c).map_or("", |l| l.name.as_str());
                    ui.separator();
                    ui.label(format!("Delete the layer “{name}”?"));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Delete Layer, Keep Its Notes").on_hover_text("Its notes move to the Default layer").clicked() {
                            actions.push(LayersAction::Delete { clip: c, keep_notes: true });
                            w.confirm_delete = None;
                        }
                        if ui.button("Delete Layer and Its Notes").clicked() {
                            actions.push(LayersAction::Delete { clip: c, keep_notes: false });
                            w.confirm_delete = None;
                        }
                        if ui.button("Cancel").clicked() {
                            w.confirm_delete = None;
                        }
                    });
                }
            });
        self.layers_window.open = open;
        for a in actions {
            self.apply_layers_action(a);
        }
    }
}

/// Selected notes over the track's visible, unlocked layers.
fn selection_count(doc: &PlumDocument, list: &[Layer]) -> usize {
    list.iter()
        .filter(|l| l.flags.visible && !l.flags.locked)
        .filter_map(|l| doc.notes_of(l.content))
        .map(|n| n.selected_count())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::Command;
    use crate::app::test_support::Harness;
    use plumspirit_engine::editor::NoteTarget;
    use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord};

    fn song() -> PlumDocument {
        let mut d = PlumDocument::new_project("layers".into(), Bpm::DEFAULT, 480);
        d.add_track().unwrap();
        let v: Vec<NoteRecord> = (0..6u64)
            .map(|i| {
                NoteRecord::new(i * 240, 240, NoteAttrs::new(60 + i as u8, 100, 0, 0, NoteOffKind::NoteOff).unwrap())
            })
            .collect();
        d.track_mut(0).unwrap().notes.insert_sorted_batch(&v, false).unwrap();
        d
    }

    /// The panel's actions on a track: new layer becomes active and receives drawn notes; selected notes move; hiding
    /// the active layer moves the focus to an editable one; locked layers are skipped by Select All; every step undoes;
    /// the Conductor has no layers.
    #[test]
    fn layers_panel_actions_edit_the_active_layer() {
        let mut h = Harness::new(song());
        h.set_track(0);
        assert!(h.command(Command::Layers));
        assert!(h.app.layers_window.open);
        h.app.apply_layers_action(LayersAction::New);
        let list = layers::layers_of(h.doc(), 0);
        assert_eq!(list.len(), 2);
        assert_eq!(h.app.active_layer(&list), Some(list[1].clip), "the new layer is active");
        // New notes go to the active layer.
        let target = h.app.edit_target();
        assert_eq!(target, list[1].target(0));
        // Select three Default notes and move them here.
        {
            let d = h.app.doc_mut().unwrap();
            let n = &mut d.track_mut(0).unwrap().notes;
            n.select_range(0, 720, false);
        }
        h.app.apply_layers_action(LayersAction::MoveSelectionHere(list[1].clip));
        let list = layers::layers_of(h.doc(), 0);
        assert_eq!((list[0].notes, list[1].notes), (3, 3));
        // Hide the active layer: the Default layer becomes active, the hidden layer keeps no selection.
        h.app.apply_layers_action(LayersAction::SetFlags { clip: list[1].clip, visible: false, locked: false });
        let list = layers::layers_of(h.doc(), 0);
        assert!(!list[1].flags.visible);
        assert_eq!(h.app.active_layer(&list), Some(list[0].clip));
        assert_eq!(h.doc().notes_of(list[1].content).unwrap().selected_count(), 0);
        assert_eq!(h.app.edit_target(), NoteTarget::Track(0));
        // Activating a hidden layer is refused.
        h.app.apply_layers_action(LayersAction::Activate(list[1].clip));
        assert_eq!(h.app.edit_target(), NoteTarget::Track(0));
        // Select All selects only what can be edited.
        h.app.select_all_notes();
        assert_eq!(h.doc().notes_of(list[1].content).unwrap().selected_count(), 0);
        assert_eq!(h.doc().track(0).unwrap().notes.selected_count(), 3);
        // Undo three times: back to one layer and every note on the track.
        for _ in 0..3 {
            assert!(h.command(Command::Undo));
        }
        assert_eq!(layers::layers_of(h.doc(), 0).len(), 1);
        assert_eq!(h.doc().track(0).unwrap().notes.len(), 6);
        // Isolate is a view setting only (nothing in the project changes).
        h.app.layers_window.isolate = true;
        h.app_frame(egui::vec2(1280.0, 800.0), 1.0);
        h.app.layers_window.isolate = false;
        // The window renders (no panic) on a track and on the Conductor.
        h.app_frame(egui::vec2(1280.0, 800.0), 1.0);
        h.set_conductor();
        h.app.apply_layers_action(LayersAction::New);
        assert_eq!(layers::layers_of(h.doc(), 0).len(), 1, "nothing on the Conductor");
        h.app_frame(egui::vec2(1280.0, 800.0), 1.0);
    }
}
