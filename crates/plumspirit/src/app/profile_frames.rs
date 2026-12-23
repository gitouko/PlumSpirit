//! v1.2 measurement (Savrien: DTYD "4x too slow"): frame times of the real
//! app with an imported project, Track List and Piano Roll.
//!
//! `PLUMSPIRIT_PROFILE_FILE=song.flp cargo test --release -p plumspirit
//! --bin PlumSpirit project_frame_times -- --ignored --nocapture`

use super::test_support::Harness;
use super::track_list::MainView;
use plumspirit_engine::interop::import::{ForeignControl, import_path};
use std::time::Instant;

/// Measures the actual Piano Roll frame path while advancing the song clock
/// by 1/60 second. The input MIDI stays outside the test and source archive.
#[test]
#[ignore = "measurement: set PLUMSPIRIT_PROFILE_MIDI and PLUMSPIRIT_PROFILE_START_MS"]
fn crashpoint_follow_frames() {
    use plumspirit_engine::analysis::Timing;
    use plumspirit_engine::midi::import::{ImportControl, import_file};
    use std::time::Duration;

    let path = std::env::var_os("PLUMSPIRIT_PROFILE_MIDI").expect("set PLUMSPIRIT_PROFILE_MIDI");
    let start_ms: u64 = std::env::var("PLUMSPIRIT_PROFILE_START_MS")
        .expect("set the start of the lead-in in milliseconds")
        .parse()
        .unwrap();
    let (mut doc, _) = import_file(std::path::Path::new(&path), ImportControl::default()).unwrap();
    if std::env::var_os("PLUMSPIRIT_PROFILE_ONION").is_some() {
        doc.project_mut().onion.mode = plumspirit_engine::model::OnionMode::AllOthers;
    }
    let timing = Timing::for_document(&doc);
    println!("{} score notes, {} tracks", doc.note_count(), doc.tracks().len());
    let mut h = Harness::new(doc);
    h.app.main_view = MainView::PianoRoll;
    let track = 1.min(h.doc().tracks().len() - 1);
    h.app.select_track(track);
    h.app.settings.follow_playhead = true;
    h.app.settings.live_keys = true;
    h.app.settings.velocity_lane_visible = false;
    h.app.settings.progressor.enabled = true;
    h.app.settings.progressor.scope = super::progressor::ScopeSetting::Audible;
    h.app.settings.progressor.template =
        "NPS: {nps} · Poly: {poly} · PPS: {pps}\nPeak Poly: {peak_poly} · Peak NPS: {peak_nps}".into();
    let pos = |nanos| timing.tick_at_nanos(start_ms * 1_000_000 + nanos);
    h.app.roll.view.time.origin_tick = pos(0);
    h.app.roll.view.time.pixels_per_tick = 2.0;
    let size = egui::vec2(1280.0, 720.0);
    let waiting = Instant::now();
    h.app.transport.set_profile_playhead(pos(0));
    loop {
        h.app_frame(size, 1.0);
        if h.app.analysis.index().is_some() && !h.app.analysis.profile_pending() {
            break;
        }
        assert!(waiting.elapsed() < Duration::from_secs(120), "analysis did not settle");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(h.app.progressor_text().is_some());
    for phase in 0..3 {
        let mut samples = Vec::with_capacity(120);
        for i in 0..120 {
            let tick = pos((phase * 120 + i) * 1_000_000_000 / 60);
            h.app.transport.set_profile_playhead(tick);
            let frame = Instant::now();
            h.app_frame(size, 1.0);
            samples.push(frame.elapsed().as_secs_f64() * 1000.0);
        }
        let (_, median, p95, p99, max) = super::bench::summary(&samples);
        println!("phase={phase} median_ms={median:.3} p95_ms={p95:.3} p99_ms={p99:.3} max_ms={max:.3}");
    }
}

#[test]
#[ignore = "measurement: PLUMSPIRIT_PROFILE_FILE, --release --ignored --nocapture"]
fn project_frame_times() {
    let Some(path) = std::env::var_os("PLUMSPIRIT_PROFILE_FILE") else {
        eprintln!("PLUMSPIRIT_PROFILE_FILE not set");
        return;
    };
    let (doc, _) = import_path(
        std::path::Path::new(&path),
        &Default::default(),
        ForeignControl { cancel: Default::default(), progress: None },
    )
    .expect("import")
    .expect("format");
    let mut h = Harness::new(doc);
    let size = egui::vec2(1920.0, 1080.0);
    for (name, view) in [("track list", MainView::TrackList), ("piano roll", MainView::PianoRoll)] {
        h.app.main_view = view;
        let mut times = Vec::new();
        for _ in 0..8 {
            let t = Instant::now();
            let shapes = h.app_frame(size, 1.0);
            times.push((t.elapsed().as_secs_f64() * 1000.0, shapes.len()));
        }
        println!("{name}: frame ms/shapes {times:.1?}");
    }
}

/// v1.2: PNG snapshots of the real app (software rasterizer) for layout review in cloud sessions:
/// `PLUMSPIRIT_SNAPSHOT_DIR=dir` (and optionally `PLUMSPIRIT_PROFILE_FILE`) `cargo test --release -p plumspirit --bin
/// PlumSpirit ui_snapshots -- --ignored`.
#[test]
#[ignore = "snapshots: PLUMSPIRIT_SNAPSHOT_DIR"]
fn ui_snapshots() {
    let Some(dir) = std::env::var_os("PLUMSPIRIT_SNAPSHOT_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let doc = match std::env::var_os("PLUMSPIRIT_PROFILE_FILE") {
        Some(path) => {
            import_path(
                std::path::Path::new(&path),
                &Default::default(),
                ForeignControl { cancel: Default::default(), progress: None },
            )
            .expect("import")
            .expect("format")
            .0
        }
        None => crate::audio::profile::bursts(64, 32, 240),
    };
    let mut h = Harness::new(doc);
    let size = egui::vec2(1600.0, 900.0);
    for theme in [
        crate::settings::ThemeSetting::Light,
        crate::settings::ThemeSetting::Dark,
        crate::settings::ThemeSetting::FlDark,
    ] {
        let ctx = h.ctx.clone();
        h.app.set_theme(theme, &ctx);
        for (name, view) in [("tracklist", MainView::TrackList), ("roll", MainView::PianoRoll)] {
            h.app.main_view = view;
            let t = Instant::now();
            h.snapshot_png(size, &dir.join(format!("{name}-{}.png", theme.as_str())));
            println!("{name} {}: {:.1} s", theme.as_str(), t.elapsed().as_secs_f64());
        }
    }
}
