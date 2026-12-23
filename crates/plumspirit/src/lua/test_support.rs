//! What several of the script tests share.

use super::{Capability, Host, Limits, World, bridge::NativeBudget};
use plumspirit_engine::history::{History, HistoryLimits};
use plumspirit_engine::model::{Bpm, PlumDocument, project::KeyRange};
use std::sync::Arc;

/// The `n`-th Lua example (from 1) after `heading` in the scripting guide.
pub(crate) fn doc_example(heading: &str, n: usize) -> &'static str {
    let section = include_str!("../../../../docs/LUA_API.md").split(heading).nth(1).unwrap();
    section.split("```lua\n").nth(n).unwrap().split("```").next().unwrap()
}

/// Gives the script `limit_vm()` (only `spare` more bytes for the interpreter) and `restore_vm()`.
pub(crate) fn vm_limit_switches(h: &Host, spare: usize) {
    let limit = h.lua.create_function(move |lua, ()| {
        lua.gc_stop();
        lua.set_memory_limit(lua.used_memory() + spare)?;
        Ok(())
    });
    let restore = h.lua.create_function(|lua, ()| {
        lua.set_memory_limit(8 * 1024 * 1024)?;
        lua.gc_restart();
        Ok(())
    });
    h.lua.globals().set("limit_vm", limit.unwrap()).unwrap();
    h.lua.globals().set("restore_vm", restore.unwrap()).unwrap();
}

/// The guide's example after `heading`, in both key modes: Preview and Apply agree on a number of notes that `expected`
/// accepts, and the result is one step that Undo takes back and Redo brings back.
pub(crate) fn published_example(heading: &str, name: &str, expected: impl Fn(usize) -> bool) {
    let source = doc_example(heading, 1);
    for keys in [KeyRange::Standard, KeyRange::Extended256] {
        let mut d = PlumDocument::new_project(format!("{name} example"), Bpm::DEFAULT, 960);
        d.project_mut().keys = keys;
        let mut doc = Arc::new(d);
        let mut history = History::new(HistoryLimits::default());
        history.reset(false);
        history.observe_ids(&doc);
        let limits = Limits { memory: 8 * 1024 * 1024, ..Default::default() };
        let h = Host::new(limits, [Capability::ReadProject, Capability::EditNotes]).unwrap();
        h.lua.set_app_data(NativeBudget::isolated(8 * 1024 * 1024));
        let bind = |h: &Host, doc: &Arc<PlumDocument>, history: &History| {
            h.set_world(Some(World::new(Arc::clone(doc), history.incarnations().snapshot())))
        };
        bind(&h, &doc, &history);
        h.run(&format!("{name}-preview.lua"), source).unwrap();
        let preview = h.take_commits().unwrap();
        let count = preview.result().note_count();
        assert!(expected(count), "{count} notes");
        let fingerprint = preview.result().export_fingerprint();
        assert_eq!(doc.note_count(), 0);
        drop(preview);
        bind(&h, &doc, &history);
        h.run(&format!("{name}-apply.lua"), source).unwrap();
        let mut commits = h.take_commits().unwrap();
        assert_eq!(commits.result().export_fingerprint(), fingerprint);
        assert_eq!(commits.steps[0].operations, 1);
        h.set_world(None);
        commits.apply(&mut history, &mut doc).unwrap();
        drop(commits);
        assert_eq!(doc.note_count(), count);
        history.undo(Arc::get_mut(&mut doc).unwrap()).unwrap().unwrap();
        assert_eq!(doc.note_count(), 0);
        assert!(!history.can_undo());
        history.redo(Arc::get_mut(&mut doc).unwrap()).unwrap().unwrap();
        assert_eq!(doc.export_fingerprint(), fingerprint);
        assert_eq!(h.lua.app_data_ref::<NativeBudget>().unwrap().used(), 0);
    }
}
