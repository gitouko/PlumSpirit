//! v1.1 V11-PAT-01 / V11-PAT-02 — the Pattern selector above the Track List
//! (the Playlist) and its workflow (contract §014).
//!
//! * The bar is one row however many Patterns the project has: they are a searchable list in one drop-down. Choosing
//!   one selects it (Paint places it); the drop-down also opens the chosen one in the Piano Roll (its first instance's
//!   first track), renames, colors and removes it.
//! * **From Selected Clips** turns the Track List's selected clips (one per track) into a Pattern.
//! * **Paint**: with it on, a click on the Track List's empty timeline places the selected Pattern there (Pencil) and
//!   dragging along the row places one after another (Paint), snapped like clips — one undo step per stroke. Esc or the
//!   button turns it off.
//! * Instances are ordinary linked clips: move, resize, copy, duplicate, delete and double-click them like any clip;
//!   Edit → Make Pattern Unique gives the selected instance its own copy.

use super::PlumSpiritApp;
use crate::ui::status_bar::StatusKind;
use plumspirit_engine::editor::patterns;

/// The Pattern bar's state.
#[derive(Default)]
pub struct PatternBar {
    pub selected: Option<u32>,
    pub brush: bool,
    pub(super) rename: Option<(u32, String)>,
    /// v1.1.2: Delete Pattern asked for a pattern that has instances.
    pub(super) confirm_delete: Option<u32>,
    /// The pattern list's search text.
    filter: String,
    /// The instance groups were computed for this clip-table revision and library (patterns, next id).
    pub(super) groups_key: Option<(u64, usize, u32)>,
    /// Instances per pattern id, computed with the groups (the list shows them without scanning the clips every frame).
    counts: std::collections::HashMap<u32, usize>,
    /// The bar's requests of this frame. The bar is drawn while the Track List holds a reference to the document, so an
    /// edit applied there would be refused as "busy"; they run after the frame has released it
    /// (`run_pattern_bar_actions`).
    pub(super) pending: Vec<BarAction>,
}

/// A request of the Pattern bar, run after the Track List frame (at most a
/// few per frame, so the planned edit is not boxed).
#[allow(clippy::large_enum_variant)]
pub(super) enum BarAction {
    /// From Selected Clips.
    Create,
    /// Rename, color or remove: the planned edit (or why there is none).
    Plan(Result<plumspirit_engine::history::Operation, String>),
    /// Double-click: open the pattern in the Piano Roll.
    Open(u32),
    /// v1.1.2 V112-FL-PAT-01: New Pattern (+).
    New,
    /// v1.1.2 V112-FL-PAT-02: Clone (a copy placed after the last instance).
    Clone(u32),
    /// v1.1.2 V112-FL-PAT-02: Delete Pattern with its instances (asked first when it has any).
    Delete(u32),
}

/// The pattern list's height before it scrolls.
const LIST_HEIGHT: f32 = 280.0;
/// The longest pattern name the bar's button shows in full.
const SHORT_NAME: usize = 28;

/// `name`, shortened with "…" past [`SHORT_NAME`] characters.
fn short_name(name: &str) -> String {
    if name.chars().count() <= SHORT_NAME {
        name.to_owned()
    } else {
        let mut s: String = name.chars().take(SHORT_NAME - 1).collect();
        s.push('…');
        s
    }
}

pub(super) const SWATCHES: [(u32, &str); 6] = [
    (0xE0_5A_47, "Red"),
    (0xF2_A1_3B, "Orange"),
    (0xE8_D4_4D, "Yellow"),
    (0x5C_B8_5C, "Green"),
    (0x4A_90_D9, "Blue"),
    (0x9B_6B_D6, "Violet"),
];

impl PlumSpiritApp {
    /// V11-PAT-02: the Track List's instance groups (recomputed only when the clips or the library change).
    pub(super) fn refresh_instance_groups(&mut self) {
        let Some(doc) = self.doc() else {
            self.track_list.instance_groups.clear();
            return;
        };
        let lib = patterns::library(doc);
        let key = (doc.clips().revision(), lib.patterns.len(), lib.next);
        if self.pattern_bar.groups_key == Some(key) {
            return;
        }
        let mut groups = Vec::new();
        let mut counts = std::collections::HashMap::with_capacity(lib.patterns.len());
        for p in &lib.patterns {
            let starts = patterns::instances(doc, p);
            counts.insert(p.id, starts.len());
            for s in starts {
                let g = patterns::instance_clips(doc, p, s);
                if g.len() > 1 {
                    groups.push(g);
                }
            }
        }
        self.pattern_bar.groups_key = Some(key);
        self.pattern_bar.counts = counts;
        self.track_list.instance_groups = groups;
    }

