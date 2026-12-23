//! V11-FMT-01 / V11-FMT-02: the owner's real FL Studio and Domino projects, decoded by the engine and compared field by
//! field with the independent Python oracle `tools/v11_fixture_probe.py`.
//!
//! The fixtures are the owner's private music and are never committed. Run with (release, one at a time):
//!
//! ```text
//! python3 -I tools/v11_fixture_probe.py --flp A.flp --dms B.dms > oracle.json
//! PLUMSPIRIT_V11_FLP=A.flp PLUMSPIRIT_V11_DMS=B.dms PLUMSPIRIT_V11_ORACLE=oracle.json \
//!   cargo test --release -p plumspirit_engine --test v11_fixtures -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Each test also checks the source SHA-256 recorded in docs/v1_1/FORMAT_EVIDENCE.md
//! through the oracle, so a similarly named file cannot pass by accident.

use plumspirit_engine::codec::Crc32;
use plumspirit_engine::interop::dms::{self, DmsNote, DmsVisitor};
use plumspirit_engine::interop::flp::{self, FlpNote, FlpVisitor};
use plumspirit_engine::interop::import::{self, Fidelity, ForeignControl};
use plumspirit_engine::interop::{Cancel, DecodeLimits};
use plumspirit_engine::json::{self, Value};
use std::collections::BTreeMap;
use std::time::Instant;

const FLP_SHA256: &str = "f0399c2edd6638bdd6cebbe13a96ffbc04411239237923c6675cd8aafa19d306";
const DMS_SHA256: &str = "86dd605da77f3928d7fae69acf05e14d2668699af079ae0bd319b2396000d3b2";

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.is_empty())
}

fn oracle() -> Value {
    let p = env("PLUMSPIRIT_V11_ORACLE").expect("PLUMSPIRIT_V11_ORACLE");
    json::parse(&std::fs::read_to_string(p).expect("oracle")).expect("oracle json")
}

fn num(v: &Value, path: &[&str]) -> u64 {
    let mut x = v;
    for k in path {
        x = x.get(k).unwrap_or_else(|| panic!("oracle lacks {path:?}"));
    }
    x.as_f64().unwrap_or_else(|| panic!("{path:?} is not a number")) as u64
}

fn peak_rss_kib() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    s.lines().find(|l| l.starts_with("VmHWM:"))?.split_whitespace().nth(1)?.parse().ok()
}

#[derive(Default)]
struct PatternStats {
    notes: u64,
    crc: Crc32,
    sum_pos: u64,
    sum_len: u64,
    sum_key: u64,
    sum_vel: u64,
    min_key: u64,
    max_key: u64,
    max_end: u64,
    rack: BTreeMap<u16, u64>,
}

#[derive(Default)]
struct PlaylistStats {
    items: u64,
    sum_pos: u64,
    sum_len: u64,
    max_end: u64,
    offsets_consistent: u64,
    no_offsets: u64,
    refs: BTreeMap<String, u64>,
    rvidx: BTreeMap<u16, u64>,
}

#[derive(Default)]
struct FlpDigest {
    patterns: BTreeMap<u16, PatternStats>,
    playlist: Vec<(u64, u32)>,
    items: PlaylistStats,
}

