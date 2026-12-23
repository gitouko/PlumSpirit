//! V11-UPD-02 tests: signature, manifest rules, download checks, unpacking safety, install / rollback / recovery and
//! the trial start. Every key here is a throwaway made by the test (`minisign`, a dev-dependency); the owner's release
//! key is never used to sign anything in tests.

use super::*;
use std::cell::RefCell;
use std::io::Cursor;

struct Keys {
    pair: minisign::KeyPair,
    public: String,
}

fn keys() -> Keys {
    let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let public = pair.pk.to_base64();
    Keys { pair, public }
}

fn sign(k: &Keys, data: &[u8]) -> String {
    minisign::sign(Some(&k.pair.pk), &k.pair.sk, Cursor::new(data), Some("PlumSpirit test"), None).unwrap().to_string()
}

fn manifest(version: &str, name: &str, bytes: u64, sha: &str) -> Vec<u8> {
    serde_json::json!({
        "schema": 1,
        "product": "PlumSpirit",
        "version": version,
        "package": {
            "name": name,
            "url": format!("{DOWNLOAD_PREFIX}v{version}/{name}"),
            "bytes": bytes,
            "sha256": sha,
            "exe": format!("PlumSpirit v{version} (Windows x64)/PlumSpirit.exe"),
        },
        "notes": "test",
    })
    .to_string()
    .into_bytes()
}

fn sha_hex(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// A minimal stored ZIP (method 0) with these files.
fn make_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let crc = crc32fast::hash(data);
        let off = out.len() as u32;
        let n = name.as_bytes();
        let mut h = Vec::new();
        h.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        h.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        h.extend_from_slice(&crc.to_le_bytes());
        h.extend_from_slice(&(data.len() as u32).to_le_bytes());
        h.extend_from_slice(&(data.len() as u32).to_le_bytes());
        h.extend_from_slice(&(n.len() as u16).to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&h);
        out.extend_from_slice(n);
        out.extend_from_slice(data);
        let mut c = Vec::new();
        c.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        c.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        c.extend_from_slice(&crc.to_le_bytes());
        c.extend_from_slice(&(data.len() as u32).to_le_bytes());
        c.extend_from_slice(&(data.len() as u32).to_le_bytes());
        c.extend_from_slice(&(n.len() as u16).to_le_bytes());
        c.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        c.extend_from_slice(&0u32.to_le_bytes());
        c.extend_from_slice(&off.to_le_bytes());
        c.extend_from_slice(n);
        central.extend_from_slice(&c);
    }
    let cd_off = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ps_upd_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn the_owner_key_is_a_valid_minisign_public_key() {
    for k in UPDATE_KEYS {
        assert!(minisign_verify::PublicKey::from_base64(k).is_ok(), "{k}");
    }
    let pk = minisign::PublicKey::from_base64(UPDATE_KEYS[0]).unwrap();
    // Key id 6513168B725018CB as minisign prints it (little-endian).
    let id: String = pk.keynum().iter().rev().map(|b| format!("{b:02X}")).collect();
    assert_eq!(id, "6513168B725018CB");
}

#[test]
fn only_a_manifest_signed_with_a_built_in_key_is_accepted() {
    let k = keys();
    let other = keys();
    let m = manifest("1.2.0", "PlumSpirit-v1.2.0-Windows-x64.zip", 10, &"ab".repeat(32));
    let sig = sign(&k, &m);
    let ok = verify_manifest(&m, &sig, &[&k.public]).unwrap();
    assert_eq!(ok.version, "1.2.0");
    assert_eq!(ok.bytes, 10);
    // A second key in the list (a backup key) is found by its id.
    assert!(verify_manifest(&m, &sig, &[&other.public, &k.public]).is_ok());
    // Signed by someone else.
    let e = verify_manifest(&m, &sign(&other, &m), &[&k.public]).unwrap_err();
    assert!(e.0.contains("not signed with PlumSpirit's release key"), "{e}");
    // One byte of the manifest changed after signing.
    let mut t = m.clone();
    let i = t.iter().position(|&b| b == b'2').unwrap();
    t[i] = b'9';
    let e = verify_manifest(&t, &sig, &[&k.public]).unwrap_err();
    assert!(e.0.contains("altered"), "{e}");
    // The trusted comment changed (it is signed too).
    let forged = sig.replace("PlumSpirit test", "PlumSpirit tesT");
    assert!(verify_manifest(&m, &forged, &[&k.public]).is_err());
    // Garbage and oversize.
    assert!(verify_manifest(&m, "not a signature", &[&k.public]).is_err());
    assert!(verify_manifest(&vec![b' '; MAX_MANIFEST + 1], &sig, &[&k.public]).is_err());
    // The real built-in key never verifies a test signature.
    assert!(verify_manifest(&m, &sig, UPDATE_KEYS).is_err());
}

