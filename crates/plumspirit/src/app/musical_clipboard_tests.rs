use super::*;
use crate::app::commands::Command;
use crate::app::test_support::Harness;
use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord};

fn project(ppqn: u32, with_notes: bool) -> Harness {
    let mut doc = PlumDocument::new_project(format!("{ppqn} PPQN"), Bpm::DEFAULT, ppqn);
    if with_notes {
        let attrs = NoteAttrs::new(66, 111, 0, 77, NoteOffKind::NoteOff).unwrap();
        doc.track_mut(0)
            .unwrap()
            .notes
            .insert_sorted_batch(&[NoteRecord::new(80, 12, attrs), NoteRecord::new(110, 15, attrs)], false)
            .unwrap();
    }
    let mut h = Harness::new(doc);
    h.app.main_view = MainView::PianoRoll;
    if with_notes {
        h.set_notes(0);
    }
    h
}

fn drain(h: &mut Harness) {
    drain_within(h, 4);
}

fn drain_within(h: &mut Harness, seconds: u64) {
    let deadline = Instant::now() + std::time::Duration::from_secs(seconds);
    while h.app.job.is_some() {
        assert!(Instant::now() < deadline, "clipboard job did not finish");
        h.poll_background_jobs();
        std::thread::yield_now();
    }
}

#[test]
fn shortcuts_paste_once_and_cut_waits_for_publication() {
    let mut a = project(480, true);
    let mut b = project(960, false);
    // A blank track's invisible primary is intentionally read-only. Make
    // the primary a real empty Clip so the Piano Roll can accept notes.
    let id = ClipId::Primary(b.id(0));
    let op = clips::resize_clip(b.doc(), id, 0, 0, Some(3_840)).unwrap();
    b.app.apply_op(op).unwrap();
    let before_paste = b.app.open.as_ref().unwrap().history.undo_len();
    let mock = Arc::new(std::sync::Mutex::new(MockClipboard::default()));
    a.app.clipboard_backend.mock = Some(mock.clone());
    b.app.clipboard_backend.mock = Some(mock.clone());
    mock.lock().unwrap().busy = true;
    let source = a.doc().state_fingerprint();
    a.shortcut_events(vec![egui::Event::Cut]);
    drain(&mut a);
    assert_eq!(a.doc().state_fingerprint(), source);
    assert!(a.status().contains("busy"));
    mock.lock().unwrap().busy = false;
    a.shortcut_events(vec![egui::Event::Cut]);
    drain(&mut a);
    assert_eq!(a.doc().track(0).unwrap().notes.len(), 0);
    assert!(a.command(Command::Undo));
    assert_eq!(a.doc().state_fingerprint(), source);
    drop(a);

    b.app.roll.cursor_tick = 420;
    let release = egui::Event::Key {
        key: egui::Key::V,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    b.shortcut_events(vec![egui::Event::Paste(String::new()), release.clone()]);
    drain(&mut b);
    let notes: Vec<_> = b
        .doc()
        .track(0)
        .unwrap()
        .notes
        .iter()
        .map(|n| (n.start_tick, n.duration_ticks, n.attrs.off_velocity()))
        .collect();
    assert_eq!(notes, [(420, 24, 77), (480, 30, 77)], "{}", b.status());
    assert_eq!(b.app.open.as_ref().unwrap().history.undo_len(), before_paste + 1);
    assert!(b.command(Command::Undo));
    assert!(b.doc().track(0).unwrap().notes.is_empty());
    assert!(b.command(Command::Redo));
    assert_eq!(b.doc().track(0).unwrap().notes.len(), 2);

    // Ordinary clipboard text replaces the registered format.
    {
        let mut clipboard = mock.lock().unwrap();
        clipboard.sequence += 1;
        clipboard.bytes = None;
    }
    b.shortcut_events(vec![egui::Event::Paste("external text".into()), release]);
    drain(&mut b);
    assert_eq!(b.doc().track(0).unwrap().notes.len(), 2);
    assert!(b.status().contains("No musical data"));
}

#[test]
fn a_pending_paste_cannot_follow_a_changed_destination_or_clipboard() {
    let mut a = project(480, true);
    let mut b = project(960, false);
    let mock = Arc::new(std::sync::Mutex::new(MockClipboard::default()));
    a.app.clipboard_backend.mock = Some(mock.clone());
    b.app.clipboard_backend.mock = Some(mock.clone());
    a.app.request_note_copy(false);
    drain(&mut a);
    b.app.paste_music();
    b.app.roll.cursor_tick = 480;
    drain(&mut b);
    assert!(b.status().contains("destination changed"));
    assert!(b.doc().track(0).unwrap().notes.is_empty());

    let destination = Destination::get(&b.app);
    let sequence = mock.lock().unwrap().sequence;
    mock.lock().unwrap().sequence += 1;
    b.app.finish_clipboard(
        Ok(Completion::Paste { sequence, destination, prepared: Paste::Notes(PreparedEdit::Identity, None) }),
        Instant::now(),
    );
    assert!(b.status().contains("clipboard or paste destination changed"));
}

#[test]
fn clip_menu_cut_and_paste_commit_once() {
    let mut a = project(480, true);
    let mut b = project(960, false);
    let mock = Arc::new(std::sync::Mutex::new(MockClipboard::default()));
    a.app.clipboard_backend.mock = Some(mock.clone());
    b.app.clipboard_backend.mock = Some(mock);
    let id = ClipId::Primary(a.id(0));
    a.set_clips(&[id]);
    a.app.main_view = MainView::TrackList;
    assert!(a.command(Command::Cut));
    drain(&mut a);
    assert!(a.doc().clips().placement(id).is_none());
    drop(a);

    b.app.main_view = MainView::TrackList;
    b.app.roll.cursor_tick = 360;
    assert!(b.command(Command::Paste));
    drain(&mut b);
    assert_eq!(b.app.open.as_ref().unwrap().history.undo_len(), 1);
    let layout = b.doc().clips().layout();
    assert_eq!(layout.placements[0].start, 360);
    let notes = b.doc().notes_of(layout.placements[0].content).unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes.iter().next().unwrap().start_tick, 160);
    assert!(b.command(Command::Undo));
    assert!(b.doc().clips().layout().placements.is_empty());
}