impl FlpVisitor for FlpDigest {
    fn note(&mut self, pattern: Option<u16>, n: &FlpNote) {
        let s = self
            .patterns
            .entry(pattern.expect("pattern context"))
            .or_insert_with(|| PatternStats { min_key: u64::MAX, ..PatternStats::default() });
        s.notes += 1;
        s.crc.update(&n.to_bytes());
        s.sum_pos += u64::from(n.position);
        s.sum_len += u64::from(n.length);
        s.sum_key += u64::from(n.key);
        s.sum_vel += u64::from(n.velocity);
        s.min_key = s.min_key.min(u64::from(n.key));
        s.max_key = s.max_key.max(u64::from(n.key));
        s.max_end = s.max_end.max(u64::from(n.position) + u64::from(n.length));
        *s.rack.entry(n.rack_channel).or_default() += 1;
    }
    fn playlist_item(&mut self, _i: u64, it: &flp::PlaylistItem) {
        let p = &mut self.items;
        p.items += 1;
        p.sum_pos += u64::from(it.position);
        p.sum_len += u64::from(it.length);
        p.max_end = p.max_end.max(u64::from(it.position) + u64::from(it.length));
        if it.start_offset >= 0
            && it.end_offset >= 0
            && i64::from(it.end_offset) - i64::from(it.start_offset) == i64::from(it.length)
        {
            p.offsets_consistent += 1;
        }
        if it.start_offset == -1 && it.end_offset == -1 {
            p.no_offsets += 1;
        }
        let key = it.pattern().map_or("channel".to_string(), |n| n.to_string());
        *p.refs.entry(key).or_default() += 1;
        *p.rvidx.entry(it.track_rvidx).or_default() += 1;
    }
    fn event(&mut self, _o: u64, id: u8, v: flp::FlpValue<'_>) {
        if let (flp::EV_PLAYLIST, flp::FlpValue::Data(d)) = (id, v) {
            self.playlist.push((d.len() as u64, Crc32::of(d)));
        }
    }
}

#[test]
#[ignore = "needs the owner's private FLP fixture and the oracle JSON"]
fn the_owner_flp_decodes_exactly_like_the_independent_oracle() {
    let path = env("PLUMSPIRIT_V11_FLP").expect("PLUMSPIRIT_V11_FLP");
    let o = oracle();
    let of = o.get("flp").expect("oracle flp");
    assert_eq!(of.get("sha256").and_then(Value::as_str), Some(FLP_SHA256));
    let t = Instant::now();
    let file = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(&path).unwrap());
    let mut d = FlpDigest::default();
    let s = flp::decode(file, &DecodeLimits::default(), Cancel::default(), &mut d).unwrap();
    let secs = t.elapsed().as_secs_f64();
    assert_eq!(u64::from(s.header.header_len), num(of, &["header_len"]));
    assert_eq!(u64::from(s.header.channels), num(of, &["channels"]));
    assert_eq!(u64::from(s.header.ppq), num(of, &["ppq"]));
    assert_eq!(u64::from(s.header.data_len), num(of, &["data_len"]));
    assert_eq!(s.trailing_bytes, 0);
    assert_eq!(s.events, num(of, &["events"]));
    assert_eq!(s.note_records, num(of, &["note_records"]));
    assert_eq!(s.unrecognized_note_blobs, 0);
    assert_eq!(s.version.as_deref(), of.get("version").and_then(Value::as_str));
    assert_eq!(u64::from(s.tempo_milli_bpm.unwrap()), num(of, &["tempo_milli_bpm"]));
    for (id, n) in &s.event_counts {
        assert_eq!(*n, num(of, &["event_counts", &id.to_string()]), "event {id}");
    }
    let op = of.get("patterns").unwrap();
    assert_eq!(d.patterns.len(), op.as_obj_len());
    for (p, st) in &d.patterns {
        let k = p.to_string();
        let q = |f: &str| num(op, &[&k, f]);
        assert_eq!(st.notes, q("notes"), "pattern {p}");
        assert_eq!(u64::from(st.crc.finish()), q("crc32"), "pattern {p} crc");
        assert_eq!((st.sum_pos, st.sum_len), (q("sum_pos"), q("sum_len")));
        assert_eq!((st.sum_key, st.sum_vel), (q("sum_key"), q("sum_vel")));
        assert_eq!((st.min_key, st.max_key, st.max_end), (q("min_key"), q("max_key"), q("max_end")));
        for (r, n) in &st.rack {
            assert_eq!(*n, num(op, &[&k, "rack", &r.to_string()]), "pattern {p} rack {r}");
        }
    }
    let pl = of.get("playlist_blobs").and_then(Value::as_arr).unwrap();
    assert_eq!(d.playlist.len(), pl.len());
    for (a, b) in d.playlist.iter().zip(pl) {
        assert_eq!((a.0, u64::from(a.1)), (num(b, &["bytes"]), num(b, &["crc32"])));
    }
    println!(
        "FLP: {} events, {} note records in {} patterns, {} playlist items, {:.2} s, peak RSS {:?} KiB",
        s.events,
        s.note_records,
        d.patterns.len(),
        s.playlist_items,
        secs,
        peak_rss_kib()
    );
}

