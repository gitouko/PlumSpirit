//! v1.2 measurement (Savrien: "DTYD is like 4x too slow"): plays an imported project through the real worker, ring and
//! external MIDI dispatcher with a simulated output, as fast as the worker produces it, and reports the production time
//! against the song's length (above 1.0 the device starves and playback stretches).
//!
//! `PLUMSPIRIT_PROFILE_FILE=song.flp cargo test --release -p plumspirit project_worker_speed -- --ignored --nocapture`

#[cfg(test)]
mod tests {
    use super::super::engine::{AudioEngine, Command, RenderConfig};
    use super::super::midi_out::{Dispatcher, ExternalRoute, MidiPort};
    use super::super::synth::SynthConfig;
    use plumspirit_engine::interop::import::{ForeignControl, import_path};
    use plumspirit_engine::model::TempoMap;
    use plumspirit_engine::playback::{PlaybackIndex, PlaybackSetup};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    struct CountPort {
        calls: AtomicU64,
        cost_ns: u64,
    }

    impl MidiPort for CountPort {
        fn short(&self, _: u32) -> bool {
            self.calls.fetch_add(1, Ordering::Relaxed);
            if self.cost_ns > 0 {
                let t = Instant::now();
                while (t.elapsed().as_nanos() as u64) < self.cost_ns {
                    std::hint::spin_loop();
                }
            }
            true
        }
        fn sysex(&self, _: &[u8]) -> bool {
            true
        }
    }

    #[test]
    #[ignore = "measurement: PLUMSPIRIT_PROFILE_FILE, --release --ignored --nocapture"]
    fn project_worker_speed() {
        let Some(path) = std::env::var_os("PLUMSPIRIT_PROFILE_FILE") else {
            eprintln!("PLUMSPIRIT_PROFILE_FILE not set");
            return;
        };
        let cost_ns: u64 = std::env::var("PLUMSPIRIT_PROFILE_COST_NS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        let keep_all = std::env::var_os("PLUMSPIRIT_PROFILE_KEEP_ALL").is_some();
        let (doc, _) = import_path(
            std::path::Path::new(&path),
            &Default::default(),
            ForeignControl { cancel: Default::default(), progress: None },
        )
        .expect("import")
        .expect("format");
        let sr = 48_000u32;
        let cfg = SynthConfig { external_keep_all: keep_all, ..SynthConfig::default() };
        let engine = AudioEngine::headless_render(sr, cfg, RenderConfig::default());
        let port = Arc::new(CountPort { calls: 0.into(), cost_ns });
        let route = ExternalRoute::new("sim".into(), port.clone());
        let mut dispatcher = Dispatcher::start(&engine.shared, sr).expect("dispatcher");
        dispatcher.set_routes(vec![route.clone()]);
        engine.send(Command::SetRoutes(vec![route.clone()]));
        let mut setup = PlaybackSetup::for_document(&doc);
        setup.routes = vec![1; doc.track_count()];
        setup.route_count = 2;
        let t = Instant::now();
        let index = Arc::new(PlaybackIndex::new(
            &doc,
            setup.control_indexes(&doc),
            Arc::new(TempoMap::for_document(&doc, sr)),
            &setup,
        ));
        let end = index.tempo.frame_at_tick(index.end_tick);
        println!("index {:.2} s, song {:.1} s", t.elapsed().as_secs_f64(), end as f64 / f64::from(sr));
        engine.send(Command::Play { index, tick: 0, generation: 1, looping: None, restrike: true });
        engine.wait_playing(true);
        let t = Instant::now();
        let mut last = (0.0, 0.0);
        let mut frames = 0u64;
        let block = 1024usize;
        let limit = std::env::var("PLUMSPIRIT_PROFILE_SECONDS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(end, |s| (s * u64::from(sr)).min(end));
        let mut report = 0u64;
        let realtime = std::env::var_os("PLUMSPIRIT_PROFILE_REALTIME").is_some();
        let mut out = vec![0f32; block * 2];
        let period = std::time::Duration::from_secs_f64(block as f64 / f64::from(sr));
        let mut heard = 0u64;
        while frames < limit {
            if realtime {
                // A device cadence: one callback per period, starving when
                // the worker is behind (the position then stretches).
                let due = t + period * ((frames / block as u64) as u32 + 1);
                if let Some(d) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(d);
                }
                let before = engine.shared.ring.read_pos();
                engine.profile_callback(&mut out, &mut last);
                heard += (engine.shared.ring.read_pos() - before) / 2;
            } else {
                engine.pump(block, &mut last);
                heard += block as u64;
            }
            frames += block as u64;
            if frames >= report + u64::from(sr) * 10 {
                report = frames;
                let song = heard as f64 / f64::from(sr);
                println!(
                    "song {song:6.1} s wall {:6.2} s ratio {:.3} sent {}",
                    t.elapsed().as_secs_f64(),
                    t.elapsed().as_secs_f64() / song,
                    port.calls.load(Ordering::Relaxed)
                );
            }
        }
        let song = heard as f64 / f64::from(sr);
        let wall = t.elapsed().as_secs_f64();
        let stats = route.delivery_stats(engine.shared.ring.read_pos());
        println!(
            "TOTAL song {song:.1} s wall {wall:.2} s ratio {:.3} sent {} expired {} aborted {} underruns {}",
            wall / song,
            port.calls.load(Ordering::Relaxed),
            stats.expired_ons,
            stats.aborted,
            engine.shared.underruns.load(Ordering::Relaxed)
        );
    }
}
