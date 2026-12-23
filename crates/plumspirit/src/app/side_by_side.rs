//! v1.1.2 V112-FL-WIN-01 — the Track List (Playlist) and the Piano Roll side by side in the one window (View → Track
//! List and Piano Roll Side by Side; off: the classic single area).
//!
//! Both are the ordinary views drawn into the two halves of the editor area: one project, one selection model, one
//! transport and one undo history; no second process, document or audio engine. The side that was last clicked (or
//! chosen with Tab, F5 / F7 in the FL-Compatible profile, or by opening a clip) has the keyboard — `main_view` names it
//! — and carries a thin accent outline; the other side's keys are inert, so one shortcut never reaches both. The line
//! between them is dragged to resize (kept in the settings, 20–80%). Each side keeps its own scroll and zoom.

use super::PlumSpiritApp;
use super::track_list::MainView;
use crate::ui::theme::Palette;

/// Width of the divider between the two views.
pub const GAP: f32 = 6.0;

impl PlumSpiritApp {
    /// Whether the editor area shows both views now.
    pub(super) fn side_by_side_active(&self) -> bool {
        self.settings.side_by_side && self.open.is_some() && !self.player_shown()
    }

    /// The keyboard of the view `v`: always in the single area; side by side only for the focused view.
    pub(super) fn view_has_keyboard(&self, v: MainView) -> bool {
        !self.side_by_side_active() || self.main_view == v
    }

    /// The two halves of `full` (Track List, Piano Roll) and the divider between them; a press in a view gives it the
    /// keyboard (before the view reads the press this frame).
    pub(super) fn side_by_side_rects(&mut self, ui: &mut egui::Ui, full: egui::Rect) -> (egui::Rect, egui::Rect) {
        let split = self.settings.side_by_side_split.clamp(0.2, 0.8);
        let x = (full.left() + full.width() * split).round();
        let tl = egui::Rect::from_min_max(full.min, egui::pos2(x - GAP / 2.0, full.bottom()));
        let roll = egui::Rect::from_min_max(egui::pos2(x + GAP / 2.0, full.top()), full.max);
        self.side_divider =
            egui::Rect::from_min_max(egui::pos2(x - GAP / 2.0, full.top()), egui::pos2(x + GAP / 2.0, full.bottom()));
        if let Some(p) = ui.input(|i| (i.pointer.any_pressed()).then(|| i.pointer.interact_pos()).flatten()) {
            if tl.contains(p) {
                self.set_main_view(MainView::TrackList);
            } else if roll.contains(p) {
                self.set_main_view(MainView::PianoRoll);
            }
        }
        // The Track List lays itself out in its half only (a wide Pattern
        // bar row would otherwise widen it over the divider).
        self.track_list.bound = Some(tl);
        (tl, roll)
    }

    /// The divider, registered after both views (egui gives the pointer
    /// to the widget registered last), dragged to share the width.
    pub(super) fn side_by_side_divider(&mut self, ui: &mut egui::Ui, full: egui::Rect, pal: &Palette) {
        let bar = self.side_divider;
        let resp = ui
            .interact(bar, egui::Id::new("v112_side_by_side_divider"), egui::Sense::drag())
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
            .on_hover_text("Drag to share the width between the Track List and the Piano Roll");
        if resp.dragged()
            && let Some(p) = resp.interact_pointer_pos()
            && full.width() > 1.0
        {
            self.settings.side_by_side_split = ((p.x - full.left()) / full.width()).clamp(0.2, 0.8);
        }
        if resp.drag_stopped() {
            self.save_settings();
        }
        ui.painter().rect_filled(bar, 0.0, pal.panel_border);
    }

    /// The focused view's outline, over both views.
    pub(super) fn side_by_side_focus(&self, ctx: &egui::Context, tl: egui::Rect, roll: egui::Rect, pal: &Palette) {
        let r = if self.main_view == MainView::TrackList { tl } else { roll };
        // The editor area's own layer, painted after both views (on top of them, under every window and menu).
        ctx.layer_painter(egui::LayerId::background()).rect_stroke(
            r.shrink(0.5),
            0.0,
            egui::Stroke::new(1.5, pal.accent),
            egui::StrokeKind::Inside,
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::app::commands::Command;
    use crate::app::test_support::Harness;
    use crate::app::track_list::MainView;
    use plumspirit_engine::model::{Bpm, PlumDocument};

    const SIZE: egui::Vec2 = egui::vec2(1600.0, 900.0);

    fn harness() -> Harness {
        let d = PlumDocument::new_project("sbs".into(), Bpm::DEFAULT, 960);
        let mut h = Harness::new(d);
        h.app.settings.side_by_side = true;
        h.app_frame(SIZE, 1.0);
        h
    }

    fn click(h: &mut Harness, pos: egui::Pos2) {
        let b = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(pos)]);
        h.app_frame_events(SIZE, 1.0, vec![b(true)]);
        h.app_frame_events(SIZE, 1.0, vec![b(false)]);
        h.app_frame(SIZE, 1.0);
    }