#[derive(Default)]
struct TrackStats {
    notes: u64,
    crc: Crc32,
    sum_pos: u64,
    sum_gate: u64,
    sum_key: u64,
    sum_vel: u64,
    max_end: u64,
    children: BTreeMap<u16, u64>,
}

#[derive(Default)]
struct DmsDigest {
    tracks: Vec<TrackStats>,
}

impl DmsVisitor for DmsDigest {
    fn track_begin(&mut self, t: u32) {
        assert_eq!(t as usize, self.tracks.len());
        self.tracks.push(TrackStats::default());
    }
    fn track_chunk(&mut self, t: u32, id: u16, _d: &[u8]) {
        *self.tracks[t as usize].children.entry(id).or_default() += 1;
    }
    fn event(&mut self, t: u32, kind: u16, _f: &[dms::Field<'_>]) {
        *self.tracks[t as usize].children.entry(kind).or_default() += 1;
    }
    fn note(&mut self, t: u32, n: DmsNote) {
        let s = &mut self.tracks[t as usize];
        *s.children.entry(dms::EVENT_NOTE).or_default() += 1;
        s.notes += 1;
        s.crc.update(&n.digest_bytes());
        s.sum_pos += u64::from(n.position);
        s.sum_gate += u64::from(n.gate);
        s.sum_key += u64::from(n.key);
        s.sum_vel += u64::from(n.velocity);
        s.max_end = s.max_end.max(u64::from(n.position) + u64::from(n.gate));
    }
}

#[test]
#[ignore = "needs the owner's private DMS fixture and the oracle JSON"]
fn the_owner_dms_decodes_exactly_like_the_independent_oracle() {
    let path = env("PLUMSPIRIT_V11_DMS").expect("PLUMSPIRIT_V11_DMS");
    let o = oracle();
    let od = o.get("dms").expect("oracle dms");
    assert_eq!(od.get("sha256").and_then(Value::as_str), Some(DMS_SHA256));
    let t = Instant::now();
    let file = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(&path).unwrap());
    let mut d = DmsDigest::default();
    let s = dms::decode(file, &DecodeLimits::default(), Cancel::default(), &mut d).unwrap();
    let secs = t.elapsed().as_secs_f64();
    assert_eq!(u64::from(s.declared_inflated), num(od, &["declared"]));
    assert_eq!(s.inflated, num(od, &["inflated"]));
    assert_eq!(s.trailing_bytes, num(od, &["trailing_bytes"]));
    assert_eq!(s.compressed + 22 + s.trailing_bytes, num(od, &["file_bytes"]));
    assert_eq!(u64::from(s.ppq.unwrap()), num(od, &["ppq"]));
    assert_eq!(s.notes, num(od, &["note_containers"]));
    assert_eq!(s.note_layout_mismatches, 0);
    assert_eq!(s.nonmonotonic_notes, 0);
    for (id, n) in &s.root_counts {
        assert_eq!(*n, num(od, &["root_counts", &id.to_string()]), "root {id}");
    }
    let ot = od.get("tracks").and_then(Value::as_arr).unwrap();
    assert_eq!(d.tracks.len(), ot.len());
    assert_eq!(u64::from(s.tracks), ot.len() as u64);
    for (i, (a, b)) in d.tracks.iter().zip(ot).enumerate() {
        assert_eq!(a.notes, num(b, &["notes"]), "track {i}");
        assert_eq!(u64::from(a.crc.finish()), num(b, &["crc32"]), "track {i} crc");
        assert_eq!((a.sum_pos, a.sum_gate), (num(b, &["sum_pos"]), num(b, &["sum_gate"])));
        assert_eq!(
            (a.sum_key, a.sum_vel, a.max_end),
            (num(b, &["sum_key"]), num(b, &["sum_vel"]), num(b, &["max_end"]))
        );
        for (id, n) in &a.children {
            assert_eq!(*n, num(b, &["children", &id.to_string()]), "track {i} child {id}");
        }
    }
    println!(
        "DMS: {} tracks, {} notes, {} inflated bytes from {} compressed, {:.2} s, peak RSS {:?} KiB",
        s.tracks,
        s.notes,
        s.inflated,
        s.compressed,
        secs,
        peak_rss_kib()
    );
}

