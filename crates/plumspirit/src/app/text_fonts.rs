//! v1.3 (V13-TEXT-FONT): installed fonts for Text MIDI Art (`gen.text`).
//!
//! * The engine's font reader ([`AppFonts`]): a family's regular face read through the same skrifa outlines as
//!   Spiderweb's Text tool (the files kept for the last few families used).
//! * The Font setting's picker ([`font_row`]): the built-in PlumSpirit Line first, then every installed family (read
//!   once in the background), a search box, keyboard choice, and a live preview of the highlighted family drawn on a
//!   worker thread with the tool's own layout and raster code, so the preview is the notes' shape and the window never
//!   waits.

use super::spiderweb::fonts::{Library, LoadedFont};
use crate::ui::fonts as uifonts;
use egui::{Color32, Rect, RichText, Sense, Vec2};
use plumspirit_engine::spiderweb::text::FontSource;
use plumspirit_engine::transform::generator::text::{self as gt, BUILT_IN_FONT, GlyphSet, Preview, TextFonts};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, Once, OnceLock};

/// Font files kept in memory (the families used last).
const FILES_KEPT: usize = 4;
/// Largest font file read (as the shaping helper).
const MAX_FONT_FILE: u64 = 64 * 1024 * 1024;
/// Previews kept.
const PREVIEWS_KEPT: usize = 48;
/// Preview: rows to a capital, widest raster.
const PREVIEW_ROWS: usize = 24;
const PREVIEW_COLS: usize = 480;
/// Preview text when the Text is empty.
const SAMPLE: &str = "AaBbCc 0123";

static LIBRARY: OnceLock<Arc<Library>> = OnceLock::new();
static SCAN: Once = Once::new();

/// The installed families (read on first need; a second caller waits).
pub(crate) fn library() -> Arc<Library> {
    LIBRARY.get_or_init(|| Arc::new(Library::from_faces(uifonts::installed_faces()))).clone()
}

/// Starts reading the installed families in the background (once).
pub(crate) fn start_scan() {
    SCAN.call_once(|| {
        let _ = std::thread::Builder::new().name("text-font-scan".into()).spawn(|| {
            library();
        });
    });
}

/// The installed families when they have been read.
pub(crate) fn scanned() -> Option<Arc<Library>> {
    LIBRARY.get().cloned()
}

/// Reads installed fonts for the engine and the picker.
pub(crate) struct AppFonts {
    /// A fixed set of families (tests); None: the installed ones.
    fixed: Option<Arc<Library>>,
    files: Mutex<Vec<(PathBuf, Arc<Vec<u8>>)>>,
}

impl AppFonts {
    pub(crate) fn installed() -> AppFonts {
        AppFonts { fixed: None, files: Mutex::new(Vec::new()) }
    }

    #[cfg(test)]
    pub(crate) fn with_library(lib: Arc<Library>) -> AppFonts {
        AppFonts { fixed: Some(lib), files: Mutex::new(Vec::new()) }
    }

    pub(crate) fn library(&self) -> Arc<Library> {
        self.fixed.clone().unwrap_or_else(library)
    }

    fn file(&self, path: &PathBuf) -> Option<Arc<Vec<u8>>> {
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = files.iter().position(|(p, _)| p == path) {
            let hit = files.remove(i);
            let data = hit.1.clone();
            files.push(hit);
            return Some(data);
        }
        drop(files);
        if std::fs::metadata(path).ok()?.len() > MAX_FONT_FILE {
            return None;
        }
        let data = Arc::new(std::fs::read(path).ok()?);
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        files.push((path.clone(), data.clone()));
        if files.len() > FILES_KEPT {
            files.remove(0);
        }
        Some(data)
    }

    /// The family's regular face (the nearest one it has).
    pub(crate) fn load(&self, family: &str) -> Option<LoadedFont> {
        let lib = self.library();
        let (face, bold, slant) = lib.pick(family, 400, false)?;
        LoadedFont::load(self.file(&face.path)?, face.index, bold, slant)
    }
}

