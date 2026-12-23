//! v1.5: edits large enough for a worker, and the optional limits, through the same calls as the windows.

use crate::app::commands::Command;
use crate::app::test_support::Harness;
use crate::settings::{OptionalLimit, UserLimit};
use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};
use plumspirit_engine::transform::ParamValue;
use std::time::{Duration, Instant};

/// Enough notes for every worker path.
const MANY: usize = 450_000;

fn project(n: usize) -> Harness {
    let mut doc = PlumDocument::new_project("Large".into(), Bpm::DEFAULT, 480);
    let records: Vec<_> = (0..n as u64)
        .map(|i| {
            let (key, vel) = ((i % 100) as u8 + 10, (i % 127) as u8 + 1);
            let attrs = NoteAttrs::new(key, vel, (i % 16) as u8, 64, NoteOffKind::NoteOff);
            NoteRecord::new(i / 100 * 30, 20 + i % 7, attrs.unwrap())
        })
        .collect();
    let notes = &mut doc.track_mut(0).unwrap().notes;
    notes.insert_sorted_batch(&records, false).unwrap();
    let mut h = Harness::new(doc);
    h.set_notes(0);
    h
}

fn drain(h: &mut Harness) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while h.app.job.is_some() {
        assert!(Instant::now() < deadline, "the job did not finish");
        h.poll_background_jobs();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Opens Transpose (+5) and presses Apply once its preview is there.
fn transpose(h: &mut Harness) {
    h.app.open_tool("transpose");
    let s = h.app.tool.as_mut().expect("the tool window opens");
    s.values.set("semis", ParamValue::Int(5));
    let ctx = h.ctx.clone();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        h.app.apply_tool(&ctx);
        let waits = h.app.tool.as_ref().is_some_and(|s| s.error.is_none());
        if h.app.job.is_some() || !waits {
            return;
        }
        assert!(Instant::now() < deadline, "the preview did not finish");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn steps(h: &Harness) -> usize {
    h.app.open.as_ref().unwrap().history.undo_len()
}

#[test]
fn a_large_tool_is_one_step_and_undo_and_redo_are_exact() {
    let mut h = project(MANY);
    let before = h.doc().state_fingerprint();
    transpose(&mut h);
    drain(&mut h);
    assert_ne!(h.doc().state_fingerprint(), before, "{}", h.status());
    let first = h.doc().track(0).unwrap().notes.iter().next().unwrap();
    assert_eq!(first.attrs.pitch(), 15);
    assert_eq!((h.doc().track(0).unwrap().notes.len(), steps(&h)), (MANY, 1));
    assert!(h.app.tool.is_none(), "the window closes after Apply");
    let after = h.doc().state_fingerprint();
    assert!(h.command(Command::Undo));
    assert_eq!(h.doc().state_fingerprint(), before);
    assert!(h.command(Command::Redo));
    assert_eq!(h.doc().state_fingerprint(), after);
}

/// Cancel while the edit is applied: the project, its selection and
/// the history stay as they were, and the next edit works.
#[test]
fn a_cancelled_large_edit_changes_nothing() {
    let mut h = project(MANY);
    let before = h.doc().state_fingerprint();
    transpose(&mut h);
    h.app.job.as_ref().expect("a worker applies it").cancel();
    drain(&mut h);
    assert_eq!(h.doc().state_fingerprint(), before, "{}", h.status());
    assert_eq!((h.app.selected_count(), steps(&h)), (MANY, 0));
    assert!(h.status().contains("canceled"), "{}", h.status());
    assert!(h.app.tool.is_some(), "the settings stay for another try");
    transpose(&mut h);
    drain(&mut h);
    assert_ne!(h.doc().state_fingerprint(), before);
}

/// The two operation limits are independent. One refuses the whole operation
/// with its place in Settings; switched off it does nothing.
#[test]
fn operation_limits_refuse_whole_tools_only_while_they_are_on() {
    let mut h = project(2_000);
    let before = h.doc().state_fingerprint();
    for limit in [UserLimit::SourceNotes, UserLimit::OutputNotes] {
        let value = 1_999;
        let enabled = true;
        *limit.of_mut(&mut h.app.settings) = OptionalLimit { enabled, value };
        transpose(&mut h);
        drain(&mut h);
        assert_eq!(h.doc().state_fingerprint(), before, "{limit:?}");
        let session = h.app.tool.as_ref().expect("the window stays open");
        let said = format!("{:?} {}", session.error, h.status());
        assert!(said.contains("1,999") && said.contains("Settings"), "{said}");
        h.app.tool = None;
        let enabled = false;
        *limit.of_mut(&mut h.app.settings) = OptionalLimit { enabled, value };
    }
    transpose(&mut h);
    drain(&mut h);
    assert_ne!(h.doc().state_fingerprint(), before);
    assert_eq!(steps(&h), 1);
}
