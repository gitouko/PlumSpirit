//! v1.1.2 V112-FL-PAT-02 — the Pattern picker at the left of the Track List (the useful interaction of FL Studio's
//! pattern list, screenshot 3; not its look). One source of truth with the Pattern bar above the Track List: both show
//! and set `PatternBar::selected`.
//!
//! * A compact, searchable list of the project's patterns: colour swatch, a small preview of the notes, the name and
//!   the instance count. Rows are virtualised (`show_rows`): only the visible ones are laid out.
//! * Click: choose it and turn Paint on (the next click on the timeline places it). Double-click: edit it in the Piano
//!   Roll. Right-click: Edit in Piano Roll, Rename, Color, Clone, Remove from Library, Delete Pattern.
//! * **New Pattern (+)** at the top; an empty library shows it prominently.
//! * Previews are cached per content revision and sample at most
//!   [`THUMB_SAMPLES`] notes (bounded work for any pattern size).
//! * Hideable (View → Pattern Picker, persisted) and resizable.

use super::PlumSpiritApp;
use super::patterns_ui::BarAction;
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::editor::patterns;
use plumspirit_engine::model::{ContentId, NoteLoc, NoteStore, PlumDocument};
use std::collections::HashMap;

/// Most notes one preview samples.
pub const THUMB_SAMPLES: usize = 160;
const ROW_H: f32 = 22.0;
const THUMB_W: f32 = 40.0;

/// One preview: note segments in 0..1 (x0, x1, y; y = 1 at the top).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thumb {
    pub segments: Vec<[f32; 3]>,
}

#[derive(Default)]
pub struct PatternPicker {
    filter: String,
    /// Previews by content id: (content revision, window, preview).
    thumbs: HashMap<ContentId, ((u64, u64, u64), Thumb)>,
}

/// The preview of `notes` in the window `[offset, offset + length)`: evenly spread samples (chunk by chunk for large
/// contents), never more than [`THUMB_SAMPLES`] notes read.
pub fn thumb_of(notes: &NoteStore, offset: u64, length: u64) -> Thumb {
    let mut picked: Vec<(u64, u64, u8)> = Vec::new();
    let n = notes.len();
    if n <= THUMB_SAMPLES {
        picked.extend(notes.iter().map(|v| (v.start_tick, v.end_tick(), v.attrs.pitch())));
    } else {
        let chunks = notes.chunk_count().max(1);
        let per_chunk = (THUMB_SAMPLES / chunks).clamp(1, 8);
        let stride = (chunks * per_chunk).div_ceil(THUMB_SAMPLES).max(1);
        'outer: for c in (0..chunks).step_by(stride) {
            for k in 0..per_chunk {
                let Some(v) = notes.get(NoteLoc { chunk: c as u32, index: k as u32 }) else {
                    break;
                };
                picked.push((v.start_tick, v.end_tick(), v.attrs.pitch()));
                if picked.len() >= THUMB_SAMPLES {
                    break 'outer;
                }
            }
        }
    }
    let len = length.max(1) as f32;
    let end = offset.saturating_add(length);
    picked.retain(|&(s, e, _)| e > offset && s < end);
    let (lo, hi) = picked.iter().fold((u8::MAX, 0u8), |(a, b), &(_, _, p)| (a.min(p), b.max(p)));
    let range = f32::from(hi.saturating_sub(lo).max(1));
    Thumb {
        segments: picked
            .iter()
            .map(|&(s, e, p)| {
                let x0 = (s.saturating_sub(offset)) as f32 / len;
                let x1 = (e.min(end).saturating_sub(offset)) as f32 / len;
                let y = if hi == lo { 0.5 } else { f32::from(p - lo) / range };
                [x0.clamp(0.0, 1.0), x1.clamp(0.0, 1.0), y]
            })
            .collect(),
    }
}

impl PatternPicker {
    /// The cached preview of a pattern's first member.
    fn thumb(&mut self, doc: &PlumDocument, p: &patterns::Pattern) -> Option<&Thumb> {
        let m = p.members.first()?;
        let content = doc.clips().content(m.content)?;
        let key = (content.notes.content_revision(), m.offset, m.length);
        let fresh = self.thumbs.get(&m.content).is_none_or(|(k, _)| *k != key);
        if fresh {
            let t = thumb_of(&content.notes, m.offset, m.length);
            self.thumbs.insert(m.content, (key, t));
        }
        self.thumbs.get(&m.content).map(|(_, t)| t)
    }
}

