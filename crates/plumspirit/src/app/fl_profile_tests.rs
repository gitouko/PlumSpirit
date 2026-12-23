//! v1.1.2 V112-FL-KEY-01 / V112-FL-ERASE-01 — the FL-Compatible keyboard and mouse profile against the PlumSpirit
//! profile (contract §010, §011, §019: profile × focus × target), through the real shortcut dispatcher and real roll
//! frames.

use super::commands::Command;
use super::keybinds::{self, FL_ROWS, KEYBINDS, Keybind, base_for, copy_command, displaced, fl_profile};
use super::test_support::Harness;
use super::track_list::MainView;
use crate::piano_roll::Tool;
use egui::{Key, Modifiers};
use plumspirit_engine::editor::patterns;
use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};

const SIZE: egui::Vec2 = egui::vec2(1400.0, 860.0);

fn chord(k: &Keybind) -> (bool, bool, bool, Key) {
    (k.mods.command || k.mods.ctrl, k.mods.shift, k.mods.alt, k.key)
}

fn harness() -> Harness {
    let d = PlumDocument::new_project("fl".into(), Bpm::DEFAULT, 960);
    let mut h = Harness::new(d);
    h.app_frame(SIZE, 1.0);
    h
}

fn set_fl(h: &mut Harness, on: bool) {
    h.app.set_fl_profile(on);
    assert_eq!(fl_profile(), on);
}

#[test]
fn each_profile_binds_one_command_per_chord_and_fl_rows_are_real_commands() {
    for fl in [false, true] {
        let t = base_for(fl);
        for (i, a) in t.iter().enumerate() {
            for b in &t[i + 1..] {
                assert!(
                    chord(a) != chord(b) || a.command == b.command,
                    "profile fl={fl}: {:?} and {:?} share {:?}",
                    a.command,
                    b.command,
                    chord(a)
                );
            }
        }
    }
    // FL rows: each is a command with a label that is not a placeholder.
    for r in FL_ROWS {
        assert!(!r.command.label().is_empty());
    }
    // Known conflicts move to the menus only in the FL profile.
    let moved: Vec<Command> = displaced().iter().map(|k| k.command).collect();
    assert!(moved.contains(&Command::RepeatLastTool), "F5");
    assert!(moved.contains(&Command::ToggleOnionOutlines), "F7");
    assert!(moved.contains(&Command::OpenTool("note_props")), "F2");
    assert_eq!(moved.len(), 3, "{moved:?}");
    // Everything else of the default table stays.
    let fl = base_for(true);
    for k in KEYBINDS {
        assert!(
            moved.contains(&k.command) || fl.iter().any(|f| chord(f) == chord(k) && f.command == k.command),
            "{:?} kept",
            k.command
        );
    }
    // Ctrl+Shift+C arrives as Copy: Clone Pattern only in the FL profile.
    assert_eq!(copy_command(Modifiers::COMMAND | Modifiers::SHIFT, true), Command::ClonePattern);
    assert_eq!(copy_command(Modifiers::COMMAND | Modifiers::SHIFT, false), Command::Copy);
    assert_eq!(copy_command(Modifiers::COMMAND, true), Command::Copy);
}

#[test]
fn the_default_profile_is_unchanged_and_fl_keys_do_nothing_there() {
    let mut h = harness();
    set_fl(&mut h, false);
    h.app.main_view = MainView::PianoRoll;
    h.app.roll.tool = Tool::Select;
    h.press(Key::P);
    h.press(Key::D);
    assert_eq!(h.app.roll.tool, Tool::Select, "P / D are not shortcuts here");
    h.press(Key::Num2);
    assert_eq!(h.app.roll.tool, Tool::Draw, "2 is still Draw");
    h.app.main_view = MainView::TrackList;
    h.press(Key::F4);
    assert!(patterns::library(h.doc()).patterns.is_empty(), "F4 is not New Pattern here");
    assert_eq!(keybinds::shortcuts_of(Command::RepeatLastTool), vec!["F5"]);
    assert_eq!(keybinds::shortcuts_of(Command::OpenTool("note_props")), vec!["F2"]);
}

