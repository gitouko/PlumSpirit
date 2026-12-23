//! v1.1 (V11-UI-05, DOCX p.12): Search Commands and Tools — one searchable list of everything a menu, a shortcut, a
//! Note Tool or an offered built-in plugin can do. Typing filters by every word (case-insensitive, in the label, the
//! menu group or the tool family); Enter or a click runs the highlighted entry exactly as its menu item would, so a
//! command that is not available now stays disabled here too.

use super::commands::Command;
use crate::ui::theme::{Palette, size, space};
use egui::{Key, RichText};

/// One searchable entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub command: Command,
    pub label: String,
    /// Where it lives: the keybind group, "Note Tools · <family>", "Plugins", "Menu".
    pub place: String,
    /// V11-UI-04: a Lua plugin's command (plugin id, command id); `command` is then only its window (unused).
    pub lua: Option<(String, String)>,
}

/// What the search runs: a command, or a Lua plugin's command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Command(Command),
    Lua(String, String),
}

/// V11-UI-04: the Lua plugins' menu commands as entries ("Lua Plugins ·
/// <plugin>"), so the compact Plugins menu loses nothing to search.
pub fn lua_entries(menu: &[crate::app::LuaMenuPlugin]) -> Vec<Entry> {
    let mut out = Vec::new();
    for (plugin, name, commands) in menu {
        for (id, label, _) in commands {
            out.push(Entry {
                command: Command::ShowLuaPlugins,
                label: label.trim_end_matches('…').to_owned(),
                place: format!("Lua Plugins · {name}"),
                lua: Some((plugin.clone(), id.clone())),
            });
        }
    }
    out
}

/// Every command the search offers, each once, sorted by label.
pub fn entries() -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut push = |command: Command, place: &str| {
        if out.iter().any(|e| e.command == command) {
            return;
        }
        if let Command::OpenPlugin(id) = command
            && plumspirit_engine::plugins::is_retired(id)
        {
            return;
        }
        let label = command.label().trim_end_matches('…').to_owned();
        if label.is_empty() {
            return;
        }
        out.push(Entry { command, label, place: place.to_owned(), lua: None });
    };
    // Note Tools first, so a tool that also has a shortcut is listed where it
    // lives (its family), not under the shortcut's group.
    for (id, def) in super::tools::menu_tools() {
        let modes = if id == super::tools::PAINT_V3 { " · Recolor · Liquify Colors" } else { "" };
        push(Command::OpenTool(id), &format!("Note Tools · {}{modes}", super::tools::menu_family(id, def).label()));
    }
    for k in super::keybinds::KEYBINDS {
        push(k.command, k.group);
    }
    for p in plumspirit_engine::plugins::active_plugins() {
        push(Command::for_plugin(p.id), "Plugins");
    }
    for &c in super::help::MENU_ONLY {
        push(c, "Menu");
    }
    out.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then_with(|| a.place.cmp(&b.place)));
    out
}

/// The rank of `e` for `query` (lower is better), or `None` when some word of the query is in neither the label nor the
/// place. An empty query matches everything in label order.
pub fn rank(e: &Entry, query: &str) -> Option<u32> {
    let label = e.label.to_lowercase();
    let place = e.place.to_lowercase();
    let mut score = 0u32;
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    for w in &words {
        if label.starts_with(w.as_str()) {
        } else if label.split(|c: char| !c.is_alphanumeric()).any(|p| p.starts_with(w.as_str())) {
            score += 1;
        } else if label.contains(w.as_str()) {
            score += 2;
        } else if place.contains(w.as_str()) {
            score += 4;
        } else {
            return None;
        }
    }
    Some(score)
}

/// The matches for `query`, best first (ties keep label order).
pub fn search<'a>(all: &'a [Entry], query: &str) -> Vec<&'a Entry> {
    let mut hits: Vec<(u32, usize, &Entry)> =
        all.iter().enumerate().filter_map(|(i, e)| rank(e, query).map(|r| (r, i, e))).collect();
    hits.sort_by_key(|(r, i, _)| (*r, *i));
    hits.into_iter().map(|(_, _, e)| e).collect()
}