impl PlumSpiritApp {
    /// The picker beside the Track List (drawn before the list, which then takes the rest of the area).
    pub(super) fn pattern_picker_ui(&mut self, ui: &mut egui::Ui) {
        if !self.settings.pattern_picker {
            return;
        }
        let Some(doc) = self.open.as_ref().map(|o| o.doc.clone()) else {
            return;
        };
        let doc = &*doc;
        let lib = patterns::library(doc);
        let editable = self.job.is_none() && self.dialog.is_none();
        let mut choose: Option<u32> = None;
        let mut open: Option<u32> = None;
        let mut rename: Option<(u32, String)> = None;
        let mut plan: Option<Result<plumspirit_engine::history::Operation, String>> = None;
        let mut new = false;
        let mut clone = None;
        let mut delete = None;
        let mut hide = false;
        let selected = self.pattern_bar.selected;
        let counts = self.pattern_bar_counts();
        let brush = self.pattern_bar.brush;
        let auto = &mut self.auto_clips;
        egui::Panel::left("v112_pattern_picker")
            .resizable(true)
            .default_size(170.0)
            .size_range(110.0..=360.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("Patterns");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("✕")
                            .on_hover_text("Hide the Pattern Picker (View → Pattern Picker shows it)")
                            .clicked()
                        {
                            hide = true;
                        }
                        if ui
                            .add_enabled(editable, egui::Button::new("➕").small())
                            .on_hover_text("New Pattern: an empty one-bar pattern on the active track at the edit cursor")
                            .clicked()
                        {
                            new = true;
                        }
                    });
                });
                // V112-AUT-CLIP-01: the Automation Clips (FL Studio's picker
                // lists them with the patterns).
                super::automation_clips_ui::picker_section(ui, doc, auto, editable, brush);
                ui.separator();
                if lib.patterns.is_empty() {
                    ui.add_space(6.0);
                    if ui
                        .add_enabled(
                            editable,
                            egui::Button::new(egui::RichText::new("➕ New Pattern").strong())
                                .min_size(egui::vec2(ui.available_width(), 28.0)),
                        )
                        .clicked()
                    {
                        new = true;
                    }
                    ui.weak("Or turn on Paint above the timeline and click it. Double-click a pattern to draw its notes.");
                    return;
                }
                let filter = &mut self.pattern_picker.filter;
                ui.add(
                    egui::TextEdit::singleline(filter)
                        .hint_text(format!("Search {} patterns", lib.patterns.len()))
                        .desired_width(f32::INFINITY),
                );
                let needle = filter.trim().to_lowercase();
                let shown: Vec<&patterns::Pattern> = lib
                    .patterns
                    .iter()
                    .filter(|p| needle.is_empty() || p.name.to_lowercase().contains(&needle))
                    .collect();
                if shown.is_empty() {
                    ui.weak("No pattern matches.");
                }
                let dark = ui.visuals().dark_mode;
                egui::ScrollArea::vertical()
                    .id_salt("v112_pattern_picker_rows")
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW_H, shown.len(), |ui, range| {
                        for p in &shown[range] {
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), ROW_H),
                                egui::Sense::click(),
                            );
                            let is_sel = selected == Some(p.id);
                            let painter = ui.painter_at(rect);
                            if is_sel {
                                painter.rect_filled(rect, 0.0, ui.visuals().selection.bg_fill);
                            } else if resp.hovered() {
                                painter.rect_filled(rect, 0.0, ui.visuals().widgets.hovered.weak_bg_fill);
                            }
                            let color = p.color.map_or(
                                if dark {
                                    egui::Color32::from_gray(110)
                                } else {
                                    egui::Color32::from_gray(150)
                                },
                                |c| {
                                    let [_, r, g, b] = c.to_be_bytes();
                                    egui::Color32::from_rgb(r, g, b)
                                },
                            );
                            let sw = egui::Rect::from_min_size(
                                rect.min + egui::vec2(3.0, 4.0),
                                egui::vec2(5.0, ROW_H - 8.0),
                            );
                            painter.rect_filled(sw, 0.0, color);
                            let tb = egui::Rect::from_min_size(
                                rect.min + egui::vec2(11.0, 3.0),
                                egui::vec2(THUMB_W, ROW_H - 6.0),
                            );
                            painter.rect_stroke(
                                tb,
                                0.0,
                                egui::Stroke::new(1.0, color.gamma_multiply(0.5)),
                                egui::StrokeKind::Inside,
                            );
                            if let Some(t) = self.pattern_picker.thumb(doc, p) {
                                let stroke = egui::Stroke::new(1.0, color);
                                for s in &t.segments {
                                    let y = tb.bottom() - 2.0 - s[2] * (tb.height() - 4.0);
                                    let x0 = tb.left() + 1.0 + s[0] * (tb.width() - 2.0);
                                    let x1 = (tb.left() + 1.0 + s[1] * (tb.width() - 2.0)).max(x0 + 1.0);
                                    painter.line_segment([egui::pos2(x0, y), egui::pos2(x1, y)], stroke);
                                }
                            }
                            let n = counts.get(&p.id).copied().unwrap_or(0);
                            let text_color = if is_sel {
                                ui.visuals().selection.stroke.color
                            } else {
                                ui.visuals().text_color()
                            };
                            painter.text(
                                egui::pos2(tb.right() + 5.0, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                &p.name,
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
                                "{}: {} track(s), {n} instance(s). Click: choose it and Paint it on the timeline. Double-click: edit its notes. Right-click: more.",
                                p.name,
                                p.members.len()
                            ));
                            if resp.double_clicked() {
                                open = Some(p.id);
                            } else if resp.clicked() {
                                choose = Some(p.id);
                            }
                            resp.context_menu(|ui| {
                                ui.add_enabled_ui(editable, |ui| {
                                    if ui.button("Edit in Piano Roll").clicked() {
                                        open = Some(p.id);
                                        ui.close();
                                    }
                                    if ui.button("Rename…").clicked() {
                                        rename = Some((p.id, p.name.clone()));
                                        ui.close();
                                    }
                                    ui.menu_button("Color", |ui| {
                                        for (c, name) in super::patterns_ui::SWATCHES {
                                            if ui.button(name).clicked() {
                                                plan = Some(patterns::recolor(doc, p.id, Some(c)).map_err(|e| e.0));
                                                ui.close();
                                            }
                                        }
                                        if ui.button("Track Color").clicked() {
                                            plan = Some(patterns::recolor(doc, p.id, None).map_err(|e| e.0));
                                            ui.close();
                                        }
                                    });
                                    if ui.button("Clone").clicked() {
                                        clone = Some(p.id);
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui
                                        .button("Remove from Library")
                                        .on_hover_text("The pattern's clips stay as linked clips")
                                        .clicked()
                                    {
                                        plan = Some(patterns::remove(doc, p.id).map_err(|e| e.0));
                                        ui.close();
                                    }
                                    if ui.button("Delete Pattern…").clicked() {
                                        delete = Some(p.id);
                                        ui.close();
                                    }
                                });
                            });
                        }
                    });
            });
        if hide {
            self.settings.pattern_picker = false;
            self.save_settings();
        }
        if let Some(id) = choose {
            self.auto_clips.selected = None;
            self.pattern_bar.selected = Some(id);
            if editable {
                self.pattern_bar.brush = true;
                let name = lib.get(id).map(|p| p.name.clone()).unwrap_or_default();
                self.set_status(
                    format!("Paint is on: click the timeline to place “{name}” (Esc turns Paint off)."),
                    StatusKind::Info,
                );
            }
        }
        if let Some(r) = rename {
            self.pattern_bar.selected = Some(r.0);
            self.pattern_bar.rename = Some(r);
        }
        if let Some(id) = delete {
            if self.pattern_instance_count(id) == 0 {
                self.pattern_bar.pending.push(BarAction::Delete(id));
            } else {
                self.pattern_bar.confirm_delete = Some(id);
            }
        }
        let pending = &mut self.pattern_bar.pending;
        if new {
            pending.push(BarAction::New);
        }
        if let Some(id) = clone {
            pending.push(BarAction::Clone(id));
        }
        if let Some(p) = plan {
            pending.push(BarAction::Plan(p));
        }
        if let Some(id) = open {
            pending.push(BarAction::Open(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumspirit_engine::model::{NoteAttrs, NoteOffKind, NoteRecord};

    #[test]
    fn a_preview_reads_a_bounded_sample_of_any_content() {
        let mut big = NoteStore::new();
        let recs: Vec<NoteRecord> = (0..200_000u64)
            .map(|k| {
                NoteRecord::new(k * 10, 10, NoteAttrs::new((k % 128) as u8, 100, 0, 0, NoteOffKind::NoteOff).unwrap())
            })
            .collect();
        big.insert_sorted_batch(&recs, false).unwrap();
        let t = thumb_of(&big, 0, 2_000_000);
        assert!(!t.segments.is_empty());
        assert!(t.segments.len() <= THUMB_SAMPLES);
        assert!(
            t.segments
                .iter()
                .all(|s| (0.0..=1.0).contains(&s[0]) && (0.0..=1.0).contains(&s[1]) && (0.0..=1.0).contains(&s[2]))
        );
        // A small content is drawn note by note, inside its window only.
        let mut small = NoteStore::new();
        small
            .insert_sorted_batch(
                &[
                    NoteRecord::new(0, 480, NoteAttrs::new(60, 100, 0, 0, NoteOffKind::NoteOff).unwrap()),
                    NoteRecord::new(960, 480, NoteAttrs::new(72, 100, 0, 0, NoteOffKind::NoteOff).unwrap()),
                    NoteRecord::new(5_000, 480, NoteAttrs::new(50, 100, 0, 0, NoteOffKind::NoteOff).unwrap()),
                ],
                false,
            )
            .unwrap();
        let t = thumb_of(&small, 0, 1_920);
        assert_eq!(t.segments, vec![[0.0, 0.25, 0.0], [0.5, 0.75, 1.0]]);
        assert!(thumb_of(&NoteStore::new(), 0, 100).segments.is_empty());
    }
}

#[cfg(test)]
mod walkthrough_a {
    //! Contract §024 Walkthrough A (steps 1–3, 7, 8) through the app: real frames for the buttons and the picker, the
    //! Track List's intents for timeline clicks, the Piano Roll's actions for drawing.
    use crate::app::commands::Command;
    use crate::app::test_support::Harness;
    use crate::app::track_list::ClipIntent;
    use crate::piano_roll::RollAction;
    use plumspirit_engine::editor::patterns;
    use plumspirit_engine::model::{Bpm, ContentRef, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};

    const BAR: u64 = 3_840;
    const SIZE: egui::Vec2 = egui::vec2(1600.0, 900.0);

    fn pattern_notes(h: &Harness, id: u32) -> usize {
        let lib = patterns::library(h.doc());
        let m = &lib.get(id).unwrap().members[0];
        h.doc().clips().content(m.content).unwrap().notes.len()
    }

    #[test]
    fn a_blank_project_makes_draws_and_reuses_patterns_without_selecting_clips() {
        let mut h = Harness::new(PlumDocument::new_project("blank".into(), Bpm::DEFAULT, 960));
        h.app.settings.pattern_picker = true;
        // 1. No pattern yet: the bar and the picker offer New Pattern.
        let texts: Vec<String> =
            Harness::texts(&h.app_frame(SIZE, 1.0)).into_iter().map(|t| t.0.trim().to_owned()).collect();
        assert!(texts.iter().filter(|t| t.contains("New Pattern")).count() >= 2, "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("none yet — select clips")));
        // 2. One click: a real, placed, empty pattern at bar 1 of Track 1.
        assert!(h.click_text(SIZE, "➕ New Pattern"));
        let lib = patterns::library(h.doc());
        assert_eq!(lib.patterns.len(), 1, "{}", h.status());
        let p1 = lib.patterns[0].clone();
        assert_eq!(p1.name, "Pattern 1");
        assert_eq!(patterns::instances(h.doc(), &p1), vec![0]);
        assert_eq!(p1.length(), BAR);
        assert_eq!(h.app.pattern_bar.selected, Some(p1.id));
        assert!(h.app.pattern_bar.brush, "Paint turns on after New Pattern");
        assert_eq!(h.doc().note_count(), 0, "no phantom note");
        // 3. Opened (double-click / Edit in Piano Roll): its own content.
        h.app.open_pattern(p1.id);
        let v = h.app.session_view().expect("a session");
        assert!(matches!(v.target, plumspirit_engine::editor::NoteTarget::Content { .. }));
        // Draw two notes into it.
        let ctx = h.ctx.clone();
        for (t, k) in [(0u64, 60u8), (960, 64)] {
            h.app.apply_roll_actions(
                vec![RollAction::InsertNote(NoteRecord::new(
                    t,
                    480,
                    NoteAttrs::new(k, 100, 0, 0, NoteOffKind::NoteOff).unwrap(),
                ))],
                &ctx,
            );
        }
        assert_eq!(pattern_notes(&h, p1.id), 2);
        // 7. Pattern #2 from the timeline with Paint and nothing chosen.
        h.app.pattern_bar.selected = None;
        h.app.pattern_bar.brush = true;
        h.clip(ClipIntent::NewPattern { track: 0, starts: vec![2 * BAR] });
        let lib = patterns::library(h.doc());
        assert_eq!(lib.patterns.len(), 2);
        let p2 = lib.patterns[1].clone();
        assert_eq!(p2.name, "Pattern 2");
        assert_eq!(h.app.pattern_bar.selected, Some(p2.id));
        assert_eq!(pattern_notes(&h, p2.id), 0);
        assert_eq!(pattern_notes(&h, p1.id), 2, "the first pattern is unchanged");
        // The picker (Track List view) lists both; clicking Pattern 1 chooses it and Paint places it.
        h.app.main_view = crate::app::track_list::MainView::TrackList;
        assert!(h.click_text(SIZE, "Pattern 1"), "picker row");
        assert_eq!(h.app.pattern_bar.selected, Some(p1.id));
        h.clip(ClipIntent::PlacePattern(vec![4 * BAR]));
        assert_eq!(patterns::instances(h.doc(), &p1), vec![0, 4 * BAR]);
        // Both instances share the notes: stored once, played twice.
        assert_eq!(pattern_notes(&h, p1.id), 2, "stored once");
        // 8. Save / reopen / export.
        let bytes = plumspirit_engine::native::project_to_bytes(h.doc()).unwrap();
        let (back, _) = plumspirit_engine::native::project_from_bytes(&bytes).unwrap();
        let lib = patterns::library(&back);
        assert_eq!(lib.patterns.len(), 2);
        assert_eq!(patterns::instances(&back, lib.get(p1.id).unwrap()), vec![0, 4 * BAR]);
        let midi = plumspirit_engine::midi::export_to_bytes(&back).unwrap();
        let (m, _) = plumspirit_engine::midi::import_bytes(&midi).unwrap();
        assert_eq!(m.note_count(), 4, "two notes × two instances");
        // Undo of the placement is one step.
        assert!(h.command(Command::Undo));
        assert_eq!(patterns::instances(h.doc(), &p1), vec![0]);
        let c = ContentRef::Owned(p1.members[0].content);
        assert_eq!(h.doc().clips().placements_of(c).len(), 1);
    }

    #[test]
    fn previous_next_wrap_and_new_pattern_avoids_occupied_bars() {
        let mut h = Harness::new(PlumDocument::new_project("nav".into(), Bpm::DEFAULT, 960));
        h.set_track(0);
        assert!(h.command(Command::NewPattern));
        assert!(h.command(Command::NewPattern));
        assert!(h.command(Command::NewPattern));
        let lib = patterns::library(h.doc());
        let starts: Vec<u64> = lib.patterns.iter().map(|p| patterns::instances(h.doc(), p)[0]).collect();
        assert_eq!(starts, vec![0, BAR, 2 * BAR], "each in the next free bar");
        let ids: Vec<u32> = lib.patterns.iter().map(|p| p.id).collect();
        assert_eq!(h.app.pattern_bar.selected, Some(ids[2]));
        h.app.step_pattern(1);
        assert_eq!(h.app.pattern_bar.selected, Some(ids[0]), "wraps");
        h.app.step_pattern(-1);
        assert_eq!(h.app.pattern_bar.selected, Some(ids[2]));
        // Delete Pattern with instances asks first; the dialog deletes all.
        h.app.delete_pattern(ids[1]);
        assert!(patterns::library(h.doc()).get(ids[1]).is_none());
        assert!(h.command(Command::Undo));
        assert!(patterns::library(h.doc()).get(ids[1]).is_some());
    }
}