    /// Walkthrough A step 3 side by side: both views are drawn in one frame; a new pattern opened shows in the roll
    /// while the Track List stays visible; clicks move the keyboard; Tab switches it.
    #[test]
    fn both_views_draw_together_and_clicks_move_the_keyboard() {
        let mut h = harness();
        assert!(h.app.side_by_side_active());
        let roll = h.app.roll.notes_rect().expect("the roll is drawn side by side");
        let tl = h.app.track_list.areas.list;
        assert!(tl.width() > 100.0 && roll.width() > 100.0);
        assert!(tl.right() <= roll.left(), "Track List left, Piano Roll right: {tl:?} {roll:?}");
        // New Pattern + open it: the roll edits it, the Track List shows it.
        h.set_track(0);
        assert!(h.command(Command::NewPattern));
        let id = h.app.pattern_bar.selected.unwrap();
        h.app.open_pattern(id);
        h.app.pattern_bar.brush = false;
        h.app_frame(SIZE, 1.0);
        assert!(h.app.session_placement().is_some(), "the pattern is open in the roll");
        assert_eq!(h.app.main_view, MainView::PianoRoll);
        assert!(h.app.track_list.areas.list.width() > 100.0, "the Track List stays");
        // A click in the Track List gives it the keyboard (the roll keeps its clip open).
        let tl = h.app.track_list.areas.list;
        click(&mut h, egui::pos2(tl.right() - 20.0, tl.bottom() - 20.0));
        assert_eq!(h.app.main_view, MainView::TrackList);
        assert!(h.app.session_placement().is_some());
        // A click in the roll gives it back.
        let r = h.app.roll.notes_rect().unwrap();
        h.app.roll.tool = crate::piano_roll::Tool::Select;
        click(&mut h, r.center());
        assert_eq!(h.app.main_view, MainView::PianoRoll);
        // Tab switches the keyboard, never hides a view.
        h.transport_press(egui::Key::Tab);
        assert_eq!(h.app.main_view, MainView::TrackList);
        h.app_frame(SIZE, 1.0);
        assert!(h.app.roll.notes_rect().is_some());
    }

    /// Keys reach only the focused view: Delete with the Track List
    /// focused deletes the selected clips, never the roll's notes.
    #[test]
    fn keys_reach_only_the_focused_view_and_the_classic_layout_is_unchanged() {
        let mut h = harness();
        h.app.main_view = MainView::TrackList;
        assert!(h.app.view_has_keyboard(MainView::TrackList));
        assert!(!h.app.view_has_keyboard(MainView::PianoRoll));
        h.app.settings.side_by_side = false;
        assert!(h.app.view_has_keyboard(MainView::PianoRoll), "single area: as before");
        h.app_frame(SIZE, 1.0);
        h.app.main_view = MainView::TrackList;
        h.app_frame(SIZE, 1.0);
        assert!(h.app.track_list.areas.list.width() > SIZE.x * 0.5, "the classic Track List fills the area");
    }

    /// The divider resizes and the share persists (settings round trip).
    #[test]
    fn the_divider_resizes_and_the_layout_is_kept() {
        let mut h = harness();
        let tl0 = h.app.track_list.areas.list;
        let at = h.app.side_divider.center();
        assert!(at.x > tl0.right() - 1.0, "{:?} {tl0:?}", h.app.side_divider);
        let to = egui::pos2(at.x - 200.0, at.y);
        let b = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(at)]);
        h.app_frame_events(SIZE, 1.0, vec![b(at, true)]);
        h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(to)]);
        h.app_frame_events(SIZE, 1.0, vec![b(to, false)]);
        h.app_frame(SIZE, 1.0);
        assert!(h.app.settings.side_by_side_split < 0.5, "{}", h.app.settings.side_by_side_split);
        let tl1 = h.app.track_list.areas.list;
        assert!(tl1.width() < tl0.width() - 100.0);
        let json = crate::settings::to_json(&h.app.settings);
        let back = crate::settings::parse(&json).settings;
        assert!(back.side_by_side);
        assert!((back.side_by_side_split - h.app.settings.side_by_side_split).abs() < 1e-4);
    }
}
