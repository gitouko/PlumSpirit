use super::*;
use crate::piano_roll::RollView;
use crate::piano_roll::dense::RenderQuality;
use plumspirit_engine::model::{NoteAttrs, NoteOffKind};
use plumspirit_engine::transform::{Growth, tools::Pointwise};
use plumspirit_engine::view::{PitchAxis, TimeAxis};
use std::time::{Duration, Instant};

const SPAN: u64 = 61_440;

fn geometry(ppp: f32, origin: u64, span: u64, top: u8) -> Geometry {
    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(1200.0, 700.0));
    let view = RollView {
        time: TimeAxis::new(origin, 1200.0 / span as f64),
        pitch: PitchAxis { scroll_rows: f64::from(top - 127), row_height: 6.0, top },
    };
    let mut g = Geometry::new(rect, view, ppp);
    g.notes = rect;
    g
}

fn normal_geometry() -> Geometry {
    geometry(1.0, 0, SPAN, 127)
}

fn note(start: u64, pitch: u8, sub: u32, vel: u8) -> TNote {
    TNote { start, dur: 1200, sub, pitch, vel, ..TNote::default() }
}

fn run(notes: Arc<Vec<TNote>>) -> Source {
    Source::Run(RunNotes::Notes(notes), None, 2400)
}

fn store(notes: &[TNote], selected: bool) -> NoteStore {
    let mut out = NoteStore::default();
    let records: Vec<_> = notes.iter().map(TNote::to_record).collect();
    out.insert_sorted_batch(&records, selected).unwrap();
    out
}

fn job(source: Source, geom: Geometry, exact: usize, limit: Option<usize>, opacity: u8) -> Job {
    let palette = Arc::new(NotePalette::default().with_selection(opacity));
    let key = Key::new(Identity::Added(1), 1, &NoteStore::default(), &geom, limit, exact, &palette, true, Color32::RED);
    Job { key, geom, palette, source }
}

fn build(source: Source, geom: Geometry, exact: usize, limit: Option<usize>) -> Picture {
    job(source, geom, exact, limit, 100).build(&Arc::new(AtomicBool::new(false)))
}

fn sample(pic: &Picture, g: &Geometry, pos: Pos2) -> Color32 {
    for layer in pic.layers.iter().rev() {
        match layer {
            Layer::Dense(tiles) => {
                for tile in tiles {
                    let width = tile.image.size[0];
                    for (row, r) in tile.rects.iter().enumerate() {
                        if r.is_positive() && r.contains(pos) {
                            let col = ((pos.x - r.left()) * g.ppp).floor() as usize;
                            if col < width {
                                let color = tile.image.pixels[row * width + col];
                                if color != Color32::TRANSPARENT {
                                    return color;
                                }
                            }
                        }
                    }
                }
            }
            Layer::Exact(mesh) => {
                for quad in mesh.vertices.chunks_exact(4).rev() {
                    let rect = quad.iter().fold(Rect::NOTHING, |rect, v| rect.union(Rect::from_min_max(v.pos, v.pos)));
                    if rect.contains(pos) {
                        return quad[0].color;
                    }
                }
            }
        }
    }
    Color32::TRANSPARENT
}

fn colors(n: &TNote, opacity: u8) -> (Color32, Color32) {
    let palette = NotePalette::default().with_selection(opacity);
    let mut subs = SubPalettes::default();
    NotePalette::selected_paint(subs.get(&palette, n.sub, true), n.vel)
}

fn assert_color(picture: &Picture, g: &Geometry, q: TNote, opacity: u8) {
    let r = note_rect(g, q.start, q.end(), q.pitch);
    let (fill, border) = colors(&q, opacity);
    assert_eq!(sample(picture, g, r.center()), fill, "{q:?}");
    assert_eq!(sample(picture, g, Pos2::new(r.center().x, r.top() + 0.5)), border, "{q:?}");
}

