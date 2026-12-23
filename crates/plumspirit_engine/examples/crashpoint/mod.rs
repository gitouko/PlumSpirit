// The sparse → dense → sparse fixture for sched_bench. This measures scheduler
// work against a timed counting sink. There is no backend, PCM or wall pacing.
use plumspirit_engine::model::document::PlumDocument;
use plumspirit_engine::model::note::{NoteAttrs, NoteOffKind};
use plumspirit_engine::model::note_store::NoteStoreBuilder;
use plumspirit_engine::model::project::Bpm;
use plumspirit_engine::model::tempo::TempoMap;
use plumspirit_engine::playback::{PlaybackIndex, PlaybackSetup, Scheduler, SchedulerLimits, SynthSink};
use std::sync::Arc;
use std::time::Instant;

const PPQN: u32 = 960;
const BPM: u64 = 522;
const TICKS_PER_SECOND: u64 = PPQN as u64 * BPM / 60;
const START: u64 = TICKS_PER_SECOND / 4;
const END: u64 = START + TICKS_PER_SECOND;
const RATE: u32 = 48_000;
const BLOCK: u32 = 64;

#[derive(Default)]
struct TimedCount {
    frame: u64,
    offset: u32,
    on: u64,
    off: u64,
    checksum: u64,
    melody: Vec<(u64, u8, u8)>,
}

impl TimedCount {
    fn record(&mut self, status: u8, key: u8, velocity: u8) {
        let at = self.frame + u64::from(self.offset);
        let packed = u64::from(status) << 16 | u64::from(key) << 8 | u64::from(velocity);
        self.checksum = (self.checksum ^ packed ^ at.rotate_left(24)).wrapping_mul(0x100000001b3);
        if status & 15 == 15 && matches!(status & 0xf0, 0x80 | 0x90) {
            self.melody.push((at, key, velocity));
        }
    }
}

impl SynthSink for TimedCount {
    fn note_on(&mut self, channel: u8, key: u8, velocity: u8) {
        self.on += 1;
        self.record(0x90 | channel, key, velocity);
    }
    fn note_off(&mut self, channel: u8, key: u8) {
        self.off += 1;
        self.record(0x80 | channel, key, 0);
    }
    fn channel_message(&mut self, status: u8, key: u8, velocity: u8) {
        self.record(status, key, velocity);
    }
    fn silence(&mut self) {}
    fn reset(&mut self) {}
    fn timed(&self) -> bool {
        true
    }
    fn at_offset(&mut self, offset: u32) {
        self.offset = offset;
    }
}

fn append(store: &mut NoteStoreBuilder, tick: u64, gate: u64, key: u8, vel: u8, channel: u8) {
    let attrs = NoteAttrs::new(key, vel, channel, 0, NoteOffKind::NoteOff).unwrap();
    let id = store.push(tick, attrs).unwrap();
    store.set_duration(id, gate).unwrap();
}