#[test]
fn manifests_must_point_at_the_release_page_and_be_newer() {
    let k = keys();
    let check = |v: serde_json::Value| {
        let b = v.to_string().into_bytes();
        verify_manifest(&b, &sign(&k, &b), &[&k.public])
    };
    let good = serde_json::from_slice::<serde_json::Value>(&manifest("1.2.0", "P.zip", 5, &"0".repeat(64))).unwrap();
    assert!(check(good.clone()).is_ok());
    let edit = |f: &dyn Fn(&mut serde_json::Value)| {
        let mut v = good.clone();
        f(&mut v);
        check(v)
    };
    for (what, f) in [
        (
            "other host",
            &(|v: &mut serde_json::Value| v["package"]["url"] = "https://evil.example/P.zip".into())
                as &dyn Fn(&mut serde_json::Value),
        ),
        ("other repository", &|v| {
            v["package"]["url"] = "https://github.com/someone/PlumSpirit/releases/download/v1/P.zip".into()
        }),
        ("http", &|v| v["package"]["url"] = "http://github.com/gitouko/PlumSpirit/releases/download/v1/P.zip".into()),
        ("dot dot", &|v| v["package"]["url"] = format!("{DOWNLOAD_PREFIX}../../x/P.zip").into()),
        ("name differs", &|v| v["package"]["name"] = "Q.zip".into()),
        ("size 0", &|v| v["package"]["bytes"] = 0.into()),
        ("size huge", &|v| v["package"]["bytes"] = (MAX_PACKAGE + 1).into()),
        ("bad hash", &|v| v["package"]["sha256"] = "xyz".into()),
        ("unsafe exe", &|v| v["package"]["exe"] = "../PlumSpirit.exe".into()),
        ("other exe", &|v| v["package"]["exe"] = "a/evil.exe".into()),
        ("product", &|v| v["product"] = "Other".into()),
        ("schema", &|v| v["schema"] = 2.into()),
        ("version", &|v| v["version"] = "banana".into()),
    ] {
        assert!(edit(f).is_err(), "{what} accepted");
    }
    let m = check(good).unwrap();
    assert!(accept(&m, "1.1.0").is_ok());
    assert!(accept(&m, "1.2.0").is_err(), "the same version is not installed again");
    assert!(accept(&m, "1.3.0").is_err(), "no downgrade");
}