impl TextFonts for AppFonts {
    fn open(&self, family: &str) -> Option<Box<dyn FontSource>> {
        self.load(family).map(|f| Box::new(f) as Box<dyn FontSource>)
    }
}

static FONTS: OnceLock<Arc<AppFonts>> = OnceLock::new();

fn fonts() -> Arc<AppFonts> {
    FONTS.get_or_init(|| Arc::new(AppFonts::installed())).clone()
}

/// Gives the engine the installed fonts (at start-up; reads nothing yet).
pub(crate) fn install() {
    gt::set_text_fonts(Some(fonts() as Arc<dyn TextFonts>));
}

// ------------------------------------------------------------------ preview

type Key = (String, String);
type Drawn = Arc<Result<Preview, String>>;

#[derive(Default)]
struct Previewer {
    done: Vec<(Key, Drawn)>,
    busy: Option<(Key, Receiver<Drawn>)>,
}

static PREVIEWER: Mutex<Option<Previewer>> = Mutex::new(None);

/// The preview text: the Text's first line (at most 32 characters), or a sample when it is empty.
pub(crate) fn sample_text(text: &str) -> String {
    let first = text.replace("\\n", "\n").lines().next().unwrap_or("").trim().chars().take(32).collect::<String>();
    if first.is_empty() { SAMPLE.to_owned() } else { first }
}

/// Draws a preview (the worker's job): the family through `fonts`, or the built-in font for an empty family.
pub(crate) fn draw_preview(fonts: &AppFonts, family: &str, text: &str) -> Result<Preview, String> {
    let set = match gt::font_family(family) {
        None => GlyphSet::built_in(),
        Some(f) => match fonts.load(f) {
            Some(font) => GlyphSet::from_source(f, &font, text),
            None => {
                return Err(format!("\u{201c}{f}\u{201d} is not installed on this computer."));
            }
        },
    };
    gt::preview(text, set, PREVIEW_ROWS, PREVIEW_COLS).map_err(|e| e.user_message())
}

fn spawn(key: &Key, ctx: &egui::Context) -> Receiver<Drawn> {
    let (tx, rx) = channel();
    let (family, text) = key.clone();
    let ctx = ctx.clone();
    let fonts = fonts();
    let _ = std::thread::Builder::new().name("text-font-preview".into()).spawn(move || {
        let _ = tx.send(Arc::new(draw_preview(&fonts, &family, &text)));
        ctx.request_repaint();
    });
    rx
}

/// The preview of `family` drawing `text`: ready, or None while it is drawn (one worker at a time; when it is done the
/// window repaints and asks again for whatever is highlighted then).
pub(crate) fn preview(ctx: &egui::Context, family: &str, text: &str) -> Option<Drawn> {
    let key: Key = (family.to_owned(), text.to_owned());
    let mut guard = PREVIEWER.lock().unwrap_or_else(|e| e.into_inner());
    let p = guard.get_or_insert_with(Previewer::default);
    if let Some((k, rx)) = &p.busy {
        if let Ok(d) = rx.try_recv() {
            p.done.push((k.clone(), d));
            if p.done.len() > PREVIEWS_KEPT {
                p.done.remove(0);
            }
            p.busy = None;
        }
    }
    if let Some((_, d)) = p.done.iter().find(|(k, _)| *k == key) {
        return Some(d.clone());
    }
    if p.busy.is_none() {
        p.busy = Some((key.clone(), spawn(&key, ctx)));
    }
    None
}

// ------------------------------------------------------------------- picker

/// The picker's state (per Font row).
#[derive(Clone, Default)]
struct PickerUi {
    open: bool,
    query: String,
    /// Highlighted entry (index in the filtered list).
    hi: usize,
    focus: bool,
}

/// The entries matching `query`: "" (the built-in font) then the families.
pub(crate) fn entries(lib: Option<&Library>, query: &str) -> Vec<String> {
    let q = query.trim().to_lowercase();
    let mut out = Vec::new();
    if q.is_empty() || BUILT_IN_FONT.to_lowercase().contains(&q) || "built-in".contains(&q) {
        out.push(String::new());
    }
    if let Some(lib) = lib {
        out.extend(lib.families.keys().filter(|f| q.is_empty() || f.to_lowercase().contains(&q)).cloned());
    }
    out
}

