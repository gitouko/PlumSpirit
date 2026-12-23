//! v1.3 (owner DOCX O-3, contract §038, D13-003): the Piano Roll tool "Patterns — Generator / Manipulator"
//! (`pattern_tool`) is retired. It is gone from the active registry and the tool definitions, an old preset that names
//! it is refused with its notice (never another tool run instead), and no lookup path can reach it. Playlist Patterns
//! are a different feature and are covered by `v11_patterns`, `v112_patterns` and `v112_patronize`.
//!
//! The fixture `tests/fixtures/presets/v12_pattern_tool_presets.txt` was written by the v1.2 engine itself (`2f611f2`,
//! `preset::to_text`) before the tool was removed: its defaults, and its defaults with all 21 functions on.

use plumspirit_engine::transform::definition;
use plumspirit_engine::transform::preset;
use plumspirit_engine::transform::{REMOVED_TOOLS, command_tool, registry, removed_tool, tool};

const ID: &str = "pattern_tool";

fn v12_presets() -> Vec<(String, String)> {
    let path = format!("{}/tests/fixtures/presets/v12_pattern_tool_presets.txt", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.split_inclusive('\n') {
        if let Some(head) = line.strip_prefix("%%% ") {
            out.push((head.trim_end().to_owned(), String::new()));
        } else {
            out.last_mut().expect("text before a header").1.push_str(line);
        }
    }
    out
}

#[test]
fn the_patterns_tool_is_no_longer_an_active_tool() {
    assert!(tool(ID).is_none(), "pattern_tool is still registered");
    assert!(command_tool(ID).is_none());
    assert!(definition::find(ID).is_none(), "pattern_tool still has a definition");
    // Not under another id or its visible name either.
    for t in registry() {
        let name = (t.spec)().name;
        assert!(!name.contains("Patterns — Generator"), "{}: {name}", t.id);
    }
}

#[test]
fn the_patterns_tool_keeps_a_removal_notice() {
    let notice = removed_tool(ID).expect("pattern_tool is a removed tool");
    assert!(notice.contains("Patterns — Generator / Manipulator"), "{notice}");
    assert!(notice.contains("removed in PlumSpirit 1.3"), "{notice}");
    assert!(notice.contains("no other tool is run instead"), "{notice}");
    assert!(notice.contains("Playlist Patterns are not affected"), "{notice}");
    assert_eq!(REMOVED_TOOLS.iter().filter(|(t, _)| *t == ID).count(), 1);
}

#[test]
fn presets_saved_by_v12_are_refused_with_the_notice_in_any_tool_window() {
    let presets = v12_presets();
    assert_eq!(presets.len(), 2, "fixture holds the v1.2 defaults and all-functions-on presets");
    let notice = removed_tool(ID).unwrap();
    // Opened as itself (no specs exist any more) and opened in another
    // tool's window: both refuse with the same sentence, nothing is applied.
    let transpose = (tool("transpose").unwrap().spec)().params;
    for (head, text) in &presets {
        assert!(text.contains("\ntool=pattern_tool\n"), "{head}");
        assert_eq!(preset::parse(text, ID, &[]).unwrap_err(), notice, "{head}");
        assert_eq!(preset::parse(text, "transpose", &transpose).unwrap_err(), notice, "{head}");
    }
}

#[test]
fn every_other_v12_tool_is_still_registered() {
    // Only the one tool leaves: the v1.2 additions around it stay.
    for id in [
        "scramble", "math_experimental", "advanced_move", "capture_slices", "tumours_v2", "slice", "gen.math",
        "gen.text", "gen.funnel", "gen.box3d",
    ] {
        assert!(tool(id).is_some(), "{id} must stay");
        assert!(definition::find(id).is_some(), "{id} must keep its definition");
    }
}