#[test]
fn package_paths_are_checked() {
    for good in ["PlumSpirit.exe", "docs/README.md", "PlumSpirit v1.2.0 (Windows x64)/legal/MIT.txt"] {
        assert!(safe_relative(good).is_some(), "{good}");
    }
    for bad in [
        "", "/etc/passwd", "../x", "a/../b", "a//b", "C:/x", "a\\b", "a/./b", "CON", "docs/nul.txt", "com1",
        "LPT9.log", "a/b.", "a/b ", "x?y", "a\0b",
    ] {
        assert!(safe_relative(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn downloads_are_bounded_and_hashed() {
    let data = b"0123456789".to_vec();
    let m = Manifest {
        version: "1.2.0".into(),
        asset_name: "P.zip".into(),
        asset_url: format!("{DOWNLOAD_PREFIX}v1.2.0/P.zip"),
        bytes: data.len() as u64,
        sha256: sha_hex(&data),
        exe: "PlumSpirit.exe".into(),
        notes: String::new(),
    };
    let mut out = Vec::new();
    let mut s = PackageSink::new(&mut out, &m);
    s.write(&data[..4]).unwrap();
    s.write(&data[4..]).unwrap();
    s.finish(&m).unwrap();
    assert_eq!(out, data);
    let mut s = PackageSink::new(Vec::new(), &m);
    assert!(s.write(&[0u8; 11]).is_err(), "more than signed");
    let mut s = PackageSink::new(Vec::new(), &m);
    s.write(&data[..9]).unwrap();
    assert!(s.finish(&m).unwrap_err().0.contains("incomplete"));
    let mut s = PackageSink::new(Vec::new(), &m);
    s.write(b"0123456788").unwrap();
    assert!(s.finish(&m).unwrap_err().0.contains("SHA-256"));
}

#[test]
fn unpacking_drops_the_top_folder_and_refuses_unsafe_entries() {
    let d = tmp("extract");
    let m = Manifest {
        version: "1.2.0".into(),
        asset_name: "P.zip".into(),
        asset_url: String::new(),
        bytes: 0,
        sha256: String::new(),
        exe: "PlumSpirit v1.2.0 (Windows x64)/PlumSpirit.exe".into(),
        notes: String::new(),
    };
    let top = "PlumSpirit v1.2.0 (Windows x64)";
    let z =
        make_zip(&[(&format!("{top}/PlumSpirit.exe"), b"NEW EXE"), (&format!("{top}/docs/README.md"), b"new readme")]);
    std::fs::write(d.join("p.zip"), &z).unwrap();
    let (files, exe) = extract(&d.join("p.zip"), &d.join("staging"), &m).unwrap();
    assert_eq!(exe, PathBuf::from("PlumSpirit.exe"));
    assert_eq!(files, vec![PathBuf::from("PlumSpirit.exe"), PathBuf::from("docs/README.md")]);
    assert_eq!(std::fs::read(d.join("staging/PlumSpirit.exe")).unwrap(), b"NEW EXE");
    for (name, why) in [("x/../../evil.exe", "unsafe path"), ("/abs.txt", "unsafe path")] {
        let z = make_zip(&[(name, b"x"), ("x/PlumSpirit.exe", b"e")]);
        std::fs::write(d.join("bad.zip"), &z).unwrap();
        let e = extract(&d.join("bad.zip"), &d.join("staging2"), &m).unwrap_err();
        assert!(e.0.contains(why), "{name}: {e}");
    }
    assert!(!d.parent().unwrap().join("evil.exe").exists());
    let z = make_zip(&[("a/readme.txt", b"no program")]);
    std::fs::write(d.join("noexe.zip"), &z).unwrap();
    assert!(extract(&d.join("noexe.zip"), &d.join("staging3"), &m).unwrap_err().0.contains("no PlumSpirit.exe"));
    // A damaged entry (CRC) is refused.
    let mut z = make_zip(&[(&format!("{top}/PlumSpirit.exe"), b"NEW EXE")]);
    let i = z.windows(7).position(|w| w == b"NEW EXE").unwrap();
    z[i] = b'X';
    std::fs::write(d.join("crc.zip"), &z).unwrap();
    assert!(extract(&d.join("crc.zip"), &d.join("staging4"), &m).is_err());
    std::fs::remove_dir_all(&d).ok();
}

/// An install folder with an old program, docs and a user's SoundFont, and a staged new version.
fn installed(name: &str) -> (Dirs, Vec<PathBuf>) {
    let d = tmp(name);
    let dirs = Dirs { install: d.clone() };
    std::fs::create_dir_all(d.join("docs")).unwrap();
    std::fs::create_dir_all(d.join("SoundFonts")).unwrap();
    std::fs::write(d.join("PlumSpirit.exe"), b"OLD EXE").unwrap();
    std::fs::write(d.join("docs/README.md"), b"old readme").unwrap();
    std::fs::write(d.join("SoundFonts/mine.sf2"), b"user data").unwrap();
    let s = dirs.staging();
    std::fs::create_dir_all(s.join("docs")).unwrap();
    std::fs::write(s.join("PlumSpirit.exe"), b"NEW EXE").unwrap();
    std::fs::write(s.join("docs/README.md"), b"new readme").unwrap();
    std::fs::write(s.join("docs/NEW.md"), b"added").unwrap();
    let files = vec![PathBuf::from("PlumSpirit.exe"), PathBuf::from("docs/README.md"), PathBuf::from("docs/NEW.md")];
    (dirs, files)
}

fn read(d: &Dirs, rel: &str) -> Option<Vec<u8>> {
    std::fs::read(d.install.join(rel)).ok()
}

#[test]
fn install_replaces_only_package_files_and_rollback_restores_exactly() {
    let (dirs, files) = installed("apply");
    let j = apply(&dirs, &files, "1.1.0", "1.2.0").unwrap();
    assert_eq!(read(&dirs, "PlumSpirit.exe").unwrap(), b"NEW EXE");
    assert_eq!(read(&dirs, "docs/NEW.md").unwrap(), b"added");
    assert_eq!(read(&dirs, "SoundFonts/mine.sf2").unwrap(), b"user data");
    assert_eq!(std::fs::read(dirs.backup().join("PlumSpirit.exe")).unwrap(), b"OLD EXE");
    assert_eq!(dirs.read_journal().unwrap(), j);
    rollback(&dirs, &j).unwrap();
    assert_eq!(read(&dirs, "PlumSpirit.exe").unwrap(), b"OLD EXE");
    assert_eq!(read(&dirs, "docs/README.md").unwrap(), b"old readme");
    assert!(read(&dirs, "docs/NEW.md").is_none());
    assert_eq!(read(&dirs, "SoundFonts/mine.sf2").unwrap(), b"user data");
    assert!(dirs.read_journal().is_none());
    // A failure part-way (a staged file missing) undoes the steps done.
    let (dirs, mut files) = installed("apply_fail");
    files.insert(1, PathBuf::from("docs/MISSING.md"));
    assert!(apply(&dirs, &files, "1.1.0", "1.2.0").is_err());
    assert_eq!(read(&dirs, "PlumSpirit.exe").unwrap(), b"OLD EXE");
    assert_eq!(read(&dirs, "docs/README.md").unwrap(), b"old readme");
    assert!(dirs.read_journal().is_none());
    for d in [&dirs.install] {
        std::fs::remove_dir_all(d).ok();
    }
}

#[test]
fn an_interrupted_install_is_rolled_back_at_the_next_start() {
    let (dirs, files) = installed("recover");
    let mut j = apply(&dirs, &files, "1.1.0", "1.2.0").unwrap();
    // The trial start itself does not roll back.
    assert_eq!(recover(&dirs, true), None);
    let msg = recover(&dirs, false).expect("restored");
    assert!(msg.contains("1.1.0 was restored"), "{msg}");
    assert_eq!(read(&dirs, "PlumSpirit.exe").unwrap(), b"OLD EXE");
    // A confirmed install is finished (backup and journal removed).
    let (dirs, files) = installed("recover_ok");
    j = apply(&dirs, &files, "1.1.0", "1.2.0").unwrap();
    let _ = j;
    finish(&dirs);
    assert!(!dirs.backup().exists());
    assert!(dirs.read_journal().is_none());
    assert_eq!(recover(&dirs, false), None);
    assert_eq!(read(&dirs, "PlumSpirit.exe").unwrap(), b"NEW EXE");
    std::fs::remove_dir_all(&dirs.install).ok();
}

#[test]
fn the_new_version_must_confirm_or_the_old_one_returns() {
    // Confirmed: the new program writes the marker.
    let (dirs, files) = installed("trial_ok");
    let calls = RefCell::new(Vec::<Vec<String>>::new());
    let marker = dirs.confirm_marker();
    let t = install_and_restart(
        &dirs,
        &files,
        Path::new("PlumSpirit.exe"),
        "1.1.0",
        "1.2.0",
        |exe, args| {
            assert_eq!(std::fs::read(exe).unwrap(), b"NEW EXE");
            calls.borrow_mut().push(args.to_vec());
            std::fs::write(&marker, b"ok").unwrap();
            Ok((|| true, || {}))
        },
        Duration::from_secs(5),
    )
    .unwrap();
    assert_eq!(t, Trial::Confirmed);
    assert_eq!(calls.borrow()[0][0], "--confirm-update");
    assert_eq!(read(&dirs, "PlumSpirit.exe").unwrap(), b"NEW EXE");
    // It exits at once: rolled back, the old version started again.
    for (name, alive, timeout) in [("trial_exit", false, 5u64), ("trial_hang", true, 0)] {
        let (dirs, files) = installed(name);
        let calls = RefCell::new(Vec::<(Vec<u8>, Vec<String>)>::new());
        let killed = RefCell::new(false);
        let t = install_and_restart(
            &dirs,
            &files,
            Path::new("PlumSpirit.exe"),
            "1.1.0",
            "1.2.0",
            |exe, args| {
                calls.borrow_mut().push((std::fs::read(exe).unwrap(), args.to_vec()));
                Ok((move || alive, || *killed.borrow_mut() = true))
            },
            Duration::from_millis(timeout * 100),
        )
        .unwrap();
        assert_eq!(t, if alive { Trial::TimedOut } else { Trial::Exited }, "{name}");
        assert_eq!(*killed.borrow(), alive, "a hung start is stopped");
        assert_eq!(read(&dirs, "PlumSpirit.exe").unwrap(), b"OLD EXE");
        assert!(read(&dirs, "docs/NEW.md").is_none());
        let c = calls.borrow();
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].0, b"OLD EXE", "the old program is started again");
        assert_eq!(c[1].1[0], "--update-rolled-back");
        std::fs::remove_dir_all(&dirs.install).ok();
    }
    std::fs::remove_dir_all(&dirs.install).ok();
}

/// Download → verify → newer → hash → unpack, end to end with a fake network; a tampered package leaves nothing behind.
#[test]
fn staging_an_update_end_to_end() {
    let k = keys();
    let top = "PlumSpirit v1.2.0 (Windows x64)";
    let zip = make_zip(&[(&format!("{top}/PlumSpirit.exe"), b"NEW EXE"), (&format!("{top}/docs/README.md"), b"r")]);
    let name = "PlumSpirit-v1.2.0-Windows-x64.zip";
    let m = manifest("1.2.0", name, zip.len() as u64, &sha_hex(&zip));
    let sig = sign(&k, &m);
    let base = format!("{DOWNLOAD_PREFIX}v1.2.0/");
    let serve = |body: Vec<u8>| {
        let (m, sig, base) = (m.clone(), sig.clone(), base.clone());
        move |url: &str, limit: u64, sink: &mut dyn FnMut(&[u8]) -> Result<(), UpdateError>| {
            let data = if url == format!("{base}{MANIFEST_ASSET}") {
                m.clone()
            } else if url == format!("{base}{SIGNATURE_ASSET}") {
                sig.clone().into_bytes()
            } else if url.ends_with(".zip") {
                body.clone()
            } else {
                return Err(UpdateError("404".into()));
            };
            if data.len() as u64 > limit {
                return Err(UpdateError("too large".into()));
            }
            for c in data.chunks(3) {
                sink(c)?;
            }
            Ok(())
        }
    };
    let dirs = Dirs { install: tmp("stage") };
    let seen = RefCell::new(0u64);
    let get = serve(zip.clone());
    let s = stage(
        &dirs,
        &format!("{base}{MANIFEST_ASSET}"),
        &format!("{base}{SIGNATURE_ASSET}"),
        "1.1.0",
        &[&k.public],
        &get,
        &|done, _| *seen.borrow_mut() = done,
    )
    .unwrap();
    assert_eq!(s.manifest.version, "1.2.0");
    assert_eq!(s.exe, PathBuf::from("PlumSpirit.exe"));
    assert_eq!(*seen.borrow(), zip.len() as u64);
    assert_eq!(std::fs::read(dirs.staging().join("PlumSpirit.exe")).unwrap(), b"NEW EXE");
    // Already this version: refused before downloading the package.
    let e = stage(
        &dirs,
        &format!("{base}{MANIFEST_ASSET}"),
        &format!("{base}{SIGNATURE_ASSET}"),
        "1.2.0",
        &[&k.public],
        &get,
        &|_, _| {},
    )
    .unwrap_err();
    assert!(e.0.contains("not newer"), "{e}");
    // A swapped package: the hash fails, nothing is kept.
    let mut evil = zip.clone();
    let i = evil.windows(7).position(|w| w == b"NEW EXE").unwrap();
    evil[i] = b'E';
    let bad = serve(evil);
    let _ = std::fs::remove_file(dirs.package());
    let e = stage(
        &dirs,
        &format!("{base}{MANIFEST_ASSET}"),
        &format!("{base}{SIGNATURE_ASSET}"),
        "1.1.0",
        &[&k.public],
        &bad,
        &|_, _| {},
    )
    .unwrap_err();
    assert!(e.0.contains("SHA-256"), "{e}");
    assert!(!dirs.work().join("package.part").exists() && !dirs.package().exists());
    // Addresses outside the release page are not even fetched.
    assert!(
        stage(
            &dirs,
            "https://evil.example/update.json",
            &format!("{base}{SIGNATURE_ASSET}"),
            "1.1.0",
            &[&k.public],
            &get,
            &|_, _| {}
        )
        .is_err()
    );
    // The owner's key does not accept the test signature.
    assert!(
        stage(
            &dirs,
            &format!("{base}{MANIFEST_ASSET}"),
            &format!("{base}{SIGNATURE_ASSET}"),
            "1.1.0",
            UPDATE_KEYS,
            &get,
            &|_, _| {}
        )
        .is_err()
    );
    std::fs::remove_dir_all(&dirs.install).ok();
}

/// The file `tools/make_update_manifest.py` wrote for the v1.1.0 package (verbatim) is accepted as a manifest once
/// signed, so the release tool and the updater agree on the format.
#[test]
fn the_release_tool_manifest_is_accepted() {
    const TOOL_OUTPUT: &str = r#"{
 "schema": 1,
 "product": "PlumSpirit",
 "version": "1.1.0",
 "package": {
  "name": "PlumSpirit-v1.1.0-Windows-x64.zip",
  "url": "https://github.com/gitouko/PlumSpirit/releases/download/v1.1.0/PlumSpirit-v1.1.0-Windows-x64.zip",
  "bytes": 17839902,
  "sha256": "2fd0f32fc7693d4dd7e77664a2c51199423b3faab4afe0c5f147ebf8f1e1ea81",
  "exe": "PlumSpirit v1.1.0 (Windows x64)/PlumSpirit.exe"
 },
 "notes": "PlumSpirit 1.1.0"
}"#;
    let k = keys();
    let m = verify_manifest(TOOL_OUTPUT.as_bytes(), &sign(&k, TOOL_OUTPUT.as_bytes()), &[&k.public]).unwrap();
    assert_eq!(m.version, "1.1.0");
    assert_eq!(m.exe, "PlumSpirit v1.1.0 (Windows x64)/PlumSpirit.exe");
    assert!(m.asset_url.starts_with(DOWNLOAD_PREFIX));
    assert!(accept(&m, "1.0.3").is_ok() && accept(&m, "1.1.0").is_err());
}

/// Manual check of a real release package (ignored by default): `PS_UPDATE_ZIP=<zip> PS_UPDATE_JSON=<update.json> cargo
/// test -p plumspirit --bin PlumSpirit real_release_package_unpacks -- --ignored`.
#[test]
#[ignore]
fn real_release_package_unpacks() {
    let zip = PathBuf::from(std::env::var("PS_UPDATE_ZIP").expect("PS_UPDATE_ZIP"));
    let json = std::fs::read(std::env::var("PS_UPDATE_JSON").expect("PS_UPDATE_JSON")).unwrap();
    let m = parse_manifest(&json).unwrap();
    let mut sink = PackageSink::new(Vec::new(), &m);
    sink.write(&std::fs::read(&zip).unwrap()).unwrap();
    sink.finish(&m).unwrap();
    let d = tmp("real");
    let (files, exe) = extract(&zip, &d.join("staging"), &m).unwrap();
    assert_eq!(exe, PathBuf::from("PlumSpirit.exe"));
    assert!(files.iter().any(|f| f.starts_with("docs")));
    println!("{} files unpacked; program {}", files.len(), exe.display());
    std::fs::remove_dir_all(&d).ok();
}