    /// The selected pattern's length while Paint is on (the Track List's brush), else `None`.
    pub(super) fn pattern_brush(&self) -> Option<u64> {
        if !self.pattern_bar.brush {
            return None;
        }
        let doc = self.doc()?;
        // V112-AUT-CLIP-01: an Automation Clip chosen in the picker.
        if let Some(id) = self.auto_brush() {
            return plumspirit_engine::editor::autoclips::library(doc).get(id).map(|c| c.length.max(1));
        }
        let Some(sel) = self.pattern_bar.selected else {
            // V112-FL-PAT-01: no pattern chosen — a press creates one bar.
            return Some(self.bar_length_at(self.roll.cursor_tick));
        };
        let lib = patterns::library(doc);
        let p = lib.get(sel)?;
        (!p.members.is_empty()).then(|| p.length().max(1))
    }

    /// V112-AUT-CLIP-01: the Automation Clip Paint places (chosen in the picker, no pattern selected, Paint on).
    pub(super) fn auto_brush(&self) -> Option<u32> {
        if !self.pattern_bar.brush || self.pattern_bar.selected.is_some() {
            return None;
        }
        let id = self.auto_clips.selected?;
        let doc = self.doc()?;
        plumspirit_engine::editor::autoclips::library(doc).get(id).map(|c| c.id)
    }

    /// The length of the bar at song tick `t` (the meter at `t`; 4 beats when the file has no musical meter).
    pub(super) fn bar_length_at(&self, t: u64) -> u64 {
        let ppq = self.doc().and_then(|d| d.division().musical_ppqn()).unwrap_or(960);
        self.meter.as_ref().and_then(|(_, m)| m.measure_length_at(t)).unwrap_or(4 * ppq).max(1)
    }

    /// v1.1.2 V112-FL-PAT-01: a new empty pattern on `track` at `starts[0]`
    /// (one bar), selected for Paint; the stroke's other starts place it too.
    pub(super) fn new_pattern_on(&mut self, track: usize, starts: &[u64]) {
        let Some(&first) = starts.first() else {
            return;
        };
        let len = self.bar_length_at(first);
        let Some(doc) = self.doc() else {
            return;
        };
        match patterns::create_empty(doc, track, first, len, None) {
            Ok((op, id)) => {
                if self.apply_op(op).is_none() {
                    return;
                }
                self.pattern_bar.selected = Some(id);
                self.pattern_bar.groups_key = None;
                if starts.len() > 1
                    && let Some(doc) = self.doc()
                    && let Ok(op) = patterns::place(doc, id, &starts[1..])
                {
                    self.apply_op(op);
                }
                let name =
                    self.doc().and_then(|d| patterns::library(d).get(id).map(|p| p.name.clone())).unwrap_or_default();
                self.set_status(
                    format!(
                        "New pattern “{name}”: double-click it to draw notes; clicks on the timeline place it again."
                    ),
                    StatusKind::Success,
                );
            }
            Err(e) => self.set_status(e.0, StatusKind::Warning),
        }
    }

    /// v1.1.2 V112-FL-PAT-01: New Pattern (+) — on the active track (the first one while the Conductor is selected), at
    /// the first bar at or after the edit cursor that no clip of that track covers. Paint turns on so further clicks
    /// place it.
    pub(super) fn new_pattern(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        if doc.track_count() == 0 {
            self.set_status("Add a track first (Track → Add Track).", StatusKind::Warning);
            return;
        }
        let track = if self.conductor_selected() { 0 } else { self.active_track().min(doc.track_count() - 1) };
        let spans: Vec<(u64, u64)> = doc
            .placements_on(track)
            .iter()
            .filter(|p| !p.is_layer())
            .map(|p| {
                let end = doc.notes_of(p.content).and_then(|n| n.max_end()).unwrap_or(0);
                p.song_span(end)
            })
            .filter(|(a, b)| b > a)
            .collect();
        let meter = self.meter.as_ref().map(|(_, m)| m.clone());
        let bar_start = |t: u64| meter.as_ref().map_or(t, |m| m.bar_start_at_or_before(t));
        let mut at = bar_start(self.roll.cursor_tick);
        for _ in 0..=spans.len() {
            let len = self.bar_length_at(at);
            match spans.iter().find(|&&(a, b)| a < at + len && at < b) {
                Some(&(_, b)) => {
                    let s = bar_start(b);
                    at = if s < b { s + self.bar_length_at(s) } else { s };
                }
                None => break,
            }
        }
        self.new_pattern_on(track, &[at]);
        if self.pattern_bar.selected.is_some() {
            self.pattern_bar.brush = true;
        }
    }

