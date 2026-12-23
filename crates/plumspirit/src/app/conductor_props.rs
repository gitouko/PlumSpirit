//! Conductor Properties (v1.1 V11-CON-01, DOCX p.2; D12: only global timing and markers). Song → *Conductor
//! Properties…*, the Conductor row's menu, and Track Properties (Ctrl+I) while the Conductor is selected: the start
//! tempo and time signature, a tempo change at the edit cursor, every tempo scaled by a percentage, and the markers
//! (rename, delete, add one at the edit cursor). Apply is one undo step (`editor::conductor_props::plan`). A project
//! whose timing is fixed (SMPTE / MIDI Format 2) shows the timing fields disabled with the reason; its markers stay
//! editable when the project allows.

use super::PlumSpiritApp;
use super::dialogs::{Dialog, DialogOutcome};
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::editor::conductor_props::{ConductorProps, plan};
use plumspirit_engine::model::conductor::{Conductor, format_tempo, parse_denominator, parse_numerator};
use plumspirit_engine::model::{Bpm, PlumDocument};

/// One marker row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkerRow {
    pub id: u32,
    pub position: String,
    pub title: String,
    pub delete: bool,
    original: String,
}

/// The window's state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConductorPropsDialog {
    pub timing: bool,
    pub markers_editable: bool,
    pub start_tempo: String,
    pub numerator: String,
    pub denominator: String,
    /// The edit cursor (where a tempo change / marker is added).
    pub cursor: u64,
    pub cursor_text: String,
    pub tempo_at_cursor: String,
    pub percent: u32,
    pub markers: Vec<MarkerRow>,
    pub new_marker: String,
    pub counts: (usize, usize, usize),
    pub error: Option<String>,
    opening: (String, String, String, String),
}

impl ConductorPropsDialog {
    pub fn new(doc: &PlumDocument, cursor: u64, position: impl Fn(u64) -> String) -> Self {
        let c: &Conductor = doc.conductor();
        let start = format_tempo(c.tempo_points()[0].value);
        let sig = c.signature_at(0);
        let (num, den) = (sig.numerator.to_string(), sig.denominator().to_string());
        let at = format_tempo(c.tempo_points()[c.tempo_index_at(cursor)].value);
        let markers = c
            .markers()
            .iter()
            .map(|m| MarkerRow {
                id: m.id,
                position: position(m.start),
                title: m.title.clone(),
                delete: false,
                original: m.title.clone(),
            })
            .collect();
        ConductorPropsDialog {
            timing: c.timing_editable(),
            markers_editable: c.markers_editable(),
            start_tempo: start.clone(),
            numerator: num.clone(),
            denominator: den.clone(),
            cursor,
            cursor_text: position(cursor),
            tempo_at_cursor: at.clone(),
            percent: 100,
            markers,
            new_marker: String::new(),
            counts: (c.tempo_points().len(), c.time_signatures().len(), c.markers().len()),
            error: None,
            opening: (start, num, den, at),
        }
    }

    /// The changes the fields ask for.
    pub fn props(&self) -> Result<ConductorProps, String> {
        let (start, num, den, at) = &self.opening;
        let mut p = ConductorProps::default();
        if self.timing {
            if self.start_tempo.trim() != start.trim() {
                p.start_tempo = Some(Bpm::parse_midi(&self.start_tempo)?);
            }
            if self.numerator.trim() != num.trim() || self.denominator.trim() != den.trim() {
                let n = parse_numerator(&self.numerator).map_err(|e| e.to_string())?;
                let d = parse_denominator(&self.denominator).map_err(|e| e.to_string())?;
                p.start_signature = Some((n, d));
            }
            if self.tempo_at_cursor.trim() != at.trim() {
                p.tempo_at = Some((self.cursor, Bpm::parse_midi(&self.tempo_at_cursor)?));
            }
            if self.percent != 100 {
                p.tempo_percent = Some(self.percent);
            }
        }
        if self.markers_editable {
            for m in &self.markers {
                if m.delete {
                    p.markers.push((m.id, None));
                } else if m.title.trim() != m.original.trim() {
                    p.markers.push((m.id, Some(m.title.clone())));
                }
            }
            if !self.new_marker.trim().is_empty() {
                p.add_marker = Some((self.cursor, self.new_marker.trim().to_string()));
            }
        }
        Ok(p)
    }
}

