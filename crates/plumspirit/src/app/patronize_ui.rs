//! v1.1.2 V112-MID-PAT-01 / V112-MID-PAT-02 — Edit → "Convert MIDI to Patterns…" and "Expand Patterns to Notes"
//! (contract §014, §015, Walkthrough B).
//!
//! The dialog plans on a worker (on its own copy of the document, so the open project stays editable and the worker
//! never blocks an edit), shows the report — motifs, instances, notes and estimated bytes before and after, windows
//! left alone and why — and changes nothing until Convert is clicked. Convert applies the plan as one undo step, then
//! proves it (`patronize::verify`: every note every track plays and every event, before and after); a difference undoes
//! the conversion and says so. A plan made for an older state of the project (an edit, Undo, another file) is never
//! applied: it is planned again.

use super::PlumSpiritApp;
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::editor::patronize::{self, Options, Report};
use plumspirit_engine::history::Operation;
use std::sync::mpsc::{Receiver, channel};

type Planned = Result<(Option<Operation>, Report), String>;

/// The window sizes offered (bars); 0 = automatic (1, 2, 4 or 8, the one saving most).
const WINDOWS: [u32; 5] = [0, 1, 2, 4, 8];

enum State {
    Idle,
    Planning(Receiver<Planned>),
    /// The plan (boxed: it holds the new contents) and its report.
    Ready(Option<Box<Operation>>, Report),
    Failed(String),
}

/// Which document state a plan belongs to: (document generation, history state).
type Key = (u64, u64);

pub(super) struct PatronizeDialog {
    pub(super) open: bool,
    window: u32,
    register: bool,
    state: State,
    key: Option<Key>,
}

impl Default for PatronizeDialog {
    fn default() -> Self {
        PatronizeDialog { open: false, window: 0, register: true, state: State::Idle, key: None }
    }
}

impl PatronizeDialog {
    fn options(&self) -> Options {
        Options {
            window_bars: if self.window == 0 { vec![1, 2, 4, 8] } else { vec![self.window] },
            tracks: None,
            register_patterns: self.register,
        }
    }

    fn replan(&mut self) {
        self.state = State::Idle;
        self.key = None;
    }

    #[cfg(test)]
    pub(super) fn report(&self) -> Option<&Report> {
        match &self.state {
            State::Ready(_, r) => Some(r),
            _ => None,
        }
    }
}

impl PlumSpiritApp {
    fn patronize_key(&self) -> Option<Key> {
        self.open.as_ref().map(|o| (o.generation, o.history.current_state()))
    }

    /// Opens the Convert MIDI to Patterns dialog (planning starts at once).
    pub(super) fn open_patronize(&mut self) {
        if self.doc().is_none() {
            return;
        }
        self.patronize.open = true;
        self.patronize.replan();
    }

    /// Starts planning on a worker, with its own copy of the document (note chunks are shared, so the copy is cheap).
    fn start_patronize_plan(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc().cloned() else {
            self.patronize.open = false;
            return;
        };
        let opts = self.patronize.options();
        let (tx, rx) = channel();
        let c = ctx.clone();
        let spawned = std::thread::Builder::new().name("plumspirit-patronize".into()).spawn(move || {
            let r = patronize::plan(&doc, &opts).map_err(|e| e.0);
            let _ = tx.send(r);
            c.request_repaint();
        });
        self.patronize.key = self.patronize_key();
        self.patronize.state = match spawned {
            Ok(_) => State::Planning(rx),
            Err(e) => State::Failed(format!("The search could not start: {e}.")),
        };
    }