/// The window's state (closed by default).
#[derive(Default)]
pub struct CommandSearch {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    focus: bool,
    cache: Vec<Entry>,
}

impl CommandSearch {
    #[cfg(test)]
    pub fn open(&mut self) {
        self.open_with(Vec::new());
    }

    /// Opens with `extra` entries too (the Lua plugins' commands, which change while the program runs).
    pub fn open_with(&mut self, extra: Vec<Entry>) {
        self.open = true;
        self.query.clear();
        self.selected = 0;
        self.focus = true;
        let mut all = entries();
        all.extend(extra);
        all.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then_with(|| a.place.cmp(&b.place)));
        self.cache = all;
    }
}

/// Draws the search window; returns the command to run.
pub fn search_window(
    ctx: &egui::Context, s: &mut CommandSearch, pal: &Palette, enabled: &dyn Fn(Command) -> bool,
) -> Option<Pick> {
    if !s.open {
        return None;
    }
    if s.cache.is_empty() {
        s.cache = entries();
    }
    let mut run = None;
    let mut open = true;
    let (up, down, enter, escape) = ctx.input(|i| {
        (
            i.key_pressed(Key::ArrowUp),
            i.key_pressed(Key::ArrowDown),
            i.key_pressed(Key::Enter),
            i.key_pressed(Key::Escape),
        )
    });
    egui::Window::new("Search Commands and Tools")
        .id(egui::Id::new("plumspirit-command-search"))
        .collapsible(false)
        .resizable(true)
        .default_width(460.0)
        .default_height(420.0)
        .open(&mut open)
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 80.0))
        .show(ctx, |ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut s.query)
                    .hint_text("Type to search every menu command, Note Tool and plugin")
                    .desired_width(f32::INFINITY),
            );
            if s.focus {
                field.request_focus();
                s.focus = false;
            }
            if field.changed() {
                s.selected = 0;
            }
            let hits = search(&s.cache, &s.query);
            if hits.is_empty() {
                s.selected = 0;
            } else {
                if down {
                    s.selected = (s.selected + 1).min(hits.len() - 1);
                }
                if up {
                    s.selected = s.selected.saturating_sub(1);
                }
                s.selected = s.selected.min(hits.len() - 1);
            }
            ui.add_space(space::MICRO);
            ui.label(
                RichText::new(format!(
                    "{} of {} — ↑ ↓ to choose, Enter to run, Esc to close",
                    hits.len(),
                    s.cache.len()
                ))
                .size(size::SMALL)
                .color(pal.text_weak),
            );
            ui.separator();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (i, e) in hits.iter().enumerate() {
                    let on = enabled(e.command);
                    let shortcut = e.command.shortcut();
                    let mut text = RichText::new(&e.label);
                    if !on {
                        text = text.color(pal.text_weak);
                    }
                    let r = ui
                        .horizontal(|ui| {
                            let r = ui.selectable_label(i == s.selected, text);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    RichText::new(if shortcut.is_empty() {
                                        e.place.clone()
                                    } else {
                                        format!("{shortcut}   {}", e.place)
                                    })
                                    .size(size::SMALL)
                                    .color(pal.text_weak),
                                );
                            });
                            r
                        })
                        .inner;
                    if i == s.selected && (up || down) {
                        r.scroll_to_me(Some(egui::Align::Center));
                    }
                    let r =
                        if on { r } else { r.on_hover_text("Not available right now (the same as its menu item).") };
                    if r.clicked() && on {
                        run = Some(pick(e));
                    }
                }
            });
            if enter
                && let Some(e) = hits.get(s.selected)
                && enabled(e.command)
            {
                run = Some(pick(e));
            }
        });
    if !open || escape || run.is_some() {
        s.open = false;
    }
    run
}