impl PlumSpiritApp {
    /// Conductor Properties… (Song menu, the Conductor's menu, Ctrl+I on the Conductor).
    pub(super) fn open_conductor_properties(&mut self) {
        let cursor = self.insert_position();
        let meter = self.meter_map().cloned();
        let Some(doc) = self.doc() else {
            return;
        };
        let position = |t: u64| {
            meter.as_ref().map_or_else(
                || plumspirit_engine::midi::group_digits(t),
                |m| format!("{} (tick {})", m.format_position(t), plumspirit_engine::midi::group_digits(t)),
            )
        };
        let d = ConductorPropsDialog::new(doc, cursor, position);
        self.dialog = Some(Dialog::ConductorProperties(Box::new(d)));
    }

    /// Apply: one undo step. `Err`: the sentence for the window.
    pub(super) fn apply_conductor_properties(&mut self) -> Result<(), String> {
        let Some(Dialog::ConductorProperties(d)) = self.dialog.as_ref() else {
            return Ok(());
        };
        let props = d.props()?;
        if props.is_empty() {
            return Err("Nothing to change.".into());
        }
        let op = {
            let Some(doc) = self.doc() else {
                return Ok(());
            };
            plan(doc.conductor(), &props).map_err(|e| e.to_string())?
        };
        let Some(op) = op else {
            return Err("Nothing to change.".into());
        };
        self.apply_op(op).ok_or_else(|| "The Conductor was not changed.".to_string())?;
        self.meter = None;
        self.set_status("Changed the Conductor's properties.", StatusKind::Info);
        Ok(())
    }
}