#[test]
fn fl_keys_run_their_commands_through_the_dispatcher() {
    let mut h = harness();
    set_fl(&mut h, true);
    h.app.main_view = MainView::TrackList;
    // F4: New Pattern (one undo step, chosen, Paint on).
    h.press(Key::F4);
    assert_eq!(patterns::library(h.doc()).patterns.len(), 1, "{}", h.status());
    let first = h.app.pattern_bar.selected.unwrap();
    // F7 / F5: the views.
    h.press(Key::F7);
    assert_eq!(h.app.main_view, MainView::PianoRoll);
    h.press(Key::F5);
    assert_eq!(h.app.main_view, MainView::TrackList);
    // P / E / D: the Piano Roll's tools (inert in the Track List, like
    // 1 / 2 / 3); 1 / 2 / 3 still work.
    h.press(Key::F7);
    h.press(Key::P);
    assert_eq!(h.app.roll.tool, Tool::Draw);
    h.press(Key::E);
    assert_eq!(h.app.roll.tool, Tool::Select);
    h.press(Key::D);
    assert_eq!(h.app.roll.tool, Tool::Erase);
    h.press(Key::Num1);
    assert_eq!(h.app.roll.tool, Tool::Select);
    h.press(Key::F5);
    // B: Paint on / off.
    let brush = h.app.pattern_bar.brush;
    h.press(Key::B);
    assert_ne!(h.app.pattern_bar.brush, brush);
    // Ctrl+Shift+C (a Copy event with Shift): Clone Pattern.
    h.shortcut_events(vec![egui::Event::ModifiersChanged(Modifiers::COMMAND | Modifiers::SHIFT), egui::Event::Copy]);
    assert_eq!(patterns::library(h.doc()).patterns.len(), 2, "{}", h.status());
    // + / −: next / previous pattern.
    h.app.pattern_bar.selected = Some(first);
    h.press(Key::Plus);
    assert_ne!(h.app.pattern_bar.selected, Some(first));
    h.press(Key::Minus);
    assert_eq!(h.app.pattern_bar.selected, Some(first));
    // F2: the name field of the chosen pattern.
    h.press(Key::F2);
    assert!(matches!(h.app.pattern_bar.rename, Some((id, _)) if id == first));
    // The displaced commands are menu-only (no key) in this profile.
    assert!(keybinds::shortcuts_of(Command::RepeatLastTool).is_empty());
    // Switching back restores the PlumSpirit table.
    set_fl(&mut h, false);
    assert_eq!(keybinds::shortcuts_of(Command::RepeatLastTool), vec!["F5"]);
    assert!(keybinds::shortcuts_of(Command::NewPattern).is_empty());
}

#[test]
fn letters_never_fire_while_a_text_field_has_the_keyboard() {
    // The pattern rename field (F2) has the keyboard: D is text there.
    let mut h = harness();
    set_fl(&mut h, true);
    h.app.main_view = MainView::TrackList;
    h.press(Key::F4);
    h.app.roll.tool = Tool::Select;
    h.press(Key::F2);
    assert!(h.app.pattern_bar.rename.is_some());
    h.app_frame(SIZE, 1.0);
    h.app_frame(SIZE, 1.0);
    assert!(h.ctx.egui_wants_keyboard_input(), "the name field has the keyboard");
    h.app_frame_events(
        SIZE,
        1.0,
        vec![
            egui::Event::Key {
                key: Key::D,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            },
            egui::Event::Text("d".into()),
        ],
    );
    assert_eq!(h.app.roll.tool, Tool::Select, "typing D in a field is text");
    let (_, text) = h.app.pattern_bar.rename.clone().expect("still renaming");
    assert!(text.ends_with('d'), "{text}");
}

