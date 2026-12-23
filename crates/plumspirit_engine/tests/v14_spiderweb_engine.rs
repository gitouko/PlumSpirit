//! v1.4 P54 (parity S07, S09, S11): Custom Shape's Spiderweb Shape Engine (c33) — the shape (its main contour, extra
//! contours and holes) becomes notes exactly as Spiderweb's custom shape makes them, through the port (pinned to
//! upstream by the v08 goldens): outline, fill, spam and outline spam, with the spam gate, ends and start.

mod v12_support;
use plumspirit_engine::spiderweb::{clean_shape, notes_tracks};
use plumspirit_engine::transform::param::ParamValue;
use std::collections::BTreeMap;
use v12_support::*;

const ID: &str = "gen.custom";

fn on() -> ParamValue {
    ParamValue::Bool(true)
}

/// (start, end, key), sorted.
fn triples(v: &Notes) -> Vec<(i64, i64, i64)> {
    let mut t: Vec<_> = v.iter().map(|n| (n.0 as i64, (n.0 + n.1) as i64, i64::from(n.2))).collect();
    t.sort_unstable();
    t
}

/// The generator on a 1-tick grid with `set` (the box: 0..3840, keys 48..84).
fn go(set: &[(&str, ParamValue)]) -> Notes {
    let mut all = vec![("gen.step", ParamValue::Int(11)), ("gen.step_ticks", ParamValue::Int(1))];
    all.extend(set.iter().cloned());
    run(&doc_subs(&[], 8), ID, &values(ID, &all)).unwrap()
}

fn shape(points: &[i64]) -> Vec<(&'static str, ParamValue)> {
    vec![
        ("c01_arbitrary_vertex_placement", on()),
        ("c01_arbitrary_vertex_placement.points", ParamValue::List(points.to_vec())),
    ]
}

/// The port's notes for a custom shape over the same box whose stroke is
/// `pts` (box fractions, closed) with `extra` settings.
fn port(pts: &[(f64, f64)], extra: &str) -> Vec<(i64, i64, i64)> {
    let mut p: Vec<String> = pts.iter().map(|(x, y)| format!("[{x}, {y}]")).collect();
    p.push(format!("[{}, {}]", pts[0].0, pts[0].1));
    let text = format!(
        r#"{{"kind": "custom", "pts": [[0, 47.5], [4, 47.5], [0, 84.5]],
        "strokes": [{{"kind": "poly", "pts": [{}]}}]{extra}}}"#,
        p.join(", ")
    );
    let sh = plumspirit_engine::json::parse(&text).unwrap();
    let (notes, _) = notes_tracks(&clean_shape(&sh).unwrap(), 960, 128);
    let mut t: Vec<(i64, i64, i64)> = notes.iter().filter(|n| n[1] > 0).map(|n| (n[0].max(0), n[1], n[2])).collect();
    t.sort_unstable();
    t
}

const SQUARE: [i64; 8] = [0, 0, 1000, 0, 1000, 1000, 0, 1000];
const SQUARE_F: [(f64, f64); 4] = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
const TRIANGLE: [i64; 6] = [0, 0, 1000, 0, 500, 1000];
const TRIANGLE_F: [(f64, f64); 3] = [(0.0, 0.0), (1.0, 0.0), (0.5, 1.0)];

#[test]
fn drawer_area_colors_survive_library_and_share_files_and_reach_the_piano_roll() {
    use plumspirit_engine::shape_draw as drawer;
    use plumspirit_engine::transform::generator::custom::SPW_SHAPE_DRAWING;

    let original = r#"{"name":"Window", "strokes":[
        {"kind":"poly", "pts":[[0,0],[1,0],[1,1],[0,1],[0,0]]},
        {"kind":"poly", "role":"cut", "pts":[[0.5,0],[0.5,1]]}
    ], "areas":[[0.25,0.5,0],[0.75,0.5,2]]}"#;
    let (name, drawing, omitted) = drawer::from_spiderweb_shape(original).unwrap().unwrap();
    assert_eq!(omitted, 0);
    assert_eq!(drawing.areas.len(), 2);
    let saved = drawer::write(&drawing, &name);
    assert!(saved.starts_with(drawer::HEADER_3));
    let (name, reopened) = drawer::read(&saved).unwrap();
    assert_eq!(reopened, drawing);
    let share = drawer::drawing_share_code(&reopened, &name).unwrap();
    let (_, pasted, omitted) = drawer::drawing_from_share_code(&share).unwrap().unwrap();
    assert_eq!(omitted, 0);
    assert_eq!(pasted, drawing);

    let recipe = drawer::fitted_spiderweb_drawing(&pasted, &name).unwrap().to_text();
    let notes = go(&[("c33_spiderweb_engine", on()), (SPW_SHAPE_DRAWING, ParamValue::Text(recipe))]);
    let middle = notes.iter().find(|n| n.2 == 60).expect("filled on the right");
    assert_eq!((middle.0, middle.1, middle.4), (1920, 1920, 2));
    assert!(notes.iter().all(|n| n.0 >= 1920 && n.4 == 2));
}

