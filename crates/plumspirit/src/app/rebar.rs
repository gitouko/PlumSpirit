//! v1.4 (parity S39): Song ▸ Change Visual Time Signature… — Spiderweb's rebar: whole bars get a new time signature,
//! each old bar one new bar; the notes stretch and the tempo scales so everything sounds the same (`editor::rebar`,
//! built on Visual BPM).

use super::PlumSpiritApp;
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::editor::rebar::{RebarPlan, plan_rebar};
use plumspirit_engine::history::Operation;
use plumspirit_engine::model::retime::RetimeMap;
use plumspirit_engine::view::grid::MeterMap;
use std::sync::mpsc::{Receiver, channel};

/// The beat units offered (2^pow).
const UNITS: &[(&str, u8)] = &[("1", 0), ("2", 1), ("4", 2), ("8", 3), ("16", 4), ("32", 5), ("64", 6)];

type Job = Receiver<(u64, Result<Box<RebarPlan>, String>)>;

pub(super) struct RebarWindow {
    pub first: u64,
    pub last: u64,
    pub numerator: u8,
    pub pow: u8,
    job: Option<(u64, Job)>,
    pub plan: Option<(u64, Box<RebarPlan>)>,
    pub lines: Vec<String>,
    pub error: Option<String>,
    generation: u64,
}

impl RebarWindow {
    fn key(&self, doc_key: u64) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (doc_key, self.first, self.last, self.numerator, self.pow).hash(&mut h);
        h.finish()
    }
}

impl PlumSpiritApp {
    pub(super) fn open_rebar(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        let meter = MeterMap::new(doc.division(), &doc.meter_events(0));
        if !meter.is_musical() {
            self.set_status("Change Visual Time Signature needs a project with PPQN timing.", StatusKind::Warning);
            return;
        }
        let (bar, _) = meter.measure_at(self.roll.cursor_tick).unwrap_or((1, 0));
        let last = self
            .time_selection
            .and_then(|(_, b)| meter.measure_at(b.saturating_sub(1)))
            .map_or(bar, |(m, _)| m.max(bar));
        let first = self.time_selection.and_then(|(a, _)| meter.measure_at(a)).map_or(bar, |(m, _)| m);
        let (num, pow) = doc
            .conductor()
            .time_signatures()
            .iter()
            .rfind(|s| meter.measure_start(first).is_some_and(|t| s.tick <= t))
            .map_or((4, 2), |s| (s.numerator, s.denom_pow));
        self.rebar = Some(RebarWindow {
            first,
            last: last.max(first),
            numerator: num,
            pow,
            job: None,
            plan: None,
            lines: vec!["Pick the bars and their new time signature, then Preview.".into()],
            error: None,
            generation: 0,
        });
    }

    pub(super) fn rebar_preview(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.open.as_ref().map(|o| o.doc.clone()) else {
            return;
        };
        let Some(w) = self.rebar.as_mut() else {
            return;
        };
        w.generation += 1;
        w.plan = None;
        w.error = None;
        w.lines = vec!["Computing the change…".into()];
        let key = w.key(super::ppqn::state_key(&doc));
        let (first, last, num, pow) = (w.first, w.last, w.numerator, w.pow);
        let (tx, rx) = channel();
        let ctx2 = ctx.clone();
        let spawned = std::thread::Builder::new().name("plumspirit-rebar".into()).spawn(move || {
            let r = plan_rebar(&doc, first, last, num, pow).map(Box::new);
            drop(doc);
            let _ = tx.send((key, r));
            ctx2.request_repaint();
        });
        match spawned {
            Ok(_) => w.job = Some((w.generation, rx)),
            Err(e) => w.error = Some(format!("Could not start the change: {e}")),
        }
    }

    /// Takes a finished Preview; true while one is running.
    pub(super) fn rebar_poll(&mut self) -> bool {
        let Some(w) = self.rebar.as_mut() else {
            return false;
        };
        let Some((g, rx)) = w.job.as_ref() else {
            return false;
        };
        let Ok((key, r)) = rx.try_recv() else {
            return true;
        };
        let current = *g == w.generation;
        w.job = None;
        if !current {
            return false;
        }
        match r {
            Ok(p) => {
                let mut lines = vec![format!(
                    "{} bar(s) become {}/{}; each stretches ×{:.4}{} and its tempo with it.",
                    p.bars,
                    w.numerator,
                    1u32 << w.pow,
                    p.factors.0,
                    if p.factors.0 == p.factors.1 { String::new() } else { format!(" … ×{:.4}", p.factors.1) }
                )];
                lines.extend(p.plan.report.lines());
                if let Err(why) = p.plan.report.check_native(false) {
                    lines.push(why);
                }
                w.lines = lines;
                w.plan = Some((key, p));
            }
            Err(e) => {
                w.lines.clear();
                w.error = Some(e);
            }
        }
        false
    }