#[test]
fn controller_cut_keeps_the_source_channel_and_rescales_for_the_target() {
    use plumspirit_engine::model::events::{RawEvent, RawKind};

    let mut a = project(480, true);
    let mut b = project(960, false);
    let mock = Arc::new(std::sync::Mutex::new(MockClipboard::default()));
    a.app.clipboard_backend.mock = Some(mock.clone());
    b.app.clipboard_backend.mock = Some(mock);
    for h in [&mut a, &mut b] {
        h.app.update_graph_slot(0, |slot| {
            slot.target = GraphTarget::Cc(10);
            slot.channel = 3;
        });
        h.app.graph_focus = true;
    }
    for (tick, value) in [(12, 39), (32, 80)] {
        a.app
            .doc_mut()
            .unwrap()
            .track_mut(0)
            .unwrap()
            .events
            .push(RawEvent { tick, anchor: 0, kind: RawKind::Channel { status: 0xB3, data: [10, value] } })
            .unwrap();
    }
    a.app.graphs.views[0].select_controllers([0, 1], false);
    assert!(a.command(Command::Cut));
    drain(&mut a);
    assert!(a.doc().track(0).unwrap().events.events().is_empty());
    drop(a);
    b.app.roll.cursor_tick = 120;
    b.app.update_graph_slot(0, |slot| slot.channel = 2);
    b.app.paste_music();
    drain(&mut b);
    assert!(b.status().contains("MIDI channel 4"));
    assert!(b.doc().track(0).unwrap().events.events().is_empty());

    b.app.update_graph_slot(0, |slot| slot.channel = 3);
    b.app.paste_music();
    drain(&mut b);
    let events = b.doc().track(0).unwrap().events.events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].tick, 120);
    assert_eq!(events[1].tick, 160);
    assert_eq!(events[0].kind, RawKind::Channel { status: 0xB3, data: [10, 39] });
    assert!(b.command(Command::Undo));
    assert!(b.doc().track(0).unwrap().events.events().is_empty());
}