/// The window's body.
pub(super) fn ui(ui: &mut egui::Ui, d: &mut ConductorPropsDialog, accept_enter: bool, outcome: &mut DialogOutcome) {
    let (tempos, signatures, markers) = d.counts;
    ui.label(format!(
        "The song's tempo, time signatures and markers ({tempos} tempo {}, {signatures} time {}, {markers} {}).",
        if tempos == 1 { "point" } else { "points" },
        if signatures == 1 { "signature" } else { "signatures" },
        if markers == 1 { "marker" } else { "markers" },
    ));
    if !d.timing {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            "This project's timing cannot be edited (SMPTE timing or a MIDI Format 2 file).",
        );
    }
    egui::Grid::new("conductor_props").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("Start tempo (BPM)");
        ui.add_enabled(d.timing, egui::TextEdit::singleline(&mut d.start_tempo).desired_width(120.0));
        ui.end_row();
        ui.label("Start time signature");
        ui.add_enabled_ui(d.timing, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut d.numerator).desired_width(40.0));
                ui.label("/");
                ui.add(egui::TextEdit::singleline(&mut d.denominator).desired_width(40.0));
            });
        });
        ui.end_row();
        ui.label("Tempo at the edit cursor");
        ui.add_enabled_ui(d.timing, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut d.tempo_at_cursor).desired_width(120.0));
                ui.weak(format!("at {}", d.cursor_text));
            });
        });
        ui.end_row();
        ui.label("Scale every tempo");
        ui.add_enabled(d.timing, egui::DragValue::new(&mut d.percent).range(1..=1000).suffix(" %"))
            .on_hover_text("100 % keeps the tempos; 50 % halves every one, 200 % doubles it");
        ui.end_row();
    });
    ui.add_space(6.0);
    ui.separator();
    ui.label("Markers");
    ui.add_enabled_ui(d.markers_editable, |ui| {
        egui::ScrollArea::vertical().max_height(180.0).id_salt("conductor_props_markers").show(ui, |ui| {
            if d.markers.is_empty() {
                ui.weak("No markers yet.");
            }
            egui::Grid::new("conductor_props_marker_rows").num_columns(3).spacing([8.0, 2.0]).show(ui, |ui| {
                for m in &mut d.markers {
                    ui.weak(&m.position);
                    ui.add_enabled(!m.delete, egui::TextEdit::singleline(&mut m.title).desired_width(180.0));
                    ui.checkbox(&mut m.delete, "Delete");
                    ui.end_row();
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label("New marker at the edit cursor");
            ui.add(egui::TextEdit::singleline(&mut d.new_marker).hint_text("Title").desired_width(160.0));
        });
    });
    super::dialogs::buttons_right(ui, |ui| {
        if ui.button("Cancel").clicked() {
            *outcome = DialogOutcome::Closed;
        }
        let typing = ui.memory(|m| m.focused().is_some());
        let enter = accept_enter && !typing && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.button("Apply").clicked() || enter {
            *outcome = DialogOutcome::ConductorPropsApply;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::Command;
    use crate::app::test_support::Harness;

    fn dialog(h: &Harness) -> ConductorPropsDialog {
        match h.app.dialog.as_ref() {
            Some(Dialog::ConductorProperties(d)) => (**d).clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn every_conductor_surface_opens_it_and_apply_is_one_step() {
        let doc = PlumDocument::new_project("c".into(), Bpm::DEFAULT, 960);
        let mut h = Harness::new(doc);
        // Song menu command.
        assert!(h.command(Command::ConductorProperties));
        let mut d = dialog(&h);
        assert_eq!(d.start_tempo, "120");
        assert_eq!((d.numerator.as_str(), d.denominator.as_str()), ("4", "4"));
        d.start_tempo = "96".into();
        d.numerator = "6".into();
        d.denominator = "8".into();
        d.new_marker = "Start".into();
        h.app.dialog = Some(Dialog::ConductorProperties(Box::new(d)));
        h.dialog_outcome(DialogOutcome::ConductorPropsApply);
        assert!(h.app.dialog.is_none(), "applied and closed");
        let c = h.doc().conductor();
        assert_eq!(format_tempo(c.tempo_points()[0].value), "96");
        assert_eq!(c.signature_at(0).numerator, 6);
        assert_eq!(c.markers().len(), 1);
        assert_eq!(h.app.open.as_ref().unwrap().history.undo_label(), Some("Conductor Properties"));
        // Track Properties on the Conductor opens Conductor Properties.
        assert!(h.command(Command::SelectConductor));
        assert!(h.command(Command::TrackProperties));
        let mut d = dialog(&h);
        assert_eq!(d.markers.len(), 1);
        d.markers[0].delete = true;
        d.percent = 50;
        h.app.dialog = Some(Dialog::ConductorProperties(Box::new(d)));
        h.dialog_outcome(DialogOutcome::ConductorPropsApply);
        let c = h.doc().conductor();
        assert_eq!(format_tempo(c.tempo_points()[0].value), "48");
        assert!(c.markers().is_empty());
        // Undo twice: back to 120 BPM, 4/4, no marker.
        assert!(h.command(Command::Undo));
        assert!(h.command(Command::Undo));
        let c = h.doc().conductor();
        assert_eq!(format_tempo(c.tempo_points()[0].value), "120");
        assert_eq!(c.signature_at(0).numerator, 4);
        // A bad value is refused in the window.
        assert!(h.command(Command::ConductorProperties));
        let mut d = dialog(&h);
        d.start_tempo = "fast".into();
        h.app.dialog = Some(Dialog::ConductorProperties(Box::new(d)));
        h.dialog_outcome(DialogOutcome::ConductorPropsApply);
        assert!(dialog(&h).error.is_some());
        assert_eq!(format_tempo(h.doc().conductor().tempo_points()[0].value), "120");
    }
}
