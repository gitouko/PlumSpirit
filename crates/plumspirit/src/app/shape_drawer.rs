//! v1.4 P14-DRAW (contract §011): the Custom Shape Drawer — Tools ▸ Generator ▸ Custom Shape Drawer…, and the Custom
//! Shape generator's "Drawer…" button. Draws shapes in their own normalized board (the model and every operation live
//! in `plumspirit_engine::shape_draw`), keeps them in the shapes library (the `shapes` folder of the settings folder),
//! and "Use on the piano roll" opens the Custom Shape generator with the shape, where the box, preview, Apply (one Undo
//! step) and Cancel are the generator's own. Workflow after Spiderweb 1.8.3's drawer (MIT; see THIRD_PARTY_NOTICES).

use super::*;
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke as Line, Vec2};
use plumspirit_engine::shape_draw::{self as sd, BOARD, Deform, Drawing, Kind, Mirror, P, Stroke, StrokeRole};
use plumspirit_engine::spiderweb::areas::AreaMap;
use plumspirit_engine::transform::param::ParamValue;
use std::path::PathBuf;

/// Most undo steps kept.
const UNDO_STEPS: usize = 200;
/// Most points a shape keeps when it goes to the generator.
const LIBRARY_POINTS: usize = 4000;
/// The saved drawings' extension.
const EXT: &str = "psdraw";
/// The Custom Shape generator's keys.
const GEN: &str = "gen.custom";
const C25: &str = "c25_save_load_custom_shape_presets";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    Select,
    Slice,
    Lasso,
    Erase,
    Area,
    Draw(Kind),
}

impl Tool {
    const ALL: [(Tool, &'static str, egui::Key); 12] = [
        (Tool::Select, "Select (V)", egui::Key::V),
        (Tool::Slice, "Slice (K)", egui::Key::K),
        (Tool::Lasso, "Lasso (J)", egui::Key::J),
        (Tool::Erase, "Eraser (E)", egui::Key::E),
        (Tool::Area, "Area color (B)", egui::Key::B),
        (Tool::Draw(Kind::Line), "Line (L)", egui::Key::L),
        (Tool::Draw(Kind::Poly), "Polyline (P)", egui::Key::P),
        (Tool::Draw(Kind::Free), "Freehand (F)", egui::Key::F),
        (Tool::Draw(Kind::Curve), "Curve (C)", egui::Key::C),
        (Tool::Draw(Kind::Arc), "Arc (A)", egui::Key::A),
        (Tool::Draw(Kind::Square), "Square (S)", egui::Key::S),
        (Tool::Draw(Kind::Circle), "Circle (O)", egui::Key::O),
    ];
}

enum Drag {
    /// Drawing a two-point stroke, freehand path, slice line or lasso loop.
    Path { start: P, path: Vec<P> },
    /// A control point of a stroke.
    Point { stroke: usize, idx: usize },
    /// The picked strokes, from where the drag began.
    Move { from: P, orig: Drawing, plan: sd::StrokeMove },
    /// A selection or eraser box.
    Box { start: P, cur: P },
    /// The area brush's last position and whether this gesture can be undone.
    Areas { last: P, changed: bool },
    /// The tracing picture.
    Picture { from: P, orig: (P, P) },
}

/// Something waiting for a yes.
#[derive(Clone, Debug, PartialEq)]
enum Confirm {
    Overwrite(String),
    Delete(String),
    Discard(After),
}

#[derive(Clone, Debug, PartialEq)]
enum After {
    New,
    Open(String),
    Close,
}

struct Picture {
    texture: egui::TextureHandle,
    /// Its box on the board (bottom-left, top-right).
    rect: (P, P),
    strength: f32,
    moving: bool,
}

struct DeformBase {
    drawing: Drawing,
    picked: Vec<usize>,
    carried: sd::AreaCarry,
}

struct LibraryThumbnail {
    strokes: Vec<(Vec<P>, u8)>,
    center: P,
    span: f64,
}

impl LibraryThumbnail {
    fn from_drawing(drawing: &Drawing) -> Option<Self> {
        let mut strokes = Vec::new();
        let mut lo = (f64::INFINITY, f64::INFINITY);
        let mut hi = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        let visible = drawing.strokes.iter().filter(|stroke| stroke.visible).count();
        let per_stroke = (16_384 / visible.max(1)).clamp(2, 192);
        for stroke in drawing.strokes.iter().filter(|stroke| stroke.visible) {
            let points = stroke.flatten();
            if points.len() < 2 {
                continue;
            }
            for &(x, y) in &points {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
            }
            let stride = points.len().div_ceil(per_stroke).max(1);
            let mut path = points.iter().step_by(stride).copied().collect::<Vec<_>>();
            let end = *points.last().expect("stroke has at least two points");
            if path.last() != Some(&end) {
                path.push(end);
            }
            if stroke.is_closed() && path.last() != path.first() {
                path.push(path[0]);
            }
            let color = if stroke.role == StrokeRole::FillBoundary { 0 } else { stroke.outline_color };
            strokes.push((path, color));
        }
        if strokes.is_empty() {
            return None;
        }
        Some(Self {
            strokes,
            center: ((lo.0 + hi.0) * 0.5, (lo.1 + hi.1) * 0.5),
            span: (hi.0 - lo.0).max(hi.1 - lo.1).max(1.0),
        })
    }

    fn show(&self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(Vec2::splat(120.0), Sense::hover());
        painter.rect_filled(resp.rect, 0.0, ui.visuals().extreme_bg_color);
        let center = resp.rect.center();
        let scale = 108.0 / self.span;
        for (points, color) in &self.strokes {
            let points = points
                .iter()
                .map(|&(x, y)| {
                    center + Vec2::new(((x - self.center.0) * scale) as f32, ((self.center.1 - y) * scale) as f32)
                })
                .collect();
            let color = if *color == 0 { ui.visuals().text_color() } else { color_slot(ui, *color) };
            painter.add(egui::Shape::line(points, Line::new(1.5, color)));
        }
    }
}

pub(crate) struct ShapeDrawer {
    drawing: Drawing,
    name: String,
    /// The name it was opened or last saved as.
    saved_as: Option<String>,
    dirty: bool,
    tool: Tool,
    last_tool: Tool,
    grid: u32,
    mirror: Mirror,
    undo: Vec<Drawing>,
    redo: Vec<Drawing>,
    picked: Vec<usize>,
    /// Points placed so far (Polyline, Arc, two-click strokes).
    pending: Vec<P>,
    drag: Option<Drag>,
    zoom: f32,
    pan: Vec2,
    library: Vec<String>,
    /// v1.4 (parity S13, Spiderweb's library sub folders): each saved shape's folder ("" = the top), the folders, the
    /// folder new shapes are saved into and a new folder's name.
    lib_folders: Vec<String>,
    shape_index: std::collections::BTreeMap<String, (PathBuf, String)>,
    thumbnail: Option<(String, Option<LibraryThumbnail>)>,
    lib_folder: String,
    folder_name: String,
    lib_pick: Option<String>,
    group_rename: Option<(String, String)>,
    message: Option<(String, bool)>,
    confirm: Option<Confirm>,
    picture: Option<Picture>,
    deform: (Deform, f64),
    deform_base: Option<DeformBase>,
    rename_to: String,
    import_text: String,
    hover: Option<P>,
    /// Lasso ▾ Polygonal: click its corners instead of dragging a loop.
    lasso_poly: bool,
    /// None restores the default fill; zero clears the picked area.
    area_color: Option<u8>,
    area_map: Option<AreaMap>,
    area_texture: Option<egui::TextureHandle>,
}

impl ShapeDrawer {
    pub(crate) fn new(dir: Option<&std::path::Path>) -> ShapeDrawer {
        let mut d = ShapeDrawer {
            drawing: Drawing::default(),
            name: String::new(),
            saved_as: None,
            dirty: false,
            tool: Tool::Draw(Kind::Poly),
            last_tool: Tool::Draw(Kind::Poly),
            grid: 16,
            mirror: Mirror::Off,
            undo: Vec::new(),
            redo: Vec::new(),
            picked: Vec::new(),
            pending: Vec::new(),
            drag: None,
            zoom: 1.0,
            pan: Vec2::ZERO,
            library: Vec::new(),
            lib_folders: Vec::new(),
            shape_index: std::collections::BTreeMap::new(),
            thumbnail: None,
            lib_folder: String::new(),
            folder_name: String::new(),
            lib_pick: None,
            group_rename: None,
            message: None,
            confirm: None,
            picture: None,
            deform: (Deform::Twist, 30.0),
            deform_base: None,
            rename_to: String::new(),
            import_text: String::new(),
            hover: None,
            lasso_poly: false,
            area_color: Some(1),
            area_map: None,
            area_texture: None,
        };
        d.refresh(dir);
        d
    }

    fn refresh(&mut self, dir: Option<&std::path::Path>) {
        self.library.clear();
        self.shape_index.clear();
        self.thumbnail = None;
        if let Some(dir) = dir {
            for (path, folder) in shape_files(dir) {
                let Some((name, _)) = std::fs::read_to_string(&path).ok().and_then(|t| sd::read(&t).ok()) else {
                    continue;
                };
                if let std::collections::btree_map::Entry::Vacant(slot) = self.shape_index.entry(name.to_lowercase()) {
                    slot.insert((path, folder));
                    self.library.push(name);
                }
            }
            self.library.sort_by_key(|name| name.to_lowercase());
        }
        self.lib_folders = dir.map(list_folders).unwrap_or_default();
        if !self.lib_folders.contains(&self.lib_folder) {
            self.lib_folder.clear();
        }
    }

    fn library_thumbnail(&mut self, name: &str) -> Option<&LibraryThumbnail> {
        if self.thumbnail.as_ref().is_none_or(|(cached, _)| cached != name) {
            let mini = self
                .shape_index
                .get(&name.to_lowercase())
                .and_then(|(path, _)| std::fs::read_to_string(path).ok())
                .and_then(|text| sd::read(&text).ok())
                .and_then(|(_, drawing)| LibraryThumbnail::from_drawing(&drawing));
            self.thumbnail = Some((name.to_owned(), mini));
        }
        self.thumbnail.as_ref().and_then(|(_, image)| image.as_ref())
    }

    /// Before every change: one Undo step.
    fn checkpoint(&mut self) {
        self.checkpoint_area_edit();
        self.area_map = None;
    }