/// What egui-winit 0.36 turns Ctrl+V into (`egui-winit/src/lib.rs`, `on_keyboard_input`): a Paste event with the
/// clipboard's text, and only when that text is not empty — otherwise nothing at all (not even a key event), so an egui
/// program never learns Ctrl+V was pressed.
fn egui_winit_ctrl_v(clipboard_text: Option<&str>) -> Option<egui::Event> {
    clipboard_text.map(|t| t.replace("\r\n", "\n")).filter(|t| !t.is_empty()).map(egui::Event::Paste)
}

/// V11-CB-01 (TJMC: "Functional Copy-Paste (Keyboard Shortcut)"): a copy publishes a text line beside the musical
/// payload, so Ctrl+V reaches PlumSpirit — in another process too — and pastes the music, not the line. Before, the
/// clipboard held only the registered format: egui-winit dropped Ctrl+V and only Edit → Paste worked.
#[test]
fn ctrl_v_reaches_another_process_after_a_copy_and_pastes_the_music() {
    let mut a = project(480, true);
    let mut b = project(960, false);
    let id = ClipId::Primary(b.id(0));
    let op = clips::resize_clip(b.doc(), id, 0, 0, Some(3_840)).unwrap();
    b.app.apply_op(op).unwrap();
    let mock = Arc::new(std::sync::Mutex::new(MockClipboard::default()));
    a.app.clipboard_backend.mock = Some(mock.clone());
    b.app.clipboard_backend.mock = Some(mock.clone());
    // The root cause: the payload alone gives egui no Ctrl+V.
    assert_eq!(egui_winit_ctrl_v(None), None);
    assert_eq!(egui_winit_ctrl_v(Some("")), None);
    a.shortcut_events(vec![egui::Event::Copy]);
    drain(&mut a);
    let text = mock.lock().unwrap().text.clone();
    assert_eq!(text.as_deref(), Some(PASTE_SHORTCUT_TEXT));
    assert_eq!(paste_shortcut_text_utf16(PASTE_SHORTCUT_TEXT).last(), Some(&0), "NUL-terminated for CF_UNICODETEXT");
    // Process B: Ctrl+V as egui-winit delivers it now.
    let paste = egui_winit_ctrl_v(text.as_deref()).expect("Ctrl+V arrives");
    b.app.roll.cursor_tick = 0;
    b.shortcut_events(vec![paste]);
    drain(&mut b);
    let notes: Vec<u64> = b.doc().track(0).unwrap().notes.iter().map(|n| n.start_tick).collect();
    assert_eq!(notes, [0, 60], "{}", b.status());
    // A copy in the same process pastes with the shortcut as well.
    a.set_notes(0);
    a.shortcut_events(vec![egui::Event::Copy]);
    drain(&mut a);
    let before = a.doc().track(0).unwrap().notes.len();
    a.app.roll.cursor_tick = 960;
    let paste = egui_winit_ctrl_v(mock.lock().unwrap().text.as_deref()).unwrap();
    a.shortcut_events(vec![paste]);
    drain(&mut a);
    assert_eq!(a.doc().track(0).unwrap().notes.len(), before + 2, "{}", a.status());
}