fn shown_name(entry: &str) -> String {
    match gt::font_family(entry) {
        None => format!("{BUILT_IN_FONT} (built-in)"),
        Some(f) => f.to_owned(),
    }
}

/// Is `entry` the font `current` names?
fn is_current(entry: &str, current: &str) -> bool {
    match (gt::font_family(entry), gt::font_family(current)) {
        (None, None) => true,
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

/// The Font row: the chosen family on a button that opens the picker. Returns the new value when one is chosen.
pub(crate) fn font_row(
    ui: &mut egui::Ui, id: egui::Id, label: &str, help: &str, current: &str, text: &str,
) -> Option<String> {
    start_scan();
    let mut st = ui.data(|d| d.get_temp::<PickerUi>(id)).unwrap_or_default();
    let lib = scanned();
    let family = gt::font_family(current);
    let missing = family.is_some_and(|f| lib.as_ref().is_some_and(|l| l.find(f).is_none()));
    let mut chosen = None;
    ui.horizontal(|ui| {
        let l = ui.label(label);
        if !help.is_empty() {
            l.on_hover_text(help);
        }
        let name = shown_name(current);
        let text = if missing {
            RichText::new(format!("\u{26a0} {name} (not installed)")).color(ui.visuals().warn_fg_color)
        } else {
            RichText::new(name)
        };
        let hover = if missing {
            "This font is not installed on this computer: the text is drawn with PlumSpirit Line. Click to choose a font."
        } else {
            "Choose the font (searchable, with a live preview)"
        };
        if ui.button(text).on_hover_text(hover).clicked() {
            st.open = !st.open;
            if st.open {
                st.query.clear();
                st.focus = true;
                st.hi = entries(lib.as_deref(), "")
                    .iter()
                    .position(|e| is_current(e, current))
                    .unwrap_or(0);
            }
        }
        if family.is_some()
            && ui
                .small_button("Built-in")
                .on_hover_text("Back to PlumSpirit Line, the built-in font (the same notes on every computer)")
                .clicked()
        {
            chosen = Some(String::new());
        }
    });
    if st.open {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            if let Some(v) = picker(ui, &mut st, lib.as_deref(), current, text) {
                chosen = Some(v);
                st.open = false;
            }
        });
    }
    ui.data_mut(|d| d.insert_temp(id, st));
    chosen
}

fn picker(ui: &mut egui::Ui, st: &mut PickerUi, lib: Option<&Library>, current: &str, text: &str) -> Option<String> {
    let mut chosen = None;
    let q = ui.add(egui::TextEdit::singleline(&mut st.query).hint_text("Search fonts").desired_width(f32::INFINITY));
    if st.focus {
        q.request_focus();
        st.focus = false;
    }
    if q.changed() {
        st.hi = 0;
    }
    let list = entries(lib, &st.query);
    let mut moved = false;
    if q.has_focus() || q.lost_focus() {
        ui.input(|i| {
            if i.key_pressed(egui::Key::ArrowDown) && st.hi + 1 < list.len() {
                st.hi += 1;
                moved = true;
            }
            if i.key_pressed(egui::Key::ArrowUp) && st.hi > 0 {
                st.hi -= 1;
                moved = true;
            }
        });
        if q.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if let Some(e) = list.get(st.hi) {
                chosen = Some(e.clone());
            }
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            st.open = false;
        }
    }
    st.hi = st.hi.min(list.len().saturating_sub(1));
    match lib {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading the installed fonts\u{2026}");
            });
        }
        Some(l) => {
            ui.label(
                RichText::new(format!(
                    "{} of {} families",
                    list.iter().filter(|e| !e.is_empty()).count(),
                    l.families.len()
                ))
                .small()
                .weak(),
            );
        }
    }
    let mut hovered: Option<String> = None;
    let row_h = ui.text_style_height(&egui::TextStyle::Button) + ui.spacing().item_spacing.y;
    egui::ScrollArea::vertical().id_salt("font-list").max_height(200.0).auto_shrink([false, true]).show_rows(
        ui,
        row_h,
        list.len(),
        |ui, range| {
            for i in range {
                let e = &list[i];
                let mut name = RichText::new(shown_name(e));
                if is_current(e, current) {
                    name = name.strong();
                }
                let r = ui.selectable_label(i == st.hi, name);
                if r.hovered() {
                    hovered = Some(e.clone());
                }
                if r.clicked() {
                    chosen = Some(e.clone());
                }
                if moved && i == st.hi {
                    r.scroll_to_me(None);
                }
            }
        },
    );
    if list.is_empty() {
        ui.label(RichText::new("No font matches.").weak());
    }
    // The preview: the hovered family, else the highlighted one.
    let show = hovered.or_else(|| list.get(st.hi).cloned()).unwrap_or_else(|| current.to_owned());
    preview_pane(ui, &show, &sample_text(text));
    chosen
}