trait ObjLen {
    fn as_obj_len(&self) -> usize;
}

impl ObjLen for Value {
    fn as_obj_len(&self) -> usize {
        match self {
            Value::Obj(m) => m.len(),
            _ => panic!("not an object"),
        }
    }
}

/// V11-FMT-03: the imported Domino document holds exactly the source notes — per track, the CRC-32 over (position, key,
/// velocity, gate) of the notes in the document equals the oracle's CRC over the file's note containers.
#[test]
#[ignore = "needs the owner's private DMS fixture and the oracle JSON"]
fn the_owner_dms_imports_to_exactly_its_notes() {
    let path = env("PLUMSPIRIT_V11_DMS").expect("PLUMSPIRIT_V11_DMS");
    let o = oracle();
    let od = o.get("dms").expect("oracle dms");
    assert_eq!(od.get("sha256").and_then(Value::as_str), Some(DMS_SHA256));
    let t = Instant::now();
    let (doc, report) =
        import::import_path(std::path::Path::new(&path), &DecodeLimits::default(), ForeignControl::default())
            .unwrap()
            .expect("a Domino project");
    let secs = t.elapsed().as_secs_f64();
    let ot = od.get("tracks").and_then(Value::as_arr).unwrap();
    // Domino's Conductor (track 0, no notes) is not a PlumSpirit track.
    assert_eq!(num(&ot[0], &["notes"]), 0);
    assert_eq!(doc.tracks().len(), ot.len() - 1);
    assert_eq!(doc.division(), plumspirit_engine::model::timing::Division::ppqn(192));
    let mut total = 0u64;
    for (track, src) in doc.tracks().iter().zip(&ot[1..]) {
        let mut crc = Crc32::new();
        let (mut n, mut channels) = (0u64, 0u16);
        for v in track.notes.iter() {
            let note = DmsNote {
                position: v.start_tick as u32,
                key: v.attrs.pitch(),
                velocity: v.attrs.velocity(),
                gate: v.duration_ticks as u32,
            };
            crc.update(&note.digest_bytes());
            channels |= 1 << v.attrs.channel();
            n += 1;
        }
        assert_eq!(n, num(src, &["notes"]));
        assert_eq!(u64::from(crc.finish()), num(src, &["crc32"]));
        // one channel per track: the track's Domino channel (property 1001)
        let want =
            u8::from_str_radix(src.get("props").and_then(|p| p.get("1001")).and_then(Value::as_str).unwrap(), 16)
                .unwrap();
        if n > 0 {
            assert_eq!(channels, 1 << want);
        }
        total += n;
    }
    assert_eq!(total, num(od, &["note_containers"]));
    assert_eq!(report.imported_notes, total);
    assert_eq!(doc.conductor().tempo_points().len(), 8);
    assert!(doc.conductor().tempo_points().iter().all(|p| (p.bpm_f64() - 120.0).abs() < 1e-9));
    // the unverified track flag is reported, never applied silently
    assert!(report.lines.iter().any(|l| l.fidelity == Fidelity::NotApplied && l.subject == "Track flag 1015"));
    assert!(report.lines.iter().any(|l| l.fidelity == Fidelity::NotImported && l.detail.contains("event 2002")));
    println!(
        "DMS import: {} tracks, {} notes, {:.2} s, peak RSS {:?} KiB\n{}",
        doc.tracks().len(),
        total,
        secs,
        peak_rss_kib(),
        report.to_text()
    );
}