#[test]
fn copied_notes_are_also_offered_as_spiderweb_notes() {
    use plumspirit_engine::interop::spwnotes;
    let mut a = project(480, true);
    let mock = Arc::new(std::sync::Mutex::new(MockClipboard::default()));
    a.app.clipboard_backend.mock = Some(mock.clone());
    a.shortcut_events(vec![egui::Event::Copy]);
    drain(&mut a);
    let bytes = mock.lock().unwrap().spiderweb.clone().expect("Spiderweb Notes");
    let d = spwnotes::read(&bytes, spwnotes::Limits::default()).unwrap();
    assert_eq!(d.ppq, 480);
    let notes: Vec<_> = d.notes.iter().map(|n| (n.tick, n.len, n.key, n.vel)).collect();
    assert_eq!(notes, [(0, 12, 66, 111), (30, 15, 66, 111)]);
    assert!(mock.lock().unwrap().bytes.is_some(), "the PlumSpirit payload stays");
    // v1.4 (S45): and as Domino's own copy, one Domino track per channel.
    let raw = mock.lock().unwrap().domino.clone().expect("Domino's format");
    let d = plumspirit_engine::interop::domino_clip::read(&raw, 127, 100, 1 << 20).unwrap();
    assert_eq!(d.ppq, Some(480));
    let notes: Vec<_> = d.notes.iter().map(|n| (n.tick, n.gate, n.key, n.vel)).collect();
    assert_eq!(notes, [(0, 12, 66, 111), (30, 15, 66, 111)]);
}

