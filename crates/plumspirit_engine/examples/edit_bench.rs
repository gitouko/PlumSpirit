//! Editing benchmark: what one large edit costs, and whether it is right.
//!
//! ```text
//! cargo run --release -p plumspirit_engine --example edit_bench -- [CASE ...] [--notes N[,N...]] [--runs R]
//! ```
//!
//! Every case runs in its own process, so peak memory belongs to that case alone. Each line reports wall time (median
//! of the runs), the process's peak and final resident memory and a fingerprint of the notes: two versions agree only
//! when their fingerprints do. `ladder` covers files, playback and views; this covers selections, tools, undo and the
//! musical clipboard.
//!
//! Cases: `transpose` (a pointwise tool), `stretch` (a tool that reads the whole selection), `duplicate` (a tool that
//! adds notes), `delete`, `paste` (copy, clipboard payload, paste), `scan` (what one settings change costs before a
//! preview starts). `tools [ID ...]` runs every tool (or those named) with its default settings and prints each one's
//! time and result.

use plumspirit_engine::editor::Clipboard;
use plumspirit_engine::editor::interchange::{self, Music, Origin};
use plumspirit_engine::history::{History, HistoryLimits, Operation};
use plumspirit_engine::model::{Bpm, NoteAttrs, NoteOffKind, NoteRecord, PlumDocument};
use plumspirit_engine::transform::registry::BuildCtx;
use plumspirit_engine::transform::run;
use plumspirit_engine::transform::{
    Ctx, Limits, ParamSet, ParamValue, Source, ToolDef, TrackScope, TransformError, tool,
};
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

const CASES: [&str; 6] = ["transpose", "stretch", "duplicate", "delete", "paste", "scan"];

fn status_mb(key: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find(|l| l.starts_with(key));
    line.and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).unwrap_or(0) / 1024
}

/// One track of `n` notes: twelve-note chords every sixteenth on 16 channels.
fn build(n: usize) -> PlumDocument {
    let mut doc = PlumDocument::new_project("edit bench".into(), Bpm::DEFAULT, 960);
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut done = 0;
    while done < n {
        let take = (n - done).min(1 << 20);
        let batch: Vec<NoteRecord> = (done..done + take)
            .map(|i| {
                let r = next();
                let attrs = NoteAttrs::new(
                    (24 + r % 80) as u8,
                    (1 + (r >> 8) % 127) as u8,
                    (i % 16) as u8,
                    64,
                    NoteOffKind::NoteOff,
                );
                NoteRecord::new((i / 12) as u64 * 240, 1 + (r >> 16) % 960, attrs.unwrap())
            })
            .collect();
        let notes = &mut doc.track_mut(0).unwrap().notes;
        notes.append_sorted(&batch, n - done).unwrap();
        done += take;
    }
    doc.track_mut(0).unwrap().infer_subchannels_from_channels();
    doc.track_mut(0).unwrap().notes.select_all();
    doc
}

/// FNV-1a over every field of every note, in stored order.
fn fingerprint(doc: &PlumDocument) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for t in doc.tracks() {
        for v in t.notes.iter() {
            let r = v.record();
            for x in [
                r.start_tick,
                r.duration_ticks,
                u64::from(r.attrs.raw()) << 32 | u64::from(r.sub.0),
                u64::from(r.group),
            ] {
                h = (h ^ x).wrapping_mul(0x0000_0100_0000_01b3);
                h ^= h >> 29;
            }
        }
    }
    h
}