#[test]
fn a_drawer_tile_survives_presets_and_changes_the_native_fill() {
    use plumspirit_engine::transform::generator::custom::{SPW_DRAWN_TILE, SPW_TILE_DRAWING};
    use plumspirit_engine::transform::{definition, preset};

    let drawing = r#"{"name":"Off-center tile","strokes":[{"kind":"poly","pts":[[0.25,0],[0.75,0],[0.75,1],[0.25,1],[0.25,0]]}]}"#;
    let mut settings = shape(&SQUARE);
    settings.extend([
        ("gen.step", ParamValue::Int(11)),
        ("gen.step_ticks", ParamValue::Int(1)),
        ("c33_spiderweb_engine", on()),
        ("c33_spiderweb_engine.tiles", on()),
        ("c33_spiderweb_engine.tile", ParamValue::Int(SPW_DRAWN_TILE as i64)),
        (SPW_TILE_DRAWING, ParamValue::Text(drawing.into())),
    ]);
    let mut preset = preset::Preset { tool: ID.into(), name: "Tile fill".into(), values: values(ID, &settings) };
    let doc = doc_subs(&[], 8);
    let output = run(&doc, ID, &preset.values).unwrap();
    let specs = definition::find(ID).unwrap().specs();
    let (restored, skipped) = preset::parse(&preset::to_text(&preset), ID, &specs).unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(run(&doc, ID, &restored.values).unwrap(), output);
    assert_eq!(triples(&output), port(&SQUARE_F, &format!(r#", "fill": "fill", "tiles": {{"of": {drawing}}}"#)));
    assert!(output.iter().map(|n| n.4).collect::<std::collections::BTreeSet<_>>().len() > 1);

    preset.values.remove(SPW_TILE_DRAWING);
    let error = run(&doc, ID, &preset.values).unwrap_err();
    assert!(error.to_string().contains("Use as fill tile"), "{error}");
    preset.values.set("c33_spiderweb_engine.tile", ParamValue::Int(1));
    assert_ne!(run(&doc, ID, &preset.values).unwrap(), output);
}

#[test]
fn each_fill_makes_the_ports_notes() {
    let cases = [
        (0, r#", "fill": "empty""#),
        (1, r#", "fill": "fill""#),
        // Upstream's new shapes start with Ends "round" (`CUSTOM_DEFAULTS`;
        // a saved shape without "ends" loads as "drop").
        (2, r#", "fill": "spam", "gate": 0.25, "ends": "round""#),
        (3, r#", "fill": "outline_spam", "gate": 0.25, "ends": "round""#),
    ];
    for (fill, extra) in cases {
        for (pts, pts_f) in [(&SQUARE[..], &SQUARE_F[..]), (&TRIANGLE[..], &TRIANGLE_F[..])] {
            let mut set = shape(pts);
            set.extend([
                ("c33_spiderweb_engine", on()),
                ("c33_spiderweb_engine.fill", ParamValue::Int(fill)),
                ("c33_spiderweb_engine.gate", ParamValue::Float(0.25)),
            ]);
            let native = triples(&go(&set));
            assert!(!native.is_empty(), "fill {fill}");
            assert_eq!(native, port(pts_f, extra), "fill {fill}");
        }
    }
}

#[test]
fn spam_ends_and_start_match_the_port() {
    // A gate that does not divide the rows: the ends matter.
    for (ends, key) in ["round", "keep", "drop", "min", "stretch"].iter().enumerate() {
        for (align, akey) in ["auto", "aligned", "centred"].iter().enumerate() {
            let mut set = shape(&TRIANGLE);
            set.extend([
                ("c33_spiderweb_engine", on()),
                ("c33_spiderweb_engine.fill", ParamValue::Int(2)),
                ("c33_spiderweb_engine.gate", ParamValue::Float(0.3)),
                ("c33_spiderweb_engine.ends", ParamValue::Int(ends as i64)),
                ("c33_spiderweb_engine.align", ParamValue::Int(align as i64)),
            ]);
            let extra = format!(r#", "fill": "spam", "gate": 0.3, "ends": "{key}", "align": "{akey}""#);
            assert_eq!(triples(&go(&set)), port(&TRIANGLE_F, &extra), "ends {key} align {akey}");
        }
    }
}

#[test]
fn the_engine_keeps_the_shapes_orientation_and_box() {
    // The triangle's base is on the low keys in both PlumSpirit's own fill
    // and the engine's: the widest row is the same end.
    let widest = |v: &Notes| -> u8 {
        let mut per: BTreeMap<u8, u64> = BTreeMap::new();
        for n in v {
            *per.entry(n.2).or_default() += n.1;
        }
        let max = *per.values().max().unwrap();
        *per.iter().find(|(_, d)| **d == max).unwrap().0
    };
    let mut own = shape(&TRIANGLE);
    own.push(("c08_filled_generation", on()));
    let own = go(&own);
    let mut spw = shape(&TRIANGLE);
    spw.extend([("c33_spiderweb_engine", on()), ("c33_spiderweb_engine.fill", ParamValue::Int(1))]);
    let spw = go(&spw);
    assert!(widest(&own) < 60 && widest(&spw) < 60);
    // Inside the box.
    assert!(spw.iter().all(|n| n.0 + n.1 <= 3840 && (48..=84).contains(&n.2)));
    // The generator's own velocity.
    assert!(spw.iter().all(|n| n.3 == 100));
    // Spam notes are a gate long (0.25 beat = 240 ticks) except at the ends.
    let mut s = shape(&SQUARE);
    s.extend([
        ("c33_spiderweb_engine", on()),
        ("c33_spiderweb_engine.fill", ParamValue::Int(2)),
        ("c33_spiderweb_engine.gate", ParamValue::Float(0.25)),
    ]);
    let spam = go(&s);
    let long = spam.iter().filter(|n| n.1 == 240).count();
    assert!(long * 2 > spam.len(), "{long} of {}", spam.len());
}

#[test]
fn outline_keeps_all_open_strokes_from_the_shape_library() {
    let notes = go(&[
        ("c25_save_load_custom_shape_presets", on()),
        (
            "c25_save_load_custom_shape_presets.library",
            ParamValue::Text("Two strokes: ~0,250 500,250 | ~500,750 1000,750".into()),
        ),
        ("c25_save_load_custom_shape_presets.name", ParamValue::Text("Two strokes".into())),
        ("c33_spiderweb_engine", on()),
        ("c33_spiderweb_engine.fill", ParamValue::Int(0)),
    ]);

    assert_eq!(triples(&notes), vec![(0, 1920, 57), (1920, 3840, 75)]);
}

#[test]
fn colored_outlines_take_their_own_grid_cells_over_colored_fill() {
    let drawing = r#"{"strokes":[
        {"kind":"poly","pts":[[0,0],[1,0],[1,1],[0,1],[0,0]],"colour":5},
        {"kind":"poly","pts":[[0.5,0],[0.5,1]],"role":"edge","colour":4},
        {"kind":"poly","pts":[[0,0.5],[1,0.5]],"role":"cut","colour":6}
    ],"areas":[[0.25,0.25,2],[0.25,0.75,3]]}"#;
    for step in [1, 120] {
        let notes = go(&[
            ("c33_spiderweb_engine", on()),
            ("c33_spiderweb_engine.fill", ParamValue::Int(1)),
            ("c33_spiderweb_engine.outlines", on()),
            ("c33_spiderweb_engine.drawing", ParamValue::Text(drawing.into())),
            ("gen.step_ticks", ParamValue::Int(step)),
        ]);
        let covers =
            |at: u64, key, color| notes.iter().any(|n| n.0 <= at && at < n.0 + n.1 && n.2 == key && n.4 == color);
        assert!(covers(960, 55, 2));
        assert!(covers(960, 77, 3));
        assert!(covers(1920, 55, 4));
        assert!(covers(0, 55, 5));
        assert!(!notes.iter().any(|n| n.4 == 6));
        for &[fill, outline] in &[[2, 4], [2, 5], [3, 4], [3, 5]] {
            for f in notes.iter().filter(|n| n.4 == fill) {
                assert!(!notes.iter().any(|o| o.4 == outline && o.2 == f.2 && f.0 < o.0 + o.1 && o.0 < f.0 + f.1));
            }
        }
    }
}

#[test]
fn a_globe_retains_colored_cells_crossing_strokes_and_a_hole() {
    use plumspirit_engine::shape_draw::{AreaMark, Drawing, Kind, Stroke, StrokeRole, fitted_spiderweb_drawing};

    let board = |v: f64| 500.0 + v * 450.0;
    let mut globe = Drawing::default();
    let mut rim = Stroke::new(Kind::Circle, vec![(50.0, 50.0), (950.0, 950.0)], true);
    rim.outline_color = 11;
    globe.strokes.push(rim);
    for offset in [-0.32, 0.32] {
        for vertical in [true, false] {
            let points = (0..=48)
                .map(|i| {
                    let end = f64::from(i) / 24.0 - 1.0;
                    let bow = offset * (1.0 - end * end).sqrt();
                    if vertical { (board(bow), board(end)) } else { (board(end), board(bow)) }
                })
                .collect();
            let mut line = Stroke::new(Kind::Poly, points, false);
            line.outline_color = if vertical { 9 } else { 12 };
            if !vertical {
                line.role = StrokeRole::FillBoundary;
            }
            globe.strokes.push(line);
        }
    }
    let mut hole = Stroke::new(Kind::Circle, vec![(412.0, 412.0), (588.0, 588.0)], true);
    hole.outline_color = 13;
    globe.strokes.push(hole);
    let mut hidden = Stroke::new(Kind::Line, vec![(100.0, 500.0), (900.0, 500.0)], false);
    hidden.visible = false;
    hidden.outline_color = 15;
    globe.strokes.push(hidden);
    let mut color = 0;
    for v in [-0.55, 0.0, 0.55] {
        for u in [-0.55, 0.0, 0.55] {
            let slot = if (u, v) == (0.0, 0.0) {
                0
            } else {
                color += 1;
                color
            };
            globe.areas.push(AreaMark { at: (board(u), board(v)), color: slot });
        }
    }
    let recipe = fitted_spiderweb_drawing(&globe, "Globe").unwrap().to_text();
    for step in [1, 30, 120] {
        let p = values(
            ID,
            &[
                ("gen.step", ParamValue::Choice(11)),
                ("gen.step_ticks", ParamValue::Int(step)),
                ("c33_spiderweb_engine", on()),
                ("c33_spiderweb_engine.fill", ParamValue::Choice(1)),
                ("c33_spiderweb_engine.outlines", on()),
                ("c33_spiderweb_engine.drawing", ParamValue::Text(recipe.clone())),
            ],
        );
        let d = doc_subs(&[], 16);
        let notes = run(&d, ID, &p).unwrap();
        assert_eq!(notes, run(&d, ID, &p).unwrap());
        let colors: std::collections::BTreeSet<_> = notes.iter().map(|n| n.4).collect();
        assert!((1..=8).all(|color| colors.contains(&color)), "{colors:?}");
        assert!(colors.contains(&9) && colors.contains(&11) && colors.contains(&13), "{colors:?}");
        assert!(!colors.contains(&12) && !colors.contains(&15), "{colors:?}");
        assert!(!notes.iter().any(|n| n.2 == 66 && n.0 <= 1920 && 1920 < n.0 + n.1));
        assert!(notes.iter().all(|n| n.1 != 0));
    }
}

/// v1.4 P55 (parity S09, Spiderweb 1.8.3 `tiles.py`): c33's Tiles inside make exactly the port's notes for every
/// layout, flip and color way, each tile color on a Subchannel of its own.
#[test]
fn tiles_inside_make_the_ports_notes() {
    let tile_json = [
        r#"{"kind": "ellipse", "box": [0, 0, 1, 1]}"#,
        r#"{"kind": "poly", "pts": [[0, 0], [1, 0], [1, 1], [0, 1], [0, 0]]}"#,
        r#"{"kind": "poly", "pts": [[0.5, 0], [1, 0.5], [0.5, 1], [0, 0.5], [0.5, 0]]}"#,
        r#"{"kind": "poly", "pts": [[0, 0], [1, 0], [0.5, 1], [0, 0]]}"#,
    ];
    let layouts = ["grid", "brick"];
    let flips = ["none", "h", "v", "hv"];
    let bys = ["diag", "cols", "rows", "checker", "one"];
    let cases: [(usize, usize, usize, usize, i64, bool); 6] = [
        (0, 0, 0, 0, 1, false),
        (1, 1, 1, 1, 2, false),
        (2, 0, 2, 2, 2, true),
        (3, 1, 3, 3, 1, false),
        (3, 0, 1, 4, 1, true),
        (1, 1, 0, 0, 2, false),
    ];
    for (tile, layout, flip, by, fill, whole) in cases {
        let mut set = shape(&TRIANGLE);
        set.extend([
            ("c33_spiderweb_engine", on()),
            ("c33_spiderweb_engine.fill", ParamValue::Int(fill)),
            ("c33_spiderweb_engine.gate", ParamValue::Float(0.125)),
            ("c33_spiderweb_engine.tiles", on()),
            ("c33_spiderweb_engine.tile", ParamValue::Int(tile as i64)),
            ("c33_spiderweb_engine.tile_keys", ParamValue::Int(5)),
            ("c33_spiderweb_engine.tile_length", ParamValue::Float(0.75)),
            ("c33_spiderweb_engine.tile_gap_keys", ParamValue::Int(1)),
            ("c33_spiderweb_engine.tile_gap", ParamValue::Float(0.25)),
            ("c33_spiderweb_engine.tile_layout", ParamValue::Int(layout as i64)),
            ("c33_spiderweb_engine.tile_flip", ParamValue::Int(flip as i64)),
            ("c33_spiderweb_engine.tile_by", ParamValue::Int(by as i64)),
            ("c33_spiderweb_engine.tile_colors", ParamValue::Int(3)),
            ("c33_spiderweb_engine.tile_whole", ParamValue::Bool(whole)),
        ]);
        let native = go(&set);
        let fills = ["empty", "fill", "spam"];
        let extra = format!(
            r#", "fill": "{}", "gate": 0.125, "ends": "round",
            "tiles": {{"of": {{"name": "t", "strokes": [{}]}}, "keys": 5, "length": 0.75,
            "gap_keys": 1, "gap": 0.25, "layout": "{}", "flip": "{}", "by": "{}",
            "colours": 3, "whole": {whole}}}"#,
            fills[fill as usize], tile_json[tile], layouts[layout], flips[flip], bys[by]
        );
        let want = port(&TRIANGLE_F, &extra);
        let case = format!("tile {tile} layout {layout} flip {flip} by {by} fill {fill}");
        assert!(!want.is_empty(), "{case}");
        assert_eq!(triples(&native), want, "{case}");
        // The plain shape is different: the tiles leave gaps.
        let subs: std::collections::BTreeSet<u32> = native.iter().map(|n| n.4).collect();
        let most = if by == 4 { 1 } else { 3 };
        assert!(subs.len() <= most && !subs.is_empty(), "{case}: {subs:?}");
        if by != 4 {
            assert!(subs.len() > 1, "{case}: {subs:?}");
        }
    }
}

/// The center point puts one tile on it.
#[test]
fn the_tiles_center_point_moves_the_grid() {
    let base = |at: Option<(i64, i64)>| {
        let mut set = shape(&SQUARE);
        set.extend([
            ("c33_spiderweb_engine", on()),
            ("c33_spiderweb_engine.fill", ParamValue::Int(1)),
            ("c33_spiderweb_engine.tiles", on()),
            ("c33_spiderweb_engine.tile", ParamValue::Int(1)),
            ("c33_spiderweb_engine.tile_keys", ParamValue::Int(4)),
            ("c33_spiderweb_engine.tile_length", ParamValue::Float(1.0)),
            ("c33_spiderweb_engine.tile_gap_keys", ParamValue::Int(2)),
            ("c33_spiderweb_engine.tile_gap", ParamValue::Float(1.0)),
        ]);
        if let Some((x, y)) = at {
            set.extend([
                ("c33_spiderweb_engine.tile_at", on()),
                ("c33_spiderweb_engine.tile_x", ParamValue::Int(x)),
                ("c33_spiderweb_engine.tile_y", ParamValue::Int(y)),
            ]);
        }
        triples(&go(&set))
    };
    // At the box's lower left corner (0 beats, key 47.5): a tile on keys
    // 46..49 from -480 to 480 ticks, cut to [0, 480) on keys 48, 49.
    let corner = base(Some((0, 0)));
    assert!(corner.contains(&(0, 480, 48)) && corner.contains(&(0, 480, 49)), "{corner:?}");
    assert!(!corner.iter().any(|n| n.2 == 50 || n.2 == 51));
    // The middle is the default (here the corner falls in step with it:
    // a 2-beat, 6-key period); a quarter of the way across moves the grid.
    assert_eq!(base(None), base(Some((500, 500))));
    let quarter = base(Some((250, 500)));
    assert_ne!(base(None), quarter);
    assert!(quarter.contains(&(480, 1440, 64)), "{quarter:?}");
}
