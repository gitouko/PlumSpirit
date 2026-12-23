//! Instrument… (v1.1 V11-INST-01, TJMC Midis: "Program Change – change instruments other than Acoustic Grand Piano").
//! Track → *Instrument…*, the track and subtrack row menus, and command search: the General MIDI instrument (Program 1
//! – 128, with a filter) and optionally a Bank Select (MSB / LSB) for a channel of the track, at the song's start or at
//! the edit cursor. Apply writes Bank Select and a Program Change there as one undo step
//! (`editor::controllers::prepare_instrument`); the internal synthesizer and MIDI outputs play it, MIDI export writes
//! it.

use super::PlumSpiritApp;
use super::dialogs::{Dialog, DialogOutcome};
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::editor::controllers::{GM_PROGRAMS, instrument_at, prepare_instrument};
use plumspirit_engine::history::Operation;

/// Where the instrument is set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum At {
    #[default]
    SongStart,
    Cursor,
}

/// The window's state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstrumentDialog {
    pub track: usize,
    pub track_name: String,
    /// MIDI channel 0 – 15 (shown 1 – 16).
    pub channel: u8,
    pub program: u8,
    pub bank: bool,
    pub msb: u8,
    pub lsb: u8,
    pub lsb_on: bool,
    pub at: At,
    pub cursor: u64,
    pub filter: String,
    /// What plays now on the channel at the chosen position.
    pub current: String,
    pub error: Option<String>,
}

/// "041 Violin".
pub fn program_label(p: u8) -> String {
    format!("{:03} {}", u32::from(p) + 1, GM_PROGRAMS[usize::from(p.min(127))])
}

impl InstrumentDialog {
    fn tick(&self) -> u64 {
        match self.at {
            At::SongStart => 0,
            At::Cursor => self.cursor,
        }
    }

    /// Refreshes the "now" line for the channel and position.
    fn describe(&mut self, events: &plumspirit_engine::model::events::EventStore) {
        self.current = match instrument_at(events, self.channel, self.tick()) {
            None => "Now: the default instrument (001 Acoustic Grand Piano)".into(),
            Some((p, msb, lsb)) => match (msb, lsb) {
                (None, None) => format!("Now: {}", program_label(p)),
                (m, l) => format!("Now: {} · Bank {}:{}", program_label(p), m.unwrap_or(0), l.unwrap_or(0)),
            },
        };
    }
}

impl PlumSpiritApp {
    /// Instrument… for track `track` (its current subchannel's channel).
    pub(super) fn open_instrument(&mut self, track: usize) {
        let cursor = self.insert_position();
        let channel = match self.active_sub_of(track) {
            Some(sc) => sc.midi_channel,
            None => self.doc().and_then(|d| d.track(track)).map_or(0, |t| t.props().default_channel),
        };
        let Some(t) = self.doc().and_then(|d| d.track(track)) else {
            return;
        };
        let existing = instrument_at(&t.events, channel, 0);
        let mut d = InstrumentDialog {
            track,
            track_name: t.name().map_or_else(|| format!("track {}", track + 1), str::to_string),
            channel,
            program: existing.map_or(0, |e| e.0),
            bank: existing.is_some_and(|e| e.1.is_some()),
            msb: existing.and_then(|e| e.1).unwrap_or(0),
            lsb: existing.and_then(|e| e.2).unwrap_or(0),
            lsb_on: existing.is_some_and(|e| e.2.is_some()),
            at: At::SongStart,
            cursor,
            ..Default::default()
        };
        d.describe(&t.events);
        self.dialog = Some(Dialog::Instrument(Box::new(d)));
    }

    /// Apply: one undo step "Set Instrument".
    pub(super) fn apply_instrument(&mut self) -> Result<(), String> {
        let Some(Dialog::Instrument(d)) = self.dialog.as_ref() else {
            return Ok(());
        };
        let d = (**d).clone();
        let edit = {
            let doc = self.doc().ok_or("No project is open.")?;
            let view = plumspirit_engine::editor::note_view(doc, d.track).map_err(|e| e.to_string())?;
            let bank = d.bank.then_some((d.msb, d.lsb_on.then_some(d.lsb)));
            prepare_instrument(view, d.channel, d.tick(), d.program, bank).map_err(|e| e.user_message())?
        };
        self.apply_op(Operation::Events { edit, label: "Set Instrument" })
            .ok_or_else(|| "The instrument was not set.".to_string())?;
        self.set_status(
            format!("{} on channel {} of {}.", program_label(d.program), d.channel + 1, d.track_name),
            StatusKind::Info,
        );
        Ok(())
    }

    /// The window's channel or position changed: refresh its "now" line.
    pub(super) fn refresh_instrument_dialog(&mut self) {
        let Some(Dialog::Instrument(d)) = self.dialog.as_ref() else {
            return;
        };
        let track = d.track;
        let Some(events) = self.open.as_ref().and_then(|o| o.doc.track(track)).map(|t| t.events.clone()) else {
            return;
        };
        if let Some(Dialog::Instrument(d)) = self.dialog.as_mut() {
            d.describe(&events);
        }
    }
}