/// The colored markers occur after progressively larger groups of notes,
/// including at the tail. Other notes overlap at different pitches.
fn pattern(n: usize, top: u8) -> (Arc<Vec<TNote>>, [TNote; 4]) {
    let first = note(2500, top - 43, 1, 77);
    let left = note(15_000, top - 43, 2, 101);
    let right = note(32_000, top - 38, 7, 52);
    let last = note(57_000, top - 43, 13, 115);
    let marked = [first, left, right, last];
    let mut notes = Vec::with_capacity(n);
    for (block, marker) in marked.iter().enumerate() {
        let count = (block + 1) * n / 4 - block * n / 4 - 1;
        for i in 0..count {
            let offset = (i % 29) as u64;
            notes.push(note(marker.start - 100 + offset, top - 48 - (i % 19) as u8, 0, 100));
        }
        notes.push(*marker);
    }
    notes.sort_by_key(|n| n.start);
    (Arc::new(notes), marked)
}

#[test]
fn colors_survive_both_legacy_count_boundaries_and_the_41312_note_reproduction() {
    let geom = normal_geometry();
    for n in [10_000, 19_999, 20_000, 20_001, 41_312, 100_000, 300_000, 1_000_000, 2_000_001] {
        let (notes, marked) = pattern(n, 127);
        let start = Instant::now();
        let picture = build(run(notes), geom, 20_000, None);
        assert!(!picture.limited);
        assert!(start.elapsed() < Duration::from_secs(15), "{n} notes: {:?}", start.elapsed());
        for marker in marked {
            assert_color(&picture, &geom, marker, 100);
        }
    }
}

#[test]
fn store_and_import_keep_scanning_past_offscreen_rows_and_store_checkpoints() {
    let geom = normal_geometry();
    let early = note(1000, 100, 7, 118);
    let tail = note(57_000, 83, 12, 71);
    let offscreen = NoteRecord::new(2000, 1000, NoteAttrs::new_wide(200, 100, 0, 0, NoteOffKind::NoteOff).unwrap());
    let mut records = vec![early.to_record()];
    records.extend(std::iter::repeat_n(offscreen, 300_000));
    records.push(tail.to_record());
    let mut notes = NoteStore::default();
    notes.insert_sorted_batch(&records, false).unwrap();
    let original_len = notes.len();
    let held = Arc::new(notes);
    for source in [
        Source::Store(held.clone()),
        Source::Added(Arc::new(vec![(*held).clone()]), None, 1200),
        Source::Added(Arc::default(), Some(Arc::new(records)), 1200),
    ] {
        let limited = match &source {
            Source::Store(st) => Source::Store(st.clone()),
            Source::Added(st, r, d) => Source::Added(st.clone(), r.clone(), *d),
            _ => unreachable!(),
        };
        let pic = build(source, geom, 1, None);
        assert!(!pic.limited);
        assert_color(&pic, &geom, early, 100);
        assert_color(&pic, &geom, tail, 100);
        let pic = build(limited, geom, 1, Some(1));
        assert!(pic.limited);
        assert_color(&pic, &geom, early, 100);
        assert_eq!(
            sample(&pic, &geom, note_rect(&geom, tail.start, tail.end(), tail.pitch).center()),
            Color32::TRANSPARENT
        );
    }
    assert_eq!(held.len(), original_len);
}

#[test]
fn lazy_batch_and_run_use_transformed_colors_at_every_quality_and_dpi() {
    let (notes, marked) = pattern(41_312, 255);
    let store = Arc::new(store(&notes, true));
    let k = Arc::new(Pointwise {
        f: |n: &TNote, out: &mut Output| {
            out.push(TNote { sub: n.sub + 2, vel: 66, ..*n });
        },
        ahead: 0,
        behind: 0,
        growth: Growth::Map,
    });
    let mapped: Vec<_> = notes.iter().map(|n| TNote { sub: n.sub + 2, vel: 66, ..*n }).collect();
    for quality in RenderQuality::ALL {
        let mut geom = geometry(1.5, 28_000, 34_000, 255);
        geom.view.pitch.scroll_rows = 0.0;
        let opacity = 31;
        let remap = Source::Lazy(store.clone(), k.clone(), Boundary { hi: 255, ..Boundary::default() }, 0, false);
        let batch = Source::Batch(store.clone(), Arc::new(NoteKernel::SetVelocity(90)), PreviewScope::Selected);
        for (source, ds, vel) in [(remap, 2, 66), (batch, 0, 90), (run(Arc::new(mapped.clone())), 2, 66)] {
            let pic = job(source, geom, quality.exact_limit(), None, opacity).build(&Arc::new(AtomicBool::new(false)));
            assert!(!pic.limited);
            for q in &marked[2..] {
                assert_color(&pic, &geom, TNote { sub: q.sub + ds, vel, ..*q }, opacity);
            }
        }
    }
}