    /// v1.1.2 V112-FL-PAT-02: Clone — a copy with its own notes, placed after the pattern's last instance.
    pub(super) fn clone_pattern(&mut self, id: u32) {
        let Some(doc) = self.doc() else {
            return;
        };
        let lib = patterns::library(doc);
        let Some(p) = lib.get(id) else {
            return;
        };
        let at = patterns::instances(doc, p).last().map_or(self.roll.cursor_tick, |s| s.saturating_add(p.length()));
        match patterns::clone_pattern(doc, id, at) {
            Ok((op, nid)) => {
                if self.apply_op(op).is_some() {
                    self.pattern_bar.selected = Some(nid);
                    self.pattern_bar.groups_key = None;
                    self.set_status(
                        "Cloned: the copy has its own notes (editing it leaves the original alone).",
                        StatusKind::Success,
                    );
                }
            }
            Err(e) => self.set_status(e.0, StatusKind::Warning),
        }
    }

    /// v1.1.2 V112-FL-PAT-02: Delete Pattern and every instance (confirmed
    /// first by the caller when it has instances). One undo step.
    pub(super) fn delete_pattern(&mut self, id: u32) {
        let Some(doc) = self.doc() else {
            return;
        };
        match patterns::delete_with_instances(doc, id) {
            Ok(op) => {
                if self.apply_op(op).is_some() {
                    if self.pattern_bar.selected == Some(id) {
                        self.pattern_bar.selected = None;
                        self.pattern_bar.brush = false;
                    }
                    self.pattern_bar.groups_key = None;
                    self.set_status("Pattern deleted with its instances (Undo brings them back).", StatusKind::Info);
                }
            }
            Err(e) => self.set_status(e.0, StatusKind::Warning),
        }
    }

    /// v1.1.2 V112-FL-PAT-02: Previous / Next in the selector (wraps). V112-FL-KEY-01 (B): Paint on / off — the Track
    /// List places the chosen pattern (a new one when none is chosen) where it is clicked.
    pub(super) fn toggle_pattern_brush(&mut self) {
        self.pattern_bar.brush = !self.pattern_bar.brush;
        if self.pattern_bar.brush {
            self.set_main_view(super::track_list::MainView::TrackList);
        }
        self.set_status(
            if self.pattern_bar.brush {
                "Paint: click or drag on the Track List's timeline to place the pattern (Esc or B ends)."
            } else {
                "Paint is off."
            },
            StatusKind::Info,
        );
    }

    /// V112-FL-KEY-01 (F2): the Pattern bar's name field for the chosen pattern (Enter renames, Esc keeps the name).
    pub(super) fn rename_chosen_pattern(&mut self) {
        let Some(doc) = self.doc() else { return };
        let lib = patterns::library(doc);
        let Some(p) = self.pattern_bar.selected.and_then(|id| lib.get(id)) else {
            self.set_status("Choose a pattern to rename first.", StatusKind::Info);
            return;
        };
        self.pattern_bar.rename = Some((p.id, p.name.clone()));
        self.set_main_view(super::track_list::MainView::TrackList);
    }

    pub(super) fn step_pattern(&mut self, delta: i64) {
        let Some(doc) = self.doc() else {
            return;
        };
        let lib = patterns::library(doc);
        let n = lib.patterns.len() as i64;
        if n == 0 {
            return;
        }
        let cur = self
            .pattern_bar
            .selected
            .and_then(|s| lib.patterns.iter().position(|p| p.id == s))
            .map_or(if delta > 0 { -1 } else { 0 }, |i| i as i64);
        let next = (cur + delta).rem_euclid(n) as usize;
        self.pattern_bar.selected = Some(lib.patterns[next].id);
    }

    /// The cached instance counts per pattern id (the picker's copy).
    pub(super) fn pattern_bar_counts(&self) -> std::collections::HashMap<u32, usize> {
        self.pattern_bar.counts.clone()
    }

    /// The instances of pattern `id` (from the cached counts).
    pub(super) fn pattern_instance_count(&self, id: u32) -> usize {
        self.pattern_bar.counts.get(&id).copied().unwrap_or(0)
    }

    /// Pencil / Paint: the selected pattern at `starts`.
    pub(super) fn place_pattern(&mut self, starts: &[u64]) {
        let Some(id) = self.pattern_bar.selected else {
            self.set_status("Select a pattern in the Pattern bar first.", StatusKind::Warning);
            return;
        };
        let Some(doc) = self.doc() else {
            return;
        };
        match patterns::place(doc, id, starts) {
            Ok(op) => {
                let n = starts.len();
                if self.apply_op(op).is_some() {
                    self.set_status(
                        if n == 1 { "Pattern placed.".to_string() } else { format!("{n} pattern instances placed.") },
                        StatusKind::Info,
                    );
                }
            }
            Err(e) => self.set_status(e.0, StatusKind::Warning),
        }
    }