    fn checkpoint_area_edit(&mut self) {
        self.undo.push(self.drawing.clone());
        if self.undo.len() > UNDO_STEPS {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
        self.deform_base = None;
        self.area_texture = None;
    }

    fn undo(&mut self) {
        if let Some(d) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.drawing, d));
            self.picked.clear();
            self.group_rename = None;
            self.dirty = true;
            self.area_map = None;
            self.area_texture = None;
        }
    }

    fn redo(&mut self) {
        if let Some(d) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.drawing, d));
            self.picked.clear();
            self.group_rename = None;
            self.dirty = true;
            self.area_map = None;
            self.area_texture = None;
        }
    }

    /// Adds a new stroke and its mirrored copies (one Undo step).
    fn add(&mut self, s: Stroke) {
        let copies = match self.drawing.mirrored_strokes(s, self.mirror) {
            Ok(copies) => copies,
            Err(why) => {
                self.say(why, true);
                return;
            }
        };
        self.checkpoint();
        self.picked = vec![self.drawing.strokes.len()];
        self.drawing.strokes.extend(copies);
    }

    fn unlink_mirror(&mut self, id: i64) {
        self.checkpoint();
        for stroke in &mut self.drawing.strokes {
            if stroke.mirror.is_some_and(|link| link.id == id) {
                stroke.mirror = None;
            }
        }
    }

    fn say(&mut self, m: impl Into<String>, warn: bool) {
        self.message = Some((m.into(), warn));
    }

    fn delete_picked(&mut self) {
        if self.picked.is_empty() {
            return;
        }
        self.checkpoint();
        let mut p = std::mem::take(&mut self.picked);
        p.sort_unstable();
        for i in p.into_iter().rev() {
            if i < self.drawing.strokes.len() {
                self.drawing.strokes.remove(i);
            }
        }
    }

    fn arrange_groups(&mut self) {
        let mut tops = std::collections::BTreeMap::new();
        for (i, stroke) in self.drawing.strokes.iter().enumerate() {
            if !stroke.group.is_empty() {
                tops.insert(stroke.group.clone(), i);
            }
        }
        let mut selected = vec![false; self.drawing.strokes.len()];
        for &i in &self.picked {
            if let Some(picked) = selected.get_mut(i) {
                *picked = true;
            }
        }
        let mut rows: Vec<_> =
            std::mem::take(&mut self.drawing.strokes).into_iter().zip(selected).enumerate().collect();
        rows.sort_by_key(|(i, (s, _))| (tops.get(&s.group).copied().unwrap_or(*i), *i));
        self.picked.clear();
        for (_, (stroke, picked)) in rows {
            if picked {
                self.picked.push(self.drawing.strokes.len());
            }
            self.drawing.strokes.push(stroke);
        }
    }

    fn assign_picked_group(&mut self, group: String) {
        if self.picked.iter().all(|&i| self.drawing.strokes[i].group == group) {
            return;
        }
        self.checkpoint();
        for &i in &self.picked {
            self.drawing.strokes[i].group.clone_from(&group);
        }
        self.arrange_groups();
    }

    fn group_picked(&mut self) {
        let group = (1..)
            .map(|n| format!("Group {n}"))
            .find(|g| self.drawing.strokes.iter().all(|s| s.group != *g))
            .expect("the number of groups is bounded by the stroke count");
        self.assign_picked_group(group);
    }

    fn ungroup_picked(&mut self) {
        let groups: std::collections::BTreeSet<_> = self
            .picked
            .iter()
            .map(|&i| &self.drawing.strokes[i].group)
            .filter(|group| !group.is_empty())
            .cloned()
            .collect();
        if groups.is_empty() {
            return;
        }
        self.checkpoint();
        for s in &mut self.drawing.strokes {
            if groups.contains(&s.group) {
                s.group.clear();
            }
        }
    }

    fn rename_group(&mut self, old: &str, typed: &str) {
        let typed: String = typed.trim().chars().filter(|c| !c.is_control()).take(100).collect();
        let name = typed.trim();
        if name.is_empty() || name == old {
            return;
        }
        if self.drawing.strokes.iter().any(|s| s.group == name) {
            self.say(format!("A layer group named “{name}” already exists."), true);
            return;
        }
        self.checkpoint();
        for s in &mut self.drawing.strokes {
            if s.group == old {
                s.group = name.to_owned();
            }
        }
    }

    fn pick_layers(&mut self, indices: &[usize], add: bool) {
        if !add {
            self.picked = indices.to_vec();
        } else if indices.iter().all(|i| self.picked.contains(i)) {
            self.picked.retain(|i| !indices.contains(i));
        } else {
            for &i in indices {
                if !self.picked.contains(&i) {
                    self.picked.push(i);
                }
            }
        }
    }

    fn move_layer_block(&mut self, anchor: usize, group: bool, up: bool) {
        self.checkpoint();
        self.picked = vec![anchor];
        self.arrange_groups();
        let i = self.picked[0];
        let name = &self.drawing.strokes[i].group;
        let run = |i| layer_group_run(&self.drawing.strokes, i);
        let from = if group { run(i) } else { i..i + 1 };
        let neighbor =
            if up { (from.end < self.drawing.strokes.len()).then_some(from.end) } else { from.start.checked_sub(1) };
        let Some(other) = neighbor else {
            return;
        };
        let to = if !group && !name.is_empty() {
            if self.drawing.strokes[other].group != *name {
                return;
            }
            other..other + 1
        } else {
            run(other)
        };
        if up {
            self.drawing.strokes[from.start..to.end].rotate_left(from.len());
        } else {
            self.drawing.strokes[to.start..from.end].rotate_right(from.len());
        }
        let start = if up { from.start + to.len() } else { to.start };
        self.picked = (start..start + from.len()).collect();
    }

    fn finish_pending(&mut self, close: bool) {
        let pts = std::mem::take(&mut self.pending);
        if let Tool::Draw(Kind::Poly) = self.tool
            && pts.len() >= 2
        {
            let closed = close && pts.len() >= 3;
            self.add(Stroke::new(Kind::Poly, pts, closed));
        } else if self.tool == Tool::Lasso && pts.len() >= 3 {
            self.lasso_cut(&pts);
        }
    }

    /// Cuts along the loop and picks what is inside (the Lasso tool).
    fn lasso_cut(&mut self, ring: &[P]) {
        let only = (!self.picked.is_empty()).then(|| self.picked.clone());
        let mut d = self.drawing.clone();
        let mut picked = sd::lasso(&mut d, ring, only.as_deref());
        // With Mirror on, the mirrored loops cut (and pick) too.
        for m in self.mirror.maps() {
            let r: Vec<P> = ring.iter().map(|p| m(*p)).collect();
            for i in sd::lasso(&mut d, &r, None) {
                if !picked.contains(&i) {
                    picked.push(i);
                }
            }
        }
        if d != self.drawing {
            self.checkpoint();
        }
        self.drawing = d;
        picked.retain(|&i| i < self.drawing.strokes.len());
        self.picked = picked;
        self.tool = Tool::Select;
        self.last_tool = Tool::Lasso;
        let n = self.picked.len();
        self.say(format!("{n} stroke(s) inside the loop picked (Delete removes them)."), false);
    }

    fn reach(&self, size: f32) -> f64 {
        // 8 screen pixels in board units.
        8.0 * BOARD / f64::from(size * self.zoom).max(1.0)
    }

    /// The library line for the generator.
    fn entry(&self) -> Result<(String, String), String> {
        let name = sd::clean_name(if self.name.trim().is_empty() { "Drawn shape" } else { &self.name })?;
        let line = sd::library_entry(&self.drawing, &name, LIBRARY_POINTS)?;
        Ok((name, line))
    }
}

/// How deep library folders go (Spiderweb: any depth; bounded here).
const FOLDER_DEPTH: usize = 8;

/// v1.4 (S13): every saved shape file in the library and its folder
/// relative to the library ("" = the top, sub folders joined by "/").
fn shape_files(dir: &std::path::Path) -> Vec<(PathBuf, String)> {
    fn walk(at: &std::path::Path, rel: &str, depth: usize, out: &mut Vec<(PathBuf, String)>) {
        let Ok(rd) = std::fs::read_dir(at) else {
            return;
        };
        let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                if depth < FOLDER_DEPTH
                    && let Some(n) = p.file_name().and_then(|x| x.to_str())
                {
                    let sub = if rel.is_empty() { n.to_string() } else { format!("{rel}/{n}") };
                    walk(&p, &sub, depth + 1, out);
                }
            } else if p.extension().and_then(|x| x.to_str()) == Some(EXT) {
                out.push((p, rel.to_string()));
            }
        }
    }
    let mut out = Vec::new();
    walk(&dir.join("shapes"), "", 0, &mut out);
    out
}

/// v1.4 (S13): the library's folders ("a", "a/b", …), sorted.
fn list_folders(dir: &std::path::Path) -> Vec<String> {
    fn walk(at: &std::path::Path, rel: &str, depth: usize, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(at) else {
            return;
        };
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir()
                && depth < FOLDER_DEPTH
                && let Some(n) = p.file_name().and_then(|x| x.to_str())
            {
                let sub = if rel.is_empty() { n.to_string() } else { format!("{rel}/{n}") };
                out.push(sub.clone());
                walk(&p, &sub, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&dir.join("shapes"), "", 0, &mut out);
    out.sort_by_key(|f| f.to_lowercase());
    out
}

/// The library folder `rel` ("" = the top) on disk.
fn folder_path(dir: &std::path::Path, rel: &str) -> PathBuf {
    let mut p = dir.join("shapes");
    for part in rel.split('/').filter(|x| !x.is_empty()) {
        p = p.join(part);
    }
    p
}

/// v1.4 (S13): a new library folder `name` inside `parent`; refused when
/// the name is not a name or the folder is there already.
fn new_folder(dir: &std::path::Path, parent: &str, name: &str) -> Result<String, String> {
    let name = sd::clean_name(name)?;
    let stem = sd::file_stem(&name);
    if stem != name {
        return Err("A folder name cannot hold < > : \" / \\ | ? * or end with a dot or a space.".into());
    }
    let rel = if parent.is_empty() { stem } else { format!("{parent}/{stem}") };
    if rel.split('/').count() > FOLDER_DEPTH {
        return Err("Folders can be at most 8 deep.".into());
    }
    let p = folder_path(dir, &rel);
    if p.exists() {
        return Err(format!("The folder “{rel}” is there already."));
    }
    std::fs::create_dir_all(&p).map_err(|e| format!("The folder could not be made: {e}."))?;
    Ok(rel)
}

/// v1.4 (S13): moves a saved shape into the folder `rel`.
fn move_shape(dir: &std::path::Path, name: &str, rel: &str) -> Result<(), String> {
    let from = find_shape(dir, name).ok_or_else(|| format!("The shape “{name}” is not in the library."))?;
    let to_dir = folder_path(dir, rel);
    std::fs::create_dir_all(&to_dir).map_err(|e| format!("The folder could not be made: {e}."))?;
    let file = from.file_name().map(PathBuf::from).unwrap_or_default();
    let mut to = to_dir.join(&file);
    let mut k = 2;
    while to.exists() && to != from {
        to = to_dir.join(format!("{} ({k}).{EXT}", sd::file_stem(name)));
        k += 1;
    }
    if to != from {
        std::fs::rename(&from, &to).map_err(|e| format!("The shape could not be moved: {e}."))?;
    }
    Ok(())
}

/// The saved shapes' names (file names without the extension), sorted.
#[cfg(test)]
fn list_shapes(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = shape_files(dir)
        .into_iter()
        .filter_map(|(p, _)| std::fs::read_to_string(&p).ok().and_then(|t| sd::read(&t).ok().map(|(n, _)| n)))
        .collect();
    v.sort_by_key(|n| n.to_lowercase());
    v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    v
}

/// The saved shape's file: the one whose drawing has this name (file names
/// may differ when two names map to one file name).
fn find_shape(dir: &std::path::Path, name: &str) -> Option<PathBuf> {
    shape_files(dir).into_iter().map(|(p, _)| p).find(|p| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| sd::read(&t).ok())
            .is_some_and(|(n, _)| n.eq_ignore_ascii_case(name))
    })
}

/// Saves a drawing as `name` in the folder `rel` (a shape already saved stays where it is); another drawing's file with
/// the same file name (a different shape name) gets a numbered file instead.
fn save_shape_in(dir: &std::path::Path, rel: &str, name: &str, d: &Drawing) -> Result<PathBuf, String> {
    let folder = folder_path(dir, rel);
    std::fs::create_dir_all(&folder).map_err(|e| format!("The shapes folder could not be made: {e}."))?;
    let path = find_shape(dir, name).unwrap_or_else(|| {
        let mut p = folder.join(format!("{}.{EXT}", sd::file_stem(name)));
        let mut k = 2;
        while p.exists() {
            p = folder.join(format!("{} ({k}).{EXT}", sd::file_stem(name)));
            k += 1;
        }
        p
    });
    // Written next to it, then moved over it (a crash never leaves half a file).
    let tmp = path.with_extension(format!("{EXT}.tmp"));
    std::fs::write(&tmp, sd::write(d, name)).map_err(|e| format!("The shape could not be saved: {e}."))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("The shape could not be saved: {e}."))?;
    Ok(path)
}

pub(crate) fn load_shape(dir: &std::path::Path, name: &str) -> Result<Drawing, String> {
    let p = find_shape(dir, name).ok_or_else(|| format!("The shape “{name}” is not in the library."))?;
    let t = std::fs::read_to_string(&p).map_err(|e| format!("The shape could not be read: {e}."))?;
    sd::read(&t).map(|(_, d)| d)
}

/// A library line (`Name: x,y … | ~x,y …`) as strokes on the board.
fn from_library_line(text: &str) -> Result<(String, Drawing), String> {
    let lib = plumspirit_engine::transform::generator::custom::parse_library(text)?;
    let (name, cs) = lib.into_iter().next().ok_or("There is no shape in the text.")?;
    let to = |p: &(f64, f64)| (100.0 + p.0 * 800.0, 100.0 + p.1 * 800.0);
    let strokes = cs.into_iter().map(|c| Stroke::new(Kind::Poly, c.pts.iter().map(to).collect(), !c.open)).collect();
    Ok((name, Drawing { strokes, ..Drawing::default() }))
}

enum DrawerUse {
    Shape { name: String, line: String, recipe: Option<String> },
    Tile { name: String, drawing: String },
}

/// The most a file is read to see whether it is a Spiderweb shape file (Spiderweb's `SHAPE_FILE_MOST`).
const SHAPE_FILE_MOST: u64 = 256 << 20;

impl PlumSpiritApp {
    /// v1.4 (opening Spiderweb files directly): a Spiderweb drawer shape file opens in the Custom Shape Drawer (Save
    /// keeps it in the library). False: not a shape file (open it as anything else).
    pub(super) fn open_spiderweb_shape_file(&mut self, path: &std::path::Path) -> bool {
        let json = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"));
        if !json || std::fs::metadata(path).map_or(true, |m| m.len() > SHAPE_FILE_MOST) {
            return false;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            return false;
        };
        match sd::from_spiderweb_shape(&text) {
            None => false,
            Some(Err(e)) => {
                self.set_status(e, StatusKind::Error);
                true
            }
            Some(Ok((name, d, areas))) => {
                self.open_shape_drawer();
                if let Some(w) = self.shape_drawer.as_mut() {
                    w.checkpoint();
                    w.drawing = d;
                    w.name = name.clone();
                    w.saved_as = None;
                    w.picked.clear();
                    w.dirty = true;
                    w.say(
                        if areas > 0 {
                            "Opened from a Spiderweb shape file. Some area marks were invalid or above the drawing limit."
                        } else {
                            "Opened from a Spiderweb shape file: Save keeps it in the library."
                        },
                        false,
                    );
                }
                self.set_status(
                    format!("Spiderweb shape “{name}” opened in the Custom Shape Drawer."),
                    StatusKind::Info,
                );
                true
            }
        }
    }

    pub(super) fn open_shape_drawer(&mut self) {
        if self.shape_drawer.is_none() {
            self.shape_drawer = Some(ShapeDrawer::new(self.config_dir.as_deref()));
        }
    }