/// The window's body.
pub(super) fn ui(ui: &mut egui::Ui, d: &mut InstrumentDialog, accept_enter: bool, outcome: &mut DialogOutcome) {
    ui.label(format!("The instrument {} plays (General MIDI; your SoundFont decides the sound).", d.track_name));
    ui.weak(&d.current);
    ui.add_space(4.0);
    egui::Grid::new("instrument_grid").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label("Channel");
        let mut ch = i32::from(d.channel) + 1;
        if ui.add(egui::DragValue::new(&mut ch).range(1..=16)).changed() {
            d.channel = (ch - 1).clamp(0, 15) as u8;
        }
        ui.end_row();
        ui.label("Where");
        ui.horizontal(|ui| {
            ui.radio_value(&mut d.at, At::SongStart, "Song start");
            ui.radio_value(&mut d.at, At::Cursor, "Edit cursor");
        });
        ui.end_row();
        ui.label("Instrument");
        ui.vertical(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut d.filter).hint_text("Filter (e.g. strings, 41)").desired_width(220.0),
            );
            egui::ScrollArea::vertical().max_height(200.0).id_salt("instrument_list").show(ui, |ui| {
                let f = d.filter.trim().to_lowercase();
                for p in 0..128u8 {
                    let label = program_label(p);
                    if !f.is_empty() && !label.to_lowercase().contains(&f) {
                        continue;
                    }
                    ui.selectable_value(&mut d.program, p, label);
                }
            });
        });
        ui.end_row();
        ui.label("Bank Select");
        ui.horizontal(|ui| {
            ui.checkbox(&mut d.bank, "MSB");
            ui.add_enabled(d.bank, egui::DragValue::new(&mut d.msb).range(0..=127));
            ui.add_enabled(d.bank, egui::Checkbox::new(&mut d.lsb_on, "LSB"));
            ui.add_enabled(d.bank && d.lsb_on, egui::DragValue::new(&mut d.lsb).range(0..=127));
        })
        .response
        .on_hover_text("Off: Program Change only (General MIDI bank). On: Bank Select CC 0 (and CC 32) before it.");
        ui.end_row();
    });
    ui.label(format!("Sets {} on channel {}.", program_label(d.program), d.channel + 1));
    super::dialogs::buttons_right(ui, |ui| {
        if ui.button("Cancel").clicked() {
            *outcome = DialogOutcome::Closed;
        }
        let typing = ui.memory(|m| m.focused().is_some());
        let enter = accept_enter && !typing && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.button("Apply").clicked() || enter {
            *outcome = DialogOutcome::InstrumentApply;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::Command;
    use crate::app::test_support::Harness;
    use plumspirit_engine::model::{Bpm, PlumDocument};

    fn dialog(h: &Harness) -> InstrumentDialog {
        match h.app.dialog.as_ref() {
            Some(Dialog::Instrument(d)) => (**d).clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_instrument_window_sets_a_program_on_a_track_and_a_subtrack() {
        let mut doc = PlumDocument::new_project("i".into(), Bpm::DEFAULT, 480);
        doc.add_track().unwrap();
        let mut h = Harness::new(doc);
        h.set_track(1);
        assert!(h.command(Command::Instrument));
        let mut d = dialog(&h);
        assert_eq!(d.track, 1);
        assert_eq!(d.program, 0);
        assert!(d.current.contains("Acoustic Grand Piano"));
        d.program = 40;
        d.bank = true;
        d.msb = 8;
        h.app.dialog = Some(Dialog::Instrument(Box::new(d)));
        h.dialog_outcome(DialogOutcome::InstrumentApply);
        assert!(h.app.dialog.is_none());
        let t = h.doc().track(1).unwrap();
        let ch = t.props().default_channel;
        assert_eq!(instrument_at(&t.events, ch, 0), Some((40, Some(8), None)));
        assert!(h.status().contains("041 Violin"), "{}", h.status());
        assert_eq!(h.app.open.as_ref().unwrap().history.undo_label(), Some("Set Instrument"));
        // Reopened, it shows what plays now.
        assert!(h.command(Command::Instrument));
        let d = dialog(&h);
        assert_eq!(d.program, 40);
        assert!(d.current.contains("041 Violin") && d.current.contains("Bank 8:0"), "{}", d.current);
        // At the edit cursor on another channel; Undo removes it.
        let mut d = d;
        d.at = At::Cursor;
        d.cursor = 960;
        d.channel = 9;
        d.bank = false;
        d.program = 0;
        h.app.dialog = Some(Dialog::Instrument(Box::new(d)));
        h.dialog_outcome(DialogOutcome::InstrumentApply);
        let t = h.doc().track(1).unwrap();
        assert_eq!(instrument_at(&t.events, 9, 960), Some((0, None, None)));
        assert!(h.command(Command::Undo));
        assert_eq!(instrument_at(&h.doc().track(1).unwrap().events, 9, 960), None);
        // The Conductor has no instrument.
        assert!(h.command(Command::SelectConductor));
        assert!(!h.app.enabled(Command::Instrument));
        // A subtrack has its own.
        h.app.dialog = None;
        h.app.apply_op(Operation::AddSubtracks { parent: 1, count: 1 }).unwrap();
        let sub = (0..h.doc().tracks().len()).find(|&i| h.doc().track(i).unwrap().parent().is_some()).unwrap();
        h.set_track(sub);
        assert!(h.command(Command::Instrument));
        assert_eq!(dialog(&h).track, sub);
    }

    #[test]
    fn program_labels_number_from_one() {
        assert_eq!(program_label(0), "001 Acoustic Grand Piano");
        assert_eq!(program_label(127), "128 Gunshot");
    }
}