struct Clock(Vec<(&'static str, Vec<Duration>)>);

impl Clock {
    fn time<T>(&mut self, name: &'static str, f: impl FnOnce() -> T) -> T {
        let t = Instant::now();
        let r = f();
        let d = t.elapsed();
        match self.0.iter_mut().find(|x| x.0 == name) {
            Some(x) => x.1.push(d),
            None => self.0.push((name, vec![d])),
        }
        r
    }

    fn medians(&mut self) -> String {
        let step = |(name, d): &mut (&str, Vec<Duration>)| {
            d.sort();
            format!("{name} {:.0}", d[d.len() / 2].as_secs_f64() * 1e3)
        };
        self.0.iter_mut().map(step).collect::<Vec<_>>().join(", ")
    }
}

fn collect(doc: &PlumDocument, def: &ToolDef, values: &ParamSet, ctx: &Ctx) -> Result<Source, TransformError> {
    let scopes = [TrackScope { index: 0, all: false, content: None }];
    run::collect_in(def, doc, &scopes, values, usize::MAX, Some(ctx))
}

fn evaluate(def: &ToolDef, values: &ParamSet, ctx: &Ctx, src: Source) -> Result<run::TransformRun, TransformError> {
    let b = BuildCtx { ctx, stats: &src.stats, tracks: &src.tracks };
    let kernel = def.kernel(values, &b)?;
    let limits = Limits::default();
    run::run_kernel_owned(kernel.as_ref(), src, def.boundary(values), &limits, None)
}

fn run_tool(doc: &PlumDocument, id: &str, set: &[(&str, ParamValue)]) -> run::TransformRun {
    let def = tool(id).expect("tool");
    let mut values = ParamSet::defaults(&(def.spec)().params);
    for (k, v) in set {
        values.set(k, v.clone());
    }
    let ctx = Ctx::simple(960);
    let src = collect(doc, def, &values, &ctx).expect("source");
    evaluate(def, &values, &ctx, src).expect("run")
}

/// Every tool with its default settings: the median time per step and a
/// fingerprint of the result (it must not change with an optimization).
fn all_tools(n: usize, runs: usize, only: &[String]) {
    let doc = build(n);
    let ctx = Ctx::simple(960);
    for def in plumspirit_engine::transform::registry::registry() {
        if !only.is_empty() && !only.iter().any(|id| id == def.id) {
            continue;
        }
        let values = ParamSet::defaults(&(def.spec)().params);
        let mut c = Clock(Vec::new());
        let mut result = String::new();
        for _ in 0..runs {
            let run = c
                .time("read", || collect(&doc, def, &values, &ctx))
                .and_then(|src| c.time("run", || evaluate(def, &values, &ctx, src)));
            result = match run {
                Ok(run) => {
                    let mut h = std::hash::DefaultHasher::new();
                    run.notes.hash(&mut h);
                    format!("{} notes {:016x}", run.notes.len(), h.finish())
                }
                Err(e) => e.user_message(),
            };
        }
        println!("{:<20} ms: {}  {result}", def.id, c.medians());
    }
}

fn case(name: &str, n: usize, runs: usize) {
    let mut doc = build(n);
    let mut h = History::new(HistoryLimits::for_system_memory(Some(8 << 30)));
    h.reset(true);
    let before = fingerprint(&doc);
    let mut c = Clock(Vec::new());
    let mut after = before;
    let mut extra = String::new();
    for _ in 0..runs {
        let mut undo = |c: &mut Clock, h: &mut History, doc: &mut PlumDocument| {
            after = fingerprint(doc);
            c.time("undo", || h.undo(doc).expect("undo").expect("step"));
            assert_eq!(fingerprint(doc), before, "undo restores every note");
            c.time("redo", || h.redo(doc).expect("redo").expect("step"));
            assert_eq!(fingerprint(doc), after, "redo makes the same notes");
            h.undo(doc).expect("undo");
            doc.track_mut(0).unwrap().notes.select_all();
        };
        match name {
            "transpose" | "stretch" | "duplicate" => {
                let (id, set): (&str, Vec<(&str, ParamValue)>) = match name {
                    "transpose" => ("transpose", vec![("semis", ParamValue::Int(3))]),
                    "stretch" => ("stretch", vec![("factor", ParamValue::Float(150.0))]),
                    _ => ("duplicate", vec![]),
                };
                let mut run = c.time("compute", || run_tool(&doc, id, &set));
                extra = format!(" out {}", run.notes.len());
                c.time("apply", || {
                    let op = run::take_operation(&mut doc, &mut run, "bench").expect("op");
                    drop(run);
                    h.apply(&mut doc, op).expect("apply");
                });
                undo(&mut c, &mut h, &mut doc);
            }
            "delete" => {
                c.time("apply", || h.apply(&mut doc, Operation::DeleteSelected { track: 0.into() }).expect("apply"));
                undo(&mut c, &mut h, &mut doc);
            }
            "paste" => {
                let end = doc.track(0).unwrap().content_end_tick();
                let clip = c.time("copy", || Clipboard::copy_selected(doc.track(0).unwrap()).unwrap().unwrap());
                let origin = Origin::new(&doc, 0);
                let music = Music::Notes(clip);
                let bytes = c.time("encode", || interchange::encode(origin, &music).expect("encode"));
                drop(music);
                // The stored checksum covers the payload before it.
                let sum: [u8; 4] = bytes[bytes.len() - 4..].try_into().unwrap();
                extra = format!(" payload {} bytes, crc {:08x}", bytes.len(), u32::from_le_bytes(sum));
                let music = c.time("decode", || interchange::decode(&bytes).expect("decode").1);
                drop(bytes);
                let Music::Notes(clip) = music else { unreachable!() };
                c.time("paste", || {
                    let edit = clip.into_paste(&doc, 0, end).expect("prepare");
                    h.apply(&mut doc, Operation::Prepared { edit, label: "Paste" }).expect("apply");
                });
                undo(&mut c, &mut h, &mut doc);
            }
            "scan" => {
                let s = [TrackScope { index: 0, all: false, content: None }];
                let count = c.time("scan", || Source::scan(&doc, &s).1.count);
                assert_eq!(count, n);
            }
            other => panic!("unknown case {other}"),
        }
    }
    println!(
        "{name:<10} {n:>10}  ms: {}  undo {} MB  peak {} MB, then {} MB  notes {after:016x}{extra}",
        c.medians(),
        h.bytes() >> 20,
        status_mb("VmHWM:"),
        status_mb("VmRSS:"),
    );
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut names, mut sizes, mut runs, mut inner) = (Vec::new(), vec![1_000_000], 1, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--notes" => {
                let v = args.next().expect("a note count");
                sizes = v.split(',').map(|n| n.parse().expect("a note count")).collect();
            }
            "--runs" => runs = args.next().expect("runs").parse().expect("runs"),
            "--inner" => inner = true,
            name => names.push(name.to_owned()),
        }
    }
    if names.is_empty() {
        names = CASES.map(str::to_owned).to_vec();
    }
    if names[0] == "tools" {
        return all_tools(sizes[0], runs, &names[1..]);
    }
    if inner {
        return case(&names[0], sizes[0], runs);
    }
    let exe = std::env::current_exe().expect("own path");
    for n in sizes {
        for name in &names {
            let status = std::process::Command::new(&exe)
                .args([name, "--inner", "--notes", &n.to_string(), "--runs", &runs.to_string()])
                .status()
                .expect("start a case");
            if !status.success() {
                println!("{name:<10} {n:>10}  FAILED ({status})");
            }
        }
    }
}