    /// Edit → Create Pattern from Selected Clips.
    pub(super) fn create_pattern_from_clips(&mut self) {
        let ids = self.clip_props_targets();
        let Some(doc) = self.doc() else {
            return;
        };
        match patterns::create_from_clips(doc, &ids, None) {
            Ok(op) => {
                if self.apply_op(op).is_some()
                    && let Some(doc) = self.doc()
                {
                    let lib = patterns::library(doc);
                    if let Some(p) = lib.patterns.last() {
                        self.pattern_bar.selected = Some(p.id);
                        let name = p.name.clone();
                        self.set_status(
                            format!("Pattern “{name}” created: Paint places it, every instance shares its notes."),
                            StatusKind::Info,
                        );
                    }
                }
            }
            Err(e) => self.set_status(e.0, StatusKind::Warning),
        }
    }

    /// Edit → Make Pattern Unique (the selected instance's clip).
    pub(super) fn make_pattern_unique(&mut self) {
        let ids = self.clip_props_targets();
        let Some(doc) = self.doc() else {
            return;
        };
        let Some((pid, start)) = ids.iter().find_map(|&c| patterns::pattern_of_clip(doc, c)) else {
            self.set_status("Select a clip of a pattern instance in the Track List first.", StatusKind::Warning);
            return;
        };
        match patterns::make_unique(doc, pid, start) {
            Ok(op) => {
                if self.apply_op(op).is_some()
                    && let Some(doc) = self.doc()
                {
                    self.pattern_bar.selected = patterns::library(doc).patterns.last().map(|p| p.id);
                    self.set_status("This instance has its own copy now (a new pattern).", StatusKind::Info);
                }
            }
            Err(e) => self.set_status(e.0, StatusKind::Warning),
        }
    }

    /// Edit in Piano Roll (the pattern list): its first instance's first track in the Piano Roll.
    pub(super) fn open_pattern(&mut self, id: u32) {
        let Some(doc) = self.doc() else {
            return;
        };
        let lib = patterns::library(doc);
        let Some(p) = lib.get(id) else {
            return;
        };
        let Some(&start) = patterns::instances(doc, p).first() else {
            self.set_status("Place the pattern first (Paint), then choose Edit in Piano Roll.", StatusKind::Info);
            return;
        };
        if let Some(&clip) = patterns::instance_clips(doc, p, start).first() {
            self.open_clip_session(clip);
        }
    }