    pub(super) fn rebar_apply(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        let doc_key = super::ppqn::state_key(doc);
        let old_points = doc.conductor().tempo_points().to_vec();
        let Ok(from) = plumspirit_engine::editor::ppqn::current_ppqn(doc) else {
            return;
        };
        let Some(w) = self.rebar.as_mut() else {
            return;
        };
        let key = w.key(doc_key);
        let Some((k, p)) = w.plan.take() else {
            w.error = Some("Press Preview first.".into());
            return;
        };
        if k != key {
            w.error = Some("The bars or the project changed since the Preview; press Preview again.".into());
            return;
        }
        if let Err(why) = p.plan.report.check_native(false) {
            w.error = Some(why);
            w.plan = Some((k, p));
            return;
        }
        let label = format!("{}/{}", w.numerator, 1u32 << w.pow);
        let worst = p.plan.report.retime.max_err_ms();
        let p = *p;
        let target = p.target;
        self.halt_for_retime();
        self.roll.cancel_gesture();
        self.graphs.cancel();
        let op = Operation::SetTimebase { timebase: Box::new(p.plan.timebase), label: "Change Visual Time Signature" };
        if self.apply_op(op).is_some() {
            if let Ok(map) = RetimeMap::new(from, &old_points, from, &target) {
                let r = |t: u64| map.map_tick(t).tick.min(u64::MAX / 2);
                for view in [&mut self.roll.view, &mut self.track_list.view] {
                    view.time.origin_tick = r(view.time.origin_tick);
                }
                self.roll.cursor_tick = r(self.roll.cursor_tick);
                self.roll.anchor = self.roll.anchor.map(r);
                self.time_selection = self.time_selection.map(|(a, b)| {
                    let (a, b) = (r(a), r(b));
                    (a, b.max(a.saturating_add(1)))
                });
                self.transport.rescale_ticks(r);
            }
            self.rebar = None;
            self.set_status(
                format!(
                    "Change Visual Time Signature: the bars are {label} now; every note keeps its time (worst {worst:.3} ms). Undo restores them."
                ),
                StatusKind::Info,
            );
        }
    }

    /// The window (once per frame while open).
    pub(super) fn rebar_ui(&mut self, ctx: &egui::Context) {
        if self.rebar.is_none() {
            return;
        }
        let busy = self.rebar_poll();
        let mut open = true;
        let (mut preview, mut apply) = (false, false);
        if let Some(w) = self.rebar.as_mut() {
            egui::Window::new("Change Visual Time Signature")
                .id(egui::Id::new("v14-rebar"))
                .open(&mut open)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(
                        "Whole bars get a new time signature, each old bar becoming one new bar: its notes stretch and its tempo scales with them, so the song sounds exactly the same. Only the bar lines change (Spiderweb's Change visual time signature).",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Bars");
                        ui.add(egui::DragValue::new(&mut w.first).range(1..=u64::MAX / 4));
                        ui.label("to");
                        ui.add(egui::DragValue::new(&mut w.last).range(1..=u64::MAX / 4));
                        if w.last < w.first {
                            w.last = w.first;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("New time signature");
                        ui.add(egui::DragValue::new(&mut w.numerator).range(1..=255));
                        ui.label("/");
                        egui::ComboBox::from_id_salt("v14-rebar-unit")
                            .selected_text(
                                UNITS.iter().find(|u| u.1 == w.pow).map_or("4", |u| u.0),
                            )
                            .show_ui(ui, |ui| {
                                for (n, p) in UNITS {
                                    ui.selectable_value(&mut w.pow, *p, *n);
                                }
                            });
                    });
                    for l in &w.lines {
                        ui.label(l);
                    }
                    if let Some(e) = &w.error {
                        ui.colored_label(ui.visuals().error_fg_color, e);
                    }
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!busy, egui::Button::new("Preview")).clicked() {
                            preview = true;
                        }
                        if ui
                            .add_enabled(!busy && w.plan.is_some(), egui::Button::new("Apply"))
                            .clicked()
                        {
                            apply = true;
                        }
                    });
                });
        }
        if !open {
            self.rebar = None;
            return;
        }
        if preview {
            self.rebar_preview(ctx);
        }
        if apply {
            self.rebar_apply();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::Harness;
    use crate::app::commands::Command;
    use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument, SubchannelId};

    fn song() -> PlumDocument {
        let mut d = PlumDocument::new_project("r".into(), Bpm::DEFAULT, 960);
        let recs: Vec<NoteRecord> = (0..24u64)
            .map(|k| NoteRecord {
                start_tick: k * 960,
                duration_ticks: 480,
                attrs: NoteAttrs::new(60, 100, 0, 64, NoteOffKind::NoteOff).unwrap(),
                sub: SubchannelId(0),
                group: 0,
            })
            .collect();
        d.track_mut(0).unwrap().notes.insert_sorted_batch(&recs, false).unwrap();
        d
    }

    /// v1.4 parity S39: the window opens on the cursor's bar, previews off
    /// the UI thread and applies one undoable change.
    #[test]
    fn changing_bars_to_six_four_keeps_the_notes_in_time_and_undoes() {
        let mut h = Harness::new(song());
        assert!(h.command(Command::ChangeVisualMeter));
        let ctx = h.ctx.clone();
        {
            let w = h.app.rebar.as_mut().expect("the window");
            w.first = 2;
            w.last = 3;
            w.numerator = 6;
            w.pow = 2;
        }
        let before: Vec<u64> = h.doc().tracks()[0].notes.iter().map(|n| n.start_tick).collect();
        h.app.rebar_preview(&ctx);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while h.app.rebar_poll() {
            assert!(std::time::Instant::now() < until, "the plan finishes");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let w = h.app.rebar.as_ref().unwrap();
        assert!(w.plan.is_some(), "{:?} {:?}", w.error, w.lines);
        h.app.rebar_apply();
        assert!(h.app.rebar.is_none(), "applied and closed");
        let sigs: Vec<String> = h.doc().conductor().time_signatures().iter().map(|s| s.label()).collect();
        assert!(sigs.contains(&"6/4".to_string()), "{sigs:?}");
        assert!(h.command(Command::Undo));
        let after: Vec<u64> = h.doc().tracks()[0].notes.iter().map(|n| n.start_tick).collect();
        assert_eq!(after, before);
    }
}