    pub(super) fn shape_drawer_ui(&mut self, ctx: &egui::Context) {
        if self.shape_drawer.is_none() {
            return;
        }
        let dir = self.config_dir.clone();
        let mut open = true;
        let mut use_it = None;
        let mut close = false;
        let Some(w) = self.shape_drawer.as_mut() else {
            return;
        };
        let title = format!(
            "Custom Shape Drawer — {}{}",
            if w.name.trim().is_empty() { "new shape" } else { w.name.trim() },
            if w.dirty { " •" } else { "" }
        );
        egui::Window::new(title)
            .id(egui::Id::new("v14-shape-drawer"))
            .open(&mut open)
            .default_width(900.0)
            .default_height(640.0)
            .resizable(true)
            .show(ctx, |ui| {
                toolbar(ui, w);
                ui.horizontal_top(|ui| {
                    let side = 260.0;
                    let size = (ui.available_width() - side - 16.0)
                        .min(ui.available_height().max(320.0) - 8.0)
                        .clamp(240.0, 1400.0);
                    board(ui, w, size);
                    ui.vertical(|ui| {
                        ui.set_width(side);
                        egui::ScrollArea::vertical().id_salt("drawer-side").max_height(size).show(ui, |ui| {
                            layers(ui, w);
                            ui.separator();
                            if let Some(u) = library(ui, w, dir.as_deref()) {
                                use_it = Some(u);
                            }
                            ui.separator();
                            extras(ui, w, ctx);
                        });
                    });
                });
                if let Some((m, warn)) = &w.message {
                    let t = RichText::new(m.as_str()).small();
                    ui.label(if *warn { t.color(Color32::from_rgb(230, 150, 40)) } else { t.weak() });
                }
                if w.drawing.strokes.iter().any(|s| !s.visible) {
                    ui.label(
                        RichText::new("Some strokes are hidden: they are left out of the shape on the piano roll.")
                            .small()
                            .color(Color32::from_rgb(230, 150, 40)),
                    );
                }
                if let Some(c) = w.confirm.clone() {
                    confirm_row(ui, w, c, dir.as_deref(), &mut close);
                }
            });
        if !open {
            let w = self.shape_drawer.as_mut().unwrap();
            if w.dirty && !w.drawing.strokes.is_empty() {
                w.confirm = Some(Confirm::Discard(After::Close));
            } else {
                close = true;
            }
        }
        if close {
            self.shape_drawer = None;
        }
        match use_it {
            Some(DrawerUse::Shape { name, line, recipe }) => self.use_drawn_shape(&name, &line, recipe),
            Some(DrawerUse::Tile { name, drawing }) => self.use_drawn_tile(&name, drawing),
            None => {}
        }
    }

    /// Opens the Custom Shape generator with the drawn shape picked.
    pub(super) fn use_drawn_shape(&mut self, name: &str, line: &str, recipe: Option<String>) {
        use plumspirit_engine::transform::generator::custom::SPW_SHAPE_DRAWING;
        self.open_tool(GEN);
        if let Some(s) = self.tool.as_mut()
            && s.def.id == GEN
        {
            s.values.set(C25, ParamValue::Bool(true));
            s.values.set(&format!("{C25}.name"), ParamValue::Text(name.to_string()));
            s.values.set(&format!("{C25}.library"), ParamValue::Text(line.to_string()));
            if let Some(recipe) = recipe {
                if !matches!(s.values.get_raw("c33_spiderweb_engine"), Some(ParamValue::Bool(true))) {
                    s.values.set("c33_spiderweb_engine.fill", ParamValue::Choice(1));
                }
                s.values.set("c33_spiderweb_engine", ParamValue::Bool(true));
                s.values.set(SPW_SHAPE_DRAWING, ParamValue::Text(recipe));
            } else {
                s.values.remove(SPW_SHAPE_DRAWING);
            }
            s.invalidate_preview();
            self.set_status(
                format!("“{name}” is ready to preview in the Custom Shape generator. Press Apply to add its notes."),
                StatusKind::Info,
            );
        }
    }

    fn use_drawn_tile(&mut self, name: &str, drawing: String) {
        use plumspirit_engine::transform::generator::custom::{SPW_DRAWN_TILE, SPW_TILE_DRAWING};
        self.open_tool(GEN);
        if let Some(s) = self.tool.as_mut()
            && s.def.id == GEN
        {
            s.values.set("c33_spiderweb_engine", ParamValue::Bool(true));
            s.values.set("c33_spiderweb_engine.tiles", ParamValue::Bool(true));
            s.values.set("c33_spiderweb_engine.tile", ParamValue::Choice(SPW_DRAWN_TILE as u32));
            s.values.set(SPW_TILE_DRAWING, ParamValue::Text(drawing));
            let fill = "c33_spiderweb_engine.fill";
            if matches!(s.values.get_raw(fill), Some(ParamValue::Int(0 | 3) | ParamValue::Choice(0 | 3))) {
                s.values.set(fill, ParamValue::Choice(1));
            }
            self.set_status(format!("“{name}” is the Custom Shape fill tile."), StatusKind::Info);
        }
    }
}

fn toolbar(ui: &mut egui::Ui, w: &mut ShapeDrawer) {
    ui.horizontal_wrapped(|ui| {
        for (t, label, _) in Tool::ALL {
            if ui.selectable_label(w.tool == t, label).clicked() {
                set_tool(w, t);
            }
            if t == Tool::Lasso {
                ui.menu_button("▾", |ui| {
                    if ui.radio(!w.lasso_poly, "Lasso (drag round, let go)").clicked() {
                        w.lasso_poly = false;
                        set_tool(w, Tool::Lasso);
                        ui.close();
                    }
                    if ui
                        .radio(
                            w.lasso_poly,
                            "Polygonal (click its corners; Enter, right-click or the first point closes)",
                        )
                        .clicked()
                    {
                        w.lasso_poly = true;
                        set_tool(w, Tool::Lasso);
                        ui.close();
                    }
                });
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Grid:");
        ui.add(egui::DragValue::new(&mut w.grid).range(4..=64))
            .on_hover_text("Grid squares across the board; new points snap to it (Shift draws freely).");
        ui.label("Mirror:");
        egui::ComboBox::from_id_salt("drawer-mirror")
            .selected_text(w.mirror.name())
            .show_ui(ui, |ui| {
                for m in Mirror::ALL {
                    ui.selectable_value(&mut w.mirror, m, m.name());
                }
            })
            .response
            .on_hover_text("Every new stroke gets mirrored copies across the middle of the board.");
        if ui.add_enabled(!w.undo.is_empty(), egui::Button::new("Undo")).clicked() {
            w.undo();
        }
        if ui.add_enabled(!w.redo.is_empty(), egui::Button::new("Redo")).clicked() {
            w.redo();
        }
        if ui
            .add_enabled(!w.drawing.strokes.is_empty(), egui::Button::new("Clear"))
            .on_hover_text("Removes everything drawn (Undo brings it back).")
            .clicked()
        {
            w.checkpoint();
            w.drawing.strokes.clear();
            w.picked.clear();
        }
        if ui.button("Reset view").clicked() {
            w.zoom = 1.0;
            w.pan = Vec2::ZERO;
        }
    });
    if w.tool == Tool::Area {
        ui.horizontal(|ui| {
            area_color_picker(ui, "drawer-area-color", &mut w.area_color, "Default fill", Some("Empty area"));
            ui.label("Click or drag across enclosed areas.");
        });
    }
}

fn color_slot(ui: &egui::Ui, id: u8) -> Color32 {
    let palette = crate::ui::theme::note_palette(ui.ctx());
    crate::ui::theme::subchannel_color(&palette, u32::from(id), ui.visuals().dark_mode)
}

fn area_color_picker(ui: &mut egui::Ui, id: &str, color: &mut Option<u8>, default: &str, zero: Option<&str>) {
    let label = |c: Option<u8>| match c {
        None => default.to_string(),
        Some(0) => zero.unwrap_or(default).to_string(),
        Some(slot) => format!("Color {slot}"),
    };
    egui::ComboBox::from_id_salt(id).selected_text(label(*color)).show_ui(ui, |ui| {
        ui.selectable_value(color, None, default);
        if let Some(zero) = zero {
            ui.selectable_value(color, Some(0), zero);
        }
        for slot in 1..=15u8 {
            let text = RichText::new(label(Some(slot))).color(color_slot(ui, slot));
            ui.selectable_value(color, Some(slot), text);
        }
    });
}

fn set_tool(w: &mut ShapeDrawer, t: Tool) {
    if w.tool != Tool::Select {
        w.last_tool = w.tool;
    }
    w.tool = t;
    w.pending.clear();
    w.drag = None;
    if let Some(p) = w.picture.as_mut() {
        p.moving = false;
    }
}

/// Board ↔ screen.
#[derive(Clone, Copy)]
struct View {
    rect: Rect,
    size: f32,
    zoom: f32,
    pan: Vec2,
}

impl View {
    fn to_screen(self, p: P) -> Pos2 {
        let s = self.size * self.zoom;
        Pos2::new(
            self.rect.left() + self.pan.x + (p.0 / BOARD) as f32 * s,
            self.rect.bottom() + self.pan.y - (p.1 / BOARD) as f32 * s,
        )
    }

    fn to_board(self, q: Pos2) -> P {
        let s = self.size * self.zoom;
        (
            f64::from((q.x - self.rect.left() - self.pan.x) / s) * BOARD,
            f64::from((self.rect.bottom() + self.pan.y - q.y) / s) * BOARD,
        )
    }
}

fn board(ui: &mut egui::Ui, w: &mut ShapeDrawer, size: f32) {
    let (resp, painter) = ui.allocate_painter(Vec2::splat(size), Sense::click_and_drag());
    let rect = resp.rect;
    let v = View { rect, size, zoom: w.zoom, pan: w.pan };
    let painter = painter.with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, Color32::from_gray(24));
    // The board, its grid and mirror lines.
    let b0 = v.to_screen((0.0, 0.0));
    let b1 = v.to_screen((BOARD, BOARD));
    let brect = Rect::from_two_pos(b0, b1);
    painter.rect_filled(brect, 0.0, Color32::from_gray(34));
    if let Some(p) = &w.picture {
        let r = Rect::from_two_pos(v.to_screen(p.rect.0), v.to_screen(p.rect.1));
        let a = (p.strength.clamp(0.0, 1.0) * 255.0) as u8;
        painter.image(
            p.texture.id(),
            r,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::from_white_alpha(a),
        );
        if p.moving {
            painter.rect_stroke(r, 0.0, Line::new(1.0, Color32::LIGHT_BLUE), egui::StrokeKind::Middle);
        }
    }
    draw_area_colors(ui, w, &painter, brect);
    let step = BOARD / f64::from(w.grid.max(1));
    for k in 0..=w.grid {
        let x = step * f64::from(k);
        let c = Color32::from_gray(if k % 4 == 0 { 60 } else { 46 });
        painter.line_segment([v.to_screen((x, 0.0)), v.to_screen((x, BOARD))], Line::new(1.0, c));
        painter.line_segment([v.to_screen((0.0, x)), v.to_screen((BOARD, x))], Line::new(1.0, c));
    }
    let mid = Color32::from_rgb(40, 170, 160);
    if matches!(w.mirror, Mirror::Horizontal | Mirror::Both) {
        painter.line_segment([v.to_screen((500.0, 0.0)), v.to_screen((500.0, BOARD))], Line::new(1.5, mid));
    }
    if matches!(w.mirror, Mirror::Vertical | Mirror::Both) {
        painter.line_segment([v.to_screen((0.0, 500.0)), v.to_screen((BOARD, 500.0))], Line::new(1.5, mid));
    }
    // Strokes.
    for (i, s) in w.drawing.strokes.iter().enumerate() {
        if !s.visible {
            continue;
        }
        let picked = w.picked.contains(&i);
        let col = if picked {
            Color32::from_rgb(255, 210, 80)
        } else if s.locked {
            Color32::from_gray(140)
        } else if s.outline_color != 0 && s.role != StrokeRole::FillBoundary {
            color_slot(ui, s.outline_color)
        } else if s.role == StrokeRole::FillBoundary {
            Color32::from_rgb(170, 170, 170)
        } else {
            Color32::from_rgb(170, 200, 255)
        };
        let mut f: Vec<Pos2> = s.flatten().into_iter().map(|p| v.to_screen(p)).collect();
        if s.is_closed() && f.len() > 2 {
            f.push(f[0]);
        }
        painter.add(egui::Shape::line(f, Line::new(if picked { 2.0 } else { 1.5 }, col)));
        if picked {
            if s.kind == Kind::Curve {
                for k in (0..s.pts.len()).step_by(3) {
                    for h in [k.wrapping_sub(1), k + 1] {
                        if let Some(&q) = s.pts.get(h) {
                            painter
                                .line_segment([v.to_screen(s.pts[k]), v.to_screen(q)], Line::new(1.0, Color32::GRAY));
                        }
                    }
                }
            }
            for &p in &s.pts {
                let c = v.to_screen(p);
                painter.rect_filled(Rect::from_center_size(c, Vec2::splat(6.0)), 0.0, col);
            }
        }
    }
    // Loose ends of open strokes (red dots): Fill closes them straight.
    for (pts, closed) in sd::outlines(&w.drawing) {
        if !closed && pts.len() >= 2 {
            for p in [pts[0], *pts.last().unwrap()] {
                painter.circle_filled(v.to_screen(p), 2.5, Color32::from_rgb(220, 70, 70));
            }
        }
    }
    let shift = ui.input(|i| i.modifiers.shift);
    let ctrl = ui.input(|i| i.modifiers.command);
    let reach = w.reach(size);
    let snap = |w: &ShapeDrawer, p: P, skip: Option<usize>| {
        if shift { sd::clamp(p) } else { sd::snap(&w.drawing, p, w.grid, reach, skip) }
    };
    let at = resp.hover_pos().map(|q| v.to_board(q));
    w.hover = at.map(|p| if w.tool == Tool::Area { p } else { snap(w, p, None) });
    // Zoom (wheel) about the mouse, scroll (middle drag).
    if resp.hovered() {
        let wheel = ui.input(|i| i.smooth_scroll_delta.y);
        if wheel != 0.0
            && let Some(q) = resp.hover_pos()
        {
            let before = v.to_board(q);
            w.zoom = (w.zoom * (1.0 + wheel * 0.002)).clamp(0.25, 16.0);
            let nv = View { zoom: w.zoom, ..v };
            let after = nv.to_screen(before);
            w.pan += q - after;
        }
    }
    if resp.dragged_by(egui::PointerButton::Middle) {
        w.pan += resp.drag_delta();
    }
    // Keys while the mouse is over the board.
    if resp.hovered() {
        keys(ui, w);
    }
    // Right-click: cancel, or finish a polyline.
    if resp.clicked_by(egui::PointerButton::Secondary) {
        if !w.pending.is_empty() {
            w.finish_pending(false);
        } else {
            w.drag = None;
            w.pending.clear();
        }
    }
    let press = resp.drag_started_by(egui::PointerButton::Primary)
        || (resp.clicked_by(egui::PointerButton::Primary) && w.drag.is_none());
    let clicked = resp.clicked_by(egui::PointerButton::Primary);
    let pos = resp.interact_pointer_pos().map(|q| v.to_board(q));
    // The tracing picture moves while "Move / size picture" is on.
    if let Some(pic) = w.picture.as_mut()
        && pic.moving
    {
        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(p) = pos
        {
            w.drag = Some(Drag::Picture { from: p, orig: pic.rect });
        }
        if let (Some(Drag::Picture { from, orig }), Some(p)) = (&w.drag, pos) {
            let (dx, dy) = (p.0 - from.0, p.1 - from.1);
            // Near the top-right corner: size; elsewhere: move.
            if sd::dist(*from, orig.1) < reach * 2.0 {
                pic.rect = (orig.0, (orig.1.0 + dx, orig.1.1 + dy));
            } else {
                pic.rect = ((orig.0.0 + dx, orig.0.1 + dy), (orig.1.0 + dx, orig.1.1 + dy));
            }
        }
        if resp.drag_stopped() {
            w.drag = None;
        }
        return;
    }
    match w.tool {
        Tool::Draw(kind) => draw_input(w, kind, press, clicked, &resp, pos, ctrl, &snap),
        Tool::Select => select_input(w, press, &resp, pos, ctrl, reach, &snap),
        Tool::Area => area_input(w, &resp, press, pos, reach * 3.0 / 8.0),
        Tool::Erase | Tool::Slice | Tool::Lasso => cut_input(w, press, clicked, &resp, pos, reach, &snap),
    }
    // Live previews.
    let ghost = Line::new(1.5, Color32::from_rgb(120, 220, 140));
    let hov = w.hover;
    match &w.drag {
        Some(Drag::Path { start, path }) => {
            let pts: Vec<Pos2> = match w.tool {
                Tool::Draw(Kind::Free) | Tool::Lasso => path.iter().map(|p| v.to_screen(*p)).collect(),
                Tool::Draw(k) => preview(k, *start, *path.last().unwrap_or(start), ctrl)
                    .into_iter()
                    .map(|p| v.to_screen(p))
                    .collect(),
                _ => vec![v.to_screen(*start), v.to_screen(*path.last().unwrap_or(start))],
            };
            painter.add(egui::Shape::line(pts, ghost));
        }
        Some(Drag::Box { start, cur }) => {
            painter.rect_stroke(
                Rect::from_two_pos(v.to_screen(*start), v.to_screen(*cur)),
                0.0,
                Line::new(1.0, Color32::LIGHT_BLUE),
                egui::StrokeKind::Middle,
            );
        }
        _ => {}
    }
    if !w.pending.is_empty() {
        let mut pts: Vec<P> = w.pending.clone();
        if let Some(h) = hov {
            pts.push(h);
        }
        let line: Vec<Pos2> = if w.tool == Tool::Draw(Kind::Arc) && pts.len() == 3 {
            sd::arc_points(pts[0], pts[1], pts[2]).into_iter().map(|p| v.to_screen(p)).collect()
        } else if let Tool::Draw(k) = w.tool
            && k != Kind::Poly
            && k != Kind::Arc
            && pts.len() == 2
        {
            preview(k, pts[0], pts[1], ctrl).into_iter().map(|p| v.to_screen(p)).collect()
        } else {
            pts.iter().map(|p| v.to_screen(*p)).collect()
        };
        painter.add(egui::Shape::line(line, ghost));
    }
    if let Some(h) = hov
        && matches!(w.tool, Tool::Draw(_) | Tool::Slice)
    {
        painter.circle_stroke(v.to_screen(h), 3.0, Line::new(1.0, Color32::from_rgb(190, 120, 255)));
    }
}

fn draw_area_colors(ui: &egui::Ui, w: &mut ShapeDrawer, painter: &egui::Painter, rect: Rect) {
    if (w.tool != Tool::Area && w.drawing.areas.is_empty())
        || w.deform_base.is_some()
        || w.drag.as_ref().is_some_and(|drag| !matches!(drag, Drag::Areas { .. }))
    {
        return;
    }
    if w.area_map.is_none() {
        w.area_map = sd::board_area_map(&w.drawing);
    }
    let Some(map) = w.area_map.as_ref() else {
        return;
    };
    if w.drawing.areas.is_empty() {
        return;
    }
    if w.area_texture.is_none() {
        const SIDE: usize = 256;
        let mut inks = vec![Color32::TRANSPARENT; map.count];
        for mark in &w.drawing.areas {
            if let Some(area) = sd::board_area_at(map, mark.at)
                && let Some(ink) = inks.get_mut(area as usize)
            {
                *ink = if mark.color == 0 {
                    Color32::from_black_alpha(130)
                } else {
                    color_slot(ui, mark.color).gamma_multiply(0.6)
                };
            }
        }
        let mut pixels = Vec::with_capacity(SIDE * SIDE);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let u = (x as f64 + 0.5) / SIDE as f64;
                let v = 1.0 - (y as f64 + 0.5) / SIDE as f64;
                let color = usize::try_from(map.cell(u, v, -1)).ok().and_then(|i| inks.get(i));
                pixels.push(color.copied().unwrap_or(Color32::TRANSPARENT));
            }
        }
        let image = egui::ColorImage::new([SIDE, SIDE], pixels);
        w.area_texture = Some(ui.ctx().load_texture("drawer-area-color", image, egui::TextureOptions::NEAREST));
    }
    if let Some(texture) = &w.area_texture {
        painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
}