    /// The Pattern bar (above the Track List): one row however many patterns the project has. The patterns are a
    /// searchable list in one drop-down (choosing one selects it for Paint); the drop-down also edits, renames, colors
    /// and removes the chosen pattern.
    pub(super) fn pattern_bar_ui(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = self.open.as_ref().map(|o| o.doc.clone()) else {
            return;
        };
        let doc = &*doc;
        let lib = patterns::library(doc);
        if self.pattern_bar.selected.is_some_and(|s| lib.get(s).is_none()) {
            self.pattern_bar.selected = None;
            self.pattern_bar.brush = false;
        }
        let editable = self.job.is_none() && self.dialog.is_none();
        let clips_selected = !self.track_list.selected.is_empty();
        let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let mut open = None;
        let mut plan: Option<Result<plumspirit_engine::history::Operation, String>> = None;
        let mut create = false;
        let mut new = false;
        let mut step = 0i64;
        let mut clone = None;
        let mut delete = None;
        let bar = &mut self.pattern_bar;
        // v1.2 (Savrien): the row has its own background (it showed the window's black clear colour) and its empty part
        // above the timeline acts as the ruler (see `TrackList::header_extra`).
        let pal = crate::ui::theme::ui_palette(ui.ctx());
        let (left, width) = (ui.cursor().min.x, ui.available_width());
        let bg = ui.painter().add(egui::Shape::Noop);
        let row = ui.horizontal(|ui| {
            ui.label("Pattern:");
            if lib.patterns.is_empty() {
                // V112-FL-PAT-01: never a dead end — one click makes one.
                if ui
                    .add_enabled(
                        editable,
                        egui::Button::new(egui::RichText::new("➕ New Pattern").strong()),
                    )
                    .on_hover_text("A new empty one-bar pattern on the active track at the edit cursor; double-click it to draw notes")
                    .clicked()
                {
                    new = true;
                }
                ui.weak("or turn on Paint and click the timeline");
            } else if let Some((id, text)) = &mut bar.rename {
                let r = ui.add(
                    egui::TextEdit::singleline(text)
                        .hint_text("Pattern name")
                        .desired_width(180.0),
                );
                if r.lost_focus() {
                    // Enter or a click elsewhere renames; Esc keeps the name.
                    if !escape {
                        plan = Some(patterns::rename(doc, *id, text).map_err(|e| e.0));
                    }
                    bar.rename = None;
                } else {
                    r.request_focus();
                }
            } else {
                if ui
                    .small_button("◀")
                    .on_hover_text("Previous pattern")
                    .clicked()
                {
                    step = -1;
                }
                let count = |id: u32| bar.counts.get(&id).copied().unwrap_or(0);
                let title = match bar.selected.and_then(|s| lib.get(s)) {
                    Some(p) => format!("{} ×{}", short_name(&p.name), count(p.id)),
                    None => "Choose a pattern".to_owned(),
                };
                let total = lib.patterns.len();
                let counts = &bar.counts;
                let selected = &mut bar.selected;
                let filter = &mut bar.filter;
                let rename = &mut bar.rename;
                crate::ui::toolbar::settings_dropdown(ui, &title, |ui| {
                    ui.set_min_width(260.0);
                    let search = ui.add(
                        egui::TextEdit::singleline(filter)
                            .hint_text(if total == 1 {
                                "Search 1 pattern".to_owned()
                            } else {
                                format!("Search {total} patterns")
                            })
                            .desired_width(f32::INFINITY),
                    );
                    if ui.memory(|m| m.focused().is_none()) {
                        search.request_focus();
                    }
                    let needle = filter.trim().to_lowercase();
                    let shown: Vec<&patterns::Pattern> = lib
                        .patterns
                        .iter()
                        .filter(|p| needle.is_empty() || p.name.to_lowercase().contains(&needle))
                        .collect();
                    // Enter in the search field takes the first match.
                    if search.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        && let Some(p) = shown.first()
                    {
                        *selected = Some(p.id);
                        filter.clear();
                        ui.close();
                    }
                    if shown.is_empty() {
                        ui.weak("No pattern matches.");
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("v11_pattern_list")
                        .max_height(LIST_HEIGHT)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for p in &shown {
                                let n = counts.get(&p.id).copied().unwrap_or(0);
                                let mut text = egui::RichText::new(format!("{} ×{n}", p.name));
                                if let Some(c) = p.color {
                                    let [_, r, g, b] = c.to_be_bytes();
                                    text = text.color(egui::Color32::from_rgb(r, g, b));
                                }
                                let r = ui
                                    .selectable_label(*selected == Some(p.id), text)
                                    .on_hover_text(format!(
                                        "{} track(s), {} instance(s). Click to choose it (Paint places it).",
                                        p.members.len(),
                                        n
                                    ));
                                if r.clicked() {
                                    *selected = Some(p.id);
                                    filter.clear();
                                    ui.close();
                                }
                            }
                        });
                    ui.separator();
                    let Some(p) = selected.and_then(|s| lib.get(s)) else {
                        ui.weak("Choose a pattern to edit, rename, color or remove it.");
                        return;
                    };
                    ui.add_enabled_ui(editable, |ui| {
                        if ui
                            .button("Edit in Piano Roll")
                            .on_hover_text("Its first instance's first track; edits change every instance")
                            .clicked()
                        {
                            open = Some(p.id);
                            ui.close();
                        }
                        if ui.button("Rename…").clicked() {
                            *rename = Some((p.id, p.name.clone()));
                            ui.close();
                        }
                        ui.menu_button("Color", |ui| {
                            for (c, name) in SWATCHES {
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
                        if ui
                            .button("Clone")
                            .on_hover_text("A new pattern with its own copy of the notes, placed after the last instance")
                            .clicked()
                        {
                            clone = Some(p.id);
                            ui.close();
                        }
                        if ui
                            .button("Remove from Library")
                            .on_hover_text("The pattern's clips stay on the timeline as linked clips")
                            .clicked()
                        {
                            plan = Some(patterns::remove(doc, p.id).map_err(|e| e.0));
                            ui.close();
                        }
                        if ui
                            .button("Delete Pattern…")
                            .on_hover_text("Removes the pattern and every instance from the timeline (Undo brings them back)")
                            .clicked()
                        {
                            delete = Some(p.id);
                            ui.close();
                        }
                    });
                })
                .on_hover_text(if total == 1 {
                    "The project's pattern: choose, search, edit, rename, color or remove".to_owned()
                } else {
                    format!("The project's {total} patterns: choose one, search, edit, rename, color or remove")
                });
                if ui.small_button("▶").on_hover_text("Next pattern").clicked() {
                    step = 1;
                }
                if ui
                    .add_enabled(editable, egui::Button::new("➕").small())
                    .on_hover_text("New Pattern: an empty one-bar pattern on the active track at the edit cursor")
                    .clicked()
                {
                    new = true;
                }
            }
            ui.separator();
            if ui
                .add_enabled(editable && clips_selected, egui::Button::new("From Selected Clips"))
                .on_hover_text("A new pattern from the selected clips (one per track)")
                .clicked()
            {
                create = true;
            }
            // V112-FL-PAT-01: Paint works without a chosen pattern too — a
            // click then makes a new empty pattern on that row.
            let can_paint = editable;
            let mut brush = bar.brush && can_paint;
            if ui
                .add_enabled(can_paint, egui::Checkbox::new(&mut brush, "Paint"))
                .on_hover_text(if bar.selected.is_some() {
                    "Click the empty timeline to place the selected pattern; drag along to place one after another (snapped). One undo step per stroke. Esc turns Paint off."
                } else {
                    "Click the empty timeline to make a new one-bar pattern on that track (FL Studio style); then clicks place it again. Esc turns Paint off."
                })
                .changed()
            {
                bar.brush = brush;
            }
        });
        let used = row.response.rect;
        let full = egui::Rect::from_min_max(egui::pos2(left, used.top()), egui::pos2(left + width, used.bottom()));
        ui.painter().set(bg, egui::Shape::rect_filled(full, 0.0, pal.ruler_bg));
        let empty = egui::Rect::from_min_max(egui::pos2(used.right() + 4.0, full.top()), full.max);
        self.track_list.header_extra = (empty.width() > 8.0).then_some(empty);
        if escape {
            self.pattern_bar.brush = false;
        }
        if step != 0 {
            self.step_pattern(step);
        }
        if let Some(id) = delete {
            if self.pattern_instance_count(id) == 0 {
                self.pattern_bar.pending.push(BarAction::Delete(id));
            } else {
                self.pattern_bar.confirm_delete = Some(id);
            }
        }
        self.confirm_delete_pattern_ui(ui.ctx(), &lib);
        let pending = &mut self.pattern_bar.pending;
        if create {
            pending.push(BarAction::Create);
        }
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

    /// Delete Pattern's confirmation (a pattern with instances).
    fn confirm_delete_pattern_ui(&mut self, ctx: &egui::Context, lib: &patterns::Library) {
        let Some(id) = self.pattern_bar.confirm_delete else {
            return;
        };
        let Some(p) = lib.get(id) else {
            self.pattern_bar.confirm_delete = None;
            return;
        };
        let n = self.pattern_instance_count(id);
        let mut close = false;
        egui::Window::new("Delete Pattern")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!(
                    "“{}” is placed {n} time{} on the timeline. Delete the pattern and every instance? Undo brings them back.",
                    p.name,
                    if n == 1 { "" } else { "s" }
                ));
                ui.horizontal(|ui| {
                    if ui.button("Delete Pattern and Instances").clicked() {
                        self.pattern_bar.pending.push(BarAction::Delete(id));
                        close = true;
                    }
                    if ui
                        .button("Remove from Library Only")
                        .on_hover_text("The clips stay as linked clips")
                        .clicked()
                    {
                        if let Some(doc) = self.doc() {
                            let plan = patterns::remove(doc, id).map_err(|e| e.0);
                            self.pattern_bar.pending.push(BarAction::Plan(plan));
                        }
                        close = true;
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        close = true;
                    }
                });
            });
        if close {
            self.pattern_bar.confirm_delete = None;
        }
    }

