//! Imports a project file and prints its time base, tempo points and length (diagnosis of time-base problems, e.g.
//! PPQ-modded FLPs). `cargo run -p plumspirit_engine --example flp_probe -- FILE`
use plumspirit_engine::interop::import::{ForeignControl, import_path};
use std::path::Path;

fn main() {
    let path = std::env::args().nth(1).expect("file");
    let limits = Default::default();
    let control = ForeignControl { cancel: Default::default(), progress: None };
    let (doc, report) = import_path(Path::new(&path), &limits, control).expect("import").expect("format");
    println!("division: {:?}", doc.division());
    let c = doc.conductor();
    println!("tempo points: {}", c.tempo_points().len());
    for t in c.tempo_points().iter().take(8) {
        println!("  tick {} value {:?} interp {:?}", t.tick, t.value, t.interp);
    }
    println!("meter: {:?}", c.time_signatures().iter().take(3).collect::<Vec<_>>());
    let mut last = 0u64;
    let mut notes = 0u64;
    for i in 0..doc.track_count() {
        let t = doc.track(i).unwrap();
        notes += t.notes.len() as u64;
        last = last.max(t.notes.max_end().unwrap_or(0));
    }
    println!("tracks {} notes {} last tick {}", doc.track_count(), notes, last);
    let tm = plumspirit_engine::model::TempoMap::for_document_at(
        &doc,
        48_000,
        plumspirit_engine::model::tempo::Speed::NORMAL,
    );
    println!("seconds at last tick: {:.2}", tm.seconds_at_tick(last));
    let mut tempos = 0usize;
    for t in doc.tracks() {
        for (tick, us) in t.events.tempos() {
            if tempos < 12 {
                println!("  track tempo at {tick}: {us} us = {:.3} BPM", 60e6 / us as f64);
            }
            tempos += 1;
        }
    }
    println!("track tempo events: {tempos}; conductor editable: {}", c.timing_editable());
    for l in report.lines.iter().take(40) {
        let s = format!("{l:?}");
        println!("  {}", &s[..s.len().min(220)]);
    }
    {
        fn gcd(a: u64, b: u64) -> u64 {
            if b == 0 { a } else { gcd(b, a % b) }
        }
        let mut starts = Vec::new();
        let mut lens = Vec::new();
        for ti in 0..doc.track_count() {
            for pc in doc.placed_contents(ti) {
                starts.push(pc.placement.start);
                let (lo, hi) = pc.window();
                if hi != u64::MAX {
                    lens.push(hi - lo);
                }
            }
        }
        let g = starts.iter().fold(0, |a, &b| gcd(a, b));
        let gl = lens.iter().fold(0, |a, &b| gcd(a, b));
        let mut hist = std::collections::BTreeMap::new();
        for &s in &starts {
            for m in [512u64, 1024, 2048, 4096, 8192, 16384] {
                if s % m == 0 {
                    *hist.entry(m).or_insert(0usize) += 1;
                }
            }
        }
        println!("placements {} gcd(start) {g} gcd(len) {gl} divisible {:?}", starts.len(), hist);
        let mut ls = lens.clone();
        ls.sort();
        ls.dedup();
        println!("distinct window lengths (first 20): {:?}", &ls[..ls.len().min(20)]);
        let mut ng = 0u64;
        let mut nd = 0u64;
        let mut cnt = 0;
        for t in doc.tracks() {
            for n in t.notes.iter().take(200_000) {
                ng = gcd(ng, n.start_tick);
                nd = gcd(nd, n.duration_ticks);
                cnt += 1;
            }
        }
        println!("note gcd start {ng} dur {nd} over {cnt}");
    }
    let end = doc.content_end_tick();
    println!("content end tick {} = {:.2} quarters = {:.2} s", end, end as f64 / 2048.0, tm.seconds_at_tick(end));
    println!("report: ppq {} seconds {:.2} notes {}", report.ppq, report.seconds, report.imported_notes);
}