pub fn run(mut args: impl Iterator<Item = String>) {
    let dense: u64 = args.next().expect("dense notes").parse().expect("dense notes");
    let gate: u64 = args.next().expect("gate in ticks").parse().expect("gate in ticks");
    let quiet: u64 = args.next().expect("quiet percentage").parse().expect("quiet percentage");
    let skip = match args.next().as_deref() {
        Some("keep") => false,
        Some("skip") => true,
        _ => panic!("choose keep or skip"),
    };
    assert!(dense <= 56_500_000 && (1..=TICKS_PER_SECOND).contains(&gate) && quiet <= 100);
    let start = Instant::now();
    let bpm = Bpm::new(BPM, 0).unwrap();
    let mut doc = PlumDocument::new_project("Crashpoint fixture".into(), bpm, PPQN);
    let mut store = NoteStoreBuilder::new();
    let melody = [
        (START / 4, 150, 60),
        (START / 2, TICKS_PER_SECOND + START, 64),
        (START + TICKS_PER_SECOND / 2, 150, 67),
        (END + START, 150, 72),
        (END + START * 3, 150, 76),
    ];
    let mut phrase = melody.into_iter().peekable();
    let mut quiet_count = 0;
    let mut seed = 0x8e0f_7dc1_a2b5_6913u64;
    for i in 0..dense {
        let tick = START + i * TICKS_PER_SECOND / dense;
        while let Some((at, len, key)) = phrase.next_if(|entry| entry.0 <= tick) {
            append(&mut store, at, len, key, 100, 15);
        }
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let vel = if seed % 100 < quiet {
            quiet_count += 1;
            5
        } else {
            100
        };
        append(&mut store, tick, gate, (i % 128) as u8, vel, 0);
    }
    for (at, len, key) in phrase {
        append(&mut store, at, len, key, 100, 15);
    }
    doc.track_mut(0).unwrap().notes = store.finish(&[]);
    let fixture = start.elapsed();
    let start = Instant::now();
    let tempo = Arc::new(TempoMap::for_document(&doc, RATE));
    let mut setup = PlaybackSetup::for_document(&doc);
    setup.routes[0] = 1;
    setup.route_count = 2;
    let index = Arc::new(PlaybackIndex::new(&doc, setup.control_indexes(&doc), tempo.clone(), &setup));
    let index_time = start.elapsed();
    let mut limits = SchedulerLimits::default();
    if skip {
        limits.processing.velocity_band = Some((1, 25));
    }
    let mut scheduler = Scheduler::new(index, limits);
    let mut unused = super::Count::default();
    let mut sink = TimedCount::default();
    scheduler.seek_multi(0, &mut [&mut unused, &mut sink]);
    let mut timings = [Vec::new(), Vec::new(), Vec::new()];
    let burst_start = tempo.frame_at_tick(START);
    let burst_end = tempo.frame_at_tick(END + gate);
    let stop = tempo.frame_at_tick(END + TICKS_PER_SECOND);
    let start = Instant::now();
    while sink.frame < stop {
        let phase = if sink.frame + u64::from(BLOCK) <= burst_start {
            0
        } else if sink.frame < burst_end {
            1
        } else {
            2
        };
        let block_start = Instant::now();
        scheduler.advance_multi(BLOCK, &mut [&mut unused, &mut sink]);
        timings[phase].push(block_start.elapsed());
        sink.frame += u64::from(BLOCK);
    }
    let elapsed = start.elapsed();
    let stats = scheduler.stats();
    let expected = dense - if skip { quiet_count } else { 0 } + melody.len() as u64;
    let logical_poly = (0..TICKS_PER_SECOND)
        .map(|tick| {
            let upper = ((tick + 1) * dense).div_ceil(TICKS_PER_SECOND);
            let lower = ((tick + 1).saturating_sub(gate) * dense).div_ceil(TICKS_PER_SECOND);
            let at = tick + START;
            upper - lower + melody.iter().filter(|&&(start, len, _)| start <= at && at < start + len).count() as u64
        })
        .max()
        .unwrap();
    println!(
        "crashpoint bpm={BPM} ppqn={PPQN} sample_rate={RATE} block={BLOCK} dense={dense} gate={gate} logical_poly={logical_poly} quiet={quiet_count} skip={skip} fixture_ms={:.3} index_ms={:.3}",
        fixture.as_secs_f64() * 1e3,
        index_time.as_secs_f64() * 1e3
    );
    println!(
        "clock scheduled_frames={} wall_ms={:.3} on={} off={} expected={expected} checksum={:016x} {stats:?}",
        sink.frame,
        elapsed.as_secs_f64() * 1e3,
        sink.on,
        sink.off,
        sink.checksum
    );
    for (phase, samples) in ["entry", "burst", "recovery"].into_iter().zip(&mut timings) {
        samples.sort_unstable();
        let ms = |i: usize| samples[i].as_secs_f64() * 1e3;
        let active = samples.iter().map(|s| s.as_secs_f64()).sum::<f64>();
        let over = samples.iter().filter(|s| s.as_secs_f64() > f64::from(BLOCK) / f64::from(RATE)).count();
        let last = samples.len() - 1;
        println!(
            "{phase} blocks={} active_ms={:.3} p50_ms={:.4} p95_ms={:.4} p99_ms={:.4} max_ms={:.4} over_block_period={over}",
            samples.len(),
            active * 1e3,
            ms(last / 2),
            ms(last * 95 / 100),
            ms(last * 99 / 100),
            ms(last)
        );
    }
    println!("melody {:?}", sink.melody);
    assert_eq!(sink.on, expected);
    assert_eq!(sink.off, expected);
    assert_eq!(sink.melody.len(), melody.len() * 2);
}