    /// The dialog (drawn once per frame; it applies Convert itself, outside any reference to the document).
    pub(super) fn patronize_ui(&mut self, ctx: &egui::Context) {
        if !self.patronize.open {
            return;
        }
        if self.doc().is_none() {
            self.patronize.open = false;
            return;
        }
        // A plan for an older state of the project is planned again.
        if self.patronize.key.is_some() && self.patronize.key != self.patronize_key() {
            self.patronize.replan();
        }
        if matches!(self.patronize.state, State::Idle) {
            self.start_patronize_plan(ctx);
        }
        if let State::Planning(rx) = &self.patronize.state {
            if let Ok(r) = rx.try_recv() {
                self.patronize.state = match r {
                    Ok((op, report)) => State::Ready(op.map(Box::new), report),
                    Err(e) => State::Failed(e),
                };
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
        let mut convert = false;
        let mut close = false;
        let mut replan = false;
        let mut offer = self.settings.patronize_after_import;
        let mut offer_changed = false;
        let d = &mut self.patronize;
        egui::Window::new("Convert MIDI to Patterns")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(
                    "Finds bars whose notes repeat exactly and stores each repeated motif once, \
                     placed as linked pattern clips. Nothing is quantized, transposed or changed: \
                     every note keeps its time, length, velocity and channel, and controllers, \
                     tempo and markers stay where they are. Bars a held note crosses are left as \
                     notes. Editing a pattern changes every instance; Make Pattern Unique \
                     separates one.",
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Window:");
                    let label = |w: u32| {
                        if w == 0 {
                            "Automatic (1, 2, 4 or 8 bars)".to_string()
                        } else if w == 1 {
                            "1 bar".to_string()
                        } else {
                            format!("{w} bars")
                        }
                    };
                    egui::ComboBox::from_id_salt("v112_patronize_window").selected_text(label(d.window)).show_ui(
                        ui,
                        |ui| {
                            for w in WINDOWS {
                                if ui.selectable_value(&mut d.window, w, label(w)).changed() {
                                    replan = true;
                                }
                            }
                        },
                    );
                });
                if ui.checkbox(&mut d.register, "Add each motif to the Pattern Picker").changed() {
                    replan = true;
                }
                if ui
                    .checkbox(&mut offer, "Offer this after every MIDI import")
                    .on_hover_text(
                        "A preview opens after the import; the file is never changed until Convert is clicked",
                    )
                    .changed()
                {
                    offer_changed = true;
                }
                ui.separator();
                match &d.state {
                    State::Idle | State::Planning(_) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Looking for exact repeats…");
                        });
                    }
                    State::Failed(e) => {
                        ui.label(e);
                    }
                    State::Ready(_, r) => {
                        ui.label(r.summary());
                        if !r.tracks_skipped.is_empty() {
                            egui::CollapsingHeader::new(format!(
                                "Tracks left as they are ({})",
                                r.tracks_skipped.len()
                            ))
                            .id_salt("v112_patronize_skipped")
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                                    for (i, why) in &r.tracks_skipped {
                                        ui.label(format!("Track {}: {why}", i + 1));
                                    }
                                });
                            });
                        }
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let ready = matches!(&d.state, State::Ready(Some(_), _));
                    if ui
                        .add_enabled(ready, egui::Button::new("Convert"))
                        .on_hover_text("One undo step; checked note by note after it is applied")
                        .clicked()
                    {
                        convert = true;
                    }
                    if ui.button("Close").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close = true;
                    }
                });
            });
        if replan {
            self.patronize.replan();
        }
        if offer_changed {
            self.settings.patronize_after_import = offer;
            self.save_settings();
        }
        if close {
            self.patronize.open = false;
            self.patronize.replan();
        }
        if convert {
            self.apply_patronize();
        }
    }

    /// Applies the ready plan, proves it, and reports.
    fn apply_patronize(&mut self) {
        if self.patronize.key != self.patronize_key() {
            self.patronize.replan();
            return;
        }
        let State::Ready(Some(op), report) = std::mem::replace(&mut self.patronize.state, State::Idle) else {
            return;
        };
        let Some(before) = self.doc().cloned() else {
            return;
        };
        if self.apply_op(*op).is_none() {
            // apply_op reported why (busy, too large, …).
            self.patronize.replan();
            return;
        }
        self.patronize.open = false;
        self.patronize.replan();
        let proof = self.doc().map_or(Err("the project closed".into()), |after| patronize::verify(&before, after));
        match proof {
            Ok(()) => {
                self.pattern_bar.groups_key = None;
                self.set_status_details(
                    "Converted to patterns: every note and event was checked and plays exactly as before. Undo restores the notes.",
                    StatusKind::Info,
                    vec![report.summary()],
                );
            }
            Err(e) => {
                self.undo();
                self.set_status(
                    format!("The conversion was undone: the check found a difference ({e}). Please report this file."),
                    StatusKind::Warning,
                );
            }
        }
    }

    /// Edit → Expand Patterns to Notes: every pattern and linked clip
    /// becomes its track's own notes again (one undo step).
    pub(super) fn expand_patterns(&mut self) {
        let Some(doc) = self.doc() else { return };
        let before = doc.clone();
        match patronize::expand(doc, None) {
            Ok((None, r)) => self.set_status(r.summary(), StatusKind::Info),
            Ok((Some(op), r)) => {
                if self.apply_op(op).is_none() {
                    return;
                }
                let proof =
                    self.doc().map_or(Err("the project closed".into()), |after| patronize::verify(&before, after));
                match proof {
                    Ok(()) => {
                        self.pattern_bar.groups_key = None;
                        self.set_status(r.summary(), StatusKind::Info);
                    }
                    Err(e) => {
                        self.undo();
                        self.set_status(
                            format!("Expanding was undone: the check found a difference ({e})."),
                            StatusKind::Warning,
                        );
                    }
                }
            }
            Err(e) => self.set_status(e.0, StatusKind::Warning),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::commands::Command;
    use crate::app::test_support::Harness;
    use plumspirit_engine::editor::patterns;

    const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

    /// 8 bars of the same 16-note "X", one track.
    fn x_song() -> Vec<u8> {
        fn vlq(mut v: u32) -> Vec<u8> {
            let mut out = vec![(v & 0x7F) as u8];
            v >>= 7;
            while v > 0 {
                out.push(0x80 | (v & 0x7F) as u8);
                v >>= 7;
            }
            out.reverse();
            out
        }
        let mut evs: Vec<(u32, [u8; 3])> = Vec::new();
        for b in 0..8u32 {
            for k in 0..8u32 {
                let s = b * 1920 + k * 240;
                for key in [60 + k as u8, 75 - k as u8] {
                    evs.push((s, [0x90, key, 100]));
                    evs.push((s + 200, [0x80, key, 64]));
                }
            }
        }
        evs.sort_by_key(|e| (e.0, e.1[0] == 0x90));
        let mut data = Vec::new();
        let mut last = 0;
        for (t, e) in evs {
            data.extend(vlq(t - last));
            data.extend(e);
            last = t;
        }
        data.extend([0x00, 0xFF, 0x2F, 0x00]);
        let mut out = b"MThd".to_vec();
        out.extend(6u32.to_be_bytes());
        out.extend([0, 1, 0, 1, 0x01, 0xE0]);
        out.extend(b"MTrk");
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(data);
        out
    }

    /// Walkthrough B in the app: import → Convert MIDI to Patterns… (a preview first, nothing changed) → Convert →
    /// patterns in the picker, one undo step; Expand Patterns to Notes reverses it.
    #[test]
    fn walkthrough_b_convert_and_expand() {
        let (doc, _) = plumspirit_engine::midi::import_bytes(&x_song()).unwrap();
        let mut h = Harness::new(doc);
        let fp = h.doc().state_fingerprint();
        h.command(Command::ConvertToPatterns);
        assert!(h.app.patronize.open);
        let mut frames = 0;
        while h.app.patronize.report().is_none() {
            h.app_frame(SIZE, 1.0);
            std::thread::sleep(std::time::Duration::from_millis(5));
            frames += 1;
            assert!(frames < 2000, "the plan never arrived");
        }
        assert_eq!(h.doc().state_fingerprint(), fp, "the preview changes nothing");
        let r = h.app.patronize.report().unwrap().clone();
        assert_eq!(r.definitions, 1);
        assert_eq!(r.instances, 8);
        assert!(h.click_text(SIZE, "Convert"));
        assert!(!h.app.patronize.open);
        assert_eq!(patterns::library(h.doc()).patterns.len(), 1);
        assert_eq!(h.doc().clips().contents().len(), 1);
        let status = h.status();
        assert!(status.starts_with("Converted to patterns"), "{status}");
        h.command(Command::Undo);
        assert_eq!(h.doc().state_fingerprint(), fp, "one undo step");
        h.command(Command::Redo);
        h.command(Command::ExpandPatterns);
        assert!(h.doc().clips().contents().is_empty());
        assert!(patterns::library(h.doc()).patterns.is_empty());
        assert_eq!(h.doc().track(0).map_or(0, |t| t.notes.len()), 8 * 16);
    }

    /// A plan for an older state is never applied: an edit while the dialog is open plans again.
    #[test]
    fn a_stale_plan_is_planned_again() {
        let (doc, _) = plumspirit_engine::midi::import_bytes(&x_song()).unwrap();
        let mut h = Harness::new(doc);
        h.command(Command::ConvertToPatterns);
        let mut frames = 0;
        while h.app.patronize.report().is_none() {
            h.app_frame(SIZE, 1.0);
            std::thread::sleep(std::time::Duration::from_millis(5));
            frames += 1;
            assert!(frames < 2000);
        }
        let old = h.app.patronize.key;
        h.command(Command::AddTrack);
        h.app_frame(SIZE, 1.0);
        assert_ne!(h.app.patronize.key, old, "planned again");
        assert_eq!(h.app.patronize.key, h.app.patronize_key(), "for the current state");
        // Convert with a stale plan is refused (planned again, not applied).
        h.app.patronize.key = old;
        let fp = h.doc().state_fingerprint();
        h.app.apply_patronize();
        assert_eq!(h.doc().state_fingerprint(), fp);
    }
}