#[test]
fn dense_and_exact_overlap_choose_the_same_foremost_note_and_preserve_gate_edges() {
    let geom = normal_geometry();
    let mut bottom = note(1000, 83, 3, 49);
    bottom.dur = 2400;
    let mut top = note(2200, 83, 12, 113);
    top.dur = 1800;
    let notes = Arc::new(vec![bottom, top]);
    let a = build(run(notes.clone()), geom, 20, None);
    let b = build(run(notes), geom, 1, None);
    let r = note_rect(&geom, bottom.start, bottom.end(), bottom.pitch);
    assert_color(&b, &geom, top, 100);
    for i in 15..88 {
        for dy in [0.5, 1.5, 3.5, 4.5] {
            let pos = Pos2::new(i as f32 + 0.5, r.top() + dy);
            assert_eq!(sample(&a, &geom, pos), sample(&b, &geom, pos), "{pos:?}");
        }
    }
}

#[test]
fn viewport_publishes_only_the_current_result_and_reuses_geometry_until_limits_change() {
    let ctx = egui::Context::default();
    let geom = normal_geometry();
    let (notes, _) = pattern(41_312, 127);
    let palette = Arc::new(NotePalette::default());
    let store = NoteStore::default();
    let mut renderer = PreviewRenderer::default();
    let frame = |renderer: &mut PreviewRenderer, rev: u64, limit| {
        let key = Key::new(Identity::Added(rev), 1, &store, &geom, limit, 3000, &palette, true, Color32::RED);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            renderer.draw(
                &ui.ctx().layer_painter(egui::LayerId::background()),
                key.clone(),
                geom,
                palette.clone(),
                Color32::WHITE,
                8.0,
                |_| run(notes.clone()),
            );
        });
        output.textures_delta.clear();
        output
    };
    fn label(output: egui::FullOutput, expected: &str) -> bool {
        output.shapes.iter().any(|shape| match &shape.shape {
            egui::Shape::Text(t) => t.galley.text() == expected,
            _ => false,
        })
    }
    let out = frame(&mut renderer, 1, None);
    assert!(label(out, "Rendering note preview…"));
    let out = frame(&mut renderer, 2, Some(100));
    assert!(label(out, "Rendering note preview…"));
    let start = Instant::now();
    while renderer.shown.is_none() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(2));
        frame(&mut renderer, 2, Some(100));
    }
    assert!(renderer.shown.as_ref().unwrap().limited);
    assert!(label(frame(&mut renderer, 2, Some(100)), "Preview limited by settings"));
    let first = renderer.shown.as_ref().unwrap().shapes[0].clone();
    frame(&mut renderer, 2, Some(100));
    assert!(Arc::ptr_eq(&first, &renderer.shown.as_ref().unwrap().shapes[0]));
    frame(&mut renderer, 2, None);
    assert!(renderer.shown.is_none());
    while renderer.shown.is_none() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(2));
        frame(&mut renderer, 2, None);
    }
    assert!(!renderer.shown.unwrap().limited);
}