fn preview_pane(ui: &mut egui::Ui, family: &str, text: &str) {
    let w = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 64.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
    let got = preview(ui.ctx(), family, text);
    let caption = match got.as_deref() {
        None => {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Drawing the preview\u{2026}",
                egui::FontId::proportional(12.0),
                ui.visuals().weak_text_color(),
            );
            format!("Preview: {}", shown_name(family))
        }
        Some(Err(e)) => {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                e,
                egui::FontId::proportional(12.0),
                ui.visuals().warn_fg_color,
            );
            format!("Preview: {}", shown_name(family))
        }
        Some(Ok(p)) => {
            paint_cells(&painter, rect.shrink(4.0), p, ui.visuals().strong_text_color());
            format!("Preview: {} \u{2014} the notes' shape, {PREVIEW_ROWS} rows to a capital", shown_name(family))
        }
    };
    ui.label(RichText::new(caption).small().weak());
}

/// The preview's cells as runs of rectangles, row 0 at the bottom.
fn paint_cells(painter: &egui::Painter, rect: Rect, p: &Preview, color: Color32) {
    if p.cols == 0 || p.rows == 0 {
        return;
    }
    let cs = (rect.width() / p.cols as f32).min(rect.height() / p.rows as f32).clamp(0.5, 6.0);
    let origin = egui::pos2(rect.left(), rect.top() + (rect.height() + p.rows as f32 * cs) / 2.0);
    for row in 0..p.rows {
        let y1 = origin.y - row as f32 * cs;
        let mut col = 0;
        while col < p.cols {
            if !p.cells[row * p.cols + col] {
                col += 1;
                continue;
            }
            let start = col;
            while col < p.cols && p.cells[row * p.cols + col] {
                col += 1;
            }
            painter.rect_filled(
                Rect::from_min_max(
                    egui::pos2(origin.x + start as f32 * cs, y1 - cs),
                    egui::pos2(origin.x + col as f32 * cs, y1),
                ),
                0.0,
                color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::fonts::{InstalledFace, inspect_font};

    /// egui's own font, written to a file, as the only installed family.
    fn one_font() -> (Arc<AppFonts>, String) {
        let defs = egui::FontDefinitions::default();
        let data = defs.font_data.get("Ubuntu-Light").or_else(|| defs.font_data.values().next()).unwrap();
        // A folder of its own: another test may be reading while this one writes.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("ps-v13-fonts-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("egui-font.ttf");
        std::fs::write(&path, &data.font[..]).unwrap();
        let names = inspect_font(&data.font[..]).into_iter().next().unwrap();
        let lib = Library::from_faces(vec![InstalledFace { names, path }]);
        let family = lib.families.keys().next().unwrap().clone();
        (Arc::new(AppFonts::with_library(Arc::new(lib))), family)
    }

    #[test]
    fn the_reader_opens_an_installed_family_and_refuses_others() {
        let (fonts, family) = one_font();
        assert!(fonts.open(&family).is_some());
        assert!(fonts.open(&family.to_uppercase()).is_some());
        assert!(fonts.open("No Such Family 123").is_none());
        // The file is read once and kept.
        assert!(fonts.open(&family).is_some());
        assert_eq!(fonts.files.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_installed_font_preview_differs_from_the_built_in_one_and_is_deterministic() {
        let (fonts, family) = one_font();
        let a = draw_preview(&fonts, &family, "Hello").unwrap();
        assert_eq!(a, draw_preview(&fonts, &family, "Hello").unwrap());
        let b = draw_preview(&fonts, "", "Hello").unwrap();
        assert!(a.cells.iter().filter(|c| **c).count() > 50);
        assert_ne!(a, b);
        // Filled letters: an "o" has an empty middle, a filled ring.
        let o = draw_preview(&fonts, &family, "o").unwrap();
        let mid = o.rows / 2;
        let row: Vec<bool> = (0..o.cols).map(|c| o.cells[mid * o.cols + c]).collect();
        let runs = row.windows(2).filter(|w| w[0] && !w[1]).count() + usize::from(*row.last().unwrap());
        assert_eq!(runs, 2, "{row:?}");
        let e = draw_preview(&fonts, "No Such Family 123", "Hello").unwrap_err();
        assert!(e.contains("not installed"), "{e}");
    }

    #[test]
    fn the_engine_draws_the_installed_font_through_the_reader() {
        let (fonts, family) = one_font();
        let set = GlyphSet::from_source(&family, fonts.load(&family).as_ref().unwrap(), "Hi");
        assert!(set.outline() && set.substituted.is_none());
        let p = gt::preview("Hi", set, 24, 480).unwrap();
        assert!(p.cells.iter().any(|c| *c));
    }

    #[test]
    fn entries_put_the_built_in_font_first_and_search_by_name() {
        let (fonts, family) = one_font();
        let lib = fonts.library();
        let all = entries(Some(&lib), "");
        assert_eq!(all[0], "");
        assert!(all.contains(&family));
        let q = family.chars().take(3).collect::<String>().to_uppercase();
        let found = entries(Some(&lib), &q);
        assert!(found.contains(&family));
        assert_eq!(entries(Some(&lib), "plumspirit"), vec![String::new()]);
        assert!(entries(Some(&lib), "zzz-no-font").is_empty());
        assert_eq!(entries(None, ""), vec![String::new()]);
        assert!(is_current("", "PlumSpirit Line") && is_current(&family, &family.to_lowercase()));
        assert_eq!(shown_name(""), "PlumSpirit Line (built-in)");
        assert_eq!(sample_text(""), SAMPLE);
        assert_eq!(sample_text("Hi\\nOK"), "Hi");
    }

    #[test]
    fn the_preview_is_drawn_on_a_worker_and_arrives() {
        let ctx = egui::Context::default();
        let text = format!("worker {}", std::process::id());
        let mut got = None;
        for _ in 0..400 {
            if let Some(d) = preview(&ctx, "", &text) {
                got = Some(d);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let d = got.expect("the preview arrives");
        assert!(d.as_ref().as_ref().unwrap().cells.iter().any(|c| *c));
    }

    #[test]
    fn the_font_row_opens_the_picker_and_lists_the_built_in_font() {
        let ctx = egui::Context::default();
        let id = egui::Id::new("font-row-test");
        let run = |ctx: &egui::Context, events: Vec<egui::Event>| {
            let mut out = None;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(500.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut o = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    out = font_row(ui, id, "Font", "", "", "Hi");
                });
            });
            o.textures_delta.clear();
            out
        };
        // The font button sits right of the label on the first row.
        let at = egui::pos2(110.0, 18.0);
        let b = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        assert_eq!(run(&ctx, vec![]), None);
        run(&ctx, vec![egui::Event::PointerMoved(at)]);
        run(&ctx, vec![b(true)]);
        run(&ctx, vec![b(false)]);
        run(&ctx, vec![]);
        let st = ctx.data(|d| d.get_temp::<PickerUi>(id)).unwrap();
        assert!(st.open, "the picker opened");
    }
}
