//! V13-PERF-ERRORS (contract §049): a corrupt project file never panics the `.lup` reader, and what it does read is a
//! valid document. The MIDI readers have their own mutation tests (`malformed_midi.rs`, `v09_export_matrix.rs`,
//! `launch_compat_import.rs`); the FL Studio and Domino readers theirs in `interop::import`'s unit tests.

use plumspirit_engine::midi::import_bytes;
use plumspirit_engine::native::{project_from_bytes, project_to_bytes};

/// A small real project: the v0.4 journey MIDI saved as a current `.lup`,
/// and the stored v0.4 `.lup` itself (an older layout).
fn bases() -> Vec<Vec<u8>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mid = std::fs::read(dir.join("journey_v04.mid")).unwrap();
    let (doc, _) = import_bytes(&mid).unwrap();
    let now = project_to_bytes(&doc).unwrap();
    let old = std::fs::read(dir.join("journey_v04.lup")).unwrap();
    assert!(project_from_bytes(&now).is_ok() && project_from_bytes(&old).is_ok());
    vec![now, old]
}

#[test]
fn mutated_and_truncated_projects_never_panic_the_reader() {
    let mut seed = 0x0013_1u64;
    let mut rnd = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n.max(1)
    };
    let mut read = 0usize;
    let mut refused = 0usize;
    for base in bases() {
        let mut cases: Vec<Vec<u8>> = (0..base.len()).map(|n| base[..n].to_vec()).collect();
        for _ in 0..2_000 {
            let mut f = base.clone();
            for _ in 0..1 + rnd(3) {
                let i = rnd(f.len() as u64) as usize;
                match rnd(4) {
                    0 => f.truncate(i.max(1)),
                    1 => {
                        let j = i.min(f.len() - 1);
                        f[j] = rnd(256) as u8;
                    }
                    2 => f.insert(i, rnd(256) as u8),
                    _ => {
                        if f.len() > 1 {
                            let j = i.min(f.len() - 1);
                            f.remove(j);
                        }
                    }
                }
            }
            cases.push(f);
        }
        for (k, f) in cases.iter().enumerate() {
            let r = std::panic::catch_unwind(|| match project_from_bytes(f) {
                Ok((doc, _)) => {
                    for t in doc.tracks() {
                        t.notes.validate().unwrap();
                    }
                    true
                }
                Err(_) => false,
            });
            match r {
                Ok(true) => read += 1,
                Ok(false) => refused += 1,
                Err(_) => panic!("case {k} ({} bytes) panicked the .lup reader", f.len()),
            }
        }
    }
    // Most damage is caught (a checksum or a structure check).
    assert!(refused > read, "read {read}, refused {refused}");
}