/// A pattern with three notes on one row (60), touching, opened in the roll.
fn roll_with_notes(fl: bool) -> Harness {
    let mut h = harness();
    set_fl(&mut h, fl);
    h.set_track(0);
    assert!(h.command(Command::NewPattern));
    let id = h.app.pattern_bar.selected.unwrap();
    h.app.open_pattern(id);
    h.app.pattern_bar.brush = false;
    h.app.main_view = MainView::PianoRoll;
    h.app.roll.tool = Tool::Select;
    let ctx = h.ctx.clone();
    for (i, key) in [(0u64, 60u8), (1, 60), (2, 60)] {
        h.app.apply_roll_actions(
            vec![crate::piano_roll::RollAction::InsertNote(NoteRecord::new(
                i * 480,
                480,
                NoteAttrs::new(key, 100, 0, 0, NoteOffKind::NoteOff).unwrap(),
            ))],
            &ctx,
        );
    }
    h.app_frame(SIZE, 1.0);
    h
}

fn notes(h: &Harness) -> Vec<u64> {
    let mut v: Vec<u64> = h
        .doc()
        .clips()
        .contents()
        .iter()
        .flat_map(|c| c.notes.iter().map(|n| n.start_tick).collect::<Vec<_>>())
        .collect();
    v.sort_unstable();
    v
}

fn right(pos: egui::Pos2, pressed: bool, modifiers: Modifiers) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers }
}

#[test]
fn fl_right_click_erases_one_note_and_right_drag_erases_the_touched_notes_in_one_step() {
    let mut h = roll_with_notes(true);
    assert_eq!(notes(&h), vec![0, 480, 960]);
    let a = h.app.roll.screen_pos(240, 60).expect("drawn");
    h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(a)]);
    h.app_frame_events(SIZE, 1.0, vec![right(a, true, Modifiers::NONE)]);
    h.app_frame_events(SIZE, 1.0, vec![right(a, false, Modifiers::NONE)]);
    h.app_frame(SIZE, 1.0);
    assert_eq!(notes(&h), vec![480, 960], "only the clicked note");
    assert!(!egui::Popup::is_any_open(&h.ctx), "no menu");
    // A right-drag across the other two: one undo step for the stroke.
    let undo_before = h.app.open.as_ref().unwrap().history.undo_len();
    let b = h.app.roll.screen_pos(700, 60).unwrap();
    let c = h.app.roll.screen_pos(1200, 60).unwrap();
    h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(b)]);
    h.app_frame_events(SIZE, 1.0, vec![right(b, true, Modifiers::NONE)]);
    h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(c)]);
    assert_eq!(notes(&h).len(), 2, "erased on release, not per sample");
    h.app_frame_events(SIZE, 1.0, vec![right(c, false, Modifiers::NONE)]);
    h.app_frame(SIZE, 1.0);
    assert!(notes(&h).is_empty());
    assert_eq!(h.app.open.as_ref().unwrap().history.undo_len(), undo_before + 1);
    // Undo restores both exactly.
    assert!(h.command(Command::Undo));
    assert_eq!(notes(&h), vec![480, 960]);
}

#[test]
fn ctrl_right_click_keeps_the_note_menu_and_the_default_profile_never_erases() {
    // FL: Ctrl+right-click selects the note and opens its menu.
    let mut h = roll_with_notes(true);
    let a = h.app.roll.screen_pos(240, 60).unwrap();
    h.modifiers = Modifiers::COMMAND;
    h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(a)]);
    h.app_frame_events(SIZE, 1.0, vec![right(a, true, Modifiers::COMMAND)]);
    h.app_frame_events(SIZE, 1.0, vec![right(a, false, Modifiers::COMMAND)]);
    h.modifiers = Modifiers::NONE;
    h.app_frame(SIZE, 1.0);
    assert_eq!(notes(&h).len(), 3, "nothing erased");
    assert!(egui::Popup::is_any_open(&h.ctx), "the note menu is open");
    // Default profile: a right-click opens the menu and erases nothing.
    let mut h = roll_with_notes(false);
    let a = h.app.roll.screen_pos(240, 60).unwrap();
    h.app_frame_events(SIZE, 1.0, vec![egui::Event::PointerMoved(a)]);
    h.app_frame_events(SIZE, 1.0, vec![right(a, true, Modifiers::NONE)]);
    h.app_frame_events(SIZE, 1.0, vec![right(a, false, Modifiers::NONE)]);
    h.app_frame(SIZE, 1.0);
    assert_eq!(notes(&h).len(), 3);
    assert!(egui::Popup::is_any_open(&h.ctx), "the note menu is open");
}