fn area_input(w: &mut ShapeDrawer, resp: &egui::Response, press: bool, to: Option<P>, spacing: f64) {
    let (from, mut changed) = match &w.drag {
        Some(Drag::Areas { last, changed }) => (Some(*last), *changed),
        _ if press => (to, false),
        _ => return,
    };
    if let (Some(from), Some(to), Some(map)) = (from, to, w.area_map.as_ref()) {
        let count = (sd::dist(from, to) / spacing.max(1e-6)).ceil().clamp(1.0, 1024.0) as usize;
        let spots = (0..=count).map(|k| sd::lerp(from, to, k as f64 / count as f64));
        match sd::paint_board_areas(map, &w.drawing.areas, spots, w.area_color) {
            Ok(Some(marks)) => {
                if !changed {
                    w.checkpoint_area_edit();
                    changed = true;
                }
                w.drawing.areas = marks;
                w.area_texture = None;
            }
            Ok(None) => {}
            Err(error) => w.say(error, true),
        }
        w.drag = resp.dragged_by(egui::PointerButton::Primary).then_some(Drag::Areas { last: to, changed });
    }
    if resp.drag_stopped() {
        w.drag = None;
    }
}

/// The outline a two-point stroke would have (Ctrl: square / circle).
fn preview(k: Kind, a: P, b: P, ctrl: bool) -> Vec<P> {
    let b = if ctrl && matches!(k, Kind::Square | Kind::Circle) {
        let side = (b.0 - a.0).abs().max((b.1 - a.1).abs());
        (a.0 + side * (b.0 - a.0).signum(), a.1 + side * (b.1 - a.1).signum())
    } else {
        b
    };
    let s = match k {
        Kind::Curve => Stroke::new(Kind::Curve, sd::straight_curve(a, b), false),
        Kind::Square | Kind::Circle => Stroke::new(k, vec![a, b], true),
        _ => Stroke::new(Kind::Line, vec![a, b], false),
    };
    let mut f = s.flatten();
    if s.is_closed() && f.len() > 2 {
        f.push(f[0]);
    }
    f
}