/// V11-FMT-03: the flattened FL Studio document equals the oracle's independent flattening — per Channel Rack channel:
/// count, sums and an order-independent digest over (start, length, key, velocity, channel).
#[test]
#[ignore = "needs the owner's private FLP fixture and the oracle JSON"]
fn the_owner_flp_flattens_exactly_like_the_independent_oracle() {
    let path = env("PLUMSPIRIT_V11_FLP").expect("PLUMSPIRIT_V11_FLP");
    let o = oracle();
    let of = o.get("flp").expect("oracle flp");
    assert_eq!(of.get("sha256").and_then(Value::as_str), Some(FLP_SHA256));
    let fl = of.get("flatten").expect("oracle flatten (rerun tools/v11_fixture_probe.py)");
    let t = Instant::now();
    let (doc, report) =
        import::import_path(std::path::Path::new(&path), &DecodeLimits::default(), ForeignControl::default())
            .unwrap()
            .expect("an FL Studio project");
    let secs = t.elapsed().as_secs_f64();
    let racks = fl.get("racks").unwrap();
    assert_eq!(doc.tracks().len(), racks.as_obj_len());
    assert_eq!(doc.division(), plumspirit_engine::model::timing::Division::ppqn(960));
    // tracks are in rack order; the fixture's racks 1..=12 are named "1".."12"
    let mut total = 0u64;
    for (i, track) in doc.tracks().iter().enumerate() {
        let rack = (i + 1).to_string();
        assert_eq!(track.name(), Some(rack.as_str()));
        let (mut n, mut ss, mut sl, mut sk, mut sv, mut sc, mut digest) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
        let mut last = 0u64;
        // v1.1.2 V112-FLP-ARR-01: the patterns are linked clips — the notes
        // the track plays (its own and its clips'), as the song plays them.
        let lanes: Vec<plumspirit_engine::model::placed::PlacedLane> = doc
            .placed_contents(i)
            .iter()
            .filter(|pc| !pc.placement.muted)
            .map(plumspirit_engine::model::placed::PlacedLane::of)
            .collect();
        for v in plumspirit_engine::model::placed::PlacedNotes::new(&lanes) {
            assert!(v.start_tick >= last);
            last = v.start_tick;
            let mut b = [0u8; 15];
            b[..8].copy_from_slice(&v.start_tick.to_le_bytes());
            b[8..12].copy_from_slice(&(v.duration_ticks as u32).to_le_bytes());
            b[12] = v.attrs.pitch();
            b[13] = v.attrs.velocity();
            b[14] = v.attrs.channel();
            digest = digest.wrapping_add(u64::from(Crc32::of(&b)));
            n += 1;
            ss += v.start_tick;
            sl += v.duration_ticks;
            sk += u64::from(v.attrs.pitch());
            sv += u64::from(v.attrs.velocity());
            sc += u64::from(v.attrs.channel());
        }
        let q = |f: &str| num(racks, &[&rack, f]);
        assert_eq!(n, q("notes"), "rack {rack}");
        assert_eq!((ss, sl, sk), (q("sum_start"), q("sum_len"), q("sum_key")), "rack {rack}");
        assert_eq!((sv, sc), (q("sum_vel"), q("sum_ch")), "rack {rack}");
        // the digest can exceed 2^53, so the oracle writes it as decimal text
        let want = racks.get(&rack).and_then(|r| r.get("digest")).and_then(Value::as_str);
        assert_eq!(Some(digest.to_string().as_str()), want, "rack {rack} digest");
        total += n;
    }
    assert_eq!(total, num(fl, &["total"]));
    assert_eq!(report.imported_notes, total);
    assert!((doc.conductor().tempo_points()[0].bpm_f64() - 320.0).abs() < 1e-9);
    println!(
        "FLP import: {} tracks, {} notes, {:.2} s, peak RSS {:?} KiB\n{}",
        doc.tracks().len(),
        total,
        secs,
        peak_rss_kib(),
        report.to_text()
    );
}