fn pick(e: &Entry) -> Pick {
    match &e.lua {
        Some((p, c)) => Pick::Lua(p.clone(), c.clone()),
        None => Pick::Command(e.command),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_shortcut_tool_and_offered_plugin_is_searchable_once() {
        let all = entries();
        for k in super::super::keybinds::KEYBINDS {
            if let Command::OpenPlugin(id) = k.command
                && plumspirit_engine::plugins::is_retired(id)
            {
                continue;
            }
            assert!(all.iter().any(|e| e.command == k.command), "{:?}", k.command);
        }
        for (id, _) in super::super::tools::menu_tools() {
            assert!(all.iter().any(|e| e.command == Command::OpenTool(id)), "tool {}", id);
        }
        for &c in super::super::help::MENU_ONLY {
            assert!(all.iter().any(|e| e.command == c), "{c:?}");
        }
        let mut seen = std::collections::HashSet::new();
        for e in &all {
            assert!(seen.insert(format!("{:?}", e.command)), "{:?} twice", e.command);
            assert!(!e.label.is_empty());
        }
        // retired front ends are not offered
        for id in
            [plumspirit_engine::plugins::PluginId::Spiderweb, plumspirit_engine::plugins::PluginId::AudioReference]
        {
            assert!(!all.iter().any(|e| e.command == Command::OpenPlugin(id)));
        }
        assert!(all.len() > 150, "{}", all.len());
    }

    #[test]
    fn search_needs_every_word_and_prefers_label_prefixes() {
        let all = entries();
        let first = |q: &str| search(&all, q).first().map(|e| e.command);
        assert_eq!(first("repeat song"), Some(Command::ToggleRepeatSong));
        assert_eq!(first("fit 128"), Some(Command::FitKeys128));
        assert_eq!(first("undo"), Some(Command::Undo));
        assert_eq!(first("paint v3 iterations"), Some(Command::OpenTool(super::super::tools::PAINT_V3)));
        assert!(search(&all, "zzqx nothing").is_empty());
        // a family word finds tools by where they live
        let tools = search(&all, "note tools");
        for (id, _) in super::super::tools::menu_tools() {
            assert!(tools.iter().any(|e| e.command == Command::OpenTool(id)), "{}", id);
        }
        assert!(tools.iter().all(|e| e.place.starts_with("Note Tools") || e.label.to_lowercase().contains("note")),);
        // empty query lists everything in label order
        assert_eq!(search(&all, "").len(), all.len());
        assert_eq!(search(&all, "   ").len(), all.len());
    }

    #[test]
    fn the_window_runs_the_highlighted_enabled_entry_and_closes() {
        let ctx = egui::Context::default();
        let pal = &crate::ui::theme::DARK;
        let mut s = CommandSearch::default();
        s.open();
        s.query = "repeat song".into();
        let frame = |s: &mut CommandSearch, events: Vec<egui::Event>, enabled: bool| {
            let mut got = None;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
                    ..Default::default()
                },
                |ui| {
                    got = search_window(ui.ctx(), s, pal, &|_| enabled);
                },
            );
            out.textures_delta.clear();
            got
        };
        let enter = || egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(frame(&mut s, vec![], true), None);
        // disabled: Enter does nothing and the window stays
        assert_eq!(frame(&mut s, vec![enter()], false), None);
        assert!(s.open);
        assert_eq!(frame(&mut s, vec![enter()], true), Some(Pick::Command(Command::ToggleRepeatSong)));
        assert!(!s.open);
    }

    /// V11-UI-04: the Lua plugins' commands are found and run as themselves.
    #[test]
    fn lua_plugin_commands_are_searchable() {
        let menu: Vec<crate::app::LuaMenuPlugin> = vec![(
            "org.example.cc".into(),
            "CC Batch".into(),
            vec![
                ("ramp".into(), "Ramp Controllers…".into(), String::new()),
                ("clear".into(), "Clear Controllers".into(), String::new()),
            ],
        )];
        let mut s = CommandSearch::default();
        s.open_with(lua_entries(&menu));
        let hits = search(&s.cache, "ramp controllers");
        assert_eq!(hits[0].label, "Ramp Controllers");
        assert_eq!(hits[0].place, "Lua Plugins · CC Batch");
        assert_eq!(pick(hits[0]), Pick::Lua("org.example.cc".into(), "ramp".into()));
        // Found by the plugin's name too; the built-in commands are still there.
        assert_eq!(search(&s.cache, "cc batch").len(), 2);
        assert!(s.cache.len() > 150);
    }
}