fn two_point(w: &mut ShapeDrawer, k: Kind, a: P, b: P, ctrl: bool) {
    if sd::dist(a, b) < 1e-6 {
        return;
    }
    let pts = preview(k, a, b, ctrl);
    let s = match k {
        Kind::Curve => Stroke::new(Kind::Curve, sd::straight_curve(a, b), false),
        Kind::Square | Kind::Circle => {
            let corner = if ctrl { pts[2] } else { b };
            let c = if k == Kind::Circle {
                // The preview's box corner (Ctrl: equal sides).
                let side = (b.0 - a.0).abs().max((b.1 - a.1).abs());
                if ctrl { (a.0 + side * (b.0 - a.0).signum(), a.1 + side * (b.1 - a.1).signum()) } else { b }
            } else {
                corner
            };
            Stroke::new(k, vec![a, c], true)
        }
        _ => Stroke::new(Kind::Line, vec![a, b], false),
    };
    w.add(s);
    if k == Kind::Curve {
        // Bend it with its handles right away.
        w.tool = Tool::Select;
        w.last_tool = Tool::Draw(Kind::Curve);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_input(
    w: &mut ShapeDrawer, kind: Kind, press: bool, clicked: bool, resp: &egui::Response, pos: Option<P>, ctrl: bool,
    snap: &dyn Fn(&ShapeDrawer, P, Option<usize>) -> P,
) {
    let Some(raw) = pos else {
        return;
    };
    let p = snap(w, raw, None);
    match kind {
        Kind::Poly => {
            if clicked {
                if w.pending.len() >= 3 && sd::dist(p, w.pending[0]) <= w.reach(400.0) {
                    w.finish_pending(true);
                } else if resp.double_clicked() {
                    w.finish_pending(false);
                } else {
                    w.pending.push(p);
                }
            }
        }
        Kind::Arc => {
            if clicked {
                w.pending.push(p);
                if w.pending.len() == 3 {
                    let q = std::mem::take(&mut w.pending);
                    w.add(Stroke::new(Kind::Arc, q, false));
                }
            }
        }
        Kind::Free => {
            if press && w.drag.is_none() {
                w.drag = Some(Drag::Path { start: p, path: vec![raw] });
            } else if let Some(Drag::Path { path, .. }) = w.drag.as_mut()
                && resp.dragged()
                && path.last().is_none_or(|l| sd::dist(*l, raw) >= 2.0)
            {
                path.push(sd::clamp(raw));
            }
            if resp.drag_stopped()
                && let Some(Drag::Path { path, .. }) = w.drag.take()
                && path.len() >= 2
            {
                let closed = path.len() >= 4 && sd::dist(path[0], *path.last().unwrap()) <= 8.0;
                let pts = sd::simplify(&path, closed, 512);
                w.add(Stroke::new(Kind::Free, pts, closed));
            }
        }
        _ => {
            // Drag from start to end, or click the start then the end.
            if resp.drag_started_by(egui::PointerButton::Primary) {
                w.drag = Some(Drag::Path { start: p, path: vec![p] });
            } else if let Some(Drag::Path { path, .. }) = w.drag.as_mut()
                && resp.dragged()
            {
                *path = vec![p];
            }
            if resp.drag_stopped()
                && let Some(Drag::Path { start, path }) = w.drag.take()
            {
                let end = *path.last().unwrap_or(&start);
                if sd::dist(start, end) > 1e-6 {
                    two_point(w, kind, start, end, ctrl);
                } else {
                    w.pending = vec![start];
                }
            } else if clicked && w.drag.is_none() {
                if let Some(&a) = w.pending.first() {
                    w.pending.clear();
                    two_point(w, kind, a, p, ctrl);
                } else {
                    w.pending = vec![p];
                }
            }
        }
    }
}

fn select_input(
    w: &mut ShapeDrawer, press: bool, resp: &egui::Response, pos: Option<P>, ctrl: bool, reach: f64,
    snap: &dyn Fn(&ShapeDrawer, P, Option<usize>) -> P,
) {
    let Some(p) = pos else {
        return;
    };
    if press && w.drag.is_none() {
        // A point of a picked stroke first, then a stroke, then a box.
        let point = w.picked.iter().find_map(|&i| {
            let s = w.drawing.strokes.get(i)?;
            if s.locked || !s.visible {
                return None;
            }
            s.pts.iter().position(|q| sd::dist(*q, p) <= reach).map(|k| (i, k))
        });
        if let Some((stroke, idx)) = point {
            w.checkpoint();
            w.drag = Some(Drag::Point { stroke, idx });
        } else if let Some(i) = sd::hit(&w.drawing, p, reach) {
            if ctrl {
                if let Some(k) = w.picked.iter().position(|&x| x == i) {
                    w.picked.remove(k);
                } else {
                    w.picked.push(i);
                }
            } else if !w.picked.contains(&i) {
                w.picked = vec![i];
            }
            if resp.drag_started() {
                let orig = w.drawing.clone();
                let plan = sd::StrokeMove::new(&orig, &w.picked, w.mirror != Mirror::Off);
                w.checkpoint();
                w.drag = Some(Drag::Move { from: p, orig, plan });
            }
        } else if resp.drag_started() {
            w.drag = Some(Drag::Box { start: p, cur: p });
        } else if !ctrl {
            w.picked.clear();
        }
    }
    let p_snapped = |w: &ShapeDrawer, skip| snap(w, p, skip);
    match w.drag.as_ref() {
        Some(Drag::Point { stroke, idx }) if resp.dragged() => {
            let (stroke, idx) = (*stroke, *idx);
            let q = p_snapped(w, Some(stroke));
            w.drawing.move_point(stroke, idx, q, w.mirror != Mirror::Off);
            w.area_map = None;
            w.area_texture = None;
        }
        Some(Drag::Move { from, orig, plan }) if resp.dragged() => {
            let (dx, dy) = (p.0 - from.0, p.1 - from.1);
            // Whole grid squares unless Shift.
            let step = BOARD / f64::from(w.grid.max(1));
            let free = resp.ctx.input(|i| i.modifiers.shift);
            let (dx, dy) = if free { (dx, dy) } else { ((dx / step).round() * step, (dy / step).round() * step) };
            let mut d = orig.clone();
            plan.apply(&mut d, (dx, dy));
            w.drawing = d;
            w.area_map = None;
            w.area_texture = None;
        }
        Some(Drag::Box { start, .. }) if resp.dragged() => {
            w.drag = Some(Drag::Box { start: *start, cur: p });
        }
        _ => {}
    }
    if resp.drag_stopped() {
        if let Some(Drag::Box { start, cur }) = w.drag.take() {
            let got = sd::in_box(&w.drawing, start, cur);
            if ctrl {
                for i in got {
                    if !w.picked.contains(&i) {
                        w.picked.push(i);
                    }
                }
            } else {
                w.picked = got;
            }
        }
        w.drag = None;
    }
}

fn cut_input(
    w: &mut ShapeDrawer, press: bool, clicked: bool, resp: &egui::Response, pos: Option<P>, reach: f64,
    snap: &dyn Fn(&ShapeDrawer, P, Option<usize>) -> P,
) {
    let Some(raw) = pos else {
        return;
    };
    let p = if w.tool == Tool::Lasso && !w.lasso_poly { sd::clamp(raw) } else { snap(w, raw, None) };
    if w.tool == Tool::Lasso && w.lasso_poly {
        if clicked {
            if w.pending.len() >= 3 && (sd::dist(p, w.pending[0]) <= reach || resp.double_clicked()) {
                w.finish_pending(true);
            } else {
                w.pending.push(p);
            }
        }
        return;
    }
    if w.tool == Tool::Erase && clicked && w.drag.is_none() {
        if let Some(i) = sd::hit(&w.drawing, p, reach) {
            w.checkpoint();
            w.drawing.strokes.remove(i);
            w.picked.clear();
        }
        return;
    }
    if press && w.drag.is_none() && resp.drag_started() {
        w.drag = Some(if w.tool == Tool::Erase {
            Drag::Box { start: p, cur: p }
        } else {
            Drag::Path { start: p, path: vec![p] }
        });
    }
    match w.drag.as_mut() {
        Some(Drag::Box { cur, .. }) if resp.dragged() => *cur = p,
        Some(Drag::Path { path, .. }) if resp.dragged() => {
            if w.tool == Tool::Lasso {
                if path.last().is_none_or(|l| sd::dist(*l, p) >= 2.0) {
                    path.push(p);
                }
            } else {
                *path = vec![p];
            }
        }
        _ => {}
    }
    if !resp.drag_stopped() {
        return;
    }
    let only = (!w.picked.is_empty()).then(|| w.picked.clone());
    match w.drag.take() {
        Some(Drag::Box { start, cur }) => {
            let gone = sd::in_box(&w.drawing, start, cur);
            if !gone.is_empty() {
                w.checkpoint();
                for i in gone.into_iter().rev() {
                    w.drawing.strokes.remove(i);
                }
                w.picked.clear();
            }
        }
        Some(Drag::Path { start, path }) if w.tool == Tool::Slice => {
            let end = *path.last().unwrap_or(&start);
            let mut d = w.drawing.clone();
            let mut n = sd::slice(&mut d, start, end, only.as_deref());
            for m in w.mirror.maps() {
                n += sd::slice(&mut d, m(start), m(end), None);
            }
            if n > 0 {
                w.checkpoint();
                w.drawing = d;
                w.picked.clear();
                w.say(format!("{n} stroke(s) cut."), false);
            }
        }
        Some(Drag::Path { path, .. }) if w.tool == Tool::Lasso && path.len() >= 3 => {
            w.lasso_cut(&path);
        }
        _ => {}
    }
}

fn keys(ui: &egui::Ui, w: &mut ShapeDrawer) {
    let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
    let typing = ui.ctx().egui_wants_keyboard_input();
    if typing {
        return;
    }
    let pressed = |k: egui::Key| ui.input(|i| i.key_pressed(k));
    if ctrl && pressed(egui::Key::Z) {
        if shift {
            w.redo()
        } else {
            w.undo()
        }
        return;
    }
    if ctrl && pressed(egui::Key::Y) {
        w.redo();
        return;
    }
    if ctrl && pressed(egui::Key::A) {
        w.picked = (0..w.drawing.strokes.len())
            .filter(|&i| w.drawing.strokes[i].visible && !w.drawing.strokes[i].locked)
            .collect();
        return;
    }
    if ctrl {
        return;
    }
    for (t, _, k) in Tool::ALL {
        if pressed(k) {
            set_tool(w, t);
        }
    }
    if pressed(egui::Key::Escape) {
        w.pending.clear();
        w.drag = None;
    }
    if pressed(egui::Key::Enter) {
        w.finish_pending(false);
    }
    if pressed(egui::Key::Backspace) {
        w.pending.pop();
    }
    if pressed(egui::Key::Delete) {
        w.delete_picked();
    }
}

type LayerEdit = Option<Box<dyn FnOnce(&mut ShapeDrawer)>>;

fn layer_group_run(strokes: &[Stroke], index: usize) -> std::ops::Range<usize> {
    let group = &strokes[index].group;
    if group.is_empty() {
        return index..index + 1;
    }
    let start = strokes[..index].iter().rposition(|s| s.group != *group).map_or(0, |i| i + 1);
    let end = strokes[index + 1..].iter().position(|s| s.group != *group).map_or(strokes.len(), |i| index + 1 + i);
    start..end
}

fn layer_order_buttons(
    ui: &mut egui::Ui, strokes: &[Stroke], members: &[usize], whole_group: bool, edit: &mut LayerEdit,
) {
    let first = members[0];
    let last = members[members.len() - 1];
    let accepts = |other: Option<&Stroke>| {
        other.is_some_and(|s| whole_group || strokes[first].group.is_empty() || s.group == strokes[first].group)
    };
    for (up, glyph, label, target) in [
        (true, "▲", "Move up", strokes.get(last + 1)),
        (false, "▼", "Move down", first.checked_sub(1).and_then(|i| strokes.get(i))),
    ] {
        if ui.add_enabled(accepts(target), egui::Button::new(glyph).small()).on_hover_text(label).clicked() {
            *edit = Some(Box::new(move |w| w.move_layer_block(first, whole_group, up)));
        }
    }
}

fn layer_visibility_buttons(ui: &mut egui::Ui, strokes: &[Stroke], members: &[usize], edit: &mut LayerEdit) {
    let mut visible = members.iter().any(|&i| strokes[i].visible);
    if ui.checkbox(&mut visible, "").on_hover_text("Shown").changed() {
        let members = members.to_vec();
        *edit = Some(Box::new(move |w| {
            w.checkpoint();
            for &i in &members {
                w.drawing.strokes[i].visible = visible;
            }
            if !visible {
                w.picked.retain(|i| !members.contains(i));
            }
        }));
    }
    let mut locked = members.iter().all(|&i| strokes[i].locked);
    if ui.checkbox(&mut locked, "🔒").on_hover_text("Locked on the board").changed() {
        let members = members.to_vec();
        *edit = Some(Box::new(move |w| {
            w.checkpoint();
            for &i in &members {
                w.drawing.strokes[i].locked = locked;
            }
            if locked {
                w.picked.retain(|i| !members.contains(i));
            }
        }));
    }
}

fn layer_row(ui: &mut egui::Ui, w: &ShapeDrawer, i: usize, edit: &mut LayerEdit) {
    let strokes = &w.drawing.strokes;
    ui.push_id(i, |ui| {
        ui.horizontal(|ui| {
            layer_visibility_buttons(ui, strokes, &[i], edit);
            let row = ui.selectable_label(w.picked.contains(&i), strokes[i].label(i + 1));
            if row.clicked() {
                let add = ui.input(|input| input.modifiers.command);
                *edit = Some(Box::new(move |w| w.pick_layers(&[i], add)));
            }
            if let Some(link) = strokes[i].mirror {
                row.context_menu(|ui| {
                    if ui.button("Unlink mirror").clicked() {
                        *edit = Some(Box::new(move |w| w.unlink_mirror(link.id)));
                        ui.close();
                    }
                });
            }
            layer_order_buttons(ui, strokes, &[i], false, edit);
        });
    });
}

fn layers(ui: &mut egui::Ui, w: &mut ShapeDrawer) {
    ui.label(RichText::new("Layers (top first)").strong());
    let n = w.drawing.strokes.len();
    if n == 0 {
        ui.label(RichText::new("Nothing drawn yet.").small().weak());
        return;
    }
    let mut change: LayerEdit = None;
    let mut groups = std::collections::BTreeMap::<&str, Vec<usize>>::new();
    for (i, s) in w.drawing.strokes.iter().enumerate() {
        if !s.group.is_empty() {
            groups.entry(&s.group).or_default().push(i);
        }
    }
    egui::ScrollArea::vertical().id_salt("drawer-layers").max_height(180.0).show(ui, |ui| {
        for i in (0..n).rev() {
            let s = &w.drawing.strokes[i];
            let Some(members) = groups.get(s.group.as_str()) else {
                layer_row(ui, w, i, &mut change);
                continue;
            };
            if members.last() != Some(&i) {
                continue;
            }
            let id = ui.make_persistent_id(("layer group", &s.group));
            let selection = members.iter().all(|i| w.picked.contains(i));
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
                .show_header(ui, |ui| {
                    layer_visibility_buttons(ui, &w.drawing.strokes, members, &mut change);
                    let row = ui.selectable_label(selection, RichText::new(&s.group).strong());
                    if row.clicked() {
                        let add = ui.input(|input| input.modifiers.command);
                        let members = members.clone();
                        change = Some(Box::new(move |w| w.pick_layers(&members, add)));
                    }
                    row.context_menu(|ui| {
                        if ui.button("Rename group").clicked() {
                            let group = s.group.clone();
                            change = Some(Box::new(move |w| w.group_rename = Some((group.clone(), group))));
                            ui.close();
                        }
                        if ui.button("Add selected strokes").clicked() {
                            let group = s.group.clone();
                            change = Some(Box::new(move |w| w.assign_picked_group(group)));
                            ui.close();
                        }
                    });
                    layer_order_buttons(ui, &w.drawing.strokes, members, true, &mut change);
                })
                .body(|ui| {
                    for &i in members.iter().rev() {
                        layer_row(ui, w, i, &mut change);
                    }
                });
        }
    });
    drop(groups);
    if let Some(f) = change {
        f(w);
    }
    if let Some((old, input)) = w.group_rename.as_mut() {
        let mut keep = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            ui.text_edit_singleline(input);
            keep = ui.button("Rename group").clicked();
            cancel = ui.button("Cancel rename").clicked();
        });
        if keep {
            let old = std::mem::take(old);
            let input = std::mem::take(input);
            w.group_rename = None;
            w.rename_group(&old, &input);
        } else if cancel {
            w.group_rename = None;
        }
    }
    if let [i] = w.picked[..] {
        ui.horizontal(|ui| {
            ui.label("Name:");
            let mut name = w.drawing.strokes[i].name.clone();
            if ui.text_edit_singleline(&mut name).changed() {
                w.drawing.strokes[i].name = name.chars().filter(|c| !c.is_control()).take(64).collect();
                w.dirty = true;
            }
        });
        let s = &w.drawing.strokes[i];
        let (old_role, old_color) = (s.role, s.outline_color);
        let mut role = old_role;
        let mut color = (old_color != 0).then_some(old_color);
        let role_name = |r| match r {
            StrokeRole::OutlineAndFill => "Outline and fill",
            StrokeRole::OutlineOnly => "Outline only",
            StrokeRole::FillBoundary => "Fill boundary",
        };
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("drawer-stroke-role").selected_text(role_name(role)).show_ui(ui, |ui| {
                for r in [StrokeRole::OutlineAndFill, StrokeRole::OutlineOnly, StrokeRole::FillBoundary] {
                    ui.selectable_value(&mut role, r, role_name(r));
                }
            });
            if role != StrokeRole::FillBoundary {
                area_color_picker(ui, "drawer-outline-color", &mut color, "Default outline color", None);
            }
        });
        if role != old_role || color.unwrap_or(0) != old_color {
            w.checkpoint();
            let s = &mut w.drawing.strokes[i];
            s.role = role;
            s.outline_color = color.unwrap_or(0);
        }
    }
    if let [i] = w.picked[..]
        && w.drawing.strokes[i].kind == Kind::Free
    {
        let mut lv = w.drawing.strokes[i].smooth;
        let r = ui
            .add(egui::Slider::new(&mut lv, 0..=100).text("Smooth"))
            .on_hover_text("Freehand made perfect: higher turns a wobbly loop into a circle, ellipse, square, rectangle or polygon, and a wobbly line into straight lines (0 = as drawn; the drawing is kept).");
        if r.drag_started() || (r.changed() && !r.dragged()) {
            w.checkpoint();
        }
        if r.changed() {
            w.drawing.strokes[i].smooth = lv;
            w.dirty = true;
        }
    }
    ui.horizontal_wrapped(|ui| {
        let any = !w.picked.is_empty();
        if ui.add_enabled(any, egui::Button::new("Group strokes")).clicked() {
            w.group_picked();
        }
        let grouped = w.picked.iter().any(|&i| !w.drawing.strokes[i].group.is_empty());
        if ui.add_enabled(grouped, egui::Button::new("Ungroup")).clicked() {
            w.ungroup_picked();
        }
        if ui.add_enabled(any, egui::Button::new("Delete")).clicked() {
            w.delete_picked();
        }
        if ui.add_enabled(any, egui::Button::new("Flip ↔")).clicked() {
            transform_picked(w, |c, p| (2.0 * c.0 - p.0, p.1), true);
        }
        if ui.add_enabled(any, egui::Button::new("Flip ↕")).clicked() {
            transform_picked(w, |c, p| (p.0, 2.0 * c.1 - p.1), true);
        }
        if ui.add_enabled(any, egui::Button::new("Turn 90°")).clicked() {
            transform_picked(w, |c, p| (c.0 - (p.1 - c.1), c.1 + (p.0 - c.0)), false);
        }
        if ui.add_enabled(any, egui::Button::new("Duplicate")).clicked() {
            w.checkpoint();
            let copies: Vec<Stroke> = w
                .picked
                .iter()
                .filter_map(|&i| w.drawing.strokes.get(i).cloned())
                .map(|mut s| {
                    s.group.clear();
                    s.mirror = None;
                    s.pts = s.pts.iter().map(|p| sd::clamp((p.0 + 20.0, p.1 - 20.0))).collect();
                    s
                })
                .collect();
            let start = w.drawing.strokes.len();
            w.drawing.strokes.extend(copies);
            w.picked = (start..w.drawing.strokes.len()).collect();
        }
    });
}