    /// Runs the Pattern bar's requests of this frame, once the frame has released its references to the document.
    pub(super) fn run_pattern_bar_actions(&mut self) {
        for a in std::mem::take(&mut self.pattern_bar.pending) {
            match a {
                BarAction::Create => self.create_pattern_from_clips(),
                BarAction::Plan(Ok(op)) => {
                    self.apply_op(op);
                }
                BarAction::Plan(Err(e)) => self.set_status(e, StatusKind::Warning),
                BarAction::Open(id) => self.open_pattern(id),
                BarAction::New => self.new_pattern(),
                BarAction::Clone(id) => self.clone_pattern(id),
                BarAction::Delete(id) => self.delete_pattern(id),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::Command;
    use crate::app::test_support::Harness;
    use crate::app::track_list::ClipIntent;
    use plumspirit_engine::model::{Bpm, ClipId, ContentRef, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};

    fn song() -> PlumDocument {
        let mut d = PlumDocument::new_project("pat".into(), Bpm::DEFAULT, 480);
        d.add_track().unwrap();
        for t in 0..2usize {
            let v: Vec<NoteRecord> = (0..4u64)
                .map(|k| {
                    NoteRecord::new(
                        k * 480,
                        240,
                        NoteAttrs::new(50 + t as u8 * 10, 100, t as u8, 0, NoteOffKind::NoteOff).unwrap(),
                    )
                })
                .collect();
            d.track_mut(t).unwrap().notes.insert_sorted_batch(&v, false).unwrap();
        }
        d
    }

    /// The Pattern bar's real buttons, clicked in full app frames (1.1.0 refused them as "the project is busy": the bar
    /// ran its edits while the Track List still held the document). From Selected Clips makes the pattern; the list's
    /// drop-down colors, renames and removes it (its clips stay).
    #[test]
    fn pattern_bar_buttons_apply_in_a_real_frame() {
        let mut h = Harness::new(song());
        let size = egui::vec2(1600.0, 900.0);
        let t0 = h.doc().track(0).unwrap().id();
        let t1 = h.doc().track(1).unwrap().id();
        assert_eq!(h.app.main_view, crate::app::track_list::MainView::TrackList);
        // The project's first frame builds the Track List (selections of
        // clips it does not show yet are dropped); the user selects after it.
        h.app_frame(size, 1.0);
        h.app.track_list.selected = [ClipId::Primary(t0), ClipId::Primary(t1)].into_iter().collect();
        assert!(h.click_text(size, "From Selected Clips"), "the bar's button is drawn");
        let lib = patterns::library(h.doc());
        assert_eq!(lib.patterns.len(), 1, "{}", h.status());
        assert!(!h.status().contains("busy"), "{}", h.status());
        let p = lib.patterns[0].clone();
        assert_eq!(h.app.pattern_bar.selected, Some(p.id));
        // The list's drop-down → Color → Blue.
        let title = format!("{} ×1", p.name);
        assert!(h.click_text(size, &title), "the bar shows the chosen pattern");
        assert!(h.click_text(size, "Color"), "the drop-down offers Color");
        assert!(h.click_text(size, "Blue"), "the Color submenu opens");
        assert_eq!(patterns::library(h.doc()).patterns[0].color, Some(0x4A_90_D9), "{}", h.status());
        // Rename… → type → Enter.
        assert!(h.click_text(size, &title));
        assert!(h.click_text(size, "Rename…"));
        h.app_frame(size, 1.0);
        let select_all = egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        h.app_frame_events(size, 1.0, vec![select_all]);
        h.app_frame_events(size, 1.0, vec![egui::Event::Text("Drums".into())]);
        let enter = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        h.app_frame_events(size, 1.0, vec![enter]);
        h.app_frame(size, 1.0);
        assert_eq!(patterns::library(h.doc()).patterns[0].name, "Drums", "{}", h.status());
        // Remove from Library.
        assert!(h.click_text(size, "Drums ×1"));
        assert!(h.click_text(size, "Remove from Library"));
        assert!(patterns::library(h.doc()).patterns.is_empty(), "{}", h.status());
        assert_eq!(h.doc().clips().placements_on(t0).len(), 1, "the clip stays");
    }

    /// Twenty patterns keep the bar one row: only the chosen one is drawn on it; the drop-down lists them, its search
    /// narrows the list, and a click chooses one (Paint then places it).
    #[test]
    fn many_patterns_stay_one_row_and_are_searched_in_the_list() {
        let mut h = Harness::new(song());
        let size = egui::vec2(1600.0, 900.0);
        h.app_frame(size, 1.0);
        for _ in 0..20 {
            let ids: Vec<ClipId> = (0..2).map(|t| h.doc().clips().placements_on(h.id(t))[0].id).collect();
            h.app.main_view = crate::app::track_list::MainView::TrackList;
            h.app.track_list.selected = ids.into_iter().collect();
            assert!(h.command(Command::CreatePattern));
        }
        assert_eq!(patterns::library(h.doc()).patterns.len(), 20);
        h.app_frame(size, 1.0);
        let shapes = h.app_frame(size, 1.0);
        let texts = Harness::texts(&shapes);
        let names: Vec<&String> =
            texts.iter().map(|t| &t.0).filter(|t| t.trim().starts_with("Pattern ") && t.contains('×')).collect();
        assert_eq!(names.len(), 1, "only the chosen pattern is on the bar: {names:?}");
        assert_eq!(names[0].trim(), "Pattern 20 ×1");
        let row = |label: &str| {
            texts.iter().find(|t| t.0.trim() == label).unwrap_or_else(|| panic!("{label:?} is drawn")).1.center().y
        };
        assert!((row("Pattern:") - row("From Selected Clips")).abs() < 2.0, "one row");
        // The drop-down lists them; "17" leaves one.
        assert!(h.click_text(size, "Pattern 20 ×1"));
        let listed = |h: &mut Harness| -> Vec<String> {
            let shapes = h.app_frame(size, 1.0);
            Harness::texts(&shapes)
                .into_iter()
                .map(|t| t.0.trim().to_owned())
                .filter(|t| t.starts_with("Pattern ") && t.contains('×'))
                .collect()
        };
        assert!(listed(&mut h).len() > 5, "the list shows the patterns");
        h.app_frame_events(size, 1.0, vec![egui::Event::Text("17".into())]);
        let after = listed(&mut h);
        assert_eq!(
            after.iter().filter(|t| *t != "Pattern 20 ×1").collect::<Vec<_>>(),
            vec!["Pattern 17 ×1"],
            "{after:?}"
        );
        assert!(h.click_text(size, "Pattern 17 ×1"));
        let p17 = patterns::library(h.doc()).patterns.iter().find(|p| p.name == "Pattern 17").map(|p| p.id);
        assert_eq!(h.app.pattern_bar.selected, p17);
        let shapes = h.app_frame(size, 1.0);
        assert!(
            Harness::texts(&shapes).iter().any(|t| t.0.trim() == "Pattern 17 ×1"),
            "the bar shows the chosen pattern and the list closed"
        );
        assert!(!Harness::texts(&shapes).iter().any(|t| t.0.trim() == "Pattern 3 ×1"), "the list closed");
    }

    /// Edit → Create Pattern from Selected Clips, clicked in the real menu
    /// bar, makes the pattern (this path also worked in 1.1.0).
    #[test]
    fn edit_menu_create_pattern_applies_in_a_real_frame() {
        let mut h = Harness::new(song());
        let size = egui::vec2(1600.0, 900.0);
        let t0 = h.doc().track(0).unwrap().id();
        let t1 = h.doc().track(1).unwrap().id();
        h.app_frame(size, 1.0);
        h.app.track_list.selected = [ClipId::Primary(t0), ClipId::Primary(t1)].into_iter().collect();
        assert!(h.click_text(size, "Edit"), "the Edit menu is drawn");
        assert!(h.click_text(size, "Create Pattern from Selected Clips"), "the Edit menu lists Create Pattern");
        assert_eq!(patterns::library(h.doc()).patterns.len(), 1, "{}", h.status());
    }

    /// From the Track List: two tracks' clips become a pattern (the sound is unchanged), Paint places three more, the
    /// instance count shows, a double-click opens the pattern in the Piano Roll, Make Unique splits one instance off,
    /// and undo walks back.
    #[test]
    fn pattern_workflow_from_selected_clips_to_paint_and_make_unique() {
        let mut h = Harness::new(song());
        let before: Vec<usize> =
            (0..2).map(|t| h.doc().placed_contents(t).iter().map(|pc| pc.notes.len()).sum()).collect();
        let t0 = h.doc().track(0).unwrap().id();
        let t1 = h.doc().track(1).unwrap().id();
        h.app.track_list.selected = [ClipId::Primary(t0), ClipId::Primary(t1)].into_iter().collect();
        assert!(h.command(Command::CreatePattern));
        let lib = patterns::library(h.doc());
        assert_eq!(lib.patterns.len(), 1, "{}", h.status());
        let p = lib.patterns[0].clone();
        assert_eq!(h.app.pattern_bar.selected, Some(p.id));
        assert!(p.members.iter().all(|_| true));
        let after: Vec<usize> =
            (0..2).map(|t| h.doc().placed_contents(t).iter().map(|pc| pc.notes.len()).sum()).collect();
        assert_eq!(before, after, "the tracks play the same notes");
        // Paint: brush on, a stroke of three instances.
        h.app.pattern_bar.brush = true;
        let len = h.app.pattern_brush().expect("brush with a length");
        assert_eq!(len, p.length());
        h.clip(ClipIntent::PlacePattern(vec![4 * len, 5 * len, 6 * len]));
        assert_eq!(patterns::instances(h.doc(), &p).len(), 4);
        // Double-click (open): the Piano Roll edits the first instance.
        h.app.open_pattern(p.id);
        assert!(h.app.clip_session().is_some());
        // Make Unique on the instance at 5 × len.
        let clip = patterns::instance_clips(h.doc(), &p, 5 * len)[0];
        h.app.main_view = crate::app::track_list::MainView::TrackList;
        h.app.track_list.selected = [clip].into_iter().collect();
        assert!(h.command(Command::MakePatternUnique));
        let lib = patterns::library(h.doc());
        assert_eq!(lib.patterns.len(), 2);
        assert_eq!(patterns::instances(h.doc(), &lib.patterns[0]).len(), 3);
        assert!(matches!(h.doc().clips().placement(clip).unwrap().content, ContentRef::Owned(_)));
        // Clicking one clip of an instance selects the whole instance (it
        // moves as one); Alt+click takes the clip alone.
        h.app.refresh_instance_groups();
        let inst = patterns::instance_clips(h.doc(), &lib.patterns[0], 4 * len);
        assert_eq!(inst.len(), 2);
        assert!(h.app.track_list.instance_groups.iter().any(|g| g == &inst));
        // The bar renders.
        h.app_frame(egui::vec2(1280.0, 800.0), 1.0);
        for _ in 0..3 {
            assert!(h.command(Command::Undo));
        }
        assert!(patterns::library(h.doc()).patterns.is_empty());
    }
}
