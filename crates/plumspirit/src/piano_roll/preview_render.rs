//! Viewport rendering for transformed notes. Dense results use the same
//! range-maximum operation as committed tiles, with paint order as priority.

use super::{Geometry, RunNotes, hit_test::note_rect};
use crate::ui::theme::{NotePalette, SubPalettes};
use egui::{Color32, ColorImage, Mesh, Painter, Pos2, Rect, TextureHandle, TextureOptions};
use plumspirit_engine::editor::preview::{KernelOutcome, NoteKernel, PreviewScope};
use plumspirit_engine::model::{NoteRecord, NoteStore};
use plumspirit_engine::transform::{Boundary, Output, PointKernel, TNote};
use plumspirit_engine::view::tiles;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

pub(super) enum Source {
    Run(RunNotes, Option<Arc<Vec<TNote>>>, u64),
    Store(Arc<NoteStore>),
    Lazy(Arc<NoteStore>, Arc<dyn PointKernel>, Boundary, u16, bool),
    Batch(Arc<NoteStore>, Arc<NoteKernel>, PreviewScope),
    Added(Arc<Vec<NoteStore>>, Option<Arc<Vec<NoteRecord>>>, u64),
    Drag(Arc<NoteStore>, Drag),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Drag {
    Move(i128, i32),
    Resize(i128),
}

impl Source {
    fn visit(&self, (t0, t1): (u64, u64), cancelled: &Arc<AtomicBool>, mut paint: impl FnMut(TNote, bool) -> bool) {
        let check = || {
            if cancelled.load(Ordering::Relaxed) { Err(()) } else { Ok(()) }
        };
        let query = |store: &NoteStore, a, b, visit: &mut dyn FnMut(_) -> bool| {
            let _ = store.try_query_ranked(a, b, check, |_, v| Ok(visit(v)));
        };
        match self {
            Self::Run(notes, extra, longest) => {
                for run in [notes.as_slice(), extra.as_deref().map_or(&[], Vec::as_slice)] {
                    let a = run.partition_point(|n| n.start < t0.saturating_sub(*longest));
                    let b = run.partition_point(|n| n.start <= t1);
                    for (i, n) in run[a.min(b)..b].iter().enumerate() {
                        if (i % 4096 == 0 && check().is_err()) || !paint(*n, false) {
                            return;
                        }
                    }
                }
            }
            Self::Store(store) => query(store, t0, t1, &mut |v: plumspirit_engine::model::NoteView| {
                paint(TNote::from_record(&v.record(), 0), false)
            }),
            Self::Lazy(store, kernel, boundary, slot, all) => {
                let (a, b) = kernel.source_window(t0, t1);
                // The operation's own preflight governs expansion. Reuse
                // one mapping buffer with cancellation inside the kernel too.
                let mut out = Output::new(*boundary, usize::MAX).with_cancel(cancelled.clone());
                query(store, a, b, &mut |v: plumspirit_engine::model::NoteView| {
                    if !*all && !v.selected {
                        return true;
                    }
                    kernel.map(&TNote::from_record(&v.record(), *slot), &mut out);
                    let more = out
                        .notes
                        .iter()
                        .enumerate()
                        .all(|(i, n)| (i % 4096 != 0 || check().is_ok()) && paint(*n, false));
                    out.notes.clear();
                    out.events.clear();
                    out.erase.clear();
                    more
                });
            }
            Self::Batch(store, kernel, scope) => {
                let (a, b) = kernel.source_window(t0, t1);
                query(store, a, b, &mut |v: plumspirit_engine::model::NoteView| {
                    if *scope == PreviewScope::Selected && !v.selected {
                        return true;
                    }
                    let original = v.record();
                    match kernel.outcome(&original) {
                        Ok(KernelOutcome::Note(n)) => paint(TNote::from_record(&n, 0), false),
                        Ok(KernelOutcome::Removed) => paint(TNote::from_record(&original, 0), true),
                        Err(_) => true,
                    }
                });
            }
            Self::Added(stores, records, longest) => {
                let mut more = true;
                for store in stores.iter() {
                    query(store, t0, t1, &mut |v: plumspirit_engine::model::NoteView| {
                        more = paint(TNote::from_record(&v.record(), 0), false);
                        more
                    });
                    if !more || check().is_err() {
                        return;
                    }
                }
                if let Some(records) = records {
                    let a = records.partition_point(|r| r.start_tick < t0.saturating_sub(*longest));
                    let b = records.partition_point(|r| r.start_tick <= t1);
                    for (i, r) in records[a.min(b)..b].iter().enumerate() {
                        if (i % 4096 == 0 && check().is_err()) || !paint(TNote::from_record(r, 0), false) {
                            return;
                        }
                    }
                }
            }
            Self::Drag(store, drag) => {
                let tick = |t: u64, delta: i128| (i128::from(t) + delta).clamp(0, i128::from(u64::MAX)) as u64;
                let (a, b) = match drag {
                    Drag::Move(dt, _) => (tick(t0, -*dt), tick(t1, -*dt)),
                    Drag::Resize(dt) => (tick(t0, -(*dt).max(0)), t1),
                };
                query(store, a, b, &mut |v: plumspirit_engine::model::NoteView| {
                    if !v.selected {
                        return true;
                    }
                    let mut n = TNote::from_record(&v.record(), 0);
                    match *drag {
                        Drag::Move(dt, dp) => {
                            let Ok(pitch) = u8::try_from(i32::from(n.pitch) + dp) else {
                                return true;
                            };
                            n.start = tick(n.start, dt);
                            n.pitch = pitch;
                        }
                        Drag::Resize(dt) => n.dur = tick(n.end(), dt).saturating_sub(n.start),
                    }
                    paint(n, false)
                });
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Identity {
    Tool(u64, bool, u8, u64),
    Batch(Arc<NoteKernel>, PreviewScope),
    Added(u64),
    Drag(Drag),
}

#[derive(Clone, PartialEq)]
pub(super) struct Key {
    id: Identity,
    host: u64,
    revision: (u64, u64),
    view: [u64; 5],
    rect: Rect,
    ppp: f32,
    pub(super) limit: Option<usize>,
    pub(super) exact: usize,
    palette: u64,
    dark: bool,
    error: Color32,
}

impl Key {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        id: Identity, host: u64, store: &NoteStore, g: &Geometry, limit: Option<usize>, exact: usize,
        palette: &NotePalette, dark: bool, error: Color32,
    ) -> Self {
        let v = &g.view;
        Self {
            id,
            host,
            revision: (store.content_revision(), store.revision()),
            view: [
                v.time.origin_tick,
                v.time.pixels_per_tick.to_bits(),
                v.pitch.scroll_rows.to_bits(),
                v.pitch.row_height.to_bits(),
                u64::from(v.pitch.top),
            ],
            rect: g.notes,
            ppp: g.ppp,
            limit,
            exact,
            palette: palette.key(),
            dark,
            error,
        }
    }
}

#[derive(Clone, Copy)]
struct Paint {
    rect: Rect,
    pitch: u8,
    fill: Color32,
    border: Option<Color32>,
}

impl Paint {
    /// Top, middle and bottom bands share the exact renderer's one-point
    /// border. Split the middle into the two side borders and the interior.
    fn pieces(self, bands: usize, mut put: impl FnMut(usize, f32, f32, Color32)) {
        let x0 = self.rect.left();
        let x1 = self.rect.right();
        if let Some(border) = self.border {
            put(0, x0, x1, border);
            put(2, x0, x1, border);
            put(1, x0, x0 + 1.0, border);
            put(1, x1 - 1.0, x1, border);
            let center = if self.fill == Color32::TRANSPARENT { self.fill } else { border.blend(self.fill) };
            put(1, x0 + 1.0, x1 - 1.0, center);
        } else {
            for band in 0..bands {
                put(band, x0, x1, self.fill);
            }
        }
    }
}

enum Surface {
    Exact(Vec<Paint>),
    Dense(Raster),
}

/// One sample per physical x pixel, with three bands per pitch row. The foremost paint at each sample wins, as in the
/// committed color tiles. The bands preserve both vertical and horizontal borders without allocating a tree for every
/// physical scanline of a tall pitch row.
struct Raster {
    x: i32,
    ppp: f32,
    cols: usize,
    stride: usize,
    lo: u8,
    rows: usize,
    bands: usize,
    border_min: f32,
    trees: Vec<u128>,
}

impl Raster {
    fn new(g: &Geometry, lo: u8, hi: u8, border_min: f32) -> Self {
        let x = (g.notes.left() * g.ppp).floor() as i32;
        let cols = ((g.notes.right() * g.ppp).ceil() as i32 - x).max(1) as usize;
        let stride = 2 * cols.next_power_of_two();
        let rows = usize::from(hi - lo) + 1;
        let borders = (lo..=hi).any(|pitch| note_rect(g, 0, 1, pitch).height() - gap(g) >= border_min);
        let bands = if borders { 3 } else { 1 };
        Self { x, ppp: g.ppp, cols, stride, lo, rows, bands, border_min, trees: vec![0; stride * rows * bands] }
    }

    fn put(&mut self, seq: usize, paint: Paint) {
        paint.pieces(self.bands, |band, x0, x1, color| {
            if color == Color32::TRANSPARENT {
                return;
            }
            // Rasterize at the physical pixel center, as for the exact quads.
            let col = |x: f32| ((x * self.ppp - 0.5).ceil() as i32 - self.x).clamp(0, self.cols as i32) as usize;
            let a = col(x0);
            let b = col(x1);
            if a < b {
                let offset = (self.bands * usize::from(paint.pitch - self.lo) + band) * self.stride;
                let rank = ((seq as u128) << 32) | u128::from(u32::from_le_bytes(color.to_array()));
                tiles::chmax(&mut self.trees[offset..offset + self.stride], a, b - 1, rank);
            }
        });
    }

    fn finish(mut self, g: &Geometry, cancelled: &AtomicBool) -> Vec<Tile> {
        for row in self.trees.chunks_exact_mut(self.stride) {
            if cancelled.load(Ordering::Relaxed) {
                return Vec::new();
            }
            for parent in 1..self.stride / 2 {
                let color = row[parent];
                row[2 * parent] = row[2 * parent].max(color);
                row[2 * parent + 1] = row[2 * parent + 1].max(color);
            }
        }
        let ys = (0..self.rows)
            .map(|r| {
                let rect = note_rect(g, 0, 1, self.lo + r as u8);
                let bottom = rect.bottom() - gap(g);
                let edge = if bottom - rect.top() >= self.border_min { 1.0 } else { 0.0 };
                if self.bands == 1 {
                    [rect.top(), bottom, bottom, bottom]
                } else {
                    [rect.top(), rect.top() + edge, bottom - edge, bottom]
                }
            })
            .collect::<Vec<_>>();
        // Reuse the committed tile width to stay within both backends'
        // texture dimensions, including at high DPI and on wide monitors.
        (0..self.cols)
            .step_by(tiles::TILE_COLS)
            .map(|start| {
                let width = (self.cols - start).min(tiles::TILE_COLS);
                let mut pixels = Vec::with_capacity(width * self.rows * self.bands);
                for row in self.trees.chunks_exact(self.stride) {
                    let from = self.stride / 2 + start;
                    pixels.extend(row[from..from + width].iter().map(|&v| {
                        let [r, g, b, a] = (v as u32).to_le_bytes();
                        Color32::from_rgba_premultiplied(r, g, b, a)
                    }));
                }
                let mut rects = Vec::with_capacity(self.rows * self.bands);
                let x0 = (self.x as f32 + start as f32) / self.ppp;
                let x1 = x0 + width as f32 / self.ppp;
                for row in &ys {
                    for edge in row[..=self.bands].windows(2) {
                        rects.push(Rect::from_min_max(Pos2::new(x0, edge[0]), Pos2::new(x1, edge[1])));
                    }
                }
                Tile { image: ColorImage::new([width, self.rows * self.bands], pixels), rects }
            })
            .collect()
    }
}

struct Tile {
    image: ColorImage,
    rects: Vec<Rect>,
}

#[derive(Default)]
struct Picture {
    layers: Vec<Layer>,
    limited: bool,
}

enum Layer {
    Exact(Arc<Mesh>),
    Dense(Vec<Tile>),
}

fn gap(g: &Geometry) -> f32 {
    if g.view.pitch.row_height >= 6.0 { 1.0 } else { 0.0 }
}

struct Job {
    key: Key,
    geom: Geometry,
    palette: Arc<NotePalette>,
    source: Source,
}

impl Job {
    fn build(self, cancelled: &Arc<AtomicBool>) -> Picture {
        let g = &self.geom;
        let (t0, t1) = g.view.time.visible_range(f64::from(g.notes.width()));
        let (lo, hi) = g.view.pitch.visible_pitches(f64::from(g.notes.height()));
        let mut subs = SubPalettes::default();
        let mut notes = Surface::Exact(Vec::new());
        let mut removed = Surface::Exact(Vec::new());
        let mut drawn = 0;
        let mut picture = Picture::default();
        self.source.visit((t0, t1), cancelled, |q, is_removed| {
            if q.pitch < lo || q.pitch > hi || q.start > t1 || q.end() < t0 {
                return true;
            }
            let mut r = note_rect(g, q.start, q.end(), q.pitch);
            let x0 = r.left().max(g.notes.left() - 4.0);
            let x1 = r.right().min(g.notes.right() + 4.0);
            r.min.x = x0;
            r.max.x = x1;
            r.max.y -= gap(g);
            if !r.intersect(g.notes).is_positive() {
                return true;
            }
            if self.key.limit == Some(drawn) {
                picture.limited = true;
                return false;
            }
            let framed = r.width() >= 4.0 && r.height() >= 4.0;
            let (fill, border) = if is_removed {
                if r.width() >= 3.0 && r.height() >= 3.0 {
                    (Color32::TRANSPARENT, Some(self.key.error.gamma_multiply(0.85)))
                } else {
                    (self.key.error.gamma_multiply(0.5), None)
                }
            } else {
                let sp = subs.get(&self.palette, q.sub, self.key.dark);
                let (fill, border) = NotePalette::selected_paint(sp, q.vel);
                let fill = if q.muted() { sp.selected_muted_fill[usize::from(q.vel.min(127))] } else { fill };
                (fill, framed.then_some(border))
            };
            let paint = Paint { rect: r, pitch: q.pitch, fill, border };
            drawn += 1;
            let surface = if is_removed { &mut removed } else { &mut notes };
            if let Surface::Exact(items) = surface
                && items.len() >= self.key.exact
            {
                let mut raster = Raster::new(g, lo, hi, if is_removed { 3.0 } else { 4.0 });
                for (i, p) in items.drain(..).enumerate() {
                    raster.put(i + 1, p);
                }
                *surface = Surface::Dense(raster);
            }
            match surface {
                Surface::Exact(items) => items.push(paint),
                Surface::Dense(raster) => raster.put(drawn, paint),
            }
            true
        });
        for surface in [notes, removed] {
            if cancelled.load(Ordering::Relaxed) {
                return Picture::default();
            }
            match surface {
                Surface::Exact(items) if !items.is_empty() => {
                    let mut mesh = Mesh::default();
                    for item in items {
                        if let Some(border) = item.border {
                            if item.fill == Color32::TRANSPARENT {
                                let r = item.rect;
                                let h = r.shrink(1.0);
                                for edge in [
                                    Rect::from_min_max(r.min, Pos2::new(r.right(), h.top())),
                                    Rect::from_min_max(Pos2::new(r.left(), h.bottom()), r.max),
                                    Rect::from_min_max(Pos2::new(r.left(), h.top()), Pos2::new(h.left(), h.bottom())),
                                    Rect::from_min_max(Pos2::new(h.right(), h.top()), Pos2::new(r.right(), h.bottom())),
                                ] {
                                    mesh.add_colored_rect(edge, border);
                                }
                            } else {
                                mesh.add_colored_rect(item.rect, border);
                                mesh.add_colored_rect(item.rect.shrink(1.0), item.fill);
                            }
                        } else {
                            mesh.add_colored_rect(item.rect, item.fill);
                        }
                    }
                    picture.layers.push(Layer::Exact(Arc::new(mesh)));
                }
                Surface::Exact(_) => {}
                Surface::Dense(raster) => picture.layers.push(Layer::Dense(raster.finish(g, cancelled))),
            }
        }
        picture
    }
}

struct Pending {
    cancel: Arc<AtomicBool>,
    result: mpsc::Receiver<Picture>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct View {
    shapes: Vec<Arc<Mesh>>,
    textures: Vec<TextureHandle>,
    limited: bool,
}

#[derive(Default)]
pub(super) struct PreviewRenderer {
    key: Option<Key>,
    pending: Option<Pending>,
    shown: Option<View>,
    snapshot: Option<Arc<NoteStore>>,
    failed: bool,
}

impl PreviewRenderer {
    pub(super) fn clear(&mut self) {
        self.key = None;
        self.shown = None;
        self.snapshot = None;
        if let Some(pending) = &self.pending {
            pending.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn draw(
        &mut self, p: &Painter, key: Key, geom: Geometry, palette: Arc<NotePalette>, text: Color32, label_y: f32,
        source: impl FnOnce(&mut Self) -> Source,
    ) {
        if self.key.as_ref() != Some(&key) {
            self.shown = None;
            self.failed = false;
            if let Some(pending) = &self.pending {
                pending.cancel.store(true, Ordering::Relaxed);
            }
        }
        if let Some(pending) = &self.pending {
            match pending.result.try_recv() {
                Ok(picture) => {
                    if !pending.cancel.load(Ordering::Relaxed) {
                        self.shown = Some(upload(p, picture));
                    }
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.failed = !pending.cancel.load(Ordering::Relaxed);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.pending.is_none() && self.shown.is_none() && !self.failed {
            let source = source(self);
            let (tx, result) = mpsc::sync_channel(1);
            let cancel = Arc::new(AtomicBool::new(false));
            let ctx = p.ctx().clone();
            let job = Job { key: key.clone(), geom, palette, source };
            let worker_cancel = cancel.clone();
            self.key = Some(key);
            let thread = std::thread::Builder::new().name("note preview".into()).spawn(move || {
                let picture = job.build(&worker_cancel);
                let _ = tx.send(picture);
                ctx.request_repaint();
            });
            if thread.is_ok() {
                self.pending = Some(Pending { cancel, result });
            } else {
                self.failed = true;
            }
        }
        let status = if let Some(view) = &self.shown {
            for mesh in &view.shapes {
                p.add(egui::Shape::Mesh(mesh.clone()));
            }
            view.limited.then_some("Preview limited by settings")
        } else if self.failed {
            Some("Preview rendering failed")
        } else {
            Some("Rendering note preview…")
        };
        if let Some(status) = status {
            let at = geom.notes.left_top() + egui::vec2(8.0, label_y);
            let galley = p.layout_no_wrap(status.to_owned(), egui::FontId::proportional(11.0), text);
            let badge = Rect::from_min_size(at, galley.size()).expand2(egui::vec2(4.0, 1.0));
            p.rect_filled(badge, 0.0, crate::ui::theme::palette(p.ctx().theme()).panel_bg);
            p.galley(at, galley, text);
        }
    }

    pub(super) fn store(&mut self, store: &NoteStore) -> Arc<NoteStore> {
        let snapshot = self.snapshot.get_or_insert_with(|| Arc::new(store.clone()));
        if snapshot.content_revision() != store.content_revision() || snapshot.revision() != store.revision() {
            *snapshot = Arc::new(store.clone());
        }
        snapshot.clone()
    }
}

fn upload(p: &Painter, picture: Picture) -> View {
    let mut view = View { shapes: Vec::new(), textures: Vec::new(), limited: picture.limited };
    for layer in picture.layers {
        match layer {
            Layer::Exact(mesh) => view.shapes.push(mesh),
            Layer::Dense(tiles) => {
                for tile in tiles {
                    let texture = p.ctx().load_texture("note preview", tile.image, TextureOptions::NEAREST);
                    let mut mesh = Mesh::with_texture(texture.id());
                    let rows = tile.rects.len();
                    for (i, rect) in tile.rects.into_iter().enumerate() {
                        if rect.is_positive() {
                            let y = (i as f32 + 0.5) / rows as f32;
                            mesh.add_rect_with_uv(
                                rect,
                                Rect::from_min_max(Pos2::new(0.0, y), Pos2::new(1.0, y)),
                                Color32::WHITE,
                            );
                        }
                    }
                    view.shapes.push(Arc::new(mesh));
                    view.textures.push(texture);
                }
            }
        }
    }
    view
}

#[cfg(test)]
#[path = "preview_render_tests.rs"]
mod tests;