fn transform_picked(w: &mut ShapeDrawer, f: fn(P, P) -> P, rigid: bool) {
    let Some((lo, hi)) = sd::bounds(&w.drawing, &w.picked) else {
        return;
    };
    let c = ((lo.0 + hi.0) / 2.0, (lo.1 + hi.1) / 2.0);
    w.checkpoint();
    let picked = w.picked.clone();
    let carried = sd::AreaCarry::for_strokes(&w.drawing, &picked);
    sd::map_strokes(&mut w.drawing, &picked, &carried, &|p| sd::clamp(f(c, p)), rigid);
}

/// The library: returns the shape to use on the piano roll.
fn library(ui: &mut egui::Ui, w: &mut ShapeDrawer, dir: Option<&std::path::Path>) -> Option<DrawerUse> {
    let mut out = None;
    ui.label(RichText::new("Shape library").strong());
    ui.horizontal(|ui| {
        ui.label("Name:");
        ui.add(egui::TextEdit::singleline(&mut w.name).desired_width(150.0).hint_text("Shape 1"));
    });
    let Some(dir) = dir else {
        ui.label(RichText::new("The library needs a settings folder.").small().weak());
        return use_row(ui, w);
    };
    egui::ScrollArea::vertical().id_salt("drawer-lib").max_height(140.0).show(ui, |ui| {
        if w.library.is_empty() && w.lib_folders.is_empty() {
            ui.label(RichText::new("No saved shapes yet.").small().weak());
        }
        // (the top's shapes, then each folder's in a section of its own)
        let folder_of = |w: &ShapeDrawer, n: &str| {
            w.shape_index.get(&n.to_lowercase()).map(|(_, folder)| folder.clone()).unwrap_or_default()
        };
        let row = |ui: &mut egui::Ui, w: &mut ShapeDrawer, n: String| {
            let r = ui.selectable_label(w.lib_pick.as_deref() == Some(n.as_str()), n.as_str());
            let r = r.on_hover_ui(|ui| {
                if let Some(thumbnail) = w.library_thumbnail(&n) {
                    thumbnail.show(ui);
                } else {
                    ui.label("No visible strokes");
                }
            });
            if r.clicked() {
                w.lib_pick = Some(n.clone());
                w.rename_to = n.clone();
            }
            if r.double_clicked() {
                ask_open(w, dir, n);
            }
        };
        for n in w.library.clone() {
            if folder_of(w, &n).is_empty() {
                row(ui, w, n);
            }
        }
        for f in w.lib_folders.clone() {
            let depth = f.matches('/').count();
            let label = format!("{}📁 {}", "    ".repeat(depth), f.rsplit('/').next().unwrap_or(&f));
            egui::CollapsingHeader::new(label).id_salt(("drawer-folder", f.clone())).show(ui, |ui| {
                let here: Vec<String> = w.library.iter().filter(|n| folder_of(w, n) == f).cloned().collect();
                if here.is_empty() {
                    ui.label(RichText::new("Empty").small().weak());
                }
                for n in here {
                    row(ui, w, n);
                }
            });
        }
    });
    // v1.4 (S13): library folders.
    ui.horizontal_wrapped(|ui| {
        ui.label("Folder:");
        egui::ComboBox::from_id_salt("drawer-lib-folder")
            .selected_text(if w.lib_folder.is_empty() { "(top)".to_string() } else { w.lib_folder.clone() })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut w.lib_folder, String::new(), "(top)");
                for f in w.lib_folders.clone() {
                    ui.selectable_value(&mut w.lib_folder, f.clone(), f);
                }
            })
            .response
            .on_hover_text("New shapes are saved in this folder; Move here moves the picked shape into it.");
        if ui.add_enabled(w.lib_pick.is_some(), egui::Button::new("Move here")).clicked()
            && let Some(n) = w.lib_pick.clone()
        {
            match move_shape(dir, &n, &w.lib_folder.clone()) {
                Ok(()) => {
                    let to =
                        if w.lib_folder.is_empty() { "the top".to_string() } else { format!("“{}”", w.lib_folder) };
                    w.say(format!("Moved “{n}” to {to}."), false);
                    w.refresh(Some(dir));
                }
                Err(e) => w.say(e, true),
            }
        }
        let can_delete = !w.lib_folder.is_empty()
            && std::fs::read_dir(folder_path(dir, &w.lib_folder)).is_ok_and(|mut rd| rd.next().is_none());
        if ui
            .add_enabled(can_delete, egui::Button::new("Delete folder"))
            .on_hover_text("Deletes the chosen folder when it is empty.")
            .clicked()
        {
            match std::fs::remove_dir(folder_path(dir, &w.lib_folder)) {
                Ok(()) => {
                    w.say(format!("Deleted the folder “{}”.", w.lib_folder), false);
                    w.lib_folder.clear();
                    w.refresh(Some(dir));
                }
                Err(e) => w.say(format!("The folder could not be deleted: {e}."), true),
            }
        }
    });
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut w.folder_name).desired_width(120.0).hint_text("New folder"));
        if ui
            .add_enabled(!w.folder_name.trim().is_empty(), egui::Button::new("New folder"))
            .on_hover_text("Makes a folder inside the chosen one.")
            .clicked()
        {
            match new_folder(dir, &w.lib_folder.clone(), &w.folder_name.clone()) {
                Ok(rel) => {
                    w.say(format!("Made the folder “{rel}”."), false);
                    w.lib_folder = rel;
                    w.folder_name.clear();
                    w.refresh(Some(dir));
                }
                Err(e) => w.say(e, true),
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Save")
            .on_hover_text("Keeps the drawing in the library under its name (a new shape goes into the chosen folder).")
            .clicked()
        {
            save(w, dir, false);
        }
        if ui.button("New").clicked() {
            if w.dirty && !w.drawing.strokes.is_empty() {
                w.confirm = Some(Confirm::Discard(After::New));
            } else {
                do_after(w, dir, After::New);
            }
        }
        let pick = w.lib_pick.clone();
        if ui.add_enabled(pick.is_some(), egui::Button::new("Open")).clicked()
            && let Some(n) = pick.clone()
        {
            ask_open(w, dir, n);
        }
        if ui.add_enabled(pick.is_some(), egui::Button::new("Delete…")).clicked()
            && let Some(n) = pick.clone()
        {
            w.confirm = Some(Confirm::Delete(n));
        }
    });
    if let Some(old) = w.lib_pick.clone() {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut w.rename_to).desired_width(150.0));
            if ui.button("Rename").clicked() {
                match rename(dir, &old, &w.rename_to, &w.library) {
                    Ok(n) => {
                        if w.saved_as.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&old)) {
                            w.saved_as = Some(n.clone());
                            w.name = n.clone();
                        }
                        w.lib_pick = Some(n.clone());
                        w.say(format!("Renamed to “{n}”."), false);
                        w.refresh(Some(dir));
                    }
                    Err(e) => w.say(e, true),
                }
            }
        });
    }
    if let Some(u) = use_row(ui, w) {
        out = Some(u);
    }
    out
}

fn use_row(ui: &mut egui::Ui, w: &mut ShapeDrawer) -> Option<DrawerUse> {
    if ui
        .add_enabled(!w.drawing.strokes.is_empty(), egui::Button::new("Use on the piano roll"))
        .on_hover_text("Send the current drawing to Custom Shape, keeping its placement and generator settings. Apply adds the previewed notes in one Undo step. Save keeps a library copy.")
        .clicked()
    {
        let picked = w.entry().and_then(|(name, line)| {
            let recipe = if w.drawing.has_fill_details() {
                use plumspirit_engine::transform::generator::custom::SPW_TILE_DRAWING_BYTES;
                let text = sd::fitted_spiderweb_drawing(&w.drawing, &name)?.to_text();
                if text.len() > SPW_TILE_DRAWING_BYTES {
                    return Err("The drawing is too large to keep its fill details in a tool preset.".into());
                }
                Some(text)
            } else {
                None
            };
            Ok(DrawerUse::Shape { name, line, recipe })
        });
        match picked {
            Ok(shape) => return Some(shape),
            Err(m) => w.say(m, true),
        }
    }
    if ui
        .add_enabled(!w.drawing.strokes.is_empty(), egui::Button::new("Use as fill tile"))
        .on_hover_text("Repeats this drawing inside the current Custom Shape. Presets keep a copy of the tile.")
        .clicked()
    {
        use plumspirit_engine::json::Value;
        use plumspirit_engine::transform::generator::custom::SPW_TILE_DRAWING_BYTES;
        let strokes = sd::to_spiderweb_strokes(&w.drawing);
        if strokes.is_empty() {
            w.say("Show at least one stroke to use this drawing as a fill tile.", true);
            return None;
        }
        let name = if w.name.trim().is_empty() { "Drawn tile" } else { w.name.trim() }.to_string();
        let mut tile = Value::obj();
        tile.set("name", Value::Str(name.clone()));
        tile.set("strokes", Value::Arr(strokes));
        let drawing = tile.to_text();
        if drawing.len() > SPW_TILE_DRAWING_BYTES {
            w.say("The drawing is too large to save as a fill tile. Simplify its strokes first.", true);
            return None;
        }
        return Some(DrawerUse::Tile { name, drawing });
    }
    None
}

fn ask_open(w: &mut ShapeDrawer, dir: &std::path::Path, n: String) {
    if w.dirty && !w.drawing.strokes.is_empty() {
        w.confirm = Some(Confirm::Discard(After::Open(n)));
    } else {
        do_after(w, dir, After::Open(n));
    }
}

fn do_after(w: &mut ShapeDrawer, dir: &std::path::Path, a: After) {
    match a {
        After::New => {
            *w = ShapeDrawer {
                grid: w.grid,
                mirror: w.mirror,
                picture: w.picture.take(),
                ..ShapeDrawer::new(Some(dir))
            };
        }
        After::Open(n) => match load_shape(dir, &n) {
            Ok(d) => {
                w.drawing = d;
                w.name = n.clone();
                w.saved_as = Some(n.clone());
                w.dirty = false;
                w.undo.clear();
                w.redo.clear();
                w.picked.clear();
                w.area_map = None;
                w.area_texture = None;
                w.say(format!("Opened “{n}”."), false);
            }
            Err(e) => w.say(e, true),
        },
        After::Close => {}
    }
}

fn save(w: &mut ShapeDrawer, dir: &std::path::Path, overwrite: bool) {
    if w.name.trim().is_empty() {
        let mut k = 1;
        while w.library.iter().any(|n| n.eq_ignore_ascii_case(&format!("Shape {k}"))) {
            k += 1;
        }
        w.name = format!("Shape {k}");
    }
    let name = match sd::clean_name(&w.name) {
        Ok(n) => n,
        Err(e) => return w.say(e, true),
    };
    let ours = w.saved_as.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&name));
    if !overwrite && !ours && w.library.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
        w.confirm = Some(Confirm::Overwrite(name));
        return;
    }
    match save_shape_in(dir, &w.lib_folder.clone(), &name, &w.drawing) {
        Ok(_) => {
            w.name = name.clone();
            w.saved_as = Some(name.clone());
            w.dirty = false;
            w.lib_pick = Some(name.clone());
            w.refresh(Some(dir));
            w.say(format!("Saved “{name}” in the library."), false);
        }
        Err(e) => w.say(e, true),
    }
}

/// Renames a saved shape (its file follows the name); refused when the new name is taken or not a name.
fn rename(dir: &std::path::Path, old: &str, new: &str, names: &[String]) -> Result<String, String> {
    let new = sd::clean_name(new)?;
    if !new.eq_ignore_ascii_case(old) && names.iter().any(|n| n.eq_ignore_ascii_case(&new)) {
        return Err(format!("The library already has a shape named “{new}”."));
    }
    let from = find_shape(dir, old).ok_or_else(|| format!("The shape “{old}” is not in the library."))?;
    let d = load_shape(dir, old)?;
    let to = save_shape_as_new(dir, &new, &d, &from)?;
    if to != from {
        std::fs::remove_file(&from).map_err(|e| format!("The old file could not be removed: {e}."))?;
    }
    Ok(new)
}