#[test]
fn cache_identity_includes_appearance_viewport_host_and_content() {
    let geom = normal_geometry();
    let palette = NotePalette::default();
    let mut store = store(&[note(100, 60, 1, 100)], true);
    let make = |host, store: &NoteStore, geom: &Geometry, palette: &NotePalette, dark, exact| {
        Key::new(Identity::Added(1), host, store, geom, None, exact, palette, dark, Color32::RED)
    };
    let base = make(1, &store, &geom, &palette, true, 20_000);
    assert!(base == make(1, &store, &geom, &palette, true, 20_000));
    assert!(base != make(2, &store, &geom, &palette, true, 20_000));
    assert!(base != make(1, &store, &geom, &palette, false, 20_000));
    assert!(base != make(1, &store, &geom, &palette, true, 10_000));
    assert!(base != make(1, &store, &geom, &palette.clone().with_selection(5), true, 20_000));
    assert!(base != make(1, &store, &geometry(1.0, 30, SPAN / 2, 255), &palette, true, 20_000));
    store.clear_selection();
    assert!(base != make(1, &store, &geom, &palette, true, 20_000));
}

/// Use the legacy tool_preview_frame_cost fixture for a comparable CPU run.
#[test]
#[ignore = "preview diagnostic benchmark"]
fn tool_preview_frame_cost() {
    let g = Geometry::new(
        Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 700.0)),
        RollView {
            time: TimeAxis::new(0, 1200.0 / SPAN as f64),
            pitch: PitchAxis { scroll_rows: 0.0, row_height: 5.0, top: 127 },
        },
        1.0,
    );
    let ctx = egui::Context::default();
    let cancel = Arc::new(AtomicBool::new(false));
    for n in [41_312, 100_000, 300_000, 1_000_000] {
        let mut notes: Vec<_> = (0..n)
            .map(|i| TNote {
                start: (i as u64 * 7919) % SPAN,
                dur: 240,
                pitch: (i % 120) as u8,
                vel: 100,
                ..TNote::default()
            })
            .collect();
        notes.sort_by_key(|q| q.start);
        let notes = Arc::new(notes);
        let store = Arc::new(store(&notes, true));
        let kernel = Arc::new(Pointwise {
            f: |n: &TNote, out: &mut Output| {
                out.push(*n);
            },
            ahead: 0,
            behind: 0,
            growth: Growth::Map,
        });
        for (mode, limit) in [("unlimited", None), ("limited", Some(20_000))] {
            for repr in ["Run", "Lazy"] {
                let source = if repr == "Run" {
                    Source::Run(RunNotes::Notes(notes.clone()), None, 240)
                } else {
                    Source::Lazy(store.clone(), kernel.clone(), Boundary::default(), 0, false)
                };
                let job = job(source, g, RenderQuality::Balanced.exact_limit(), limit, 100);
                let start = Instant::now();
                let pic = job.build(&cancel);
                let preparation = start.elapsed();
                let output_bytes: usize = pic
                    .layers
                    .iter()
                    .map(|layer| match layer {
                        Layer::Exact(m) => {
                            m.vertices.len() * std::mem::size_of::<egui::epaint::Vertex>()
                                + m.indices.len() * std::mem::size_of::<u32>()
                        }
                        Layer::Dense(tiles) => tiles.iter().map(|tile| tile.image.pixels.len() * 4).sum(),
                    })
                    .sum();
                let mut shown = None;
                let mut upload_time = Duration::ZERO;
                let mut picture = Some(pic);
                let mut output = ctx.run_ui(Default::default(), |ui| {
                    let painter = ui.ctx().layer_painter(egui::LayerId::background());
                    let start = Instant::now();
                    if let Some(picture) = picture.take() {
                        shown = Some(upload(&painter, picture));
                    }
                    upload_time = start.elapsed();
                });
                output.textures_delta.clear();
                let shown = shown.unwrap();
                let mut steady = Duration::ZERO;
                for _ in 0..8 {
                    let mut output = ctx.run_ui(Default::default(), |ui| {
                        let p = ui.ctx().layer_painter(egui::LayerId::background());
                        let start = Instant::now();
                        for shape in &shown.shapes {
                            p.add(egui::Shape::Mesh(shape.clone()));
                        }
                        steady += start.elapsed();
                    });
                    output.textures_delta.clear();
                }
                println!(
                    "{n} {mode:9} {repr:4} build {preparation:?} upload {upload_time:?} cached {:?} output {output_bytes} bytes, limited={}",
                    steady / 8,
                    shown.limited
                );
            }
        }
    }
}