/// v1.4 parity S43: a Spiderweb share code on the clipboard (copied shapes, as text) pastes as the notes those shapes
/// make, at the paste position, in one Undo step; a text without one still says there is no music.
#[test]
fn a_spiderweb_share_code_pastes_as_notes() {
    use plumspirit_engine::json;
    use plumspirit_engine::spiderweb;
    let mut b = project(480, true);
    let had = b.doc().track(0).unwrap().notes.len();
    let mock = Arc::new(std::sync::Mutex::new(MockClipboard::default()));
    b.app.clipboard_backend.mock = Some(mock);
    let sh = json::parse(r#"{"kind":"line","pts":[[0,60],[1,64]],"gate":0.25}"#).unwrap();
    let code = spiderweb::share::shapes_line(&[spiderweb::clean_shape(&sh).unwrap()]);
    let undo = b.app.open.as_ref().unwrap().history.undo_len();
    b.shortcut_events(vec![egui::Event::Paste(code)]);
    drain(&mut b);
    let n = b.doc().track(0).unwrap().notes.len();
    assert!(n >= had + 2, "{n} notes; {}", b.status());
    let keys: std::collections::BTreeSet<u8> =
        b.doc().track(0).unwrap().notes.iter().map(|v| v.attrs.pitch()).collect();
    assert!(keys.contains(&60) && keys.contains(&64), "{keys:?}");
    assert_eq!(b.app.open.as_ref().unwrap().history.undo_len(), undo + 1);
    assert!(b.command(Command::Undo));
    assert_eq!(b.doc().track(0).unwrap().notes.len(), had);
}

/// `n` selected notes on 128 keys over the whole keyboard's worth of ticks.
fn many_notes(n: usize) -> Harness {
    let mut doc = PlumDocument::new_project("Many".into(), Bpm::DEFAULT, 480);
    let records: Vec<_> = (0..n as u64)
        .map(|i| {
            let (key, vel) = ((i % 128) as u8, (i % 127) as u8 + 1);
            let attrs = NoteAttrs::new(key, vel, (i % 16) as u8, 64, NoteOffKind::NoteOff);
            NoteRecord::new(i / 128 * 3, 5 + i % 7, attrs.unwrap())
        })
        .collect();
    let notes = &mut doc.track_mut(0).unwrap().notes;
    notes.insert_sorted_batch(&records, false).unwrap();
    let mut h = Harness::new(doc);
    h.set_notes(0);
    h
}

fn pasted_equals_source(n: usize, seconds: u64) {
    let (mut a, mut b) = (many_notes(n), project(480, false));
    let id = ClipId::Primary(b.id(0));
    let op = clips::resize_clip(b.doc(), id, 0, 0, Some(3_840)).unwrap();
    b.app.apply_op(op).unwrap();
    let mock = Arc::new(std::sync::Mutex::new(MockClipboard::default()));
    a.app.clipboard_backend.mock = Some(mock.clone());
    b.app.clipboard_backend.mock = Some(mock.clone());
    let same = |a: &Harness, b: &Harness| {
        let (a, b) = (a.doc().track(0).unwrap(), b.doc().track(0).unwrap());
        assert_eq!((a.notes.len(), b.notes.len()), (n, n));
        let key = |v: plumspirit_engine::model::NoteView| (v.start_tick, v.duration_ticks, v.attrs.raw(), v.sub);
        assert!(a.notes.iter().map(key).eq(b.notes.iter().map(key)));
    };

    a.app.request_note_copy(false);
    drain_within(&mut a, seconds);
    b.app.paste_music();
    drain_within(&mut b, seconds);
    same(&a, &b);
    assert!(b.command(Command::Undo));
    assert!(b.doc().track(0).unwrap().notes.is_empty());
    assert!(b.command(Command::Redo));
    same(&a, &b);

    // Cut takes the notes away only with the copy published; undo returns them.
    let source = a.doc().state_fingerprint();
    mock.lock().unwrap().busy = true;
    a.app.request_note_copy(true);
    drain_within(&mut a, seconds);
    assert_eq!(a.doc().state_fingerprint(), source, "{}", a.status());
    mock.lock().unwrap().busy = false;
    a.app.request_note_copy(true);
    drain_within(&mut a, seconds);
    assert!(a.doc().track(0).unwrap().notes.is_empty(), "{}", a.status());
    assert!(a.command(Command::Undo));
    assert_eq!(a.doc().state_fingerprint(), source);
}

/// v1.5: more notes than v1.4.2 could hold in the clipboard.
#[test]
fn more_than_four_million_notes_are_copied_cut_and_pasted_between_windows() {
    pasted_equals_source(4_000_001, 120);
}

/// Needs about 6 GB.
#[test]
#[ignore = "twenty million notes"]
fn more_than_twenty_million_notes_are_copied_cut_and_pasted_between_windows() {
    pasted_equals_source(20_000_001, 1_200);
}

/// v1.5: the clipboard limits are independent, refuse the whole copy or paste with their names, and change nothing.
#[test]
fn an_enabled_clipboard_limit_refuses_whole_copies_and_pastes() {
    use crate::settings::{OptionalLimit, UserLimit};
    let (mut a, mut b) = (many_notes(200_000), project(480, false));
    let id = ClipId::Primary(b.id(0));
    let op = clips::resize_clip(b.doc(), id, 0, 0, Some(3_840)).unwrap();
    b.app.apply_op(op).unwrap();
    let mock = Arc::new(std::sync::Mutex::new(MockClipboard::default()));
    a.app.clipboard_backend.mock = Some(mock.clone());
    b.app.clipboard_backend.mock = Some(mock.clone());
    a.app.request_note_copy(false);
    drain(&mut a);
    let copied = mock.lock().unwrap().bytes.clone();
    assert!(copied.is_some());
    let source = a.doc().state_fingerprint();
    let empty = b.doc().state_fingerprint();
    let steps = b.app.open.as_ref().unwrap().history.undo_len();
    for (limit, value) in
        [(UserLimit::ClipboardNotes, 199_999), (UserLimit::ClipboardSize, 1), (UserLimit::ClipboardDuration, 4)]
    {
        let on = OptionalLimit { enabled: true, value };
        *limit.of_mut(&mut a.app.settings) = on;
        a.app.request_note_copy(true);
        drain(&mut a);
        assert!(a.status().contains("Settings"), "{}", a.status());
        assert_eq!(a.doc().state_fingerprint(), source);
        assert_eq!(mock.lock().unwrap().bytes, copied);
        *limit.of_mut(&mut b.app.settings) = on;
        b.app.paste_music();
        drain(&mut b);
        assert!(b.status().contains("Settings"), "{}", b.status());
        assert_eq!(b.doc().state_fingerprint(), empty);
        assert_eq!(b.app.open.as_ref().unwrap().history.undo_len(), steps);
        // Switched off, the same number changes nothing.
        let off = OptionalLimit { enabled: false, value };
        *limit.of_mut(&mut a.app.settings) = off;
        *limit.of_mut(&mut b.app.settings) = off;
    }
    a.app.request_note_copy(true);
    drain(&mut a);
    assert!(a.doc().track(0).unwrap().notes.is_empty());
}