fn save_shape_as_new(
    dir: &std::path::Path, name: &str, d: &Drawing, replacing: &std::path::Path,
) -> Result<PathBuf, String> {
    // (in the folder of the shape it replaces)
    let folder = replacing.parent().map(std::path::Path::to_path_buf).unwrap_or_else(|| dir.join("shapes"));
    let mut p = folder.join(format!("{}.{EXT}", sd::file_stem(name)));
    let mut k = 2;
    while p.exists() && p != replacing {
        p = folder.join(format!("{} ({k}).{EXT}", sd::file_stem(name)));
        k += 1;
    }
    let tmp = p.with_extension(format!("{EXT}.tmp"));
    std::fs::write(&tmp, sd::write(d, name)).map_err(|e| format!("The shape could not be saved: {e}."))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("The shape could not be saved: {e}."))?;
    Ok(p)
}

fn confirm_row(ui: &mut egui::Ui, w: &mut ShapeDrawer, c: Confirm, dir: Option<&std::path::Path>, close: &mut bool) {
    let text = match &c {
        Confirm::Overwrite(n) => {
            format!("The library already has “{n}”. Replace it with this drawing?")
        }
        Confirm::Delete(n) => {
            format!("Delete “{n}” from the library? This cannot be undone (shapes already placed stay as they are).")
        }
        Confirm::Discard(_) => "The drawing has changes that are not saved. Throw them away?".to_string(),
    };
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(text).color(Color32::from_rgb(230, 150, 40)));
        if ui.button("Yes").clicked() {
            w.confirm = None;
            match c {
                Confirm::Overwrite(_) => {
                    if let Some(d) = dir {
                        save(w, d, true);
                    }
                }
                Confirm::Delete(n) => {
                    if let Some(d) = dir {
                        match find_shape(d, &n).map(std::fs::remove_file) {
                            Some(Ok(())) => {
                                w.say(format!("Deleted “{n}”."), false);
                                if w.saved_as.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&n)) {
                                    w.saved_as = None;
                                    w.dirty = true;
                                }
                                w.lib_pick = None;
                                w.refresh(Some(d));
                            }
                            Some(Err(e)) => w.say(format!("The shape could not be deleted: {e}."), true),
                            None => w.say(format!("The shape “{n}” is not in the library."), true),
                        }
                    }
                }
                Confirm::Discard(After::Close) => *close = true,
                Confirm::Discard(a) => {
                    if let Some(d) = dir {
                        do_after(w, d, a);
                    } else if a == After::New {
                        *w = ShapeDrawer::new(None);
                    }
                }
            }
        }
        if ui.button("No").clicked() {
            w.confirm = None;
        }
    });
}

