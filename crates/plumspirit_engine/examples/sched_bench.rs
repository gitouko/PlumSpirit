//! Runs the playback scheduler over a whole project as fast as it can with a counting sink: how long event production
//! takes for the song's length (a value above 1.0 means real-time playback falls behind and stretches). `cargo run
//! --release -p plumspirit_engine --example sched_bench -- FILE`
use plumspirit_engine::interop::import::{ForeignControl, import_path};
use plumspirit_engine::playback::{PlaybackIndex, Scheduler, SchedulerLimits, SynthSink};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

mod crashpoint;

#[derive(Default)]
struct Count {
    on: u64,
    off: u64,
    other: u64,
}

impl SynthSink for Count {
    fn note_on(&mut self, _c: u8, _k: u8, _v: u8) {
        self.on += 1;
    }
    fn note_off(&mut self, _c: u8, _k: u8) {
        self.off += 1;
    }
    fn channel_message(&mut self, _s: u8, _a: u8, _b: u8) {
        self.other += 1;
    }
    fn silence(&mut self) {}
    fn reset(&mut self) {}
}

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("file or --crashpoint");
    if path == "--crashpoint" {
        crashpoint::run(args);
        return;
    }
    let t0 = Instant::now();
    let (doc, _) = import_path(
        Path::new(&path),
        &Default::default(),
        ForeignControl { cancel: Default::default(), progress: None },
    )
    .expect("import")
    .expect("format");
    println!("import {:.1} s", t0.elapsed().as_secs_f64());
    let rate = 48_000u32;
    let t1 = Instant::now();
    let index = Arc::new(PlaybackIndex::build(&doc, rate));
    println!("index {:.1} s, {} notes, {} routes", t1.elapsed().as_secs_f64(), index.note_count(), index.route_count());
    let mut s = Scheduler::new(index, SchedulerLimits::default());
    let mut sink = Count::default();
    s.seek(0, &mut sink);
    let block = 512u32;
    let t2 = Instant::now();
    let mut frames = 0u64;
    let mut last_report = 0u64;
    while !s.finished() {
        s.advance(block, &mut sink);
        frames += u64::from(block);
        if frames - last_report >= u64::from(rate) * 20 {
            last_report = frames;
            let song = frames as f64 / f64::from(rate);
            let wall = t2.elapsed().as_secs_f64();
            println!("song {song:7.1} s  wall {wall:7.2} s  ratio {:.3}  ons {}", wall / song, sink.on);
        }
        if frames > u64::from(rate) * 600 {
            break;
        }
    }
    let song = frames as f64 / f64::from(rate);
    let wall = t2.elapsed().as_secs_f64();
    println!(
        "TOTAL song {song:.1} s wall {wall:.2} s ratio {:.3} ons {} offs {} other {}",
        wall / song,
        sink.on,
        sink.off,
        sink.other
    );
}