/// Deform, the tracing picture, export and import.
fn extras(ui: &mut egui::Ui, w: &mut ShapeDrawer, ctx: &egui::Context) {
    ui.collapsing("Deform", |ui| {
        ui.horizontal(|ui| {
            for d in Deform::ALL {
                if ui.selectable_label(w.deform.0 == d, d.name()).clicked() {
                    w.deform.0 = d;
                }
            }
        });
        let changed = ui
            .add(egui::Slider::new(&mut w.deform.1, -100.0..=100.0).text("%"))
            .on_hover_text("Live on the board (the picked strokes, or everything shown). Undo goes back to before.")
            .changed();
        if changed {
            if w.deform_base.is_none() {
                let drawing = w.drawing.clone();
                let picked = w.picked.clone();
                let carried = if picked.is_empty() {
                    sd::AreaCarry::all(&drawing)
                } else {
                    sd::AreaCarry::for_strokes(&drawing, &picked)
                };
                w.checkpoint();
                w.deform_base = Some(DeformBase { drawing, picked, carried });
            }
            if let Some(base) = &w.deform_base {
                let mut d = base.drawing.clone();
                sd::deform(&mut d, &base.picked, &base.carried, w.deform.0, w.deform.1);
                w.drawing = d;
            }
        }
        if ui.button("Done").on_hover_text("Keeps the deformed drawing; the slider starts again from it.").clicked() {
            w.deform_base = None;
        }
    });
    ui.collapsing("Tracing picture", |ui| {
        if ui.button("Open picture…").clicked()
            && let Some(path) = crate::app::files::pick_picture()
        {
            match crate::app::image_midi::decode(&path) {
                Ok(img) => {
                    // At most 1024 pixels across: it is only a guide.
                    let k = (img.w.max(img.h) as f64 / 1024.0).max(1.0);
                    let (tw, th) = (((img.w as f64) / k).max(1.0) as usize, ((img.h as f64) / k).max(1.0) as usize);
                    let mut px = Vec::with_capacity(tw * th * 4);
                    for y in 0..th {
                        for x in 0..tw {
                            let sx = ((x as f64 * k) as u32).min(img.w - 1);
                            let sy = ((y as f64 * k) as u32).min(img.h - 1);
                            px.extend_from_slice(&img.px[(sy * img.w + sx) as usize]);
                        }
                    }
                    let image = egui::ColorImage::from_rgba_unmultiplied([tw, th], &px);
                    let texture = ctx.load_texture("plumspirit-drawer-picture", image, egui::TextureOptions::LINEAR);
                    let aspect = th as f64 / tw as f64;
                    let (ww, hh) = if aspect <= 1.0 { (BOARD, BOARD * aspect) } else { (BOARD / aspect, BOARD) };
                    w.picture =
                        Some(Picture { texture, rect: ((0.0, BOARD - hh), (ww, BOARD)), strength: 0.3, moving: false });
                }
                Err(e) => w.say(e, true),
            }
        }
        if let Some(p) = w.picture.as_mut() {
            ui.add(egui::Slider::new(&mut p.strength, 0.0..=1.0).text("Picture strength"));
            ui.checkbox(&mut p.moving, "Move / size picture")
                .on_hover_text("Drag the picture to move it; drag near its top-right corner to size it.");
            if ui.button("Remove picture").clicked() {
                w.picture = None;
            }
        }
        ui.label(RichText::new("Only a guide: never saved in the shape.").small().weak());
    });
    ui.collapsing("Share", |ui| {
        if ui
            .button("Copy drawing as text")
            .on_hover_text("The whole drawing (strokes, names, hidden and locked ones) as text to share.")
            .clicked()
        {
            let name = if w.name.trim().is_empty() { "Shape" } else { w.name.trim() };
            ctx.copy_text(sd::write(&w.drawing, name));
            w.say("The drawing is on the clipboard.", false);
        }
        if ui
            .button("Copy library line")
            .on_hover_text("The line the Custom Shape generator's library uses (Name: x,y …).")
            .clicked()
        {
            match w.entry() {
                Ok((_, line)) => {
                    ctx.copy_text(line);
                    w.say("The library line is on the clipboard.", false);
                }
                Err(e) => w.say(e, true),
            }
        }
        if ui
            .button("Copy Spiderweb share code")
            .on_hover_text(
                "The drawing as a Spiderweb share code (SPIDERWEB1: …): paste it into Spiderweb's drawer or back here.",
            )
            .clicked()
        {
            let name = if w.name.trim().is_empty() { "Shape" } else { w.name.trim() };
            match sd::drawing_share_code(&w.drawing, name) {
                Ok(code) => {
                    ctx.copy_text(code);
                    w.say("The Spiderweb share code is on the clipboard.", false);
                }
                Err(e) => w.say(e, true),
            }
        }
        ui.add(
            egui::TextEdit::multiline(&mut w.import_text)
                .desired_rows(2)
                .hint_text("Paste a drawing, a library line or a Spiderweb share code here"),
        );
        if ui.add_enabled(!w.import_text.trim().is_empty(), egui::Button::new("Import")).clicked() {
            let t = w.import_text.trim().to_string();
            // v1.4 (S43): a Spiderweb share code of a drawing, or a Spiderweb shape file's text, comes in too.
            let spw = sd::drawing_from_share_code(&t).or_else(|| sd::from_spiderweb_shape(&t));
            let got = if let Some(r) = spw {
                r
            } else if t.starts_with("PlumSpirit drawing ") {
                sd::read(&t).map(|(name, drawing)| (name, drawing, 0))
            } else {
                from_library_line(&t).map(|(name, drawing)| (name, drawing, 0))
            };
            match got {
                Ok((name, d, omitted)) => {
                    w.checkpoint();
                    w.drawing = d;
                    w.name = name;
                    w.saved_as = None;
                    w.picked.clear();
                    w.import_text.clear();
                    if omitted == 0 {
                        w.say("Imported: Save keeps it in the library.", false);
                    } else {
                        w.say(format!("Imported with {omitted} invalid or over-limit area marks omitted."), true);
                    }
                }
                Err(e) => w.say(e, true),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let p = std::env::temp_dir().join(format!("plum-v14-drawer-{}-{}", std::process::id(), rand_tag()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn rand_tag() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        N.fetch_add(1, Ordering::Relaxed)
    }

    fn heart() -> Drawing {
        Drawing {
            strokes: vec![
                Stroke::new(Kind::Poly, vec![(500.0, 0.0), (0.0, 600.0), (250.0, 1000.0), (500.0, 800.0)], false),
                Stroke::new(Kind::Poly, vec![(500.0, 800.0), (750.0, 1000.0), (1000.0, 600.0), (500.0, 0.0)], false),
            ],
            ..Drawing::default()
        }
    }

    #[test]
    fn the_library_saves_reopens_renames_and_deletes_shapes() {
        let dir = temp();
        let first = save_shape_in(&dir, "", "Heart", &heart()).unwrap();
        let odd = save_shape_in(&dir, "", "Spiky*Star?", &heart()).unwrap();
        assert_eq!(list_shapes(&dir), ["Heart", "Spiky*Star?"]);
        assert!(odd.ends_with("shapes/Spiky_Star_.psdraw"));
        assert_eq!(load_shape(&dir, "heart").unwrap(), heart());
        // Saving again replaces the same file (no second copy).
        let mut d = heart();
        d.strokes.pop();
        save_shape_in(&dir, "", "Heart", &d).unwrap();
        assert_eq!(list_shapes(&dir).len(), 2);
        assert_eq!(load_shape(&dir, "Heart").unwrap(), d);
        // Rename: taken names are refused; the file follows the name.
        let names = list_shapes(&dir);
        assert!(rename(&dir, "Heart", "spiky*star?", &names).is_err());
        assert_eq!(rename(&dir, "Heart", "Love", &names).unwrap(), "Love");
        assert_eq!(list_shapes(&dir), ["Love", "Spiky*Star?"]);
        assert!(!first.exists());
        // Two names with one file name both keep a file.
        save_shape_in(&dir, "", "Spiky?Star*", &heart()).unwrap();
        assert_eq!(list_shapes(&dir).len(), 3);
        std::fs::remove_file(find_shape(&dir, "Love").unwrap()).unwrap();
        assert_eq!(list_shapes(&dir).len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_library_line_imports_as_strokes_and_round_trips() {
        let (name, d) = from_library_line("Bow: 0,0 1000,0 500,500 | ~0,1000 1000,1000").unwrap();
        assert_eq!(name, "Bow");
        assert_eq!(d.strokes.len(), 2);
        assert!(d.strokes[0].closed && !d.strokes[1].closed);
        let back = sd::library_entry(&d, &name, 100).unwrap();
        assert_eq!(back, "Bow: 0,0 1000,0 500,500 | ~0,1000 1000,1000");
        assert!(from_library_line("nonsense").is_err());
    }

    #[test]
    fn a_colored_drawer_shape_opens_the_fill_engine_and_plain_shapes_clear_the_snapshot() {
        let mut h = super::super::test_support::Harness::new(plumspirit_engine::model::PlumDocument::new_project(
            "Area test".into(),
            plumspirit_engine::model::Bpm::DEFAULT,
            960,
        ));
        h.app.open_shape_drawer();
        let w = h.app.shape_drawer.as_mut().unwrap();
        w.drawing = heart();
        w.drawing.areas.push(sd::AreaMark { at: (500.0, 500.0), color: 3 });
        assert!(h.click_text(egui::vec2(1600.0, 1050.0), "Use on the piano roll"));
        let s = h.app.tool.as_ref().unwrap();
        assert_eq!(s.values.get_raw("c33_spiderweb_engine"), Some(&ParamValue::Bool(true)));
        let key = plumspirit_engine::transform::generator::custom::SPW_SHAPE_DRAWING;
        assert!(matches!(s.values.get_raw(key), Some(ParamValue::Text(recipe)) if recipe.contains("areas")));

        h.app.use_drawn_shape("Plain", "Plain: 0,0 1000,0 500,1000", None);
        assert!(h.app.tool.as_ref().unwrap().values.get_raw(key).is_none());
    }

    #[test]
    fn the_polygonal_lasso_cuts_and_picks_and_mirrors() {
        let mut w = ShapeDrawer::new(None);
        w.drawing = Drawing {
            strokes: vec![Stroke::new(Kind::Line, vec![(0.0, 500.0), (1000.0, 500.0)], false)],
            ..Drawing::default()
        };
        w.mirror = Mirror::Horizontal;
        w.tool = Tool::Lasso;
        w.lasso_poly = true;
        w.pending = vec![(100.0, 400.0), (300.0, 400.0), (300.0, 600.0), (100.0, 600.0)];
        w.finish_pending(true);
        // Cut at 100, 300 and (mirrored) 700, 900: five pieces, two picked.
        assert_eq!(w.drawing.strokes.len(), 5);
        assert_eq!(w.picked.len(), 2);
        assert_eq!(w.tool, Tool::Select);
        w.undo();
        assert_eq!(w.drawing.strokes.len(), 1);
    }

    #[test]
    fn drawing_strokes_mirrors_and_undoes() {
        let mut w = ShapeDrawer::new(None);
        w.mirror = Mirror::Horizontal;
        w.add(Stroke::new(Kind::Line, vec![(100.0, 100.0), (300.0, 500.0)], false));
        assert_eq!(w.drawing.strokes.len(), 2);
        assert_eq!(w.drawing.strokes[1].pts, [(900.0, 100.0), (700.0, 500.0)]);
        let link = w.drawing.strokes[0].mirror.unwrap().id;
        assert_eq!(w.drawing.strokes[1].mirror.unwrap().id, link);
        w.unlink_mirror(link);
        assert!(w.drawing.strokes.iter().all(|s| s.mirror.is_none()));
        w.undo();
        assert!(w.drawing.strokes.iter().all(|s| s.mirror.unwrap().id == link));
        w.undo();
        assert!(w.drawing.strokes.is_empty());
        w.redo();
        assert_eq!(w.drawing.strokes.len(), 2);
        w.picked = vec![0, 1];
        w.delete_picked();
        assert!(w.drawing.strokes.is_empty());
        // The heart: two open halves make one closed outline for the generator.
        w.drawing = heart();
        w.name = "My heart".into();
        let (name, line) = w.entry().unwrap();
        assert_eq!(name, "My heart");
        assert!(!line.contains('~'), "{line}");
    }

    #[test]
    fn the_layer_list_groups_nonadjacent_strokes_and_ungroups_with_undo() {
        use super::super::test_support::Harness;
        use crate::app::commands::Command;
        let mut h = Harness::new(plumspirit_engine::model::PlumDocument::new_project(
            "layers".into(),
            plumspirit_engine::model::Bpm::DEFAULT,
            960,
        ));
        assert!(h.command(Command::ShapeDrawer));
        let w = h.app.shape_drawer.as_mut().unwrap();
        w.drawing = heart();
        w.drawing.strokes.push(Stroke::new(Kind::Line, vec![(200.0, 100.0), (700.0, 200.0)], false));
        for (s, name) in w.drawing.strokes.iter_mut().zip(["A", "B", "C"]) {
            s.name = name.into();
        }
        w.picked = vec![0, 2];
        let size = egui::vec2(1600.0, 1100.0);
        assert!(h.click_text(size, "Group strokes"));
        let names = |w: &ShapeDrawer| w.drawing.strokes.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        let w = h.app.shape_drawer.as_ref().unwrap();
        assert_eq!(names(w), ["B", "A", "C"]);
        assert_eq!(w.picked, [1, 2]);
        assert!(h.click_text(size, "Group 1"));
        let w = h.app.shape_drawer.as_mut().unwrap();
        assert_eq!(w.picked, [1, 2]);
        w.move_layer_block(1, true, false);
        assert_eq!(names(w), ["A", "C", "B"]);
        assert_eq!(w.picked, [0, 1]);
        w.rename_group("Group 1", "Frame");
        assert!(h.click_text(size, "Ungroup"));
        let w = h.app.shape_drawer.as_mut().unwrap();
        assert!(w.drawing.strokes.iter().all(|s| s.group.is_empty()));
        w.undo();
        assert_eq!(names(w), ["A", "C", "B"]);
        assert_eq!(w.drawing.strokes[0].group, "Frame");
        assert_eq!(w.drawing.strokes[1].group, "Frame");
        w.redo();
        assert!(w.drawing.strokes.iter().all(|s| s.group.is_empty()));
    }

    #[test]
    fn use_on_the_piano_roll_opens_the_generator_with_the_shape() {
        use super::super::test_support::Harness;
        use crate::app::commands::Command;
        let mut h = Harness::new(plumspirit_engine::model::PlumDocument::new_project(
            "d".into(),
            plumspirit_engine::model::Bpm::DEFAULT,
            960,
        ));
        assert!(h.command(Command::ShapeDrawer));
        // The window draws (board, layers, library) without a settings folder.
        h.app_frame(egui::vec2(1600.0, 1000.0), 1.0);
        let w = h.app.shape_drawer.as_mut().unwrap();
        w.drawing = heart();
        w.name = "Heart 2".into();
        let (name, line) = w.entry().unwrap();
        h.app.use_drawn_shape(&name, &line, None);
        let s = h.app.tool.as_ref().expect("the generator is open");
        assert_eq!(s.def.id, GEN);
        assert_eq!(s.values.get_raw(C25), Some(&ParamValue::Bool(true)));
        assert_eq!(s.values.get_raw(&format!("{C25}.name")), Some(&ParamValue::Text("Heart 2".into())));
        h.app_frame(egui::vec2(1600.0, 1000.0), 1.0);
    }

    #[test]
    fn generator_preview_follows_snap_and_drawer_replacement_keeps_its_box() {
        use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument, Snap};
        let mut doc = PlumDocument::new_project("Shape replacement".into(), Bpm::DEFAULT, 960);
        // Give the track an editable primary clip and existing music to preserve.
        let original = NoteRecord::new(0, 240, NoteAttrs::new(48, 100, 0, 64, NoteOffKind::NoteOff).unwrap());
        doc.track_mut(0).unwrap().notes.insert(original, false).unwrap();
        let mut h = super::super::test_support::Harness::new(doc);
        let size = egui::vec2(1600.0, 1050.0);
        h.app.roll.snap = Snap::Sixteenth;
        h.app.time_selection = Some((1200, 5400));
        h.app.use_drawn_shape("A", "A: 0,0 500,1000 1000,0", None);
        let tool = h.app.tool.as_mut().unwrap();
        tool.values.set("gen.place", ParamValue::Choice(1));
        tool.values.set("gen.low", ParamValue::Int(54));
        tool.values.set("gen.high", ParamValue::Int(69));
        let box_settings = tool.values.clone();
        h.app_frame(size, 1.0);
        let before = h.app.tool.as_ref().unwrap().run.as_ref().unwrap().clone();
        h.app.roll.snap = Snap::ThirtySecond;
        h.app_frame(size, 1.0);
        let after_snap = h.app.tool.as_ref().unwrap().run.as_ref().unwrap().clone();
        assert_ne!(before.notes, after_snap.notes);

        h.app.use_drawn_shape("B", "B: 0,500 500,1000 1000,500 500,0", None);
        h.app_frame(size, 1.0);
        let tool = h.app.tool.as_ref().unwrap();
        for k in ["gen.place", "gen.low", "gen.high", "gen.sub"] {
            assert_eq!(tool.values.get_raw(k), box_settings.get_raw(k));
        }
        assert_eq!(h.app.time_selection, Some((1200, 5400)));
        let preview = tool.run.as_ref().unwrap().clone();
        assert_ne!(preview.notes, after_snap.notes);
        h.app.apply_tool(&h.ctx);
        let read = |h: &super::super::test_support::Harness| {
            let mut notes: Vec<_> = h
                .doc()
                .track(0)
                .unwrap()
                .notes
                .iter_audible()
                .map(|n| (n.start_tick, n.duration_ticks, n.attrs.pitch(), n.attrs.velocity(), n.sub.0))
                .collect();
            notes.sort_unstable();
            notes
        };
        let mut expected: Vec<_> = preview.notes.iter().map(|n| (n.start, n.dur, n.pitch, n.vel, n.sub)).collect();
        expected.push((0, 240, 48, 100, 0));
        expected.sort_unstable();
        assert_eq!(read(&h), expected, "{}", h.status());
        assert!(h.command(crate::app::commands::Command::Undo));
        assert_eq!(read(&h), [(0, 240, 48, 100, 0)]);
    }

    #[test]
    fn drawer_uses_a_copy_of_its_drawing_as_a_fill_tile() {
        use super::super::test_support::Harness;
        use crate::app::commands::Command;
        use plumspirit_engine::transform::generator::custom::{SPW_DRAWN_TILE, SPW_TILE_DRAWING};

        let mut h = Harness::new(plumspirit_engine::model::PlumDocument::new_project(
            "d".into(),
            plumspirit_engine::model::Bpm::DEFAULT,
            960,
        ));
        assert!(h.command(Command::ShapeDrawer));
        let drawer = h.app.shape_drawer.as_mut().unwrap();
        drawer.drawing = heart();
        drawer.name = "Tile heart".into();
        assert!(h.click_text(egui::vec2(1600.0, 1000.0), "Use as fill tile"));

        let session = h.app.tool.as_ref().expect("the generator is open");
        assert_eq!(session.def.id, GEN);
        assert_eq!(session.values.get_raw("c33_spiderweb_engine.tiles"), Some(&ParamValue::Bool(true)));
        assert_eq!(
            session.values.get_raw("c33_spiderweb_engine.tile"),
            Some(&ParamValue::Choice(SPW_DRAWN_TILE as u32))
        );
        let Some(ParamValue::Text(saved)) = session.values.get_raw(SPW_TILE_DRAWING) else {
            panic!("the tile drawing was not saved");
        };
        let tile = plumspirit_engine::json::parse(saved).unwrap();
        assert_eq!(tile.get("name").and_then(|v| v.as_str()), Some("Tile heart"));
        assert_eq!(session.values.get_raw(C25), Some(&ParamValue::Bool(false)));
    }

    /// v1.4 (opening Spiderweb files directly): File ▸ Open of a Spiderweb drawer shape file opens it in the Custom
    /// Shape Drawer; a Spiderweb project is not taken for one.
    #[test]
    fn a_spiderweb_shape_file_opens_in_the_drawer() {
        use super::super::test_support::Harness;
        let mut h = Harness::new(plumspirit_engine::model::PlumDocument::new_project(
            "d".into(),
            plumspirit_engine::model::Bpm::DEFAULT,
            960,
        ));
        let dir = temp();
        let file = dir.join("Kite.json");
        std::fs::write(
            &file,
            r#"{"name": "Kite", "strokes": [{"kind": "poly", "pts": [[0.5, 0], [1, 0.5], [0.5, 1], [0, 0.5], [0.5, 0]]}]}"#,
        )
        .unwrap();
        let ctx = h.ctx.clone();
        h.app.start_open(file.clone(), &ctx);
        let w = h.app.shape_drawer.as_ref().expect("the Drawer opened");
        assert_eq!(w.name, "Kite");
        assert_eq!(w.drawing.strokes.len(), 1);
        assert!(w.drawing.strokes[0].closed);
        assert!(super::super::files::opens_as_file(&file));
        // A project file is not a shape file.
        let proj = dir.join("song.json");
        std::fs::write(&proj, r#"{"version": 2, "shapes": []}"#).unwrap();
        h.app.shape_drawer = None;
        assert!(!h.app.open_spiderweb_shape_file(&proj));
        assert!(h.app.shape_drawer.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn library_thumbnail_fits_visible_geometry_and_refreshes_after_save() {
        let dir = temp();
        let mut d = Drawing::default();
        let mut visible = Stroke::new(Kind::Line, vec![(200.0, 200.0), (600.0, 400.0)], false);
        visible.outline_color = 4;
        let mut hidden = Stroke::new(Kind::Line, vec![(0.0, 0.0), (900.0, 900.0)], false);
        hidden.visible = false;
        d.strokes.extend([visible, hidden]);
        save_shape_in(&dir, "Examples", "River", &d).unwrap();

        let mut drawer = ShapeDrawer::new(Some(&dir));
        assert!(drawer.thumbnail.is_none());
        let mini = drawer.library_thumbnail("River").unwrap();
        assert_eq!(mini.center, (400.0, 300.0));
        assert_eq!(mini.span, 400.0);
        assert_eq!(mini.strokes, vec![(vec![(200.0, 200.0), (600.0, 400.0)], 4)]);
        assert_eq!(drawer.shape_index["river"].1, "Examples");

        d.strokes[0].pts[1] = (800.0, 800.0);
        save_shape_in(&dir, "Examples", "River", &d).unwrap();
        drawer.refresh(Some(&dir));
        let mini = drawer.library_thumbnail("River").unwrap();
        assert_eq!(mini.center, (500.0, 500.0));
        assert_eq!(mini.span, 600.0);
        assert!(drawer.drawing.strokes.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// v1.4 (parity S13, Spiderweb's library sub folders): folders are made inside folders, new shapes saved into the
    /// chosen one, shapes moved between them and still found by name; a rename keeps the folder.
    #[test]
    fn library_folders_hold_shapes() {
        let dir = temp();
        let mut d = Drawing::default();
        d.strokes.push(Stroke::new(Kind::Line, vec![(100.0, 100.0), (900.0, 900.0)], false));
        assert_eq!(new_folder(&dir, "", "Stars").unwrap(), "Stars");
        assert_eq!(new_folder(&dir, "Stars", "Big").unwrap(), "Stars/Big");
        assert!(new_folder(&dir, "", "Stars").is_err(), "already there");
        assert!(new_folder(&dir, "", "a/b").is_err(), "not a folder name");
        save_shape_in(&dir, "Stars/Big", "Nova", &d).unwrap();
        save_shape_in(&dir, "", "Loose", &d).unwrap();
        let files = shape_files(&dir);
        let of = |n: &str| {
            files.iter().find(|(p, _)| p.file_stem().and_then(|x| x.to_str()) == Some(n)).map(|(_, f)| f.clone())
        };
        assert_eq!(of("Nova").as_deref(), Some("Stars/Big"));
        assert_eq!(of("Loose").as_deref(), Some(""));
        assert_eq!(list_folders(&dir), vec!["Stars".to_string(), "Stars/Big".to_string()]);
        assert_eq!(list_shapes(&dir), vec!["Loose".to_string(), "Nova".to_string()]);
        assert!(load_shape(&dir, "Nova").is_ok());
        move_shape(&dir, "Nova", "Stars").unwrap();
        assert!(folder_path(&dir, "Stars").join("Nova.psdraw").exists());
        let names = list_shapes(&dir);
        assert_eq!(rename(&dir, "Nova", "Nova II", &names).unwrap(), "Nova II");
        assert!(folder_path(&dir, "Stars").join("Nova II.psdraw").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
